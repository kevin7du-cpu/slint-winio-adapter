use super::Item;
use crate::Result;
use async_channel::Receiver;
use gtk4::{Orientation, PolicyType, accessible::Property, prelude::*};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

pub(super) struct Control {
    parent: gtk4::Fixed,
    root: gtk4::Box,
    adjustment: gtk4::Adjustment,
    preferred: Size,
    activated: Receiver<usize>,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, items: &[Item]) -> Result<Self> {
        let parent = parent.as_container().to_gtk().clone();
        let root = gtk4::Box::new(Orientation::Horizontal, 0);
        root.update_property(&[Property::Label(name)]);
        let back = gtk4::Button::from_icon_name("pan-start-symbolic");
        let next = gtk4::Button::from_icon_name("pan-end-symbolic");
        back.update_property(&[Property::Label("Scroll toward start")]);
        next.update_property(&[Property::Label("Scroll toward end")]);
        let strip = gtk4::Box::new(Orientation::Horizontal, 4);
        let viewport = gtk4::ScrolledWindow::new();
        viewport.set_policy(PolicyType::External, PolicyType::Never);
        viewport.set_propagate_natural_width(false);
        viewport.set_min_content_width(1);
        viewport.set_hexpand(true);
        viewport.set_child(Some(&strip));
        let adjustment = viewport.hadjustment();
        let (notify, activated) = async_channel::unbounded();
        let mut step = 0.;
        for (index, item) in items.iter().enumerate() {
            let button = gtk4::Button::with_label(&item.label);
            let (_, width, _, _) = button.measure(Orientation::Horizontal, -1);
            if index == 0 {
                step = f64::from(width + 4);
            }
            let notify = notify.clone();
            button.connect_clicked(move |_| {
                let _ = notify.try_send(index);
            });
            strip.append(&button);
        }
        let previous = adjustment.clone();
        back.connect_clicked(move |_| previous.set_value(previous.value() - step));
        let following = adjustment.clone();
        next.connect_clicked(move |_| following.set_value(following.value() + step));
        for signal in [false, true] {
            let back = back.downgrade();
            let next = next.downgrade();
            let update = move |adjustment: &gtk4::Adjustment| {
                if let (Some(back), Some(next)) = (back.upgrade(), next.upgrade()) {
                    let offset = adjustment.value();
                    let last = adjustment.upper() - adjustment.page_size();
                    back.set_sensitive(offset > 0.5);
                    next.set_sensitive(offset + 0.5 < last);
                }
            };
            if signal {
                adjustment.connect_value_changed(update);
            } else {
                adjustment.connect_changed(update);
            }
        }
        back.set_sensitive(false);
        root.append(&back);
        root.append(&viewport);
        root.append(&next);
        parent.put(&root, 0., 0.);
        let (_, left_width, _, _) = back.measure(Orientation::Horizontal, -1);
        let (_, right_width, _, _) = next.measure(Orientation::Horizontal, -1);
        let width = step + f64::from(left_width + right_width);
        let (_, height, _, _) = root.measure(Orientation::Vertical, width.ceil() as i32);
        Ok(Self {
            parent,
            root,
            adjustment,
            preferred: Size::new(width, f64::from(height)),
            activated,
        })
    }

    pub(super) fn measure(&self) -> Result<Size> {
        Ok(self.preferred)
    }

    pub(super) fn offset(&self) -> f64 {
        self.adjustment.value()
    }

    pub(super) fn set_offset(&self, offset: f64) {
        self.adjustment.set_value(offset);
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

    pub(super) async fn wait_activation(&self) -> Option<usize> {
        self.activated.recv().await.ok()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.root.parent().as_ref() == Some(self.parent.upcast_ref()) {
            self.parent.remove(&self.root);
        }
    }
}
