//! A native multiline editor with portable character formatting.
use crate::{Node, Result, widget_layout::WidgetLayout};
use futures_util::{FutureExt, future::LocalBoxFuture};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

#[cfg(target_os = "macos")]
#[path = "rich_edit/appkit.rs"]
mod backend;
#[cfg(target_os = "linux")]
#[path = "rich_edit/gtk.rs"]
mod backend;
#[cfg(windows)]
#[path = "rich_edit/win32.rs"]
mod backend;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    pub text: String,
    pub style: Style,
}

#[derive(Clone)]
struct Span {
    #[cfg(target_os = "linux")]
    chars: Range<usize>,
    #[cfg(not(target_os = "linux"))]
    units: Range<usize>,
}

type EditHandler = Rc<dyn Fn() -> Result<()>>;

struct State {
    control: backend::Control,
    changing: Rc<Cell<bool>>,
    handler: RefCell<Option<EditHandler>>,
}

impl State {
    fn edit<T>(&self, action: impl FnOnce() -> Result<T>) -> Result<T> {
        let previous = self.changing.replace(true);
        let result = action();
        self.changing.set(previous);
        result
    }
}

impl WidgetLayout for State {
    fn preferred_size(&self) -> Result<Size> {
        self.control.measure()
    }
    fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        self.control.allocate(origin, size)
    }

    fn set_visible(&self, visible: bool) -> Result<()> {
        self.control.show(visible);
        Ok(())
    }

    fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.control.enable(enabled);
        Ok(())
    }

    fn wait_changed(&self) -> LocalBoxFuture<'_, ()> {
        self.control.wait_edit().boxed_local()
    }

    fn publish_change(&self) -> Result<()> {
        let handler = self.handler.borrow().clone();
        if let Some(handler) = handler {
            handler()?;
        }
        Ok(())
    }
}

/// A multiline editor with native caret, selection, clipboard, and scroll behavior.
#[derive(Clone)]
pub struct RichEdit {
    state: Rc<State>,
    node: Node,
}

impl RichEdit {
    pub fn new(parent: impl AsContainer, name: &str) -> Result<Self> {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err("The rich-text editor requires a single-line accessible name".into());
        }
        let changing = Rc::new(Cell::new(false));
        let control = backend::Control::new(parent, name, changing.clone())?;
        let state = Rc::new(State {
            control,
            changing,
            handler: RefCell::new(None),
        });
        let node = Node::native_widget(state.clone());
        node.set_hexpand(true);
        Ok(Self { node, state })
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    /// Read the current text as Unicode with LF line endings.
    pub fn text(&self) -> Result<String> {
        self.state.control.text()
    }

    /// Replace the document with plain and styled runs, without a user event.
    pub fn replace_runs(&self, runs: &[Run]) -> Result<()> {
        let mut text = String::new();
        let mut spans = Vec::with_capacity(runs.len());
        let mut chars = 0usize;
        let mut units = 0usize;
        for run in runs {
            if run.text.contains(['\0', '\r']) {
                return Err("Rich-text runs require LF line endings and no NUL characters".into());
            }
            let end_chars = chars
                .checked_add(run.text.chars().count())
                .ok_or("Too many rich-text characters")?;
            let end_units = units
                .checked_add(run.text.encode_utf16().count())
                .ok_or("Too many rich-text code units")?;
            if end_units >= i32::MAX as usize {
                return Err("The document exceeds native rich-text range limits".into());
            }
            if chars != end_chars && run.style != Style::default() {
                spans.push((span(chars..end_chars, units..end_units), run.style));
            }
            text.push_str(&run.text);
            chars = end_chars;
            units = end_units;
        }
        self.state.edit(|| {
            self.state.control.set_text(&text)?;
            for (span, style) in spans {
                self.state.control.format(span, style)?;
            }
            Ok(())
        })
    }

    /// Apply the specified style to a Unicode scalar range in the current document.
    pub fn set_style(&self, range: Range<usize>, style: Style) -> Result<()> {
        let bounds = offsets(&self.text()?, range)?;
        self.state.edit(|| self.state.control.format(bounds, style))
    }

    /// Read formatting at a Unicode scalar offset, including supplementary characters.
    pub fn style_at(&self, offset: usize) -> Result<Style> {
        let end = offset
            .checked_add(1)
            .ok_or("Rich Edit offset is outside the document")?;
        let text = self.text()?;
        let span = offsets(&text, offset..end)?;
        self.state.edit(|| {
            #[cfg(windows)]
            self.state.control.record_application_text(&text);
            self.state.control.style(span)
        })
    }

    /// Observe user edits. Call text when the application needs a snapshot.
    /// Deliver the current text without requiring listeners to retain the editor.
    pub fn on_text_change(&self, handler: impl Fn(String) -> Result<()> + 'static) {
        let weak = Rc::downgrade(&self.state);
        self.on_edit(move || match weak.upgrade() {
            Some(state) => handler(state.control.text()?),
            None => Ok(()),
        });
    }

    pub fn on_edit(&self, handler: impl Fn() -> Result<()> + 'static) {
        *self.state.handler.borrow_mut() = Some(Rc::new(handler));
    }
}

fn span(chars: Range<usize>, units: Range<usize>) -> Span {
    #[cfg(target_os = "linux")]
    {
        let _ = units;
        Span { chars }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = chars;
        Span { units }
    }
}

fn offsets(text: &str, range: Range<usize>) -> Result<Span> {
    if range.start >= range.end {
        return Err("Rich Edit requires a nonempty style range".into());
    }
    let mut units = 0;
    let mut start = None;
    for (position, value) in text.chars().enumerate() {
        if position == range.start {
            start = Some(units);
        }
        units += value.len_utf16();
        if position + 1 == range.end {
            let start = start.ok_or("Rich Edit range is outside the document")?;
            return Ok(span(range, start..units));
        }
    }
    Err("Rich Edit range is outside the document".into())
}
