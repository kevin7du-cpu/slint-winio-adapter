use super::ScrollRange;
use crate::Result;
use async_channel::Receiver;
use gtk4::{Orientation, accessible::Property, prelude::*};
use winio::{
    handle::AsContainer,
    primitive::{Orient, Point, Size},
};

pub(super) struct Control {
    parent: gtk4::Fixed,
    bar: gtk4::Scrollbar,
    adjustment: gtk4::Adjustment,
    preferred: Size,
    changes: Receiver<()>,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, orientation: Orient) -> Result<Self> {
        let parent = parent.as_container().to_gtk().clone();
        let native = match orientation {
            Orient::Horizontal => Orientation::Horizontal,
            Orient::Vertical => Orientation::Vertical,
        };
        let adjustment = gtk4::Adjustment::new(0., 0., 1., 1., 1., 1.);
        let bar = gtk4::Scrollbar::new(native, Some(&adjustment));
        bar.update_property(&[Property::Label(name)]);
        parent.put(&bar, 0., 0.);
        let (_, width, _, _) = bar.measure(Orientation::Horizontal, -1);
        let (_, height, _, _) = bar.measure(Orientation::Vertical, -1);
        let (width, height) = match orientation {
            Orient::Horizontal => (width.max(6 * height), height),
            Orient::Vertical => (width, height.max(6 * width)),
        };
        let (notify, changes) = async_channel::bounded(1);
        adjustment.connect_value_changed(move |_| {
            let _ = notify.try_send(());
        });
        Ok(Self {
            parent,
            bar,
            adjustment,
            preferred: Size::new(f64::from(width), f64::from(height)),
            changes,
        })
    }

    pub(super) fn configure(&self, range: ScrollRange, position: u32) -> Result<()> {
        self.adjustment.configure(
            f64::from(position),
            f64::from(range.start()),
            f64::from(range.end()),
            1.,
            f64::from(range.page()),
            f64::from(range.page()),
        );
        Ok(())
    }

    pub(super) fn position(&self) -> Result<u32> {
        Ok(self.adjustment.value().round() as u32)
    }

    pub(super) fn measure(&self) -> Result<Size> {
        Ok(self.preferred)
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        self.parent.move_(&self.bar, origin.x, origin.y);
        let width = size.width.ceil().max(1.) as i32;
        let height = size.height.ceil().max(1.) as i32;
        if self.bar.width_request() != width || self.bar.height_request() != height {
            self.bar.set_size_request(width, height);
        }
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) -> Result<()> {
        self.bar.set_visible(visible);
        Ok(())
    }

    pub(super) fn enable(&self, enabled: bool) -> Result<()> {
        self.bar.set_sensitive(enabled);
        Ok(())
    }

    pub(super) async fn wait_scroll(&self) {
        let _ = self.changes.recv().await;
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.bar.parent().as_ref() == Some(self.parent.upcast_ref()) {
            self.parent.remove(&self.bar);
        }
    }
}
