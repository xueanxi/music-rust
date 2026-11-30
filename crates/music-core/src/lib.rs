//! Core domain logic for music-rust.
//!
//! This crate must not depend on any UI or OS crate; see
//! `docs/architecture.md` §1.1 for the enforced allowlist.
#![allow(unused_crate_dependencies)]
#![deny(unsafe_code)]

#[cfg(test)]
mod tests {
    #[test]
    fn crate_compiles() {
        assert_eq!(2 + 2, 4);
    }
}
