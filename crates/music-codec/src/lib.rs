//! Audio decoding and tag reading for music-rust.
//!
//! The only production implementation is MP3 through symphonia (`mp3`), with ID3 tags read by
//! the `id3` crate (`tags`) because a corrupt tag must not make a playable file look broken.
//! `skip_id3` is the narrow escape hatch for symphonia's probe failure on such files, and `pcm`
//! keeps sample-format conversion in one place.
#![deny(unsafe_code)]

pub mod duration;
pub mod mp3;
pub mod pcm;
pub mod skip_id3;
pub mod tags;

pub use mp3::{Mp3Factory, Mp3Source};
pub use pcm::to_interleaved_f32;
pub use skip_id3::SkipId3Source;
pub use tags::Id3Reader;
