//! A native choice field with optional images and stable item identities.
use crate::{Node, Result, image_list::ImageList, widget_layout::WidgetLayout};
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
#[path = "combo_box_ex/appkit.rs"]
mod backend;
#[cfg(target_os = "linux")]
#[path = "combo_box_ex/gtk.rs"]
mod backend;
#[cfg(windows)]
#[path = "combo_box_ex/win32.rs"]
mod backend;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Choice {
    pub id: u64,
    pub label: String,
    pub image: Option<usize>,
}

type Handler = Rc<dyn Fn(Option<u64>) -> Result<()>>;

struct State {
    control: backend::Control,
    choices: Vec<Choice>,
    published: Cell<Option<u64>>,
    changing: Cell<bool>,
    handler: RefCell<Option<Handler>>,
}

impl State {
    fn selected(&self) -> Option<u64> {
        Some(self.choices.get(self.control.selected()?)?.id)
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
        self.control.wait_selection().boxed_local()
    }

    fn publish_change(&self) -> Result<()> {
        if self.changing.get() {
            return Ok(());
        }
        let selected = self.selected();
        if self.published.replace(selected) != selected {
            let handler = self.handler.borrow().clone();
            if let Some(handler) = handler {
                handler(selected)?;
            }
        }
        Ok(())
    }
}

/// A drop-down choice field that can show images in its items.
#[derive(Clone)]
pub struct ComboBoxEx {
    state: Rc<State>,
    node: Node,
}

impl ComboBoxEx {
    pub fn new(
        parent: impl AsContainer,
        name: &str,
        choices: Vec<Choice>,
        images: ImageList,
    ) -> Result<Self> {
        let valid = |text: &str| !text.trim().is_empty() && !text.chars().any(char::is_control);
        let mut ids = HashSet::with_capacity(choices.len());
        if !valid(name)
            || choices.is_empty()
            || choices.len() > i32::MAX as usize
            || choices.iter().any(|choice| {
                !valid(&choice.label)
                    || !ids.insert(choice.id)
                    || choice.image.is_some_and(|index| index >= images.len())
            })
        {
            return Err(
                "A choice field requires a name, stable IDs, and valid image indexes".into(),
            );
        }
        let control = backend::Control::new(parent, name, &choices, images)?;
        control.select(None)?;
        let state = Rc::new(State {
            control,
            choices,
            published: Cell::new(None),
            changing: Cell::new(false),
            handler: RefCell::new(None),
        });
        let node = Node::native_widget(state.clone());
        Ok(Self { node, state })
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    pub fn selected(&self) -> Option<u64> {
        self.state.selected()
    }

    pub fn set_selected(&self, id: Option<u64>) -> Result<()> {
        let index = id
            .map(|id| {
                self.state
                    .choices
                    .iter()
                    .position(|item| item.id == id)
                    .ok_or("Unknown native choice ID")
            })
            .transpose()?;
        let previous = self.state.changing.replace(true);
        let result = self.state.control.select(index);
        self.state.published.set(self.selected());
        self.state.changing.set(previous);
        result
    }

    pub fn on_selection(&self, handler: impl Fn(Option<u64>) -> Result<()> + 'static) {
        *self.state.handler.borrow_mut() = Some(Rc::new(handler));
    }
}
