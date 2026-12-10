//! Font and combo-box geometry that Winio's Win32 beta does not expose yet.
use super::super::super::calibration::{BODY_FONT_PX, win32 as metrics};
use super::{Result, native};
use std::{cell::RefCell, collections::BTreeMap};
use windows_sys::Win32::{
    Foundation::{HWND, RECT, SIZE},
    Graphics::Gdi::{
        CreateFontIndirectW, DeleteObject, GetDC, GetTextExtentPoint32W, HFONT, ReleaseDC,
        SelectObject,
    },
    UI::{
        Accessibility::HIGHCONTRASTW,
        Controls::CB_SETMINVISIBLE,
        HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi},
        WindowsAndMessaging::*,
    },
};
use winio::{handle::AsWidget, primitive::Size};

struct Font(HFONT);
impl Drop for Font {
    fn drop(&mut self) {
        // Fonts outlive all controls on this UI thread; they are released at exit.
        unsafe {
            DeleteObject(self.0);
        }
    }
}
#[derive(Default)]
struct Fonts {
    fonts: BTreeMap<(u32, u32), Font>,
    sizes: BTreeMap<usize, u32>,
}
thread_local! { static FONTS: RefCell<Fonts> = RefCell::new(Fonts::default()); }

pub fn set_control_font(hwnd: HWND, logical_size: f64) -> Result<()> {
    FONTS.with(|fonts| {
        fonts
            .borrow_mut()
            .sizes
            .insert(hwnd as usize, logical_size.clamp(10., 48.).round() as u32)
    });
    ensure_control_font(hwnd)
}
pub fn forget_control_font(hwnd: HWND) {
    FONTS.with(|fonts| fonts.borrow_mut().sizes.remove(&(hwnd as usize)));
}
#[expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "HWND is an opaque Win32 handle, and the font messages pass only handles and scalar flags."
)]
pub fn ensure_control_font(hwnd: HWND) -> Result<()> {
    // These are borrowed handles owned by the caller's live native control.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let font = FONTS.with(|fonts| -> Result<HFONT> {
        let mut fonts = fonts.borrow_mut();
        let size = fonts
            .sizes
            .get(&(hwnd as usize))
            .copied()
            .unwrap_or(BODY_FONT_PX);
        if let Some(font) = fonts.fonts.get(&(dpi, size)) {
            return Ok(font.0);
        }
        let mut metrics: NONCLIENTMETRICSW = unsafe { std::mem::zeroed() };
        metrics.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        if unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                metrics.cbSize,
                (&mut metrics as *mut NONCLIENTMETRICSW).cast(),
                0,
                dpi,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut desc = metrics.lfMessageFont;
        desc.lfHeight = -(((size * dpi + 48) / 96) as i32);
        desc.lfWeight = 400;
        let handle = unsafe { CreateFontIndirectW(&desc) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        fonts.fonts.insert((dpi, size), Font(handle));
        Ok(handle)
    })?;
    // Do not hold a RefCell borrow across a native callback.
    if unsafe { SendMessageW(hwnd, WM_GETFONT, 0, 0) } as HFONT != font {
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
        }
    }
    Ok(())
}

#[expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "HWND is an opaque Win32 handle. The text and size pointers refer to initialized Rust storage."
)]
pub fn measure_control_text(window: HWND, text: &[u16]) -> Result<i32> {
    let length = i32::try_from(text.len())?;
    let mut size = SIZE::default();
    // SAFETY: The measured UTF-16 slice is valid for its explicit length. The
    // borrowed window font and device context are restored before returning.
    let measured = unsafe {
        let dc = GetDC(window);
        if dc.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let font = SendMessageW(window, WM_GETFONT, 0, 0);
        let previous = SelectObject(dc, font as _);
        let measured = GetTextExtentPoint32W(dc, text.as_ptr(), length, &mut size);
        if !previous.is_null() {
            SelectObject(dc, previous);
        }
        ReleaseDC(window, dc);
        measured
    };
    if measured == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(size.cx)
}

pub fn size_combo(combo: &mut native::ComboBox, size: Size) -> Result<()> {
    let hwnd = combo.as_widget().as_win32();
    ensure_control_font(hwnd)?;
    let scale = f64::from(unsafe { GetDpiForWindow(hwnd) }.max(96)) / 96.;
    let target = (size.height * scale).round() as i32;
    let list_item = (metrics::POPUP_ROW_HEIGHT * scale).round() as isize;
    // Configure the list and popup BEFORE the closed field. Windows can reset
    // the selection height when either of those changes. Applying it first left
    // a 27px field in a 32px layout slot, even though the popup itself worked.
    unsafe {
        SendMessageW(hwnd, CB_SETITEMHEIGHT, 0, list_item);
        SendMessageW(hwnd, CB_SETMINVISIBLE, metrics::POPUP_VISIBLE_ROWS, 0);
    }
    combo.set_size(Size::new(
        size.width,
        size.height + metrics::POPUP_VISIBLE_ROWS as f64 * metrics::POPUP_ROW_HEIGHT + 4.,
    ))?;
    // Measure the themed border, rather than assuming a fixed pixel thickness.
    // Two bounded passes accommodate themed Win32 rounding at fractional DPI.
    for _ in 0..2 {
        let mut bounds: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetWindowRect(hwnd, &mut bounds) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let item = unsafe { SendMessageW(hwnd, CB_GETITEMHEIGHT, usize::MAX, 0) };
        if item < 0 {
            return Err("Cannot measure the native dropdown selection field".into());
        }
        let adjustment = target - (bounds.bottom - bounds.top);
        if adjustment == 0 {
            break;
        }
        let selection = (item + adjustment as isize).max(list_item);
        if unsafe { SendMessageW(hwnd, CB_SETITEMHEIGHT, usize::MAX, selection) } == -1 {
            return Err("Cannot size the native dropdown selection field".into());
        }
    }
    Ok(())
}

pub fn outline_combo(hwnd: HWND) -> Result<()> {
    // Only the border is accented; the OS still owns the text, arrow, popup,
    // keyboard navigation and accessibility. No dependency fork is needed.
    if unsafe {
        windows_sys::Win32::UI::Shell::SetWindowSubclass(hwnd, Some(combo_border), 0x50444342, 0)
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
unsafe extern "system" fn combo_border(
    hwnd: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    _id: usize,
    _data: usize,
) -> isize {
    use windows_sys::Win32::{
        Graphics::Gdi::*,
        UI::Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled},
    };
    let result =
        unsafe { windows_sys::Win32::UI::Shell::DefSubclassProc(hwnd, message, wparam, lparam) };
    if message == WM_PAINT || message == WM_PRINTCLIENT {
        // Respect Windows high-contrast colors instead of imposing our accent.
        let mut contrast: HIGHCONTRASTW = unsafe { std::mem::zeroed() };
        contrast.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
        let high_contrast = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&mut contrast as *mut HIGHCONTRASTW).cast(),
                0,
            ) != 0
                && contrast.dwFlags & 1 != 0
        };
        if high_contrast {
            return result;
        }
        let dc = if message == WM_PRINTCLIENT {
            wparam as HDC
        } else {
            unsafe { GetDC(hwnd) }
        };
        if !dc.is_null() {
            let mut rect: RECT = unsafe { std::mem::zeroed() };
            let color = if unsafe { IsWindowEnabled(hwnd) } == 0 {
                0x00c3b8b2
            } else if unsafe { GetFocus() } == hwnd {
                0x00a67f5b
            } else {
                0x00b3a397
            };
            unsafe {
                GetClientRect(hwnd, &mut rect);
                let previous = SetDCBrushColor(dc, color);
                FrameRect(dc, &rect, GetStockObject(DC_BRUSH) as _);
                SetDCBrushColor(dc, previous);
                if message != WM_PRINTCLIENT {
                    ReleaseDC(hwnd, dc);
                }
            }
        }
    }
    result
}
