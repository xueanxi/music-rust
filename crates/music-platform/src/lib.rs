//! Windows integration: audio output, windowing, fonts, single instance.
#![allow(unused_crate_dependencies)]
#![allow(unsafe_code)]

pub mod audio;

pub use audio::{create_sink, AudioSinkKind, WasapiSink};
