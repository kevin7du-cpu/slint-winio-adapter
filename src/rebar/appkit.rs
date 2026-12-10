use super::Band;
use crate::Result;
use async_channel::{Receiver, Sender};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityGroupRole, NSButton, NSLayoutAttribute, NSStackView,
    NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaperDeskRebarTarget"]
    #[ivars = Sender<usize>]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(commandAction:))]
        fn command_action(&self, sender: &NSButton) {
            if let Ok(index) = usize::try_from(sender.tag()) {
                let _ = self.ivars().try_send(index);
            }
        }
    }
);

pub(super) struct Control {
    parent: Retained<NSView>,
    root: Retained<NSStackView>,
    bands: Vec<(u32, Retained<NSView>)>,
    buttons: Vec<Retained<NSButton>>,
    preferred: Size,
    _target: Retained<Target>,
    changes: Receiver<usize>,
}

impl Control {
    pub(super) fn new(parent: impl AsContainer, name: &str, bands: &[Band]) -> Result<Self> {
        let main = MainThreadMarker::new().ok_or("AppKit Rebar requires the main thread")?;
        let parent = parent.as_container().as_app_kit().clone();
        let root = group(main, name, 9.);
        let (notify, changes) = async_channel::unbounded();
        let allocated = main.alloc::<Target>().set_ivars(notify);
        // SAFETY: The weak AppKit targets stay live until all buttons are disconnected.
        let target: Retained<Target> = unsafe { msg_send![super(allocated), init] };
        let mut buttons = Vec::new();
        let bands = bands
            .iter()
            .map(|band| {
                let view = group(main, &band.name, 2.);
                view.addArrangedSubview(&NSTextField::labelWithString(
                    &NSString::from_str(&band.name),
                    main,
                ));
                for command in &band.commands {
                    let label = NSString::from_str(&command.label);
                    // SAFETY: The retained target implements the one-argument selector for NSButton.
                    let button = unsafe {
                        NSButton::buttonWithTitle_target_action(
                            &label,
                            Some(target.as_ref()),
                            Some(sel!(commandAction:)),
                            main,
                        )
                    };
                    button.setTag(buttons.len() as isize);
                    view.addArrangedSubview(&button);
                    buttons.push(button);
                }
                root.addArrangedSubview(&view);
                (band.id, Retained::into_super(view))
            })
            .collect();
        parent.addSubview(&root);
        let size = root.fittingSize();
        Ok(Self {
            parent,
            root,
            bands,
            buttons,
            _target: target,
            changes,
            preferred: Size::new(size.width, size.height),
        })
    }

    pub(super) fn order(&self) -> Result<Vec<u32>> {
        self.root
            .arrangedSubviews()
            .iter()
            .map(|view| {
                self.bands
                    .iter()
                    .find(|(_, band)| std::ptr::eq(&*view, &**band))
                    .map(|(id, _)| *id)
                    .ok_or_else(|| "Unknown native AppKit rebar band".into())
            })
            .collect()
    }

    pub(super) fn move_band(&self, from: usize, to: usize) -> Result<()> {
        let row = self.root.arrangedSubviews();
        let view = row.objectAtIndex(from);
        self.root.removeArrangedSubview(&view);
        view.removeFromSuperview();
        self.root
            .insertArrangedSubview_atIndex(&view, isize::try_from(to)?);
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
        self.root.setFrame(NSRect::new(
            NSPoint::new(bounds.origin.x + origin.x, bounds.origin.y + y),
            NSSize::new(size.width, size.height),
        ));
        Ok(())
    }

    pub(super) fn show(&self, visible: bool) {
        self.root.setHidden(!visible);
    }

    pub(super) fn enable(&self, enabled: bool) {
        for button in &self.buttons {
            button.setEnabled(enabled);
        }
    }

    pub(super) async fn wait_command(&self) -> Option<usize> {
        self.changes.recv().await.ok()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        for button in &self.buttons {
            // SAFETY: The weak targets are disconnected before the retained object is released.
            unsafe {
                button.setAction(None);
                button.setTarget(None);
            }
        }
        self.root.removeFromSuperview();
    }
}

fn group(main: MainThreadMarker, name: &str, spacing: f64) -> Retained<NSStackView> {
    let group = NSStackView::new(main);
    group.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    group.setAlignment(NSLayoutAttribute::CenterY);
    group.setSpacing(spacing);
    group.setAccessibilityElement(true);
    // SAFETY: This is a native process-global accessibility role constant.
    group.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
    group.setAccessibilityLabel(Some(&NSString::from_str(name)));
    group
}
