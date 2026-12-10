//! A native pager for a command strip wider than its viewport.
use crate::{Node, Result, widget_layout::WidgetLayout};
use futures_util::{FutureExt, future::LocalBoxFuture};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

#[cfg(target_os = "macos")]
#[path = "pager/appkit.rs"]
mod backend;
#[cfg(target_os = "linux")]
#[path = "pager/gtk.rs"]
mod backend;
#[cfg(windows)]
#[path = "pager/win32.rs"]
mod backend;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub id: u64,
    pub label: String,
}

type Handler = Rc<dyn Fn(u64) -> Result<()>>;

struct State {
    widget: backend::Control,
    items: Vec<Item>,
    pending: Cell<Option<usize>>,
    handler: RefCell<Option<Handler>>,
}

impl WidgetLayout for State {
    fn preferred_size(&self) -> Result<Size> {
        self.widget.measure()
    }

    fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        self.widget.allocate(origin, size)
    }

    fn set_visible(&self, visible: bool) -> Result<()> {
        self.widget.show(visible);
        Ok(())
    }

    fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.widget.enable(enabled);
        Ok(())
    }

    fn wait_changed(&self) -> LocalBoxFuture<'_, ()> {
        async {
            self.pending.set(self.widget.wait_activation().await);
        }
        .boxed_local()
    }

    fn publish_change(&self) -> Result<()> {
        if let Some(item) = self.pending.take().and_then(|index| self.items.get(index)) {
            let handler = self.handler.borrow().clone();
            if let Some(handler) = handler {
                handler(item.id)?;
            }
        }
        Ok(())
    }
}

/// A horizontal native viewport over independently activatable buttons.
#[derive(Clone)]
pub struct Pager {
    state: Rc<State>,
    node: Node,
}

impl Pager {
    pub fn new(parent: impl AsContainer, name: &str, items: Vec<Item>) -> Result<Self> {
        let valid = |text: &str| !text.trim().is_empty() && !text.chars().any(char::is_control);
        let mut seen = HashSet::with_capacity(items.len());
        if !valid(name)
            || items.is_empty()
            || items.len() > u16::MAX as usize
            || items
                .iter()
                .any(|item| !valid(&item.label) || !seen.insert(item.id))
        {
            return Err("A pager needs a name and uniquely identified, single-line buttons".into());
        }
        let state = Rc::new(State {
            widget: backend::Control::new(parent, name, &items)?,
            items,
            pending: Cell::new(None),
            handler: RefCell::new(None),
        });
        let node = Node::native_widget(state.clone());
        node.set_hexpand(true);
        Ok(Self { state, node })
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    /// Current leading offset in logical pixels.
    pub fn offset(&self) -> f64 {
        self.state.widget.offset()
    }

    /// Scroll within the current viewport. Call after initial native layout.
    pub fn set_offset(&self, offset: f64) -> Result<()> {
        if !offset.is_finite() {
            return Err("Pager offset must be finite".into());
        }
        self.state.widget.set_offset(offset.max(0.));
        Ok(())
    }

    /// Report an item action. Scrolling the strip does not activate its items.
    pub fn on_activate(&self, handler: impl Fn(u64) -> Result<()> + 'static) {
        *self.state.handler.borrow_mut() = Some(Rc::new(handler));
    }
}
