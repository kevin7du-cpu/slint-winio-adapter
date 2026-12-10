//! Small OS hooks: appearance, ownership, input and DPI. Forms/layouts live elsewhere.
//!
//! ### Borrowing a modal owner
//!
//! An event loop can hold a shared `RefCell` borrow of the owner window while it
//! polls spawned tasks. If a consumer's `Overlay::spawn` task needs to disable or
//! re-enable that owner, use `borrow()`. Calling `borrow_mut()` while the loop
//! holds its borrow would panic. [`set_modal`] accepts a shared window reference.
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
