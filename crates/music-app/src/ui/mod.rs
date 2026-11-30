//! egui widgets for the app shell (`docs/ui.md`).
//!
//! Nothing in here performs IO, spawns threads or touches the network: every
//! module mutates [`crate::app::UiState`] and lets `App` push a `Command`.

pub mod dialogs;
pub mod sidebar;
pub mod table;
pub mod theme;
pub mod toast;
pub mod topbar;
pub mod transport;
