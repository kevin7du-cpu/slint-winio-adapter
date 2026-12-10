use super::{Span, Style};
use crate::Result;
use async_channel::Receiver;
use gtk4::{Orientation, accessible::Property, pango, prelude::*};
use std::{cell::Cell, rc::Rc};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

pub(super) struct Control {
    parent: gtk4::Fixed,
    root: gtk4::ScrolledWindow,
    buffer: gtk4::TextBuffer,
    tags: [gtk4::TextTag; 3],
    preferred: Size,
    changes: Receiver<()>,
}

impl Control {
    pub(super) fn new(
        parent: impl AsContainer,
        name: &str,
        programmatic: Rc<Cell<bool>>,
    ) -> Result<Self> {
        let parent = parent.as_container().to_gtk().clone();
        let editor = gtk4::TextView::new();
        editor.set_wrap_mode(gtk4::WrapMode::WordChar);
        editor.set_left_margin(6);
        editor.set_right_margin(6);
        editor.set_top_margin(5);
        editor.set_bottom_margin(5);
        editor.update_property(&[Property::Label(name)]);
        let buffer = editor.buffer();
        buffer.set_enable_undo(true);
        let tags = [
            gtk4::TextTag::builder()
                .name("paperdesk-bold")
                .weight(700)
                .build(),
            gtk4::TextTag::builder()
                .name("paperdesk-italic")
                .style(pango::Style::Italic)
                .build(),
            gtk4::TextTag::builder()
                .name("paperdesk-underline")
                .underline(pango::Underline::Single)
                .build(),
        ];
        for tag in &tags {
            buffer.tag_table().add(tag);
        }
        let root = gtk4::ScrolledWindow::new();
        root.set_has_frame(true);
        root.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        root.set_child(Some(&editor));
        parent.put(&root, 0., 0.);
        let sample = gtk4::Label::new(Some("MMMMMMMMMMMMMMMMMM"));
        let (_, width, _, _) = sample.measure(Orientation::Horizontal, -1);
        let (_, line, _, _) = sample.measure(Orientation::Vertical, -1);
        let (notify, changes) = async_channel::bounded(1);
        buffer.connect_changed(move |_| {
            if !programmatic.get() {
                let _ = notify.try_send(());
            }
        });
        Ok(Self {
            parent,
            root,
            buffer,
            tags,
            changes,
            preferred: Size::new(f64::from(width + 18), f64::from(5 * line + 14)),
        })
    }

    pub(super) fn text(&self) -> Result<String> {
        Ok(self
            .buffer
            .text(&self.buffer.start_iter(), &self.buffer.end_iter(), true)
            .to_string())
    }

    pub(super) fn set_text(&self, text: &str) -> Result<()> {
        self.buffer.begin_irreversible_action();
        self.buffer.set_text(text);
        self.buffer.end_irreversible_action();
        Ok(())
    }

    pub(super) fn format(&self, span: Span, style: Style) -> Result<()> {
        let first = self.buffer.iter_at_offset(span.chars.start as i32);
        let last = self.buffer.iter_at_offset(span.chars.end as i32);
        for (tag, enabled) in self
            .tags
            .iter()
            .zip([style.bold, style.italic, style.underline])
        {
            if enabled {
                self.buffer.apply_tag(tag, &first, &last);
            } else {
                self.buffer.remove_tag(tag, &first, &last);
            }
        }
        Ok(())
    }

    pub(super) fn style(&self, span: Span) -> Result<Style> {
        let iter = self.buffer.iter_at_offset(span.chars.start as i32);
        Ok(Style {
            bold: iter.has_tag(&self.tags[0]),
            italic: iter.has_tag(&self.tags[1]),
            underline: iter.has_tag(&self.tags[2]),
        })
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

    pub(super) async fn wait_edit(&self) {
        let _ = self.changes.recv().await;
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.root.parent().as_ref() == Some(self.parent.upcast_ref()) {
            self.parent.remove(&self.root);
        }
    }
}
