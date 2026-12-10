use crate::{Result, native};
use async_channel::{Receiver, Sender};
use std::io;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Controls::SetScrollInfo,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetParent, GetScrollInfo, SB_BOTTOM, SB_CTL, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN,
            SB_PAGEUP, SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SCROLLINFO, SIF_ALL, SIF_POS,
            WM_HSCROLL, WM_VSCROLL,
        },
    },
};
use winio::handle::AsWidget;

pub(crate) struct ScrollHook {
    parent: HWND,
    source: HWND,
    receiver: Receiver<()>,
    _sender: Box<Sender<()>>,
}

impl ScrollHook {
    pub(crate) fn new(widget: &native::ScrollBar) -> Result<Self> {
        let source = widget.as_widget().as_win32();
        let parent = unsafe { GetParent(source) };
        let (sender, receiver) = async_channel::bounded(1);
        let sender = Box::new(sender);
        let data = (&*sender as *const Sender<()>) as usize;
        if parent.is_null()
            || unsafe { SetWindowSubclass(parent, Some(scroll), source as usize, data) } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
            parent,
            source,
            receiver,
            _sender: sender,
        })
    }
    pub(crate) fn receiver(&self) -> Receiver<()> {
        self.receiver.clone()
    }
}

impl Drop for ScrollHook {
    fn drop(&mut self) {
        unsafe { RemoveWindowSubclass(self.parent, Some(scroll), self.source as usize) };
    }
}

fn scroll_info(source: HWND) -> io::Result<SCROLLINFO> {
    let mut info = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        ..Default::default()
    };
    if unsafe { GetScrollInfo(source, SB_CTL, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

pub(crate) fn position(widget: &native::ScrollBar) -> Result<usize> {
    Ok(usize::try_from(
        scroll_info(widget.as_widget().as_win32())?.nPos,
    )?)
}

unsafe extern "system" fn scroll(
    parent: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // Win32 sends the requested action to the parent; it does not maintain the
    // position of a standalone scrollbar. Let Winio see the updated position.
    if matches!(msg, WM_HSCROLL | WM_VSCROLL)
        && lparam as usize == id
        && let Ok(mut info) = scroll_info(lparam as HWND)
        && let Some(position) = next_position(&info, i32::from(wparam as u16))
        && position != info.nPos
    {
        info.fMask = SIF_POS;
        info.nPos = position;
        unsafe { SetScrollInfo(lparam as HWND, SB_CTL, &info, 1) };
        // The subclass is removed before the boxed sender is released.
        let sender = unsafe { &*(data as *const Sender<()>) };
        let _ = sender.try_send(());
    }
    unsafe { DefSubclassProc(parent, msg, wparam, lparam) }
}

fn next_position(info: &SCROLLINFO, request: i32) -> Option<i32> {
    let start = i64::from(info.nMin);
    let end = (i64::from(info.nMax) - i64::from(info.nPage.saturating_sub(1))).max(start);
    let current = i64::from(info.nPos);
    let page = i64::from(info.nPage.max(1));
    let target = match request {
        SB_LINEUP => current - 1,
        SB_LINEDOWN => current + 1,
        SB_PAGEUP => current - page,
        SB_PAGEDOWN => current + page,
        SB_THUMBPOSITION | SB_THUMBTRACK => i64::from(info.nTrackPos),
        SB_TOP => start,
        SB_BOTTOM => end,
        _ => return None,
    };
    Some(target.clamp(start, end) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::SB_ENDSCROLL;

    #[test]
    fn line_page_thumb_and_end_respect_the_native_page_range() {
        let info = SCROLLINFO {
            nMin: 0,
            nMax: 100_000,
            nPage: 20_000,
            nPos: 70_000,
            nTrackPos: 75_000,
            ..Default::default()
        };
        assert_eq!(next_position(&info, SB_LINEDOWN), Some(70_001));
        assert_eq!(next_position(&info, SB_PAGEDOWN), Some(80_001));
        assert_eq!(next_position(&info, SB_THUMBTRACK), Some(75_000));
        assert_eq!(next_position(&info, SB_TOP), Some(0));
        assert_eq!(next_position(&info, SB_ENDSCROLL), None);
    }
}
