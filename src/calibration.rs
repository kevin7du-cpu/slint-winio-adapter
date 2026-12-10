//! Reusable native-control policy in logical pixels before desktop DPI scaling.
//! Forms measure native text before applying these minimums; long labels grow.
#[cfg(target_os = "linux")]
pub const BODY_FONT_PX: u32 = 14;
// Segoe UI's visible glyphs are smaller than Ubuntu's at the same nominal size.
// Preserve the native face and normal weight; this optical correction matches
// the Ubuntu 14px reference without scaling the whole form or the page viewer.
#[cfg(windows)]
pub const BODY_FONT_PX: u32 = 15;
pub const FIELD_LABEL_MIN_WIDTH: f64 = 122.;
pub const FIELD_GAP: f64 = 8.;
#[cfg(target_os = "macos")]
pub const FIELD_MIN_HEIGHT: f64 = 34.;

// GTK supplies themed minimums. Winio's Win32 beta reports near-bare text
// extents, so its adapter needs explicit padding and minimum control sizes.
#[cfg(windows)]
pub mod win32 {
    pub const BUTTON_MIN_WIDTH: f64 = 80.;
    pub const BUTTON_MIN_HEIGHT: f64 = 30.;
    pub const FIELD_MIN_HEIGHT: f64 = 30.;
    pub const TOGGLE_MIN_HEIGHT: f64 = 22.;
    pub const LABEL_MIN_HEIGHT: f64 = 20.;
    pub const BUTTON_PADDING: f64 = 24.;
    pub const POPUP_ROW_HEIGHT: f64 = 22.;
    pub const POPUP_VISIBLE_ROWS: usize = 8;
}
