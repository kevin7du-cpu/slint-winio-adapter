use super::{Choice, ImageList};
use crate::Result;
use async_channel::{Receiver, Sender};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{NSAccessibility, NSPopUpButton, NSTextField, NSView};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaperDeskImageComboTarget"]
    #[ivars = Sender<()>]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(choiceChanged:))]
        fn choice_changed(&self, _popup: &NSPopUpButton) {
            let _ = self.ivars().try_send(());
        }
    }
);

pub(super) struct Control {
    parent: Retained<NSView>,
    widget: Retained<NSPopUpButton>,
    preferred: Size,
    _target: Retained<Target>,
    changes: Receiver<()>,
}

impl Control {
    pub(super) fn new(
        parent: impl AsContainer,
        name: &str,
        choices: &[Choice],
        images: ImageList,
    ) -> Result<Self> {
        let main = MainThreadMarker::new().ok_or("AppKit ComboBoxEx requires the main thread")?;
        let parent = parent.as_container().as_app_kit().clone();
        let widget = NSPopUpButton::initWithFrame_pullsDown(
            main.alloc(),
            NSRect::new(NSPoint::new(0., 0.), NSSize::new(1., 1.)),
            false,
        );
        widget.setAccessibilityLabel(Some(&NSString::from_str(name)));
        // Let AppKit wire every menu item to the popup cell. Assign the real
        // titles afterward so equal captions keep distinct native entries.
        for index in 0..choices.len() {
            widget.addItemWithTitle(&NSString::from_str(&index.to_string()));
        }
        let mut text_width: f64 = 0.;
        for (index, choice) in choices.iter().enumerate() {
            let item = widget
                .itemAtIndex(index as isize)
                .ok_or("Could not find AppKit choice")?;
            let label = NSString::from_str(&choice.label);
            item.setTitle(&label);
            item.setImage(choice.image.and_then(|index| images.as_appkit(index)));
            let sample = NSTextField::labelWithString(&label, main);
            text_width = text_width.max(sample.intrinsicContentSize().width);
        }
        let (icon_width, icon_height) = images.dimensions();
        let measured = widget.intrinsicContentSize();
        let size = Size::new(
            measured.width.max(text_width + f64::from(icon_width) + 40.),
            measured.height.max(f64::from(icon_height) + 8.),
        );
        let (notify, changes) = async_channel::bounded(1);
        let created = main.alloc::<Target>().set_ivars(notify);
        // SAFETY: The popup has a weak target, retained until Drop disconnects it.
        let target: Retained<Target> = unsafe { msg_send![super(created), init] };
        unsafe {
            widget.setTarget(Some(target.as_ref()));
            widget.setAction(Some(sel!(choiceChanged:)));
        }
        parent.addSubview(&widget);
        Ok(Self {
            parent,
            widget,
            preferred: size,
            _target: target,
            changes,
        })
    }

    pub(super) fn selected(&self) -> Option<usize> {
        usize::try_from(self.widget.indexOfSelectedItem()).ok()
    }

    pub(super) fn select(&self, index: Option<usize>) -> Result<()> {
        if let Some(index) = index {
            self.widget.selectItemAtIndex(index as isize);
        } else {
            self.widget.selectItem(None);
        }
        if self.selected() != index {
            return Err("AppKit could not update the native choice".into());
        }
        Ok(())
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
        self.widget.setFrame(NSRect::new(
            NSPoint::new(bounds.origin.x + origin.x, bounds.origin.y + y),
            NSSize::new(size.width, size.height),
        ));
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        self.widget.setHidden(!visible);
    }

    pub(super) fn enable(&self, enabled: bool) {
        self.widget.setEnabled(enabled);
    }

    pub(super) async fn wait_selection(&self) {
        let _ = self.changes.recv().await;
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: The weak target is still held by this wrapper.
        unsafe {
            self.widget.setAction(None);
            self.widget.setTarget(None);
        }
        self.widget.removeFromSuperview();
    }
}
