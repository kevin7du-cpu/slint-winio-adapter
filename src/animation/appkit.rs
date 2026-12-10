use super::{Clip, Playback};
use crate::Result;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSAccessibility, NSImageScaling, NSImageView, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

pub(super) struct Control {
    parent: Retained<NSView>,
    view: Retained<NSImageView>,
    playback: Playback,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, clip: Clip) -> Result<Self> {
        let main = MainThreadMarker::new().ok_or("AppKit Animation requires the main thread")?;
        let parent = parent.as_container().as_app_kit().clone();
        let playback = Playback::new(clip)?;
        let view = NSImageView::new(main);
        view.setImageScaling(NSImageScaling::ScaleProportionallyDown);
        view.setImage(playback.frames.as_appkit(0));
        view.setAccessibilityLabel(Some(&NSString::from_str(name)));
        parent.addSubview(&view);
        Ok(Self {
            parent,
            view,
            playback,
        })
    }

    pub(super) fn play(&self) -> Result<()> {
        let view = self.view.clone();
        self.playback
            .play(move |images, frame| view.setImage(images.as_appkit(frame)));
        Ok(())
    }

    pub(super) fn stop(&self) {
        self.playback.timer.stop();
    }

    pub(super) fn is_playing(&self) -> bool {
        self.playback.timer.running()
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        let bounds = self.parent.bounds();
        let y = if self.parent.isFlipped() {
            origin.y
        } else {
            bounds.size.height - origin.y - size.height
        };
        self.view.setFrame(NSRect::new(
            NSPoint::new(bounds.origin.x + origin.x, bounds.origin.y + y),
            NSSize::new(size.width, size.height),
        ));
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        self.view.setHidden(!visible);
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
        self.view.removeFromSuperview();
    }
}
