//! Structural guards that keep the architecture from rotting:
//! 1. `music-core` may only depend on its allowlist (docs/architecture.md §1.1).
//! 2. Exactly one `egui` version may be resolved in the workspace.
//! 3. The binary must stay on the Windows subsystem (no conhost window).

use std::process::Command;

const CORE_ALLOWED: &[&str] = &[
    "serde",
    "serde_derive",
    "serde_json",
    "thiserror",
    "walkdir",
    "crossbeam-channel",
    "tracing",
    "unicode-normalization",
];

fn metadata(extra: &[&str]) -> serde_json::Value {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.args(["metadata", "--format-version", "1"]).args(extra);
    let out = cmd.output().expect("failed to run cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("metadata is not valid JSON")
}

#[test]
fn core_dependencies_are_whitelisted() {
    let meta = metadata(&["--no-deps"]);
    let core = meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .find(|p| p["name"] == "music-core")
        .expect("music-core package not found");

    for dep in core["dependencies"].as_array().expect("dependencies") {
        let name = dep["name"].as_str().expect("dep name");
        let kind = dep["kind"].as_str().unwrap_or("normal");
        let allowed = match kind {
            "normal" | "build" => CORE_ALLOWED.contains(&name),
            "dev" => matches!(name, "tempfile" | "proptest"),
            other => panic!("unexpected dependency kind {other}"),
        };
        assert!(
            allowed,
            "music-core {kind} dependency `{name}` is not allowlisted; allowed: {CORE_ALLOWED:?}"
        );
    }
}

#[test]
fn single_egui_version() {
    let meta = metadata(&[]);
    let count = meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .filter(|p| p["name"] == "egui")
        .count();
    assert_eq!(count, 1, "workspace must resolve exactly one egui version");
}

#[test]
fn binary_has_no_console_window() {
    let src = include_str!("../src/main.rs");
    assert!(
        src.contains("#![windows_subsystem = \"windows\"]"),
        "main.rs must keep the windows subsystem attribute (AGENTS.md rule 2)"
    );
}
