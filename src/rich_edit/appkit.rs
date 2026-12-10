use super::{Span, Style};
use crate::Result;
use async_channel::{Receiver, Sender};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSAccessibility, NSColor, NSFont, NSFontAttributeName, NSFontManager, NSFontTraitMask,
    NSForegroundColorAttributeName, NSScrollView,
    NSTextDelegate, NSTextField, NSTextStorage, NSTextView, NSTextViewDelegate,
    NSUnderlineStyleAttributeName, NSView,
};
use objc2_foundation::{
    NSAttributedString, NSNotification, NSNumber, NSObject, NSObjectProtocol, NSPoint, NSRange,
    NSRect, NSSize, NSString,
};
use std::{cell::Cell, ptr::null_mut, rc::Rc};
use winio::{
    handle::AsContainer,
    primitive::{Point, Size},
};

struct Events {
    programmatic: Rc<Cell<bool>>,
    notify: Sender<()>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PaperDeskRichTextDelegate"]
    #[ivars = Events]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}
    unsafe impl NSTextViewDelegate for Delegate {}

    #[allow(non_snake_case)]
    unsafe impl NSTextDelegate for Delegate {
        #[unsafe(method(textDidChange:))]
        fn textDidChange(&self, _note: &NSNotification) {
            let events = self.ivars();
            if !events.programmatic.get() {
                let _ = events.notify.try_send(());
            }
        }
    }
);

pub(super) struct Control {
    parent: Retained<NSView>,
    root: Retained<NSScrollView>,
    editor: Retained<NSTextView>,
    manager: Retained<NSFontManager>,
    font: Retained<NSFont>,
    preferred: Size,
    _delegate: Retained<Delegate>,
    changes: Receiver<()>,
}

impl Control {
    pub(super) fn new(
        parent: impl AsContainer,
        name: &str,
        programmatic: Rc<Cell<bool>>,
    ) -> Result<Self> {
        let main = MainThreadMarker::new().ok_or("AppKit Rich Edit requires the main thread")?;
        let parent = parent.as_container().as_app_kit().clone();
        let root = NSTextView::scrollableTextView(main);
        let editor = root
            .documentView()
            .and_then(|view| view.downcast::<NSTextView>().ok())
            .ok_or("AppKit did not create its native rich text editor")?;
        editor.setRichText(true);
        editor.setAllowsUndo(true);
        editor.setTextContainerInset(NSSize::new(5., 5.));
        editor.setAccessibilityLabel(Some(&NSString::from_str(name)));
        let (notify, changes) = async_channel::bounded(1);
        let object = main.alloc::<Delegate>().set_ivars(Events {
            programmatic,
            notify,
        });
        // SAFETY: Retain the native text delegate until the editor has been disconnected.
        let delegate: Retained<Delegate> = unsafe { msg_send![super(object), init] };
        editor.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        let manager = NSFontManager::sharedFontManager(main);
        let font = NSFont::systemFontOfSize(NSFont::systemFontSize());
        editor.setFont(Some(&font));
        editor.setTextColor(Some(&NSColor::textColor()));
        crate::platform::add_top_anchored_view(&parent, &root);
        let sample = NSTextField::labelWithString(&NSString::from_str("MMMMMMMMMMMMMMMMMM"), main)
            .intrinsicContentSize();
        let preferred = Size::new(sample.width + 22., 5. * sample.height + 14.);
        Ok(Self {
            parent,
            root,
            editor,
            manager,
            font,
            preferred,
            _delegate: delegate,
            changes,
        })
    }

    fn storage(&self) -> Result<Retained<NSTextStorage>> {
        // SAFETY: The text view and its native storage have the same
        // retained scrolling container and are used only on the main thread.
        unsafe { self.editor.textStorage() }
            .ok_or_else(|| "AppKit native text storage is missing".into())
    }

    pub(super) fn text(&self) -> Result<String> {
        Ok(self.editor.string().to_string())
    }

    pub(super) fn set_text(&self, text: &str) -> Result<()> {
        let attributed = NSAttributedString::initWithString(
            self.editor.mtm().alloc(),
            &NSString::from_str(text),
        );
        let storage = self.storage()?;
        storage.setAttributedString(&attributed);
        if !text.is_empty() {
            self.format(
                Span {
                    units: 0..text.encode_utf16().count(),
                },
                Style::default(),
            )?;
        }
        if let Some(undo) = self.editor.undoManager() {
            undo.removeAllActions();
        }
        Ok(())
    }

    pub(super) fn format(&self, span: Span, style: Style) -> Result<()> {
        let mut font = self.font.clone();
        if style.bold {
            font = self
                .manager
                .convertFont_toHaveTrait(&font, NSFontTraitMask::BoldFontMask);
        }
        if style.italic {
            font = self
                .manager
                .convertFont_toHaveTrait(&font, NSFontTraitMask::ItalicFontMask);
        }
        let line = NSNumber::numberWithBool(style.underline);
        let foreground = NSColor::textColor();
        let storage = self.storage()?;
        let range = NSRange::new(span.units.start, span.units.len());
        // SAFETY: Public validation ensures the UTF-16 range is in bounds. AppKit
        // expects NSFont and NSNumber objects for these two attribute keys.
        unsafe {
            storage.addAttribute_value_range(NSFontAttributeName, font.as_ref(), range);
            storage.addAttribute_value_range(NSForegroundColorAttributeName, foreground.as_ref(), range);
            storage.addAttribute_value_range(NSUnderlineStyleAttributeName, line.as_ref(), range);
        }
        Ok(())
    }

    pub(super) fn style(&self, span: Span) -> Result<Style> {
        let storage = self.storage()?;
        let offset = span.units.start;
        // SAFETY: This is an in-range UTF-16 offset. No effective-range output is requested.
        let (font, line) = unsafe {
            (
                storage.attribute_atIndex_effectiveRange(NSFontAttributeName, offset, null_mut()),
                storage.attribute_atIndex_effectiveRange(
                    NSUnderlineStyleAttributeName,
                    offset,
                    null_mut(),
                ),
            )
        };
        let traits = font
            .and_then(|value| value.downcast::<NSFont>().ok())
            .map_or(NSFontTraitMask::empty(), |font| {
                self.manager.traitsOfFont(&font)
            });
        let underline = line
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .is_some_and(|flag| flag.boolValue());
        Ok(Style {
            bold: traits.contains(NSFontTraitMask::BoldFontMask),
            italic: traits.contains(NSFontTraitMask::ItalicFontMask),
            underline,
        })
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
        self.editor.setEditable(enabled);
        self.editor.setSelectable(enabled);
    }

    pub(super) async fn wait_edit(&self) {
        let _ = self.changes.recv().await;
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: The delegate remains retained until the window is disconnected.
        self.editor.setDelegate(None);
        self.root.removeFromSuperview();
    }
}
