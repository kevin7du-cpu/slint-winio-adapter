use super::Page;
use crate::{Result, native};
use std::{cell::Cell, io};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Controls::{
            BST_CHECKED, BST_UNCHECKED, CheckDlgButton, ICC_TAB_CLASSES, INITCOMMONCONTROLSEX,
            InitCommonControlsEx, IsDlgButtonChecked, NMHDR, PROPSHEETHEADERW_V2,
            PROPSHEETHEADERW_V2_2, PROPSHEETPAGEW, PROPSHEETPAGEW_0, PSH_NOAPPLYNOW,
            PSH_NOCONTEXTHELP, PSH_PROPSHEETPAGE, PSN_APPLY, PSP_DLGINDIRECT, PSP_PREMATURE,
            PSP_USETITLE, PropertySheetW,
        },
        WindowsAndMessaging::{
            BS_AUTOCHECKBOX, BS_MULTILINE, DS_CONTROL, DS_SETFONT, DWLP_MSGRESULT, GWLP_USERDATA,
            GetWindowLongPtrW, SetWindowLongPtrW, WM_INITDIALOG, WM_NOTIFY, WS_CHILD, WS_TABSTOP,
            WS_VISIBLE,
        },
    },
};
use winio::handle::AsWindow;

struct PageState {
    fields: Vec<(u64, Cell<bool>)>,
    applied: Cell<bool>,
}

pub(super) fn owner(window: &native::Window) -> windows_sys::Win32::Foundation::HWND {
    window.as_window().as_win32()
}

pub(super) async fn show(
    owner: &windows_sys::Win32::Foundation::HWND,
    title: &str,
    pages: &[Page],
) -> Result<Option<Vec<(u64, bool)>>> {
    let request = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_TAB_CLASSES,
    };
    // SAFETY: Windows borrows the registration request for this call.
    if unsafe { InitCommonControlsEx(&request) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let states: Vec<_> = pages
        .iter()
        .map(|page| PageState {
            applied: Cell::new(false),
            fields: page
                .properties
                .iter()
                .map(|property| (property.id, Cell::new(property.checked)))
                .collect(),
        })
        .collect();
    let names: Vec<_> = pages.iter().map(|page| wide(&page.title)).collect();
    let mut templates = pages.iter().map(template).collect::<Result<Vec<_>>>()?;
    let title = wide(title);
    let mut native_pages: Vec<_> = templates
        .iter_mut()
        .zip(&names)
        .zip(&states)
        .map(|((template, name), data)| PROPSHEETPAGEW {
            dwSize: size_of::<PROPSHEETPAGEW>() as u32,
            dwFlags: PSP_DLGINDIRECT | PSP_USETITLE | PSP_PREMATURE,
            Anonymous1: PROPSHEETPAGEW_0 {
                pResource: template.as_mut_ptr().cast(),
            },
            pszTitle: name.as_ptr(),
            pfnDlgProc: Some(page_proc),
            lParam: (data as *const PageState) as LPARAM,
            ..Default::default()
        })
        .collect();
    let mut request = PROPSHEETHEADERW_V2 {
        dwSize: size_of::<PROPSHEETHEADERW_V2>() as u32,
        dwFlags: PSH_PROPSHEETPAGE | PSH_NOAPPLYNOW | PSH_NOCONTEXTHELP,
        hwndParent: *owner,
        pszCaption: title.as_ptr(),
        nPages: native_pages.len() as u32,
        Anonymous3: PROPSHEETHEADERW_V2_2 {
            ppsp: native_pages.as_mut_ptr(),
        },
        ..Default::default()
    };
    // SAFETY: This modal call pumps the owner thread. Every page, template,
    // label, and page state stays alive until the native sheet closes.
    let result = unsafe { PropertySheetW(&mut request) };
    match result {
        -1 => Err("Windows could not open the native property sheet".into()),
        _ if states.iter().any(|page| page.applied.get()) => Ok(Some(
            states
                .into_iter()
                .flat_map(|page| page.fields)
                .map(|(id, value)| (id, value.into_inner()))
                .collect(),
        )),
        _ => Ok(None),
    }
}

unsafe extern "system" fn page_proc(
    dialog: HWND,
    message: u32,
    _: WPARAM,
    payload: LPARAM,
) -> isize {
    if message == WM_INITDIALOG && payload != 0 {
        // SAFETY: Windows passes our initialized property page and its live state pointer.
        let page = unsafe { &*(payload as *const PROPSHEETPAGEW) };
        let state = unsafe { &*(page.lParam as *const PageState) };
        unsafe {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, page.lParam);
        }
        for (index, (_, value)) in state.fields.iter().enumerate() {
            let checked = if value.get() {
                BST_CHECKED
            } else {
                BST_UNCHECKED
            };
            // SAFETY: This control ID belongs to the native page template.
            unsafe {
                CheckDlgButton(dialog, id(index), checked);
            }
        }
        return 1;
    }
    if message == WM_NOTIFY && payload != 0 {
        // SAFETY: The native dialog message borrows a notification header.
        let notice = unsafe { &*(payload as *const NMHDR) };
        if notice.code == PSN_APPLY {
            // SAFETY: This is the same pointer installed when this page initialized.
            let state = unsafe { GetWindowLongPtrW(dialog, GWLP_USERDATA) } as *const PageState;
            if let Some(state) = unsafe { state.as_ref() } {
                state.applied.set(true);
                for (index, (_, checked)) in state.fields.iter().enumerate() {
                    checked.set(unsafe { IsDlgButtonChecked(dialog, id(index)) } == BST_CHECKED);
                }
            }
            // SAFETY: Property sheets use the dialog result slot for PSN_APPLY.
            unsafe {
                SetWindowLongPtrW(dialog, DWLP_MSGRESULT as i32, 0);
            }
            return 1;
        }
    }
    0
}

fn id(index: usize) -> i32 {
    100 + index as i32
}

fn template(page: &Page) -> Result<Vec<u32>> {
    // The template uses native dialog units. Each button wraps long labels at
    // the page width and receives enough rows to fit the supplied text.
    const WIDTH: u16 = 214;
    const GUTTER: u16 = 10;
    let heights: Vec<_> = page
        .properties
        .iter()
        .map(|property| u16::try_from(property.label.chars().count().div_ceil(40).max(1) * 12 + 4))
        .collect::<std::result::Result<_, _>>()?;
    let height = heights
        .iter()
        .try_fold(2 * GUTTER, |sum, height| sum.checked_add(*height))
        .filter(|height| *height <= i16::MAX as u16)
        .ok_or("Windows property page is too tall to fit its dialog template")?;
    let style = WS_CHILD | WS_VISIBLE | DS_CONTROL as u32 | DS_SETFONT as u32;
    let mut words = vec![
        style as u16,
        (style >> 16) as u16,
        0,
        0,
        page.properties.len() as u16,
        0,
        0,
        WIDTH,
        height,
        0,
        0,
        0,
        9,
    ];
    words.extend(wide("Segoe UI"));
    let control_style =
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32 | BS_MULTILINE as u32;
    let mut y = GUTTER;
    for (index, (property, height)) in page.properties.iter().zip(heights).enumerate() {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        words.extend([
            control_style as u16,
            (control_style >> 16) as u16,
            0,
            0,
            GUTTER,
            y,
            WIDTH - 2 * GUTTER,
            height,
            id(index) as u16,
            0xffff,
            0x0080,
        ]);
        words.extend(wide(&property.label.replace('&', "&&")));
        words.push(0);
        y += height;
    }
    if words.len() % 2 != 0 {
        words.push(0);
    }
    // A standard DLGTEMPLATE is a word stream aligned to a DWORD.
    let (dwords, _) = words.as_chunks::<2>();
    Ok(dwords
        .iter()
        .map(|&[low, high]| u32::from(low) | (u32::from(high) << 16))
        .collect())
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
