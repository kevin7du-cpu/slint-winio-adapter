//! Compact native scroll bars with a viewport-aware integer range.
use crate::{Node, Result, widget_layout::WidgetLayout};
use futures_util::{FutureExt, future::LocalBoxFuture};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use winio::{
    handle::AsContainer,
    primitive::{Orient, Point, Size},
};

#[cfg(target_os = "macos")]
#[path = "flat_scroll/appkit.rs"]
mod backend;
#[cfg(target_os = "linux")]
#[path = "flat_scroll/gtk.rs"]
mod backend;
#[cfg(windows)]
#[path = "flat_scroll/win32.rs"]
mod backend;

/// A nonempty content interval with an exclusive end and a positive page size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScrollRange {
    start: u32,
    end: u32,
    page: u32,
}

impl ScrollRange {
    pub fn new(start: u32, end: u32, page: u32) -> Result<Self> {
        if start >= end || end > i32::MAX as u32 || page == 0 || page > end - start {
            return Err(
                "Scroll range and page must fit the nonempty native content interval".into(),
            );
        }
        Ok(Self { start, end, page })
    }

    pub fn start(self) -> u32 {
        self.start
    }
    pub fn end(self) -> u32 {
        self.end
    }
    pub fn page(self) -> u32 {
        self.page
    }
    pub fn last_position(self) -> u32 {
        self.end - self.page
    }

    fn clamp(self, position: u32) -> u32 {
        position.clamp(self.start, self.last_position())
    }
}

type Handler = Rc<dyn Fn(u32) -> Result<()>>;

struct State {
    widget: backend::Control,
    range: Cell<ScrollRange>,
    published: Cell<u32>,
    changing: Cell<bool>,
    handler: RefCell<Option<Handler>>,
}

impl State {
    fn configure(&self, range: ScrollRange, position: u32) -> Result<()> {
        let previous = self.changing.replace(true);
        let result = self.widget.configure(range, range.clamp(position));
        if result.is_ok() {
            self.range.set(range);
        }
        let observed = self.widget.position();
        self.changing.set(previous);
        if let Ok(position) = observed {
            self.published.set(self.range.get().clamp(position));
        }
        result.and(observed.map(|_| ()))
    }
}

impl WidgetLayout for State {
    fn preferred_size(&self) -> Result<Size> {
        self.widget.measure()
    }

    fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        self.widget.allocate(origin, size)
    }

    fn set_visible(&self, visible: bool) -> Result<()> {
        self.widget.show(visible)
    }

    fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.widget.enable(enabled)
    }

    fn wait_changed(&self) -> LocalBoxFuture<'_, ()> {
        self.widget.wait_scroll().boxed_local()
    }

    fn publish_change(&self) -> Result<()> {
        if self.changing.get() {
            return Ok(());
        }
        let current = self.range.get().clamp(self.widget.position()?);
        if self.published.replace(current) != current {
            let handler = self.handler.borrow().clone();
            if let Some(handler) = handler {
                handler(current)?;
            }
        }
        Ok(())
    }
}

/// A standalone native scrollbar. The application scrolls its content in response.
/// Windows uses the supported themed scrollbar, AppKit uses a visible NSScroller,
/// and GTK4 uses a GtkScrollbar with a native adjustment.
#[derive(Clone)]
pub struct FlatScrollBar {
    state: Rc<State>,
    node: Node,
}

impl FlatScrollBar {
    pub fn new(
        parent: impl AsContainer,
        name: &str,
        orientation: Orient,
        range: ScrollRange,
    ) -> Result<Self> {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err("The scrollbar needs a single-line accessible name".into());
        }
        let widget = backend::Control::new(parent, name, orientation)?;
        widget.configure(range, range.start())?;
        let state = Rc::new(State {
            widget,
            range: Cell::new(range),
            published: Cell::new(range.start()),
            changing: Cell::new(false),
            handler: RefCell::new(None),
        });
        let node = Node::native_widget(state.clone());
        if orientation == Orient::Horizontal {
            node.set_hexpand(true);
        }
        Ok(Self { node, state })
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    pub fn range(&self) -> ScrollRange {
        self.state.range.get()
    }

    pub fn position(&self) -> Result<u32> {
        Ok(self.range().clamp(self.state.widget.position()?))
    }

    /// Set and clamp the model value without publishing a user event.
    pub fn set_position(&self, position: u32) -> Result<()> {
        self.state.configure(self.range(), position)
    }

    /// Replace the viewport and preserve the current position when available.
    pub fn set_range(&self, range: ScrollRange) -> Result<()> {
        self.state.configure(range, self.position()?)
    }

    pub fn on_scroll(&self, handler: impl Fn(u32) -> Result<()> + 'static) {
        *self.state.handler.borrow_mut() = Some(Rc::new(handler));
    }
}
