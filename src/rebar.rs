//! A horizontal native rebar with stable command and band identities.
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
#[path = "rebar/appkit.rs"]
mod backend;
#[cfg(target_os = "linux")]
#[path = "rebar/gtk.rs"]
mod backend;
#[cfg(windows)]
#[path = "rebar/win32.rs"]
mod backend;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Command {
    pub id: u64,
    pub label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Band {
    pub id: u32,
    pub name: String,
    pub commands: Vec<Command>,
}

type CommandHandler = Rc<dyn Fn(u64) -> Result<()>>;

struct State {
    view: backend::Control,
    commands: Vec<u64>,
    pending: Cell<Option<usize>>,
    handler: RefCell<Option<CommandHandler>>,
}

impl WidgetLayout for State {
    fn preferred_size(&self) -> Result<Size> {
        self.view.measure()
    }
    fn set_rect(&self, origin: Point, size: Size) -> Result<()> {
        self.view.allocate(origin, size)
    }
    fn set_visible(&self, visible: bool) -> Result<()> {
        self.view.show(visible);
        Ok(())
    }
    fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.view.enable(enabled);
        Ok(())
    }
    fn wait_changed(&self) -> LocalBoxFuture<'_, ()> {
        async {
            self.pending.set(self.view.wait_command().await);
        }
        .boxed_local()
    }
    fn publish_change(&self) -> Result<()> {
        if let Some(id) = self
            .pending
            .take()
            .and_then(|index| self.commands.get(index))
        {
            let handler = self.handler.borrow().clone();
            if let Some(handler) = handler {
                handler(*id)?;
            }
        }
        Ok(())
    }
}

/// A row of native command groups that can be reordered independently of their actions.
#[derive(Clone)]
pub struct Rebar {
    state: Rc<State>,
    node: Node,
}

impl Rebar {
    pub fn new(parent: impl AsContainer, name: &str, bands: Vec<Band>) -> Result<Self> {
        let valid = |name: &str| !name.trim().is_empty() && !name.chars().any(char::is_control);
        let mut band_ids = HashSet::new();
        let mut command_ids = HashSet::new();
        if bands.is_empty()
            || !valid(name)
            || bands.iter().any(|band| {
                !band_ids.insert(band.id)
                    || !valid(&band.name)
                    || band.commands.is_empty()
                    || band
                        .commands
                        .iter()
                        .any(|command| !valid(&command.label) || !command_ids.insert(command.id))
            })
            || command_ids.len() > u16::MAX as usize
        {
            return Err("Rebar needs named bands with unique band and command IDs".into());
        }
        let commands = bands
            .iter()
            .flat_map(|band| band.commands.iter().map(|command| command.id))
            .collect();
        let state = Rc::new(State {
            view: backend::Control::new(parent, name, &bands)?,
            commands,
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

    pub fn order(&self) -> Result<Vec<u32>> {
        self.state.view.order()
    }

    /// Move a band to its new zero-based position while retaining its command objects.
    pub fn move_band(&self, id: u32, position: usize) -> Result<()> {
        let current = self.order()?;
        let index = current
            .iter()
            .position(|band| *band == id)
            .ok_or("Unknown rebar band")?;
        if position >= current.len() {
            return Err("Rebar band position is out of range".into());
        }
        if index != position {
            self.state.view.move_band(index, position)?;
        }
        Ok(())
    }

    pub fn on_command(&self, handler: impl Fn(u64) -> Result<()> + 'static) {
        *self.state.handler.borrow_mut() = Some(Rc::new(handler));
    }
}
