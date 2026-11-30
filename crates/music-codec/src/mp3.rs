//! MP3 (`SourceFactory` / `AudioSource`) built on symphonia 0.6.
//!
//! The public surface is format-neutral (`music_core::ports`); symphonia never leaks out of
//! this crate. Samples are handed out as interleaved `f32`, which is what the WASAPI sink
//! expects regardless of the source bit depth.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use music_core::error::DecodeError;
use music_core::model::SourceSpec;
use music_core::ports::{AudioSource, ChunkStatus, SourceFactory};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

use crate::pcm::to_interleaved_f32;
use crate::skip_id3::SkipId3Source;

/// `SourceFactory` for MP3 files.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mp3Factory;

impl Mp3Factory {
    pub const fn new() -> Self {
        Self
    }
}

impl SourceFactory for Mp3Factory {
    fn extensions(&self) -> &'static [&'static str] {
        &["mp3"]
    }

    fn open(&self, path: &Path) -> Result<Box<dyn AudioSource>, DecodeError> {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        if !extension.eq_ignore_ascii_case("mp3") {
            return Err(DecodeError::UnsupportedFormat(extension.to_owned()));
        }

        match open_source(path, false) {
            Ok(source) => Ok(Box::new(source)),
            Err(first) => {
                // decisions.md T17: a corrupt ID3 tag must not cost us the audio behind it.
                // Retry exactly once with the tag hidden, and only for the two failures that a
                // bad tag actually produces.
                let retryable =
                    matches!(first, DecodeError::Corrupt(_) | DecodeError::UnexpectedEof);
                if retryable && starts_with_id3(path) {
                    open_source(path, true).map(|source| Box::new(source) as Box<dyn AudioSource>)
                } else {
                    Err(first)
                }
            }
        }
    }
}

fn starts_with_id3(path: &Path) -> bool {
    let mut magic = [0u8; 3];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && &magic == b"ID3"
}

fn open_source(path: &Path, skip_id3: bool) -> Result<Mp3Source, DecodeError> {
    let file = File::open(path).map_err(DecodeError::Io)?;
    let source: Box<dyn MediaSource> = if skip_id3 {
        Box::new(SkipId3Source::new(Box::new(file)).map_err(DecodeError::Io)?)
    } else {
        Box::new(file)
    };
    let stream = MediaSourceStream::new(source, Default::default());

    let mut hint = Hint::new();
    hint.with_extension("mp3");

    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(map_probe_error)?;

    let track = format
        .first_track(TrackType::Audio)
        .ok_or_else(|| DecodeError::Corrupt("no audio track".to_owned()))?;
    let track_id = track.id;
    let params = match track.codec_params.as_ref() {
        Some(CodecParameters::Audio(params)) => params.clone(),
        _ => return Err(DecodeError::Corrupt("track is not audio".to_owned())),
    };
    let sample_rate = params
        .sample_rate
        .ok_or_else(|| DecodeError::Corrupt("missing sample rate".to_owned()))?;
    let channels = params
        .channels
        .as_ref()
        .map(|channels| channels.count())
        .ok_or_else(|| DecodeError::Corrupt("missing channel layout".to_owned()))?;
    let channels = u16::try_from(channels)
        .map_err(|_| DecodeError::Corrupt("channel count out of range".to_owned()))?;
    if channels == 0 {
        return Err(DecodeError::Corrupt("zero channels".to_owned()));
    }

    let time_base = track.time_base;
    let duration = match (time_base, track.duration) {
        (Some(time_base), Some(duration)) => time_base
            .calc_duration(duration)
            .and_then(|time| u64::try_from(time.as_nanos()).ok())
            .map(Duration::from_nanos),
        _ => None,
    };

    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(map_decode_error)?;

    Ok(Mp3Source {
        format,
        decoder,
        track_id,
        sample_rate,
        channels,
        time_base,
        duration,
        buffer: Vec::new(),
        buffer_pos: 0,
        eof: false,
    })
}

fn map_probe_error(err: SymphoniaError) -> DecodeError {
    match err {
        SymphoniaError::IoError(err) => map_io_error(err),
        SymphoniaError::Unsupported(feature) => DecodeError::UnsupportedFormat(feature.to_owned()),
        SymphoniaError::DecodeError(message) => DecodeError::Corrupt(message.to_owned()),
        SymphoniaError::SeekError(kind) => DecodeError::Corrupt(format!("seek: {kind:?}")),
        SymphoniaError::LimitError(message) => DecodeError::Corrupt(message.to_owned()),
        SymphoniaError::ResetRequired => DecodeError::Corrupt("probe needs a reset".to_owned()),
        other => DecodeError::Corrupt(other.to_string()),
    }
}

fn map_decode_error(err: SymphoniaError) -> DecodeError {
    match err {
        SymphoniaError::IoError(err) => map_io_error(err),
        SymphoniaError::Unsupported(feature) => DecodeError::UnsupportedFormat(feature.to_owned()),
        SymphoniaError::DecodeError(message) => DecodeError::Corrupt(message.to_owned()),
        SymphoniaError::SeekError(kind) => DecodeError::Corrupt(format!("seek: {kind:?}")),
        SymphoniaError::LimitError(message) => DecodeError::Corrupt(message.to_owned()),
        SymphoniaError::ResetRequired => DecodeError::Corrupt("decoder needs a reset".to_owned()),
        other => DecodeError::Corrupt(other.to_string()),
    }
}

fn map_io_error(err: std::io::Error) -> DecodeError {
    if err.kind() == std::io::ErrorKind::UnexpectedEof {
        DecodeError::UnexpectedEof
    } else {
        DecodeError::Io(err)
    }
}

/// One open MP3 stream, decoded to interleaved `f32`.
pub struct Mp3Source {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    sample_rate: u32,
    channels: u16,
    time_base: Option<TimeBase>,
    duration: Option<Duration>,
    /// Decoded samples not yet handed out; always whole frames.
    buffer: Vec<f32>,
    /// Read cursor into `buffer`, in samples.
    buffer_pos: usize,
    eof: bool,
}

impl Mp3Source {
    fn spec_inner(&self) -> SourceSpec {
        SourceSpec {
            sample_rate: self.sample_rate,
            channels: self.channels,
            duration: self.duration,
        }
    }

    /// Decode one packet and append its samples to `buffer`. Returns false at end of stream.
    fn decode_next_packet(&mut self) -> Result<bool, DecodeError> {
        loop {
            match self.format.next_packet() {
                Ok(Some(packet)) => {
                    if packet.track_id != self.track_id {
                        continue;
                    }
                    match self.decoder.decode(&packet) {
                        Ok(buffer) => {
                            self.buffer.extend_from_slice(&to_interleaved_f32(&buffer));
                            return Ok(true);
                        }
                        // A frame the decoder rejects is skipped, matching the research
                        // skeleton; one damaged frame should not stop playback.
                        Err(SymphoniaError::DecodeError(_)) => continue,
                        Err(err) => return Err(map_decode_error(err)),
                    }
                }
                // symphonia 0.6 signals EOF as `Ok(None)`.
                Ok(None) => return Ok(false),
                // A truncated final frame is a clean end for MP3 (decisions.md T11). symphonia
                // normally maps this to `Ok(None)`, but keep the belt-and-braces mapping.
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(false);
                }
                Err(err) => return Err(map_decode_error(err)),
            }
        }
    }

    fn frames_available(&self) -> usize {
        (self.buffer.len().saturating_sub(self.buffer_pos)) / self.channels as usize
    }
}

impl AudioSource for Mp3Source {
    fn spec(&self) -> SourceSpec {
        self.spec_inner()
    }

    fn seek(&mut self, to: Duration) -> Result<(), DecodeError> {
        let target_time = Time::try_from_secs_f64(to.as_secs_f64())
            .ok_or_else(|| DecodeError::Corrupt("seek target out of range".to_owned()))?;
        let target_ts = self
            .time_base
            .and_then(|time_base| time_base.calc_timestamp(target_time))
            .ok_or_else(|| DecodeError::Corrupt("stream has no time base".to_owned()))?;

        // Ask for a position one second before the target. `format.seek` only guarantees a
        // packet boundary, and the decoder needs a little history; the extra second is decoded
        // and discarded below so the samples at the target are fully settled rather than the
        // first transient packet after `reset()`.
        let seek_to = to.checked_sub(Duration::from_secs(1)).unwrap_or_default();
        let seek_time = Time::try_from_secs_f64(seek_to.as_secs_f64())
            .ok_or_else(|| DecodeError::Corrupt("seek target out of range".to_owned()))?;

        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: seek_time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(map_decode_error)?;

        // The decoder's state is invalid after a seek.
        self.decoder.reset();
        self.buffer.clear();
        self.buffer_pos = 0;
        self.eof = false;

        // symphonia lands on a packet boundary at or before the requested position (measured
        // -36.5 ms on raw/test2.mp3). Decode and throw away whole frames until the exact target
        // tick.
        //
        // A negative `actual_ts` means the packet straddles the start of the stream; the decoder
        // trims those frames itself (`trim_start`), so output begins at timestamp 0 rather than
        // at `actual_ts`. Discarding from `actual_ts` would overshoot by the trimmed amount.
        let first_output_ts = seeked.actual_ts.get().max(0);
        let mut discard = target_ts.get().saturating_sub(first_output_ts).max(0) as u64;

        while discard > 0 {
            if !self.decode_next_packet()? {
                self.eof = true;
                return Ok(());
            }
            let frames = (self.buffer.len() / self.channels as usize) as u64;
            if discard >= frames {
                discard -= frames;
                self.buffer.clear();
                self.buffer_pos = 0;
            } else {
                self.buffer_pos = (discard as usize) * self.channels as usize;
                discard = 0;
            }
        }

        // Accurate seeks return a timestamp at or before the requested position, and the
        // pre-roll request is itself at or before the target.
        debug_assert!(seeked.actual_ts.get() <= target_ts.get());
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

        // Fill up to the caller's limit across packets so a short first packet (the LAME delay
        // trim leaves 47 frames) does not produce needlessly tiny chunks.
        while self.frames_available() < max_frames && !self.eof {
            if !self.decode_next_packet()? {
                self.eof = true;
                break;
            }
        }

        if self.frames_available() == 0 {
            self.eof = true;
            return Ok((Vec::new(), ChunkStatus::Eof));
        }

        let channels = self.channels as usize;
        let frames = self.frames_available().min(max_frames);
        let start = self.buffer_pos;
        let end = start + frames * channels;
        let out = self.buffer[start..end].to_vec();
        self.buffer_pos = end;
        if self.buffer_pos == self.buffer.len() {
            self.buffer.clear();
            self.buffer_pos = 0;
        }

        Ok((out, ChunkStatus::Data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/lib")
            .join(name)
    }

    #[test]
    fn unknown_extension_is_rejected_before_opening() {
        let result = Mp3Factory.open(Path::new("does-not-exist.wav"));
        assert!(matches!(
            result,
            Err(DecodeError::UnsupportedFormat(ext)) if ext == "wav"
        ));
    }

    #[test]
    fn corrupt_id3_requires_the_skip_retry() {
        let path = fixture("12-bad-id3.mp3");
        match open_source(&path, false) {
            Err(DecodeError::Corrupt(_) | DecodeError::UnexpectedEof) => {}
            Err(other) => panic!("expected a probe failure that triggers the retry, got {other}"),
            Ok(_) => panic!("12-bad-id3 must fail a direct probe"),
        }
        let mut source = open_source(&path, true).expect("skip retry must open the audio");
        let (chunk, _) = source.next_chunk(1_024).unwrap();
        assert!(!chunk.is_empty());
    }

    #[test]
    fn garbage_body_fails_to_probe() {
        let result = Mp3Factory.open(&fixture("13-garbage.mp3"));
        assert!(result.is_err(), "13-garbage must not probe");
    }

    #[test]
    fn chunking_never_splits_a_frame() {
        let mut source = Mp3Factory.open(&fixture("01-qingtian.mp3")).unwrap();
        let spec = source.spec();
        let channels = spec.channels as usize;

        let (first, status) = source.next_chunk(100).unwrap();
        assert_eq!(status, ChunkStatus::Data);
        assert_eq!(first.len(), 100 * channels);

        let (second, _) = source.next_chunk(3).unwrap();
        assert_eq!(second.len(), 3 * channels);

        let mut total = first.len() + second.len();
        loop {
            let (chunk, status) = source.next_chunk(64).unwrap();
            assert_eq!(chunk.len() % channels, 0);
            total += chunk.len();
            if status == ChunkStatus::Eof {
                assert!(chunk.is_empty());
                break;
            }
        }
        assert!(total > 0);
    }
}
