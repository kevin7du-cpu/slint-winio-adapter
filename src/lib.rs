//! Native Winio controls and an embedded Slint viewer for Win32, AppKit, and GTK4.
//! Build forms with [Bindings] and [Node], or use [run] for a one-window app.

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
compile_error!("The native adapter requires Windows (Win32), macOS (AppKit), or Linux (GTK4).");

pub mod animation;
pub mod bindings;
pub mod calibration;
mod color;
pub mod combo_box_ex;
pub mod controls;
pub mod dates;
pub mod flat_scroll;
pub mod image_list;
pub mod layout;
pub mod multi_window;
pub mod pager;
pub mod platform;
pub mod property_sheet;
pub mod rebar;
pub mod rendering;
pub mod repaint;
pub mod rich_edit;
mod viewer;
mod widget_layout;

pub use bindings::Bindings;
pub use layout::Node;
pub use rendering::Graphics;
pub use slint;
pub use viewer::{HostEvent, Options, Viewer, run};
pub use winio;
#[cfg(target_os = "macos")]
pub use winio_ui_app_kit as native;
#[cfg(target_os = "linux")]
pub use winio_ui_gtk as native;
#[cfg(windows)]
pub use winio_ui_win32 as native;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
