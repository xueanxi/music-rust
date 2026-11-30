//! Shared symphonia-backed [`AudioSource`] for every container we support.
//!
//! MP3 and WAV differ only in the probe hint and in the MP3-specific corrupt-ID3 retry
//! (`mp3.rs`); packet decoding, sample conversion and accurate seeking are identical and live
//! here. Samples are interleaved `f32`, which is what the WASAPI sink expects regardless of the
//! source bit depth.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use music_core::error::DecodeError;
use music_core::model::SourceSpec;
use music_core::ports::{AudioSource, ChunkStatus};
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

impl SymphoniaSource {
    pub(crate) fn open(
        path: &Path,
        extension: &str,
        skip_id3: bool,
    ) -> Result<SymphoniaSource, DecodeError> {
        let file = File::open(path).map_err(DecodeError::Io)?;
        let source: Box<dyn MediaSource> = if skip_id3 {
            Box::new(SkipId3Source::new(Box::new(file)).map_err(DecodeError::Io)?)
        } else {
            Box::new(file)
        };
        let stream = MediaSourceStream::new(source, Default::default());

        let mut hint = Hint::new();
        hint.with_extension(extension);

        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                stream,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            // The extension is one we claim to support, so "no format reader" means the bytes
            // are corrupt, not that the container is unsupported.
            .map_err(|err| match err {
                SymphoniaError::Unsupported(_) => {
                    DecodeError::Corrupt(format!("not a valid {extension} container"))
                }
                other => map_probe_error(other),
            })?;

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

        Ok(SymphoniaSource {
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

/// One open audio stream, decoded to interleaved `f32`.
pub struct SymphoniaSource {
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

impl SymphoniaSource {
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

impl AudioSource for SymphoniaSource {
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
        // Release the samples just handed out. Advancing a cursor and clearing only when the
        // buffer happens to be drained exactly is not enough: the residue `len - pos` is
        // invariant modulo `gcd(packet_samples, chunk_samples)`, and for 2048-frame requests
        // against 1152-frame MPEG-1 Layer III packets that residue never reaches zero (it
        // cycles 606, 862, ... 2142 samples). `clear()` therefore never ran and the buffer
        // grew at the playback rate for the whole track: 90 MB of samples for a 4:22 song,
        // ~21 MB/min of private working set while playing.
        self.buffer.drain(..end);
        self.buffer_pos = 0;

        Ok((out, ChunkStatus::Data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// Mirrors `music_core::player::CHUNK_FRAMES`. Kept literal so this crate stays unaware
    /// of the player; the test is about the request/consume pattern, not the exact number.
    const CHUNK_FRAMES: usize = 2048;
    /// One MPEG-1 Layer III packet (granule pair).
    const MP3_PACKET_FRAMES: usize = 1152;

    fn reference_track() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../raw/test2.mp3")
    }

    /// Streaming a whole track must not retain what was already handed out. Before the
    /// `drain` fix this reached 23 M samples (90 MB) for the reference track, because the
    /// cursor's residue never happened to equal zero and `clear()` was unreachable.
    #[test]
    fn a_whole_track_does_not_accumulate_in_the_decode_buffer() {
        let path = reference_track();
        if !path.exists() {
            eprintln!("skipping: {} is not in this checkout", path.display());
            return;
        }
        let mut source = SymphoniaSource::open(&path, "mp3", false).expect("reference track");
        let channels = usize::from(source.channels);
        // A request plus at most two packets of residue.
        let ceiling = (CHUNK_FRAMES + 2 * MP3_PACKET_FRAMES) * channels;

        let mut peak = 0;
        let mut chunks = 0;
        loop {
            let (_samples, status) = source.next_chunk(CHUNK_FRAMES).expect("decode");
            peak = peak.max(source.buffer.len());
            chunks += 1;
            if status == ChunkStatus::Eof {
                break;
            }
        }
        assert!(
            chunks > 5_000,
            "only {chunks} chunks decoded; the reference track is wrong"
        );
        assert!(
            peak <= ceiling,
            "decode buffer peaked at {peak} samples ({} MB), ceiling is {ceiling} samples",
            peak * 4 / (1024 * 1024)
        );
    }
}
