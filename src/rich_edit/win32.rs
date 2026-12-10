use super::{Span, Style};
use crate::Result;
use async_channel::{Receiver, Sender};
use std::{
    cell::{Cell, RefCell},
    io,
    ptr::null_mut,
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::EnableWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, EN_CHANGE, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN,
            GetDialogBaseUnits, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW,
            SetWindowPos, ShowWindow, WM_COMMAND, WM_USER, WS_BORDER, WS_CHILD, WS_TABSTOP,
            WS_VISIBLE, WS_VSCROLL,
        },
    },
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

// Rich Edit message and buffer layouts from the Windows SDK Richedit.h.
const EM_EXGETSEL: u32 = WM_USER + 52;
const EM_EXLIMITTEXT: u32 = WM_USER + 53;
const EM_EXSETSEL: u32 = WM_USER + 55;
const EM_GETCHARFORMAT: u32 = WM_USER + 58;
const EM_GETEVENTMASK: u32 = WM_USER + 59;
const EM_SETCHARFORMAT: u32 = WM_USER + 68;
const EM_SETEVENTMASK: u32 = WM_USER + 69;
const EM_GETTEXTEX: u32 = WM_USER + 94;
const EM_GETTEXTLENGTHEX: u32 = WM_USER + 95;
const EM_SETTEXTEX: u32 = WM_USER + 97;
const ENM_CHANGE: isize = 1;
const SCF_SELECTION: usize = 1;
const SCF_ALL: usize = 4;
const BOLD: u32 = 1;
const ITALIC: u32 = 2;
const UNDERLINE: u32 = 4;
const UNICODE: u32 = 1200;

#[repr(C)]
struct TextLength {
    flags: u32,
    codepage: u32,
}

#[repr(C)]
struct GetText {
    bytes: u32,
    flags: u32,
    codepage: u32,
    default_char: *const u8,
    used_default: *mut i32,
}

#[repr(C)]
struct SetText {
    flags: u32,
    codepage: u32,
}

#[derive(Default)]
#[repr(C)]
struct Selection {
    start: i32,
    end: i32,
}

#[derive(Default)]
#[repr(C)]
struct Format {
    size: u32,
    mask: u32,
    effects: u32,
    height: i32,
    offset: i32,
    color: u32,
    charset: u8,
    pitch: u8,
    face: [u16; 32],
}

impl Format {
    fn new(style: Style) -> Self {
        Self {
            size: size_of::<Self>() as u32,
            mask: BOLD | ITALIC | UNDERLINE,
            effects: (u32::from(style.bold) * BOLD)
                | (u32::from(style.italic) * ITALIC)
                | (u32::from(style.underline) * UNDERLINE),
            ..Default::default()
        }
    }
}

struct Module(HMODULE);
impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: Release the handle after the last owned editor window was destroyed.
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

struct Events {
    programmatic: Rc<Cell<bool>>,
    send: Sender<()>,
}

pub(super) struct Control {
    parent: HWND,
    window: HWND,
    events: Box<Events>,
    changes: Receiver<()>,
    application_text: RefCell<Option<String>>,
    _module: Module,
}

impl Control {
    pub(super) fn new(
        parent: impl AsContainer,
        _name: &str,
        programmatic: Rc<Cell<bool>>,
    ) -> Result<Self> {
        // SAFETY: Load the native Rich Edit module from the Windows system directory only.
        let library = unsafe {
            LoadLibraryExW(
                windows_sys::w!("Msftedit.dll"),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if library.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let module = Module(library);
        let parent = parent.as_container().as_win32();
        // The container can supply a preceding native label. The window title is the
        // document itself on Windows, so it must start empty.
        // SAFETY: The system DLL and the native parent will both outlive this editor.
        let window = unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("RICHEDIT50W"),
                std::ptr::null(),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_BORDER
                    | WS_TABSTOP
                    | WS_VSCROLL
                    | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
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
            return Err(io::Error::last_os_error().into());
        }
        let (send, changes) = async_channel::bounded(1);
        let editor = Self {
            parent,
            window,
            changes,
            events: Box::new(Events { programmatic, send }),
            application_text: RefCell::new(None),
            _module: module,
        };
        crate::platform::set_control_font(window, f64::from(crate::calibration::BODY_FONT_PX))?;
        let context = (&*editor.events as *const Events) as usize;
        // SAFETY: The event context remains live until Drop removes the parent subclass.
        unsafe {
            if SetWindowSubclass(parent, Some(text_notification), window as usize, context) == 0 {
                return Err(io::Error::last_os_error().into());
            }
            SendMessageW(window, EM_EXLIMITTEXT, 0, (i32::MAX - 1) as LPARAM);
            let mask = SendMessageW(window, EM_GETEVENTMASK, 0, 0);
            SendMessageW(window, EM_SETEVENTMASK, 0, mask | ENM_CHANGE);
        }
        Ok(editor)
    }

    pub(super) fn text(&self) -> Result<String> {
        let spec = TextLength {
            flags: 2 | 8,
            codepage: UNICODE,
        };
        // SAFETY: Rich Edit borrows the request structure for this synchronous query.
        let length = unsafe {
            SendMessageW(
                self.window,
                EM_GETTEXTLENGTHEX,
                (&spec as *const TextLength) as WPARAM,
                0,
            )
        };
        let length = usize::try_from(length)?
            .checked_add(1)
            .ok_or("Rich Edit length overflow")?;
        let bytes = u32::try_from(length.checked_mul(2).ok_or("Rich Edit buffer overflow")?)?;
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(length)?;
        buffer.resize(length, 0_u16);
        let spec = GetText {
            bytes,
            flags: 0,
            codepage: UNICODE,
            default_char: std::ptr::null(),
            used_default: null_mut(),
        };
        // SAFETY: The preallocated UTF-16 output buffer exactly matches the requested byte capacity.
        let read = unsafe {
            SendMessageW(
                self.window,
                EM_GETTEXTEX,
                (&spec as *const GetText) as WPARAM,
                buffer.as_mut_ptr() as LPARAM,
            )
        };
        let count = usize::try_from(read)?;
        Ok(
            String::from_utf16(buffer.get(..count).ok_or("Invalid Rich Edit read length")?)?
                .replace('\r', "\n"),
        )
    }

    pub(super) fn record_application_text(&self, text: &str) {
        *self.application_text.borrow_mut() = Some(text.to_owned());
    }

    pub(super) fn set_text(&self, text: &str) -> Result<()> {
        self.record_application_text(text);
        let text: Vec<_> = text.replace('\n', "\r").encode_utf16().chain([0]).collect();
        let request = SetText {
            flags: 0,
            codepage: UNICODE,
        };
        // SAFETY: Rich Edit copies the terminated Unicode text synchronously.
        let result = unsafe {
            SendMessageW(
                self.window,
                EM_SETTEXTEX,
                (&request as *const SetText) as WPARAM,
                text.as_ptr() as LPARAM,
            )
        };
        if result < 0 {
            return Err("Windows Rich Edit rejected the new text".into());
        }
        self.apply(SCF_ALL, Style::default())
    }

    fn apply(&self, scope: usize, style: Style) -> Result<()> {
        let format = Format::new(style);
        // SAFETY: The initialized character format is borrowed for this synchronous message.
        if unsafe {
            SendMessageW(
                self.window,
                EM_SETCHARFORMAT,
                scope,
                (&format as *const Format) as LPARAM,
            )
        } == 0
        {
            return Err("Windows Rich Edit rejected character formatting".into());
        }
        Ok(())
    }

    fn with_selection<T>(&self, span: Span, action: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut saved = Selection::default();
        let selected = Selection {
            start: i32::try_from(span.units.start)?,
            end: i32::try_from(span.units.end)?,
        };
        // SAFETY: Both native selection buffers remain valid until the synchronous calls return.
        unsafe {
            SendMessageW(
                self.window,
                EM_EXGETSEL,
                0,
                (&mut saved as *mut Selection) as LPARAM,
            );
            SendMessageW(
                self.window,
                EM_EXSETSEL,
                0,
                (&selected as *const Selection) as LPARAM,
            );
        }
        let result = action();
        // SAFETY: Restore the previous native caret or selection.
        unsafe {
            SendMessageW(
                self.window,
                EM_EXSETSEL,
                0,
                (&saved as *const Selection) as LPARAM,
            );
        }
        result
    }

    pub(super) fn format(&self, span: Span, style: Style) -> Result<()> {
        if self.application_text.borrow().is_none() {
            *self.application_text.borrow_mut() = Some(self.text()?);
        }
        self.with_selection(span, || self.apply(SCF_SELECTION, style))
    }

    pub(super) fn style(&self, span: Span) -> Result<Style> {
        self.with_selection(span, || {
            let mut format = Format::new(Style::default());
            // SAFETY: Rich Edit initializes the borrowed character-format output.
            unsafe {
                SendMessageW(
                    self.window,
                    EM_GETCHARFORMAT,
                    SCF_SELECTION,
                    (&mut format as *mut Format) as LPARAM,
                );
            }
            let bits = format.mask & format.effects;
            Ok(Style {
                bold: bits & BOLD != 0,
                italic: bits & ITALIC != 0,
                underline: bits & UNDERLINE != 0,
            })
        })
    }

    pub(super) fn measure(&self) -> Result<Size> {
        // WM_SETFONT resets character formatting in Rich Edit. Set the base
        // font at construction and measure without sending it again.
        // SAFETY: This returns the native dialog metrics for the current font environment.
        let metrics = unsafe { GetDialogBaseUnits() } as u32;
        Ok(Size::new(
            28. * f64::from(metrics as u16),
            5. * f64::from((metrics >> 16) as u16) + 8.,
        ))
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        // SAFETY: The editor is owned and its current DPI is available.
        let scale = f64::from(unsafe { GetDpiForWindow(self.window) }.max(96)) / 96.;
        if unsafe {
            SetWindowPos(
                self.window,
                null_mut(),
                (origin.x * scale).round() as i32,
                (origin.y * scale).round() as i32,
                (size.width * scale).ceil().max(1.) as i32,
                (size.height * scale).ceil().max(1.) as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        // SAFETY: This is the current owned Rich Edit window.
        unsafe {
            ShowWindow(self.window, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub(super) fn enable(&self, enabled: bool) {
        // SAFETY: This is the current owned Rich Edit window.
        unsafe {
            EnableWindow(self.window, enabled.into());
        }
    }

    pub(super) async fn wait_edit(&self) {
        while self.changes.recv().await.is_ok() {
            let expected = self.application_text.borrow_mut().take();
            if let Some(text) = expected
                && self.text().is_ok_and(|current| current == text)
            {
                // Native formatting and layout can emit delayed EN_CHANGE
                // for the same document. Only retain a baseline after an
                // application update, so normal typing needs no snapshot.
                *self.application_text.borrow_mut() = Some(text);
            } else {
                return;
            }
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        crate::platform::forget_control_font(self.window);
        // SAFETY: Disconnect the callback and destroy the editor before unloading its DLL.
        unsafe {
            RemoveWindowSubclass(self.parent, Some(text_notification), self.window as usize);
            DestroyWindow(self.window);
        }
    }
}

unsafe extern "system" fn text_notification(
    parent: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    child: usize,
    context: usize,
) -> LRESULT {
    if message == WM_COMMAND && lparam as usize == child && (wparam >> 16) as u32 == EN_CHANGE {
        // SAFETY: The installed callback's context remains owned until removed.
        let events = unsafe { &*(context as *const Events) };
        if !events.programmatic.get() {
            let _ = events.send.try_send(());
        }
    }
    // SAFETY: The native subclass parameters remain valid.
    unsafe { DefSubclassProc(parent, message, wparam, lparam) }
}
