//! Native tabbed property sheets with transactional checkbox settings.
use crate::{Result, native};
use std::collections::HashSet;

#[cfg(target_os = "macos")]
#[path = "property_sheet/appkit.rs"]
mod backend;
#[cfg(target_os = "linux")]
#[path = "property_sheet/gtk.rs"]
mod backend;
#[cfg(windows)]
#[path = "property_sheet/win32.rs"]
mod backend;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Property {
    pub id: u64,
    pub label: String,
    pub checked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Page {
    pub title: String,
    pub properties: Vec<Property>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PropertySheet {
    title: String,
    pages: Vec<Page>,
}

impl PropertySheet {
    pub fn new(title: &str, pages: Vec<Page>) -> Result<Self> {
        let valid = |text: &str| !text.trim().is_empty() && !text.chars().any(char::is_control);
        let mut ids = HashSet::new();
        if !valid(title)
            || pages.is_empty()
            || pages.len() > 100
            || pages.iter().any(|page| {
                !valid(&page.title)
                    || page.properties.is_empty()
                    || page.properties.len() > u16::MAX as usize - 100
                    || page
                        .properties
                        .iter()
                        .any(|field| !valid(&field.label) || !ids.insert(field.id))
            })
        {
            return Err("A property sheet requires named pages and unique property IDs".into());
        }
        Ok(Self {
            title: title.into(),
            pages,
        })
    }

    /// Show the native sheet. OK returns the checked states in input order.
    /// Cancel and window close discard the draft.
    pub async fn show(&self, owner: &native::Window) -> Result<Option<Vec<(u64, bool)>>> {
        backend::show(&backend::owner(owner), &self.title, &self.pages).await
    }

    /// Keep the native parent alive without borrowing the host window across a modal await.
    pub async fn show_shared(&self, owner: &std::rc::Rc<std::cell::RefCell<native::Window>>) -> Result<Option<Vec<(u64, bool)>>> {
        let handle = backend::owner(&owner.borrow());
        backend::show(&handle, &self.title, &self.pages).await
    }
}
