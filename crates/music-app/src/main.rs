// The console subsystem must never be used: a conhost window would appear on the
// user's primary monitor. See AGENTS.md rule 2.
#![allow(unused_crate_dependencies)]
#![windows_subsystem = "windows"]

fn main() {
    // Wired up in T08.
}
