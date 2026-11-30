//! Zero-copy access to the system CJK font (`decisions.md` T8).
//!
//! `C:\Windows\Fonts\msyh.ttc` is mapped, never read into a `Vec<u8>`. The
//! calling UI layer wraps [`SystemFont::blob`] in `egui::FontData::from_blob`
//! with [`SystemFont::index`], so no font bytes are copied by this crate.

use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;
use tracing::warn;

/// Path used by decisions.md T8 / architecture.md §1.3.
pub const SYSTEM_CJK_FONT: &str = r"C:\Windows\Fonts\msyh.ttc";

/// `msyh.ttc` is a collection; index 0 is Microsoft YaHei (verified in the
/// egui research notes).
pub const SYSTEM_CJK_INDEX: u32 = 0;

/// An mmapped system font. `blob` keeps the mapping alive for the font atlas.
#[derive(Clone, Debug)]
pub struct SystemFont {
    pub blob: Arc<Mmap>,
    pub index: u32,
}

impl SystemFont {
    /// Type-erased blob for `egui::FontData::from_blob`.
    pub fn blob(&self) -> Arc<dyn AsRef<[u8]> + Send + Sync> {
        self.blob.clone()
    }

    pub fn len(&self) -> usize {
        self.blob.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blob.is_empty()
    }
}

/// Map the system CJK font, or return `None` and warn.
///
/// Missing file, permission error and mmap failure all degrade to `None`: the
/// app then keeps egui's default fonts (Chinese renders as boxes, no crash).
pub fn load_system_cjk() -> Option<SystemFont> {
    load_from(Path::new(SYSTEM_CJK_FONT))
}

/// Same as [`load_system_cjk`] but with an explicit path (tests).
pub fn load_from(path: &Path) -> Option<SystemFont> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "system CJK font is unavailable; Chinese text will render as boxes"
            );
            return None;
        }
    };

    let len = match file.metadata() {
        Ok(meta) => meta.len(),
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "system CJK font metadata failed; Chinese text will render as boxes"
            );
            return None;
        }
    };
    if len == 0 {
        warn!(
            path = %path.display(),
            "system CJK font is empty; Chinese text will render as boxes"
        );
        return None;
    }

    // SAFETY: the mapping is read-only and the file is owned by the OS font
    // directory; the mapping is kept alive by the returned Arc.
    match unsafe { Mmap::map(&file) } {
        Ok(mmap) => Some(SystemFont {
            blob: Arc::new(mmap),
            index: SYSTEM_CJK_INDEX,
        }),
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "system CJK font mmap failed; Chinese text will render as boxes"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_font_returns_none() {
        assert!(load_from(Path::new(r"C:\definitely\not\here\msyh.ttc")).is_none());
    }

    #[test]
    fn system_font_maps_without_copying() {
        if !Path::new(SYSTEM_CJK_FONT).exists() {
            // Windows without the optional YaHei feature: degradation is valid.
            assert!(load_system_cjk().is_none());
            return;
        }

        let font = load_system_cjk().expect("msyh.ttc should map");
        assert_eq!(font.index, SYSTEM_CJK_INDEX);
        assert!(font.len() > 19_000_000, "msyh.ttc is about 19.7 MB");
        assert!(font.len() > 1_000_000, "expected a real font collection");
        assert!(!font.is_empty());

        let blob = font.blob();
        let bytes: &[u8] = (*blob).as_ref();
        assert_eq!(bytes.len(), font.len());
        assert_eq!(&bytes[..4], b"ttcf", "msyh.ttc must stay zero-copy");
    }
}
