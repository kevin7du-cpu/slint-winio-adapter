//! Native Winio controls and an embedded Slint viewer for Windows and GTK4 Linux.
//! Build forms with [Bindings] and [Node], or use [run] for a one-window app.

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("The native adapter requires Windows (Win32) or Linux (GTK4).");

pub mod bindings;
pub mod calibration;
mod color;
pub mod controls;
pub mod layout;
pub mod platform;
pub mod rendering;
pub mod repaint;
mod viewer;

pub use bindings::Bindings;
pub use layout::Node;
pub use rendering::Graphics;
pub use slint;
pub use viewer::{HostEvent, Options, Viewer, run};
pub use winio;
#[cfg(target_os = "linux")]
pub use winio_ui_gtk as native;
#[cfg(windows)]
pub use winio_ui_win32 as native;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
