// The console subsystem must never be used: a conhost window would appear on the
// user's primary monitor. See AGENTS.md rule 2.
#![allow(unused_crate_dependencies)]
#![windows_subsystem = "windows"]

use tracing_subscriber::EnvFilter;

fn main() {
    // Before anything can enumerate monitors: eframe/winit only becomes
    // Per-Monitor-V2 DPI aware while creating the event loop, which happens
    // after `restore_rect` reads the saved geometry. An unaware process sees
    // every monitor at 96 DPI with virtualized bounds, so a 1000x700 window
    // saved on a 120-DPI monitor was restored at 800x560.
    let dpi_aware = music_platform::set_dpi_awareness();
    let config = music_app::AppConfig::from_env();
    let _guard = init_logging(&config);
    tracing::info!(dpi_aware, "process DPI awareness");
    // GUI threads' panics go to stderr, which a windows-subsystem binary does
    // not have; keep them in the log file instead.
    std::panic::set_hook(Box::new(|info| {
        tracing::error!(%info, "panic");
    }));
    if let Err(err) = music_app::host::run(config) {
        tracing::error!(%err, "eframe exited with an error");
    }
}

/// File logging under the data directory; stderr when there is none. The guard
/// must stay alive for the process lifetime or the worker drops the tail.
fn init_logging(
    config: &music_app::AppConfig,
) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let filter = EnvFilter::try_new(&config.log_filter)
        .unwrap_or_else(|_| EnvFilter::new(music_app::config::DEFAULT_LOG_FILTER));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match &config.data_dir {
        Some(dir) => {
            let appender = tracing_appender::rolling::never(dir, "music-rust.log");
            let (writer, guard) = tracing_appender::non_blocking(appender);
            builder.with_writer(writer).with_ansi(false).init();
            Some(guard)
        }
        None => {
            builder.init();
            None
        }
    }
}
