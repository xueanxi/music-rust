//! Production [`Transport`]: decoder factories plus an [`AudioSink`].
//!
//! `PlayerCore` knows nothing about MP3 or WASAPI; this adapter is the only
//! place where the two ports meet. It owns the open [`AudioSource`] and forwards
//! every output operation to the sink unchanged (architecture.md §3.2–§3.3).

use std::path::Path;
use std::time::Duration;

use music_core::error::{AudioError, DecodeError};
use music_core::model::{AudioChunk, AudioEvent, SourceSpec};
use music_core::ports::{AudioSink, AudioSource, ChunkStatus, SourceFactory, Transport};

/// Decoder + output pair implementing [`Transport`] for the playback thread.
pub struct RealTransport {
    factories: Vec<Box<dyn SourceFactory>>,
    sink: Box<dyn AudioSink>,
    source: Option<Box<dyn AudioSource>>,
    spec: Option<SourceSpec>,
    /// Media time of the last seek (or zero after `open`).
    seek_base: Duration,
    /// Sink clock reading when `seek_base` was established. The sink clock is
    /// monotonic across flushes but knows nothing about media time, so the
    /// playhead is `seek_base + (sink.position() - anchor)`.
    anchor: Duration,
}

impl RealTransport {
    /// `factories` are tried in order; the first extension match wins.
    pub fn new(factories: Vec<Box<dyn SourceFactory>>, sink: Box<dyn AudioSink>) -> Self {
        Self {
            factories,
            sink,
            source: None,
            spec: None,
            seek_base: Duration::ZERO,
            anchor: Duration::ZERO,
        }
    }

    /// The format of the stream currently open, if any.
    pub fn spec(&self) -> Option<SourceSpec> {
        self.spec
    }

    fn factory_for(&self, path: &Path) -> Option<&dyn SourceFactory> {
        let extension = path.extension().and_then(|ext| ext.to_str())?;
        self.factories.iter().find_map(|factory| {
            factory
                .extensions()
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(extension))
                .then_some(factory.as_ref())
        })
    }
}

impl Transport for RealTransport {
    fn open(
        &mut self,
        path: &Path,
        _spec_hint: Option<Duration>,
    ) -> Result<SourceSpec, DecodeError> {
        // A failed open must not leave the previous stream readable through
        // `next_chunk`; `PlayerCore` would otherwise decode stale audio.
        self.source = None;
        self.spec = None;
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        let factory = self
            .factory_for(path)
            .ok_or_else(|| DecodeError::UnsupportedFormat(extension.to_owned()))?;
        let source = factory.open(path)?;
        let spec = source.spec();
        self.sink.start(spec).map_err(audio_to_decode)?;
        self.seek_base = Duration::ZERO;
        self.anchor = self.sink.position();
        self.source = Some(source);
        self.spec = Some(spec);
        Ok(spec)
    }

    fn seek(&mut self, to: Duration) -> Result<(), DecodeError> {
        let source = self
            .source
            .as_mut()
            .ok_or_else(|| DecodeError::Corrupt("no stream is open".to_owned()))?;
        source.seek(to)?;
        // Drop the queued audio, then establish a new media-time base: the
        // device clock keeps counting frames since the stream opened and knows
        // nothing about the decoder's new timestamp.
        self.sink.flush().map_err(audio_to_decode)?;
        self.seek_base = to;
        self.anchor = self.sink.position();
        Ok(())
    }

    fn pause(&mut self) {
        self.sink.pause();
    }

    fn resume(&mut self) {
        self.sink.resume();
    }

    fn next_chunk(&mut self, max_frames: usize) -> Result<Option<AudioChunk>, DecodeError> {
        let source = self
            .source
            .as_mut()
            .ok_or_else(|| DecodeError::Corrupt("no stream is open".to_owned()))?;
        match source.next_chunk(max_frames)? {
            (samples, ChunkStatus::Eof) if samples.is_empty() => Ok(None),
            (samples, _) => Ok(Some(samples.into_boxed_slice())),
        }
    }

    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError> {
        self.sink.submit(chunk)
    }

    fn flush(&mut self) -> Result<(), AudioError> {
        self.sink.flush()
    }

    fn set_gain(&mut self, gain: f32) {
        self.sink.set_gain(gain);
    }

    fn position(&self) -> Duration {
        self.seek_base
            .saturating_add(self.sink.position().saturating_sub(self.anchor))
    }

    fn poll_event(&mut self) -> Option<AudioEvent> {
        self.sink.poll_event()
    }

    fn close(&mut self) {
        // Dropping the source releases the decoder's file handle, which is what
        // lets the UI delete the file it was just playing.
        self.source = None;
        self.spec = None;
    }

    fn stop(&mut self) {
        self.sink.stop();
    }
}

/// `Transport::open`/`seek` can only report [`DecodeError`]; an output failure
/// is surfaced through the IO variant so `PlayerCore` advances exactly as it
/// does for a broken file.
fn audio_to_decode(error: AudioError) -> DecodeError {
    DecodeError::Io(std::io::Error::other(error))
}

#[cfg(test)]
mod tests;
