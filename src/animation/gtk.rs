use super::{Clip, Playback};
use crate::Result;
use gtk4::{accessible::Property, prelude::*};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

pub(super) struct Control {
    parent: gtk4::Fixed,
    view: gtk4::Picture,
    playback: Playback,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, clip: Clip) -> Result<Self> {
        let parent = parent.as_container().to_gtk().clone();
        let playback = Playback::new(clip)?;
        let view = gtk4::Picture::new();
        view.set_content_fit(gtk4::ContentFit::Contain);
        view.set_can_shrink(false);
        view.set_paintable(playback.frames.as_gtk(0));
        view.update_property(&[Property::Label(name)]);
        parent.put(&view, 0., 0.);
        Ok(Self {
            parent,
            view,
            playback,
        })
    }

    pub(super) fn play(&self) -> Result<()> {
        let widget = self.view.downgrade();
        self.playback.play(move |images, frame| {
            if let Some(widget) = widget.upgrade() {
                widget.set_paintable(images.as_gtk(frame));
            }
        });
        Ok(())
    }

    pub(super) fn stop(&self) {
        self.playback.timer.stop();
    }

    pub(super) fn is_playing(&self) -> bool {
        self.playback.timer.running()
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        self.parent.move_(&self.view, origin.x, origin.y);
        let w = size.width.ceil().max(1.) as i32;
        let h = size.height.ceil().max(1.) as i32;
        if self.view.width_request() != w || self.view.height_request() != h {
            self.view.set_size_request(w, h);
        }
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        self.view.set_visible(visible);
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
        if self.view.parent().as_ref() == Some(self.parent.upcast_ref()) {
            self.parent.remove(&self.view);
        }
    }
}
