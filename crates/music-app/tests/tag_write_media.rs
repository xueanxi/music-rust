//! Integration check: a WMA whose ASF header was rewritten by the tag editor
//! still opens and decodes through Media Foundation.

use std::path::Path;

use music_codec::AudioTagWriter;
use music_core::model::TrackTags;
use music_core::ports::{ChunkStatus, SourceFactory, TagWriter};
use music_platform::WmaFactory;

#[test]
fn rewritten_wma_still_decodes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/wma/tone.wma");
    let path = dir.path().join("tone.wma");
    std::fs::copy(&source, &path).expect("copy fixture");

    AudioTagWriter
        .write(
            &path,
            &TrackTags {
                title: "重写标题".to_owned(),
                artist: "重写艺术家".to_owned(),
            },
        )
        .expect("rewrite wma tags");

    let mut decoder = WmaFactory
        .open(&path)
        .expect("rewritten wma must still open");
    assert_eq!(decoder.spec().sample_rate, 44_100);
    let (first, status) = decoder.next_chunk(4096).expect("decode first chunk");
    assert_eq!(status, ChunkStatus::Data);
    assert!(
        first.iter().any(|sample| sample.abs() > 0.05),
        "the rewritten file must still contain audible samples"
    );
}
