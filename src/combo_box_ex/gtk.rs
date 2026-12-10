use super::{Choice, ImageList};
use crate::Result;
use async_channel::Receiver;
use gtk4::{Orientation, accessible::Property, gio, glib, prelude::*};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

pub(super) struct Control {
    parent: gtk4::Fixed,
    widget: gtk4::DropDown,
    preferred: Size,
    changes: Receiver<()>,
}

impl Control {
    pub(super) fn new(
        parent: impl AsContainer,
        name: &str,
        choices: &[Choice],
        images: ImageList,
    ) -> Result<Self> {
        let parent = parent.as_container().to_gtk().clone();
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        // GTK4 versions that require a selected model position can still
        // represent an empty optional choice through this native first row.
        let rows: Vec<_> = std::iter::once(None)
            .chain(choices.iter().cloned().map(Some))
            .map(glib::BoxedAnyObject::new)
            .collect();
        model.splice(0, 0, &rows);
        let widget = gtk4::DropDown::new(Some(model), None::<gtk4::Expression>);
        // GTK exposes the selected caption as its accessible name.
        widget.update_property(&[Property::Label(name), Property::Description(name)]);
        widget.set_factory(Some(&factory(images.clone())));
        widget.set_list_factory(Some(&factory(images.clone())));
        parent.put(&widget, 0., 0.);
        let title_width = choices
            .iter()
            .map(|choice| {
                let label = gtk4::Label::new(Some(&choice.label));
                let (_, width, _, _) = label.measure(Orientation::Horizontal, -1);
                width
            })
            .max()
            .unwrap_or_default();
        let (icon_width, _) = images.dimensions();
        let (_, native_width, _, _) = widget.measure(Orientation::Horizontal, -1);
        let width = native_width.max(title_width + icon_width as i32 + 48);
        let (_, height, _, _) = widget.measure(Orientation::Vertical, width);
        let (signal, changes) = async_channel::bounded(1);
        widget.connect_selected_item_notify(move |_| {
            let _ = signal.try_send(());
        });
        Ok(Self {
            parent,
            widget,
            changes,
            preferred: Size::new(f64::from(width), f64::from(height)),
        })
    }

    pub(super) fn selected(&self) -> Option<usize> {
        let selected = self.widget.selected();
        if selected == gtk4::INVALID_LIST_POSITION {
            return None;
        }
        (selected as usize).checked_sub(1)
    }

    pub(super) fn select(&self, index: Option<usize>) -> Result<()> {
        self.widget
            .set_selected(index.map_or(0, |index| index as u32 + 1));
        Ok(())
    }

    pub(super) fn measure(&self) -> Result<Size> {
        Ok(self.preferred)
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        self.parent.move_(&self.widget, origin.x, origin.y);
        let w = size.width.ceil().max(1.) as i32;
        let h = size.height.ceil().max(1.) as i32;
        if self.widget.width_request() != w || self.widget.height_request() != h {
            self.widget.set_size_request(w, h);
        }
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        self.widget.set_visible(visible);
    }

    pub(super) fn enable(&self, enabled: bool) {
        self.widget.set_sensitive(enabled);
    }

    pub(super) async fn wait_selection(&self) {
        let _ = self.changes.recv().await;
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.widget.parent().as_ref() == Some(self.parent.upcast_ref()) {
            self.parent.remove(&self.widget);
        }
    }
}

fn factory(images: ImageList) -> gtk4::SignalListItemFactory {
    let factory = gtk4::SignalListItemFactory::new();
    let (width, height) = images.dimensions();
    factory.connect_setup(move |_, row| {
        let Some(row) = row.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let content = gtk4::Box::new(Orientation::Horizontal, 6);
        let icon = gtk4::Image::new();
        icon.set_size_request(width as i32, height as i32);
        let label = gtk4::Label::new(None);
        label.set_xalign(0.);
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        content.append(&icon);
        content.append(&label);
        row.set_child(Some(&content));
    });
    factory.connect_bind(move |_, row| {
        let Some(row) = row.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let Some(content) = row.child() else { return };
        let Some(value) = row.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let choice = value.borrow::<Option<Choice>>();
        if let Some(image) = content.first_child().and_downcast::<gtk4::Image>() {
            image.set_paintable(
                choice
                    .as_ref()
                    .and_then(|choice| choice.image)
                    .and_then(|index| images.as_gtk(index)),
            );
        }
        if let Some(label) = content.last_child().and_downcast::<gtk4::Label>() {
            label.set_text(
                choice
                    .as_ref()
                    .map_or("No selection", |choice| &choice.label),
            );
        }
    });
    factory.connect_unbind(|_, row| {
        if let Some(icon) = row
            .downcast_ref::<gtk4::ListItem>()
            .and_then(|row| row.child())
            .and_then(|content| content.first_child())
            .and_downcast::<gtk4::Image>()
        {
            icon.clear();
        }
    });
    factory
}
