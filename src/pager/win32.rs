use super::Item;
use crate::Result;
use async_channel::{Receiver, Sender};
use std::{io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, SIZE, WPARAM},
    UI::{
        Controls::{
            ICC_BAR_CLASSES, ICC_PAGESCROLLER_CLASS, INITCOMMONCONTROLSEX, InitCommonControlsEx,
            NMHDR, NMPGCALCSIZE, NMPGSCROLL, PGF_CALCHEIGHT, PGF_CALCWIDTH, PGM_GETBUTTONSIZE,
            PGM_GETPOS, PGM_RECALCSIZE, PGM_SETCHILD, PGM_SETPOS, PGN_CALCSIZE, PGN_SCROLL,
            PGS_HORZ, WC_PAGESCROLLERW,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::EnableWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DestroyWindow, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW,
            SetWindowPos, ShowWindow, WM_COMMAND, WM_NOTIFY,
        },
    },
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

struct Events {
    toolbar: HWND,
    content: SIZE,
    step: i32,
    count: usize,
    notify: Sender<usize>,
}

struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: The pager owns this child HWND.
        unsafe { DestroyWindow(self.0) };
    }
}

pub(super) struct Control {
    parent: HWND,
    pager: Window,
    events: Box<Events>,
    activated: Receiver<usize>,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, items: &[Item]) -> Result<Self> {
        let request = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PAGESCROLLER_CLASS | ICC_BAR_CLASSES,
        };
        // SAFETY: The request is initialized for the native class registration.
        if unsafe { InitCommonControlsEx(&request) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let parent = parent.as_container().as_win32();
        // SAFETY: WC_PAGESCROLLERW is a static, NUL-terminated Win32 class name.
        let pager = Window(unsafe {
            crate::platform::native_child(parent, WC_PAGESCROLLERW, name, PGS_HORZ)
        }?);
        let native = crate::platform::command_toolbar(
            pager.0,
            parent,
            name,
            1,
            items.iter().map(|item| item.label.as_str()),
        )?;
        let toolbar = native.window;
        let (notify, activated) = async_channel::unbounded();
        let control = Self {
            parent,
            pager,
            activated,
            events: Box::new(Events {
                toolbar,
                content: native.natural,
                step: native.first_width,
                count: items.len(),
                notify,
            }),
        };
        let events = (&*control.events as *const Events) as usize;
        // SAFETY: The notification context is boxed and remains live until Drop detaches it.
        unsafe {
            if SetWindowSubclass(
                parent,
                Some(pager_message),
                control.pager.0 as usize,
                events,
            ) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            SendMessageW(control.pager.0, PGM_SETCHILD, 0, toolbar as LPARAM);
            SendMessageW(control.pager.0, PGM_RECALCSIZE, 0, 0);
        }
        Ok(control)
    }

    fn scale(&self) -> f64 {
        // SAFETY: The pager owns a live HWND.
        f64::from(unsafe { GetDpiForWindow(self.pager.0) }.max(96)) / 96.
    }

    pub(super) fn measure(&self) -> Result<Size> {
        // SAFETY: This is a scalar query of the owned control.
        let edge = unsafe { SendMessageW(self.pager.0, PGM_GETBUTTONSIZE, 0, 0) };
        let scale = self.scale();
        Ok(Size::new(
            (f64::from(self.events.step) + 2. * edge as f64) / scale,
            f64::from(self.events.content.cy) / scale,
        ))
    }

    pub(super) fn offset(&self) -> f64 {
        // SAFETY: The owned pager exposes its applied scalar offset.
        (unsafe { SendMessageW(self.pager.0, PGM_GETPOS, 0, 0) } as f64 / self.scale()).max(0.)
    }

    pub(super) fn set_offset(&self, offset: f64) {
        let pixels = (offset * self.scale())
            .round()
            .min(f64::from(self.events.content.cx)) as LPARAM;
        // SAFETY: The pager clamps this scalar as needed for its current native viewport.
        unsafe { SendMessageW(self.pager.0, PGM_SETPOS, 0, pixels) };
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        let scale = self.scale();
        // SAFETY: The native pager is live; z-order and focus are preserved.
        if unsafe {
            SetWindowPos(
                self.pager.0,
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
        // SAFETY: The control owns the native pager.
        unsafe {
            ShowWindow(self.pager.0, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub(super) fn enable(&self, enabled: bool) {
        // SAFETY: Both HWNDs are live and belong to this pager group.
        unsafe {
            EnableWindow(self.pager.0, enabled.into());
            EnableWindow(self.events.toolbar, enabled.into());
        }
    }

    pub(super) async fn wait_activation(&self) -> Option<usize> {
        self.activated.recv().await.ok()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: Disconnect parent notifications before native child release.
        unsafe { RemoveWindowSubclass(self.parent, Some(pager_message), self.pager.0 as usize) };
    }
}

unsafe extern "system" fn pager_message(
    parent: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    pager: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: The parent subclass owns the boxed context until it is removed.
    let events = unsafe { &*(data as *const Events) };
    if message == WM_COMMAND && lparam == events.toolbar as LPARAM {
        let index = (wparam as u16).wrapping_sub(1) as usize;
        if index < events.count {
            let _ = events.notify.try_send(index);
        }
    }
    if message == WM_NOTIFY && lparam != 0 {
        // SAFETY: The native parent receives a valid, borrowed notification header.
        let note = unsafe { &*(lparam as *const NMHDR) };
        if note.hwndFrom as usize == pager {
            // SAFETY: These notification kinds carry writable messages of the matching layout.
            unsafe {
                match note.code {
                    PGN_CALCSIZE => {
                        let size = &mut *(lparam as *mut NMPGCALCSIZE);
                        if size.dwFlag & PGF_CALCWIDTH != 0 {
                            size.iWidth = events.content.cx;
                        }
                        if size.dwFlag & PGF_CALCHEIGHT != 0 {
                            size.iHeight = events.content.cy;
                        }
                    }
                    PGN_SCROLL => {
                        (*(lparam as *mut NMPGSCROLL)).iScroll = events.step;
                    }
                    _ => {}
                }
            }
        }
    }
    // SAFETY: These parameters remain valid for the native subclass call.
    unsafe { DefSubclassProc(parent, message, wparam, lparam) }
}
