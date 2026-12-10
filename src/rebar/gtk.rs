use super::Band;
use crate::Result;
use async_channel::Receiver;
use gtk4::{Orientation, accessible::Property, prelude::*};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

pub(super) struct Control {
    parent: gtk4::Fixed,
    root: gtk4::Box,
    bands: Vec<(u32, gtk4::Box)>,
    preferred: Size,
    changes: Receiver<usize>,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, bands: &[Band]) -> Result<Self> {
        let parent = parent.as_container().to_gtk().clone();
        let root = gtk4::Box::new(Orientation::Horizontal, 9);
        root.update_property(&[Property::Label(name)]);
        let (notify, changes) = async_channel::unbounded();
        let mut index = 0;
        let bands = bands
            .iter()
            .map(|band| {
                let group = gtk4::Box::new(Orientation::Horizontal, 2);
                group.update_property(&[Property::Label(&band.name)]);
                group.append(&gtk4::Label::new(Some(&band.name)));
                for command in &band.commands {
                    let button = gtk4::Button::with_label(&command.label);
                    let id = index;
                    let sender = notify.clone();
                    button.connect_clicked(move |_| {
                        let _ = sender.try_send(id);
                    });
                    index += 1;
                    group.append(&button);
                }
                root.append(&group);
                (band.id, group)
            })
            .collect();
        parent.put(&root, 0., 0.);
        let (_, width, _, _) = root.measure(Orientation::Horizontal, -1);
        let (_, height, _, _) = root.measure(Orientation::Vertical, width);
        Ok(Self {
            parent,
            root,
            bands,
            preferred: Size::new(f64::from(width), f64::from(height)),
            changes,
        })
    }

    fn children(&self) -> Vec<gtk4::Widget> {
        let mut children = Vec::with_capacity(self.bands.len());
        let mut next = self.root.first_child();
        while let Some(current) = next {
            next = current.next_sibling();
            children.push(current);
        }
        children
    }

    pub(super) fn order(&self) -> Result<Vec<u32>> {
        self.children()
            .iter()
            .map(|child| {
                self.bands
                    .iter()
                    .find(|(_, band)| child == band.upcast_ref::<gtk4::Widget>())
                    .map(|(id, _)| *id)
                    .ok_or_else(|| "Unknown native GTK4 rebar band".into())
            })
            .collect()
    }

    pub(super) fn move_band(&self, from: usize, to: usize) -> Result<()> {
        let mut children = self.children();
        let moving = children.remove(from);
        let previous = to.checked_sub(1).map(|index| &children[index]);
        self.root.reorder_child_after(&moving, previous);
        Ok(())
    }

    pub(super) fn measure(&self) -> Result<Size> {
        Ok(self.preferred)
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        self.parent.move_(&self.root, origin.x, origin.y);
        let w = size.width.ceil().max(1.) as i32;
        let h = size.height.ceil().max(1.) as i32;
        if self.root.width_request() != w || self.root.height_request() != h {
            self.root.set_size_request(w, h);
        }
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        self.root.set_visible(visible);
    }

    pub(super) fn enable(&self, enabled: bool) {
        self.root.set_sensitive(enabled);
    }

    pub(super) async fn wait_command(&self) -> Option<usize> {
        self.changes.recv().await.ok()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.root.parent().as_ref() == Some(self.parent.upcast_ref()) {
            self.parent.remove(&self.root);
        }
    }
}
