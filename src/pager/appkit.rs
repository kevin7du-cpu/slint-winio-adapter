use super::Item;
use crate::Result;
use async_channel::{Receiver, Sender};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityGroupRole, NSButton, NSClipView, NSControl, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use std::{cell::Cell, rc::Rc};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

struct Viewport {
    clip: Retained<NSClipView>,
    back: Retained<NSButton>,
    next: Retained<NSButton>,
    step: f64,
    content_width: f64,
    enabled: Cell<bool>,
}

impl Viewport {
    fn offset(&self) -> f64 {
        self.clip.bounds().origin.x
    }

    fn move_to(&self, offset: f64) {
        let maximum = (self.content_width - self.clip.bounds().size.width).max(0.);
        let offset = offset.clamp(0., maximum);
        self.clip.scrollToPoint(NSPoint::new(offset, 0.));
        let enabled = self.enabled.get();
        self.back.setEnabled(enabled && offset > 0.5);
        self.next.setEnabled(enabled && offset + 0.5 < maximum);
    }
}

struct Events {
    viewport: Rc<Viewport>,
    notify: Sender<usize>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaperDeskAppKitPagerTarget"]
    #[ivars = Events]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(pagerAction:))]
        fn pager_action(&self, control: &NSControl) {
            let events = self.ivars();
            let viewport = &events.viewport;
            match control.tag() {
                -1 => viewport.move_to(viewport.offset() - viewport.step),
                -2 => viewport.move_to(viewport.offset() + viewport.step),
                index => { let _ = events.notify.try_send(index as usize); }
            }
        }
    }
);

pub(super) struct Control {
    parent: Retained<NSView>,
    root: Retained<NSView>,
    viewport: Rc<Viewport>,
    buttons: Vec<Retained<NSButton>>,
    _target: Retained<Target>,
    preferred: Size,
    edge_width: f64,
    activated: Receiver<usize>,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, items: &[Item]) -> Result<Self> {
        let main = MainThreadMarker::new().ok_or("AppKit Pager requires the main thread")?;
        let parent = parent.as_container().as_app_kit().clone();
        let root = NSView::new(main);
        root.setAccessibilityElement(true);
        // SAFETY: AppKit defines the accessibility group role for this process.
        root.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        root.setAccessibilityLabel(Some(&NSString::from_str(name)));
        let back = button("‹", main);
        let next = button("›", main);
        back.setTag(-1);
        next.setTag(-2);
        back.setAccessibilityLabel(Some(&NSString::from_str("Scroll toward start")));
        next.setAccessibilityLabel(Some(&NSString::from_str("Scroll toward end")));
        let clip = NSClipView::new(main);
        clip.setDrawsBackground(false);
        let document = NSView::new(main);
        let sizes = [back.intrinsicContentSize(), next.intrinsicContentSize()];
        let edge_width = sizes[0].width.max(sizes[1].width);
        let mut height = sizes[0].height.max(sizes[1].height);
        let mut buttons = Vec::with_capacity(items.len());
        let mut widths = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let button = button(&item.label, main);
            button.setTag(index as isize);
            let measured = button.intrinsicContentSize();
            height = height.max(measured.height);
            widths.push(measured.width);
            buttons.push(button);
        }
        let mut width = 0.;
        for (button, size) in buttons.iter().zip(&widths) {
            button.setFrame(frame(width, 0., *size, height));
            document.addSubview(button);
            width += size;
        }
        document.setFrame(frame(0., 0., width, height));
        clip.setDocumentView(Some(&document));
        root.addSubview(&back);
        root.addSubview(&clip);
        root.addSubview(&next);
        let step = widths[0];
        let viewport = Rc::new(Viewport {
            clip,
            back,
            next,
            step,
            content_width: width,
            enabled: Cell::new(true),
        });
        let (notify, activated) = async_channel::unbounded();
        let object = main.alloc::<Target>().set_ivars(Events {
            viewport: viewport.clone(),
            notify,
        });
        // SAFETY: The wrapper owns the weak native action target until all buttons are disconnected.
        let target: Retained<Target> = unsafe { msg_send![super(object), init] };
        for button in buttons.iter().chain([&viewport.back, &viewport.next]) {
            unsafe {
                button.setTarget(Some(target.as_ref()));
                button.setAction(Some(sel!(pagerAction:)));
            }
        }
        parent.addSubview(&root);
        Ok(Self {
            parent,
            root,
            viewport,
            buttons,
            _target: target,
            preferred: Size::new(step + 2. * edge_width, height),
            edge_width,
            activated,
        })
    }

    pub(super) fn measure(&self) -> Result<Size> {
        Ok(self.preferred)
    }

    pub(super) fn offset(&self) -> f64 {
        self.viewport.offset()
    }

    pub(super) fn set_offset(&self, offset: f64) {
        self.viewport.move_to(offset);
    }

    pub(super) fn allocate(&self, origin: Point, size: Size) -> Result<()> {
        let bounds = self.parent.bounds();
        let y = if self.parent.isFlipped() {
            origin.y
        } else {
            bounds.size.height - origin.y - size.height
        };
        let offset = self.viewport.offset();
        self.root.setFrame(frame(
            bounds.origin.x + origin.x,
            bounds.origin.y + y,
            size.width,
            size.height,
        ));
        self.viewport
            .back
            .setFrame(frame(0., 0., self.edge_width, size.height));
        self.viewport.clip.setFrame(frame(
            self.edge_width,
            0.,
            (size.width - 2. * self.edge_width).max(0.),
            size.height,
        ));
        self.viewport.next.setFrame(frame(
            size.width - self.edge_width,
            0.,
            self.edge_width,
            size.height,
        ));
        self.viewport.move_to(offset);
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        self.root.setHidden(!visible);
    }

    pub(super) fn enable(&self, enabled: bool) {
        self.viewport.enabled.set(enabled);
        for button in &self.buttons {
            button.setEnabled(enabled);
        }
        self.viewport.move_to(self.viewport.offset());
    }

    pub(super) async fn wait_activation(&self) -> Option<usize> {
        self.activated.recv().await.ok()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        for control in self
            .buttons
            .iter()
            .chain([&self.viewport.back, &self.viewport.next])
        {
            // SAFETY: The retained target remains live until every action is disconnected.
            unsafe {
                control.setAction(None);
                control.setTarget(None);
            }
        }
        self.root.removeFromSuperview();
    }
}

fn button(title: &str, main: MainThreadMarker) -> Retained<NSButton> {
    // SAFETY: The initial native button has no target or selector.
    unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, main) }
}

fn frame(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
