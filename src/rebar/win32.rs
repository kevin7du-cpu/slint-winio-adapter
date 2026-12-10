use super::Band;
use crate::Result;
use async_channel::{Receiver, Sender};
use std::{io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    UI::{
        Controls::{
            CCS_NODIVIDER, CCS_NOPARENTALIGN, CCS_NORESIZE, ICC_BAR_CLASSES, ICC_COOL_CLASSES,
            INITCOMMONCONTROLSEX, InitCommonControlsEx, RB_GETBANDCOUNT, RB_GETBANDINFOW,
            RB_INSERTBANDW, RB_MOVEBAND, RBBIM_CHILD, RBBIM_CHILDSIZE, RBBIM_ID, RBBIM_IDEALSIZE,
            RBBIM_SIZE, RBBIM_STYLE, RBBIM_TEXT, RBBS_GRIPPERALWAYS, RBS_VARHEIGHT, REBARBANDINFOW,
            REBARCLASSNAMEW,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::EnableWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DestroyWindow, GetClientRect, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER,
            SendMessageW, SetWindowPos, ShowWindow, WM_COMMAND, WM_SIZE,
        },
    },
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

struct Events {
    toolbars: Vec<HWND>,
    count: usize,
    notify: Sender<usize>,
}

pub(super) struct Control {
    parent: HWND,
    window: HWND,
    events: Box<Events>,
    changes: Receiver<usize>,
    preferred: Size,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, bands: &[Band]) -> Result<Self> {
        let request = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_COOL_CLASSES | ICC_BAR_CLASSES,
        };
        // SAFETY: This request structure remains live until registration completes.
        if unsafe { InitCommonControlsEx(&request) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let parent = parent.as_container().as_win32();
        // SAFETY: REBARCLASSNAMEW is a static, NUL-terminated Win32 class name.
        let window = unsafe {
            crate::platform::native_child(
                parent,
                REBARCLASSNAMEW,
                name,
                RBS_VARHEIGHT | CCS_NOPARENTALIGN as u32 | CCS_NORESIZE as u32 | CCS_NODIVIDER as u32,
            )
        }?;
        let (notify, changes) = async_channel::unbounded();
        let mut control = Self {
            parent,
            window,
            changes,
            preferred: Size::new(0., 0.),
            events: Box::new(Events {
                toolbars: Vec::with_capacity(bands.len()),
                count: 0,
                notify,
            }),
        };
        crate::platform::set_control_font(window, f64::from(crate::calibration::BODY_FONT_PX))?;
        let scale = control.scale();
        for band in bands {
            let toolbar = crate::platform::command_toolbar(
                window,
                parent,
                &band.name,
                control.events.count + 1,
                band.commands.iter().map(|command| command.label.as_str()),
            )?;
            let mut label: Vec<_> = band.name.encode_utf16().chain([0]).collect();
            let header = crate::platform::measure_control_text(window, &label[..label.len() - 1])?;
            let width = (toolbar.natural.cx + header + (21. * scale).ceil() as i32).max(1) as u32;
            let height = toolbar.natural.cy.max(1) as u32;
            let band_info = REBARBANDINFOW {
                cbSize: size_of::<REBARBANDINFOW>() as u32,
                fMask: RBBIM_ID
                    | RBBIM_TEXT
                    | RBBIM_CHILD
                    | RBBIM_CHILDSIZE
                    | RBBIM_SIZE
                    | RBBIM_IDEALSIZE
                    | RBBIM_STYLE,
                fStyle: RBBS_GRIPPERALWAYS,
                lpText: label.as_mut_ptr(),
                cch: label.len() as u32,
                wID: band.id,
                hwndChild: toolbar.window,
                cxMinChild: toolbar.natural.cx.max(1) as u32,
                cyMinChild: height,
                cx: width,
                cxIdeal: width,
                ..Default::default()
            };
            // SAFETY: Rebar copies the band information while the toolbar remains owned by it.
            if unsafe {
                SendMessageW(
                    window,
                    RB_INSERTBANDW,
                    usize::MAX,
                    (&band_info as *const REBARBANDINFOW) as LPARAM,
                )
            } == 0
            {
                return Err("Windows could not attach a native toolbar band".into());
            }
            control.events.toolbars.push(toolbar.window);
            control.events.count += band.commands.len();
            control.preferred.width += f64::from(width) / scale;
            control.preferred.height = control.preferred.height.max(f64::from(height) / scale + 4.);
        }
        let data = (&*control.events as *const Events) as usize;
        // SAFETY: The parent subclass is removed before the boxed context is released.
        if unsafe { SetWindowSubclass(parent, Some(command_notification), window as usize, data) }
            == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(control)
    }

    pub(super) fn order(&self) -> Result<Vec<u32>> {
        // SAFETY: The rebar owns the band order; query scalar length before reading each band.
        let count = unsafe { SendMessageW(self.window, RB_GETBANDCOUNT, 0, 0) };
        (0..usize::try_from(count)?)
            .map(|index| {
                let mut band = REBARBANDINFOW {
                    cbSize: size_of::<REBARBANDINFOW>() as u32,
                    fMask: RBBIM_ID,
                    ..Default::default()
                };
                // SAFETY: The native rebar writes only the initialized output structure.
                if unsafe {
                    SendMessageW(
                        self.window,
                        RB_GETBANDINFOW,
                        index,
                        (&mut band as *mut REBARBANDINFOW) as LPARAM,
                    )
                } == 0
                {
                    return Err("Windows could not read back the native band ID".into());
                }
                Ok(band.wID)
            })
            .collect()
    }

    pub(super) fn move_band(&self, from: usize, to: usize) -> Result<()> {
        // SAFETY: Both indices have been validated against this native rebar.
        if unsafe { SendMessageW(self.window, RB_MOVEBAND, from, to as LPARAM) } == 0 {
            return Err("Windows rejected the native band move".into());
        }
        let mut client = RECT::default();
        // SAFETY: The view is live. Notify its existing size so the native
        // band layout also repositions its child HWNDs after the reorder.
        unsafe {
            if GetClientRect(self.window, &mut client) != 0 {
                let width = (client.right - client.left) as u16;
                let height = (client.bottom - client.top) as u16;
                let dimensions = u32::from(width) | u32::from(height) << 16;
                SendMessageW(self.window, WM_SIZE, 0, dimensions as LPARAM);
            }
        }
        Ok(())
    }

    fn scale(&self) -> f64 {
        // SAFETY: The native Win32 rebar is live.
        f64::from(unsafe { GetDpiForWindow(self.window) }.max(96)) / 96.
    }

    pub(super) fn measure(&self) -> Result<Size> {
        Ok(self.preferred)
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        let scale = self.scale();
        // SAFETY: This synchronous placement owns the native child and preserves focus and z-order.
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
        // SAFETY: The rebar is an owned native child.
        unsafe {
            ShowWindow(self.window, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub(super) fn enable(&self, enabled: bool) {
        // SAFETY: The group is an owned native child.
        unsafe {
            EnableWindow(self.window, enabled.into());
        }
    }

    pub(super) async fn wait_command(&self) -> Option<usize> {
        self.changes.recv().await.ok()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        crate::platform::forget_control_font(self.window);
        // SAFETY: Remove parent routing before releasing the rebar and its native toolbar children.
        unsafe {
            RemoveWindowSubclass(
                self.parent,
                Some(command_notification),
                self.window as usize,
            );
            DestroyWindow(self.window);
        }
    }
}

unsafe extern "system" fn command_notification(
    parent: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    context: usize,
) -> LRESULT {
    if message == WM_COMMAND && lparam != 0 {
        // SAFETY: The parent subclass's boxed context is retained until removal.
        let events = unsafe { &*(context as *const Events) };
        let index = (wparam as u16).wrapping_sub(1) as usize;
        if index < events.count && events.toolbars.contains(&(lparam as HWND)) {
            let _ = events.notify.try_send(index);
        }
    }
    // SAFETY: The subclass parameters belong to this invocation.
    unsafe { DefSubclassProc(parent, message, wparam, lparam) }
}
