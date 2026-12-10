use super::ScrollRange;
use crate::{
    Result, native,
    platform::windows_scroll::{self, ScrollHook},
};
use async_channel::Receiver;
use std::{cell::RefCell, io};
use windows_sys::Win32::UI::{
    Controls::SetScrollInfo,
    WindowsAndMessaging::{
        SB_CTL, SCROLLINFO, SIF_DISABLENOSCROLL, SIF_PAGE, SIF_POS, SIF_RANGE, SetWindowTextW,
    },
};
use winio::{
    handle::{AsContainer, AsWidget},
    primitive::{Orient, Point, Size},
};

pub(super) struct Control {
    _hook: ScrollHook,
    bar: RefCell<native::ScrollBar>,
    changes: Receiver<()>,
    orientation: Orient,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, orientation: Orient) -> Result<Self> {
        let mut bar = native::ScrollBar::new(parent)?;
        bar.set_orient(orientation)?;
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        // SAFETY: The Winio scrollbar owns the HWND and the accessible title is terminated.
        if unsafe { SetWindowTextW(bar.as_widget().as_win32(), name.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let hook = ScrollHook::new(&bar)?;
        Ok(Self {
            changes: hook.receiver(),
            _hook: hook,
            bar: RefCell::new(bar),
            orientation,
        })
    }

    pub(super) fn configure(&self, range: ScrollRange, position: u32) -> Result<()> {
        let window = self.bar.borrow().as_widget().as_win32();
        let info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS | SIF_DISABLENOSCROLL,
            nMin: range.start() as i32,
            nMax: range.end() as i32 - 1,
            nPage: range.page(),
            nPos: position as i32,
            nTrackPos: 0,
        };
        // SAFETY: Info is initialized and the native scrollbar remains owned by the wrapper.
        unsafe { SetScrollInfo(window, SB_CTL, &info, 1) };
        if self.position()? != position {
            return Err("Windows did not apply the native scrollbar position".into());
        }
        Ok(())
    }

    pub(super) fn position(&self) -> Result<u32> {
        Ok(u32::try_from(windows_scroll::position(
            &self.bar.borrow(),
        )?)?)
    }

    pub(super) fn measure(&self) -> Result<Size> {
        let natural = self.bar.borrow().preferred_size()?;
        let (width, height) = match self.orientation {
            Orient::Horizontal => (natural.width.max(6. * natural.height), natural.height),
            Orient::Vertical => (natural.width, natural.height.max(6. * natural.width)),
        };
        Ok(Size::new(width, height))
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        let mut bar = self.bar.borrow_mut();
        bar.set_loc(origin)?;
        bar.set_size(size)?;
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) -> Result<()> {
        self.bar.borrow_mut().set_visible(visible)?;
        Ok(())
    }

    pub(super) fn enable(&self, enabled: bool) -> Result<()> {
        self.bar.borrow_mut().set_enabled(enabled)?;
        Ok(())
    }

    pub(super) async fn wait_scroll(&self) {
        let _ = self.changes.recv().await;
    }
}
