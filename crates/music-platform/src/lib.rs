//! Windows integration: atomic writes, fonts, window helpers, folder dialogs,
//! monitor enumeration and single-instance coordination.
//!
//! Everything FFI lives here so `music-app` never writes `unsafe` Win32 code.
//! No function creates or shows a window of our own; [`reveal_in_explorer`]
//! only asks the shell to show an Explorer window.

#![allow(unused_crate_dependencies)]
#![allow(unsafe_code)]

pub mod audio;
mod com;
pub mod dialog;
pub mod font;
pub mod fs_atomic;
pub mod http;
pub mod monitor;
pub mod shell;
pub mod single_instance;
pub mod window;

pub mod wma;

mod util;

pub use audio::{create_sink, AudioSinkKind, WasapiSink};
pub use dialog::pick_folders;
pub use font::{load_from as load_system_cjk_from, load_system_cjk, SystemFont, SYSTEM_CJK_FONT};
pub use fs_atomic::{FailPolicy, Win32Writer};
pub use http::{HttpClient, HttpError, HttpResponse};
pub use monitor::{Monitor, MonitorList, Rect};
pub use shell::reveal_in_explorer;
pub use single_instance::{
    acquire, activate, activate_event_name, activate_raw, bring_to_front, bring_to_front_raw,
    clear_instance, mutex_name, read_instance, request_close_raw, signal_activate,
    wait_for_instance, write_instance, AcquireResult, ActivateListener, InstanceInfo,
    SingleInstance, WM_APP_ACTIVATE,
};
pub use window::{
    apply_dark_titlebar, dpi_to_scale, find_window, icon_pixels_from_file, icon_pixels_from_handle,
    install_dpi_drag_fix, load_icon, load_icon_pixels, logical_to_physical, main_window_for_pid,
    make_no_activate, min_window_size, physical_to_logical, place_window, place_window_raw,
    process_window_rect, rect_to_points, rect_touches_any_work_area, restore_rect,
    set_app_user_model_id, set_dpi_awareness, set_window_icon, show_no_activate, window_dpi,
    window_icons, window_icons_raw, window_placement, window_placement_raw, window_rect,
    window_rect_raw, window_scale, IconPixels, WindowIcons, WindowPlacement, DEFAULT_WINDOW_H,
    DEFAULT_WINDOW_W, MIN_WINDOW_POINTS_H, MIN_WINDOW_POINTS_W,
};
pub use wma::{WmaFactory, WmaSource};
