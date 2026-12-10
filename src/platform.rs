//! Small OS hooks: appearance, ownership, input and DPI. Forms/layouts live elsewhere.
#[cfg(target_os = "linux")]
mod gtk;
#[cfg(target_os = "linux")]
pub use gtk::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
#[cfg(target_os = "macos")]
mod appkit;
#[cfg(windows)]
#[path = "platform/windows_scroll.rs"]
pub(crate) mod windows_scroll;
#[cfg(target_os = "macos")]
pub use appkit::*;
