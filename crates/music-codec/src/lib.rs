//! Audio decoding and tag reading for music-rust.
//!
//! v1 ships MP3, WAV and WMA. MP3/WAV decode through the shared symphonia source
//! ([`symphonia_source`]); `mp3` adds the corrupt-ID3 retry (`skip_id3`) and `wav` adds a RIFF
//! metadata reader; WMA decodes through Media Foundation in `music-platform` and reads its ASF
//! metadata here (`asf`). ID3 tags are read by the `id3` crate because a corrupt tag must not
//! make a playable file look broken; `pcm` keeps sample-format conversion in one place.
//!
//! Adding a format means adding a [`SourceFactory`](music_core::ports::SourceFactory), a
//! [`MetadataReader`](music_core::ports::MetadataReader) arm in [`AudioTags`], and registering
//! the factory in `music-app`; the player, scanner and UI stay format-agnostic.
#![deny(unsafe_code)]

pub mod asf;
pub mod duration;
pub mod mp3;
pub mod pcm;
pub mod skip_id3;
pub mod symphonia_source;
pub mod tag_write;
pub mod tags;
mod text;
pub mod wav;

pub use asf::AsfReader;
pub use mp3::{Mp3Factory, Mp3Source};
pub use pcm::to_interleaved_f32;
pub use skip_id3::SkipId3Source;
pub use tag_write::AudioTagWriter;
pub use tags::{AudioTags, Id3Reader};
pub use wav::{WavFactory, WavReader, WavSource};
