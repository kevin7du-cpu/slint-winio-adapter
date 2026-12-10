use super::ScrollRange;
use crate::Result;
use async_channel::{Receiver, Sender};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSAccessibility, NSControlSize, NSScroller, NSScrollerPart, NSScrollerStyle, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use std::cell::Cell;
use winio::{
    handle::AsContainer,
    primitive::{Orient, Point, Size},
};

#[derive(Clone, Copy)]
struct Viewport {
    range: ScrollRange,
    position: u32,
}

struct Events {
    viewport: Cell<Viewport>,
    notify: Sender<()>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaperDeskCompactScrollerTarget"]
    #[ivars = Events]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(scrollAction:))]
        fn scroll_action(&self, bar: &NSScroller) {
            let old = self.ivars().viewport.get();
            let next = old.range.clamp(position_for_part(bar, old));
            if old.position != next {
                self.ivars().viewport.set(Viewport { position: next, ..old });
                let _ = self.ivars().notify.try_send(());
            }
            apply_position(bar, old.range, next);
        }
    }
);

#[allow(deprecated)]
fn position_for_part(bar: &NSScroller, viewport: Viewport) -> u32 {
    let range = viewport.range;
    match bar.hitPart() {
        NSScrollerPart::DecrementLine => viewport.position.saturating_sub(1),
        NSScrollerPart::IncrementLine => viewport.position.saturating_add(1),
        NSScrollerPart::DecrementPage => viewport.position.saturating_sub(range.page()),
        NSScrollerPart::IncrementPage => viewport.position.saturating_add(range.page()),
        NSScrollerPart::Knob | NSScrollerPart::KnobSlot | NSScrollerPart::NoPart => {
            let units = f64::from(range.last_position() - range.start());
            range.start() + (bar.doubleValue().clamp(0., 1.) * units).round() as u32
        }
        _ => viewport.position,
    }
}

fn apply_position(bar: &NSScroller, range: ScrollRange, position: u32) {
    let scrollable = range.last_position() - range.start();
    let fraction = if scrollable == 0 {
        0.
    } else {
        f64::from(position - range.start()) / f64::from(scrollable)
    };
    bar.setDoubleValue(fraction);
}

pub(super) struct Control {
    parent: Retained<NSView>,
    bar: Retained<NSScroller>,
    target: Retained<Target>,
    preferred: Size,
    changes: Receiver<()>,
    enabled: Cell<bool>,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, orientation: Orient) -> Result<Self> {
        let main = MainThreadMarker::new().ok_or("AppKit scrollbars require the main thread")?;
        let parent = parent.as_container().as_app_kit().clone();
        let thickness = NSScroller::scrollerWidthForControlSize_scrollerStyle(
            NSControlSize::Regular,
            NSScrollerStyle::Legacy,
            main,
        );
        let size = match orientation {
            Orient::Horizontal => Size::new(6. * thickness, thickness),
            Orient::Vertical => Size::new(thickness, 6. * thickness),
        };
        let bar = NSScroller::initWithFrame(
            main.alloc(),
            NSRect::new(NSPoint::new(0., 0.), NSSize::new(size.width, size.height)),
        );
        bar.setScrollerStyle(NSScrollerStyle::Legacy);
        bar.setAccessibilityLabel(Some(&NSString::from_str(name)));
        let (notify, changes) = async_channel::bounded(1);
        let viewport = Viewport {
            range: ScrollRange::new(0, 1, 1)?,
            position: 0,
        };
        let alloc = main.alloc::<Target>().set_ivars(Events {
            viewport: Cell::new(viewport),
            notify,
        });
        // SAFETY: The callback is retained for the full time the native scroller is connected.
        let target: Retained<Target> = unsafe { msg_send![super(alloc), init] };
        unsafe {
            bar.setTarget(Some(target.as_ref()));
            bar.setAction(Some(sel!(scrollAction:)));
        }
        crate::platform::add_top_anchored_view(&parent, &bar);
        Ok(Self {
            parent,
            bar,
            target,
            preferred: size,
            changes,
            enabled: Cell::new(true),
        })
    }

    pub(super) fn configure(&self, range: ScrollRange, position: u32) -> Result<()> {
        self.target
            .ivars()
            .viewport
            .set(Viewport { range, position });
        self.bar
            .setKnobProportion(f64::from(range.page()) / f64::from(range.end() - range.start()));
        self.bar
            .setEnabled(self.enabled.get() && range.last_position() > range.start());
        apply_position(&self.bar, range, position);
        Ok(())
    }

    pub(super) fn position(&self) -> Result<u32> {
        Ok(self.target.ivars().viewport.get().position)
    }

    pub(super) fn measure(&self) -> Result<Size> {
        Ok(self.preferred)
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        let bounds = self.parent.bounds();
        let y = if self.parent.isFlipped() {
            origin.y
        } else {
            bounds.size.height - origin.y - size.height
        };
        self.bar.setFrame(NSRect::new(
            NSPoint::new(bounds.origin.x + origin.x, bounds.origin.y + y),
            NSSize::new(size.width, size.height),
        ));
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) -> Result<()> {
        self.bar.setHidden(!visible);
        Ok(())
    }

    pub(super) fn enable(&self, enabled: bool) -> Result<()> {
        self.enabled.set(enabled);
        let range = self.target.ivars().viewport.get().range;
        self.bar
            .setEnabled(enabled && range.last_position() > range.start());
        Ok(())
    }

    pub(super) async fn wait_scroll(&self) {
        let _ = self.changes.recv().await;
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: Disconnect the native action before releasing its retained target.
        unsafe {
            self.bar.setAction(None);
            self.bar.setTarget(None);
        }
        self.bar.removeFromSuperview();
    }
}
