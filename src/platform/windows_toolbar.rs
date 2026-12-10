use crate::Result;
use std::{io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT, SIZE, WPARAM},
    UI::{
        Controls::{
            BTNS_AUTOSIZE, BTNS_SHOWTEXT, CCS_NODIVIDER, CCS_NOPARENTALIGN, CCS_NORESIZE,
            I_IMAGENONE, TB_ADDBUTTONSW, TB_ADDSTRINGW, TB_BUTTONSTRUCTSIZE, TB_GETITEMRECT,
            TB_GETMAXSIZE, TB_SETEXTENDEDSTYLE, TB_SETPARENT, TBBUTTON, TBSTATE_ENABLED,
            TBSTYLE_EX_MIXEDBUTTONS, TBSTYLE_FLAT, TBSTYLE_LIST, TOOLBARCLASSNAMEW,
        },
        WindowsAndMessaging::{CreateWindowExW, SendMessageW, WS_CHILD, WS_VISIBLE},
    },
};

pub struct CommandToolbar {
    pub window: HWND,
    pub natural: SIZE,
    pub first_width: i32,
}

#[expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "The parent is an opaque HWND. The raw class pointer comes from the Win32 SDK."
)]
pub fn command_toolbar<'a>(
    host: HWND,
    owner: HWND,
    name: &str,
    first_command: usize,
    labels: impl IntoIterator<Item = &'a str>,
) -> Result<CommandToolbar> {
    // SAFETY: TOOLBARCLASSNAMEW is a static, NUL-terminated Win32 class name.
    let toolbar = unsafe {
        native_child(
            host,
            TOOLBARCLASSNAMEW,
            name,
            TBSTYLE_FLAT
                | TBSTYLE_LIST
                | CCS_NOPARENTALIGN as u32
                | CCS_NORESIZE as u32
                | CCS_NODIVIDER as u32,
        )
    }?;
    crate::platform::ensure_control_font(toolbar)?;
    // SAFETY: The two HWNDs are live and these messages carry scalar flags and IDs.
    unsafe {
        SendMessageW(toolbar, TB_BUTTONSTRUCTSIZE, size_of::<TBBUTTON>(), 0);
        SendMessageW(
            toolbar,
            TB_SETEXTENDEDSTYLE,
            0,
            TBSTYLE_EX_MIXEDBUTTONS as LPARAM,
        );
        SendMessageW(toolbar, TB_SETPARENT, owner as WPARAM, 0);
    }
    let buttons = labels
        .into_iter()
        .enumerate()
        .map(|(index, label)| -> Result<TBBUTTON> {
            let label = label.replace('&', "&&");
            let text: Vec<_> = label.encode_utf16().chain([0, 0]).collect();
            // SAFETY: The toolbar copies the double-NUL-terminated string synchronously.
            let string =
                unsafe { SendMessageW(toolbar, TB_ADDSTRINGW, 0, text.as_ptr() as LPARAM) };
            if string < 0 {
                return Err("Win32 rejected a native toolbar button label".into());
            }
            Ok(TBBUTTON {
                iBitmap: I_IMAGENONE,
                idCommand: (index + first_command) as i32,
                fsState: TBSTATE_ENABLED as u8,
                fsStyle: (BTNS_AUTOSIZE | BTNS_SHOWTEXT) as u8,
                iString: string,
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut content = SIZE::default();
    let mut first = RECT::default();
    // SAFETY: All message buffers are initialized and valid until the synchronous calls return.
    unsafe {
        if SendMessageW(
            toolbar,
            TB_ADDBUTTONSW,
            buttons.len(),
            buttons.as_ptr() as LPARAM,
        ) == 0
            || SendMessageW(
                toolbar,
                TB_GETMAXSIZE,
                0,
                (&mut content as *mut SIZE) as LPARAM,
            ) == 0
            || SendMessageW(
                toolbar,
                TB_GETITEMRECT,
                0,
                (&mut first as *mut RECT) as LPARAM,
            ) == 0
        {
            return Err("The native command toolbar could not place or measure its buttons".into());
        }
    }
    Ok(CommandToolbar {
        window: toolbar,
        natural: content,
        first_width: (first.right - first.left).max(1),
    })
}

/// Creates a child window of the given native class.
///
/// # Safety
///
/// `class` must be a valid Win32 class atom or point to a readable, NUL-terminated
/// UTF-16 class name for the duration of the call.
pub unsafe fn native_child(parent: HWND, class: *const u16, name: &str, style: u32) -> Result<HWND> {
    let name: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: The caller supplies the class, and the terminated title stays alive during creation.
    let window = unsafe {
        CreateWindowExW(
            0,
            class,
            name.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            1,
            1,
            parent,
            null_mut(),
            null_mut(),
            std::ptr::null(),
        )
    };
    if window.is_null() {
        Err(io::Error::last_os_error().into())
    } else {
        Ok(window)
    }
}
