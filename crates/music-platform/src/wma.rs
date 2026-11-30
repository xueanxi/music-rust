//! WMA decoding through Windows Media Foundation.
//!
//! Symphonia has no WMA decoder, so this module asks the OS for one: an
//! `IMFSourceReader` inserts the WMA decoder and outputs 16-bit PCM at the
//! source rate/channels, which we convert to the interleaved `f32` the player
//! expects. Metadata lives in `music-codec::asf` and needs no COM.
//!
//! Media Foundation is COM-based and the SourceReader is created and used on
//! the playback thread (already MTA for WASAPI), so no interface ever crosses
//! an apartment. `MFStartup` is process-wide and runs once.

use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::slice;
use std::sync::OnceLock;
use std::time::Duration;

use music_core::error::DecodeError;
use music_core::model::SourceSpec;
use music_core::ports::{AudioSource, ChunkStatus, SourceFactory};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFSourceReader, MFAudioFormat_PCM, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Audio, MFStartup, MFSTARTUP_NOSOCKET,
    MF_E_TOPO_CODEC_NOT_FOUND, MF_E_UNSUPPORTED_BYTESTREAM_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Variant::{VT_I8, VT_UI8};

use crate::audio::wasapi::ensure_com;

/// `SourceFactory` for WMA files.
#[derive(Clone, Copy, Debug, Default)]
pub struct WmaFactory;

impl WmaFactory {
    pub const fn new() -> Self {
        Self
    }
}

impl SourceFactory for WmaFactory {
    fn extensions(&self) -> &'static [&'static str] {
        &["wma"]
    }

    fn open(&self, path: &Path) -> Result<Box<dyn AudioSource>, DecodeError> {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        if !extension.eq_ignore_ascii_case("wma") {
            return Err(DecodeError::UnsupportedFormat(extension.to_owned()));
        }
        WmaSource::open(path).map(|source| Box::new(source) as Box<dyn AudioSource>)
    }
}

/// One open WMA stream, decoded to interleaved `f32` through Media Foundation.
pub struct WmaSource {
    reader: IMFSourceReader,
    sample_rate: u32,
    channels: u16,
    duration: Option<Duration>,
    buffer: Vec<f32>,
    buffer_pos: usize,
    eof: bool,
    /// Set by `seek`; the first packet after the seek tells us where the
    /// decoder actually landed, so the difference can be discarded exactly.
    pending_seek: Option<Duration>,
    discard: usize,
}

// SAFETY: the SourceReader is created, used and dropped on the playback thread
// (MTA). Media Foundation's SourceReader is free-threaded, but the COM
// apartment still belongs to that thread, so moving it elsewhere is not
// intended; the trait requires `Send` only because transports live on their own
// thread.
unsafe impl Send for WmaSource {}

impl WmaSource {
    fn open(path: &Path) -> Result<Self, DecodeError> {
        ensure_com().map_err(|err| DecodeError::Corrupt(err.to_string()))?;
        mf_startup()?;

        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        let reader =
            unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None) }.map_err(map_mf)?;
        let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        unsafe {
            reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .map_err(map_mf)?;
            reader.SetStreamSelection(stream, true).map_err(map_mf)?;
        }

        let native = unsafe { reader.GetNativeMediaType(stream, 0) }.map_err(map_mf)?;
        let channels = unsafe { native.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.map_err(map_mf)?;
        let sample_rate =
            unsafe { native.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.map_err(map_mf)?;
        if channels == 0 || channels > u32::from(u16::MAX) || sample_rate == 0 {
            return Err(DecodeError::Corrupt(
                "WMA stream has no usable rate/channels".to_owned(),
            ));
        }
        let channels = channels as u16;

        let pcm = pcm_type(sample_rate, channels)?;
        unsafe { reader.SetCurrentMediaType(stream, None, &pcm) }.map_err(map_mf)?;
        let current = unsafe { reader.GetCurrentMediaType(stream) }.map_err(map_mf)?;
        let bits = unsafe { current.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE) }.map_err(map_mf)?;
        if bits != 16 {
            return Err(DecodeError::UnsupportedFormat(format!(
                "WMA output is {bits}-bit, expected 16-bit PCM"
            )));
        }

        let duration = unsafe {
            reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|value| prop_u64(&value))
                .filter(|ticks| *ticks > 0)
                .map(|ticks| Duration::from_nanos(ticks.saturating_mul(100)))
        };

        Ok(Self {
            reader,
            sample_rate,
            channels,
            duration,
            buffer: Vec::new(),
            buffer_pos: 0,
            eof: false,
            pending_seek: None,
            discard: 0,
        })
    }

    fn frames_available(&self) -> usize {
        (self.buffer.len() - self.buffer_pos) / usize::from(self.channels)
    }

    /// Read one packet into `buffer`; `false` at end of stream.
    fn read_packet(&mut self) -> Result<bool, DecodeError> {
        loop {
            let mut flags = 0u32;
            let mut timestamp = 0i64;
            let mut sample: Option<IMFSample> = None;
            unsafe {
                self.reader
                    .ReadSample(
                        MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut timestamp),
                        Some(&mut sample),
                    )
                    .map_err(map_mf)?;
            }
            let at_end = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            let Some(sample) = sample else {
                if at_end {
                    self.eof = true;
                    return Ok(false);
                }
                continue;
            };

            let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(map_mf)?;
            let mut data: *mut u8 = ptr::null_mut();
            let mut len = 0u32;
            unsafe {
                buffer
                    .Lock(&mut data, None, Some(&mut len))
                    .map_err(map_mf)?;
            }
            if !len.is_multiple_of(2) {
                unsafe {
                    let _ = buffer.Unlock();
                }
                return Err(DecodeError::Corrupt("odd PCM byte count".to_owned()));
            }
            let bytes = unsafe { slice::from_raw_parts(data, len as usize) };
            let mut decoded: Vec<f32> = Vec::with_capacity(bytes.len() / 2);
            decoded.extend(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0),
            );
            unsafe {
                buffer.Unlock().map_err(map_mf)?;
            }

            if let Some(target) = self.pending_seek.take() {
                self.plan_discard(target, timestamp);
            }
            if self.discard > 0 {
                let drop = self.discard.min(decoded.len());
                decoded.drain(..drop);
                self.discard -= drop;
            }
            if !decoded.is_empty() {
                self.buffer.extend_from_slice(&decoded);
            }
            if at_end {
                self.eof = true;
            }
            return Ok(true);
        }
    }

    /// WMA seeks to a packet boundary at or before the target; discard the
    /// difference using the first packet's timestamp.
    fn plan_discard(&mut self, target: Duration, timestamp: i64) {
        if timestamp <= 0 {
            return;
        }
        let start = Duration::from_nanos((timestamp as u64).saturating_mul(100));
        if start >= target {
            return;
        }
        let frames =
            ((target - start).as_secs_f64() * f64::from(self.sample_rate)).round() as usize;
        self.discard = frames.saturating_mul(usize::from(self.channels));
    }
}

impl AudioSource for WmaSource {
    fn spec(&self) -> SourceSpec {
        SourceSpec {
            sample_rate: self.sample_rate,
            channels: self.channels,
            duration: self.duration,
        }
    }

    fn seek(&mut self, to: Duration) -> Result<(), DecodeError> {
        unsafe {
            self.reader
                .Flush(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32)
                .map_err(map_mf)?;
        }
        let ticks = i64::try_from(to.as_nanos() / 100).unwrap_or(i64::MAX);
        let position = prop_time(ticks);
        unsafe {
            self.reader
                .SetCurrentPosition(&GUID::zeroed(), &position)
                .map_err(map_mf)?;
        }
        self.buffer.clear();
        self.buffer_pos = 0;
        self.eof = false;
        self.pending_seek = Some(to);
        self.discard = 0;
        Ok(())
    }

    fn next_chunk(&mut self, max_frames: usize) -> Result<(Vec<f32>, ChunkStatus), DecodeError> {
        if max_frames == 0 {
            let status = if self.eof && self.frames_available() == 0 {
                ChunkStatus::Eof
            } else {
                ChunkStatus::Data
            };
            return Ok((Vec::new(), status));
        }

        while self.frames_available() < max_frames && !self.eof {
            if !self.read_packet()? {
                break;
            }
        }

        let frames = self.frames_available().min(max_frames);
        let start = self.buffer_pos;
        let end = start + frames * usize::from(self.channels);
        let out = self.buffer[start..end].to_vec();
        // Same trap as `SymphoniaSource::next_chunk`: a cursor alone leaks, because the
        // residue only hits zero when packet and chunk sizes happen to divide. Drop what was
        // handed out instead of advancing past it.
        self.buffer.drain(..end);
        self.buffer_pos = 0;
        let status = if self.eof && self.frames_available() == 0 {
            ChunkStatus::Eof
        } else {
            ChunkStatus::Data
        };
        Ok((out, status))
    }
}

fn pcm_type(sample_rate: u32, channels: u16) -> Result<IMFMediaType, DecodeError> {
    let pcm = unsafe { MFCreateMediaType() }.map_err(map_mf)?;
    let channels_u32 = u32::from(channels);
    unsafe {
        pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .and_then(|()| pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM))
            .and_then(|()| pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels_u32))
            .and_then(|()| pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate))
            .and_then(|()| pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16))
            .and_then(|()| pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels_u32 * 2))
            .and_then(|()| {
                pcm.SetUINT32(
                    &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                    sample_rate.saturating_mul(channels_u32).saturating_mul(2),
                )
            })
            .map_err(map_mf)?;
    }
    Ok(pcm)
}

fn prop_time(ticks: i64) -> PROPVARIANT {
    PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_I8,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 { hVal: ticks },
            }),
        },
    }
}

fn prop_u64(value: &PROPVARIANT) -> Option<u64> {
    // SAFETY: `vt` says which union arm is valid; only the matching arm is read.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        match inner.vt {
            VT_UI8 => Some(inner.Anonymous.uhVal),
            VT_I8 => u64::try_from(inner.Anonymous.hVal).ok(),
            _ => None,
        }
    }
}

fn mf_startup() -> Result<(), DecodeError> {
    static START: OnceLock<Result<(), String>> = OnceLock::new();
    match START.get_or_init(|| {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }.map_err(|err| err.to_string())
    }) {
        Ok(()) => Ok(()),
        Err(err) => Err(DecodeError::UnsupportedFormat(format!(
            "Media Foundation 初始化失败：{err}"
        ))),
    }
}

fn map_mf(err: windows::core::Error) -> DecodeError {
    let code = err.code();
    if code == MF_E_TOPO_CODEC_NOT_FOUND || code == MF_E_UNSUPPORTED_BYTESTREAM_TYPE {
        DecodeError::UnsupportedFormat(format!("WMA：{err}"))
    } else {
        DecodeError::Corrupt(format!("WMA：{err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::ports::AudioSource;

    const CHUNK_FRAMES: usize = 2048;

    /// Same regression as the MP3 source: a whole stream must not stay in the decode buffer.
    ///
    /// 2048 is what the player asks for; 997 is deliberately unaligned with Media Foundation's
    /// packet size so the read cursor's residue can never land on exactly zero. That second
    /// case is the one that catches a cursor that is never compacted — with only the aligned
    /// size the residue happens to return to zero and the leak stays hidden.
    #[test]
    fn a_whole_stream_does_not_accumulate_in_the_decode_buffer() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/wma/tone.wma");
        for chunk_frames in [CHUNK_FRAMES, 997] {
            let mut source = WmaSource::open(&path).expect("wma fixture");
            let channels = usize::from(source.channels);
            // A request plus at most two packets of residue; loose because MF packets vary.
            let ceiling = (chunk_frames + 8192) * channels;

            let mut peak = 0;
            loop {
                let (_samples, status) = source.next_chunk(chunk_frames).expect("decode");
                peak = peak.max(source.buffer.len());
                if status == ChunkStatus::Eof {
                    break;
                }
            }
            assert!(
                peak <= ceiling,
                "chunk {chunk_frames}: decode buffer peaked at {peak} samples, ceiling is {ceiling}"
            );
        }
    }
}
