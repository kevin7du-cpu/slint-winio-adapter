use super::Page;
use crate::{Result, native};
use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSButton, NSControlStateValueOff, NSControlStateValueOn,
    NSLayoutAttribute, NSModalResponse, NSModalResponseCancel, NSStackView, NSTabView,
    NSTabViewItem, NSUserInterfaceLayoutOrientation, NSView, NSWindow,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use winio::handle::AsWindow;

struct Sheet {
    window: Retained<NSWindow>,
    completed: bool,
}

impl Drop for Sheet {
    fn drop(&mut self) {
        if !self.completed
            && let Some(owner) = self.window.sheetParent()
        {
            owner.endSheet_returnCode(&self.window, NSModalResponseCancel);
        }
    }
}

pub(super) fn owner(window: &native::Window) -> objc2::rc::Retained<objc2_app_kit::NSWindow> {
    window.as_window().as_app_kit().clone()
}

pub(super) async fn show(
    owner: &objc2::rc::Retained<objc2_app_kit::NSWindow>,
    title: &str,
    pages: &[Page],
) -> Result<Option<Vec<(u64, bool)>>> {
    let main = MainThreadMarker::new().ok_or("AppKit property sheets require the main thread")?;
    let alert = NSAlert::new(main);
    alert.setMessageText(&NSString::from_str(title));
    alert.addButtonWithTitle(&NSString::from_str("OK"));
    let cancel = alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let mut fields = Vec::new();
    let mut layouts = Vec::new();
    let mut content_width: f64 = 0.;
    let mut content_height: f64 = 0.;
    for page in pages {
        let group = NSStackView::new(main);
        group.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        group.setAlignment(NSLayoutAttribute::Leading);
        group.setSpacing(8.);
        for property in &page.properties {
            // SAFETY: The native checkbox toggles itself without a target or selector.
            let button = unsafe {
                NSButton::checkboxWithTitle_target_action(
                    &NSString::from_str(&property.label),
                    None,
                    None,
                    main,
                )
            };
            button.setState(if property.checked {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            group.addArrangedSubview(&button);
            fields.push((property.id, button));
        }
        let size = group.fittingSize();
        content_width = content_width.max(size.width);
        content_height = content_height.max(size.height);
        layouts.push((group, size));
    }
    let tabs = NSTabView::initWithFrame(
        main.alloc(),
        frame(
            0.,
            0.,
            (content_width + 42.).max(228.),
            content_height + 67.,
        ),
    );
    let rectangle = tabs.contentRect();
    for (index, (page, (group, fit))) in pages.iter().zip(layouts).enumerate() {
        // SAFETY: A retained NSString is a valid native tab identifier.
        let item = unsafe {
            NSTabViewItem::initWithIdentifier(
                main.alloc(),
                Some(NSString::from_str(&index.to_string()).as_ref()),
            )
        };
        item.setLabel(&NSString::from_str(&page.title));
        let view = NSView::initWithFrame(
            main.alloc(),
            frame(0., 0., rectangle.size.width, rectangle.size.height),
        );
        group.setFrame(frame(
            12.,
            rectangle.size.height - fit.height - 10.,
            fit.width,
            fit.height,
        ));
        view.addSubview(&group);
        item.setView(Some(&view));
        tabs.addTabViewItem(&item);
    }
    alert.setAccessoryView(Some(&tabs));
    let mut sheet = Sheet {
        window: alert.window(),
        completed: false,
    };
    sheet.window.setTitle(&NSString::from_str(title));
    let (send, result) = async_channel::bounded(1);
    let completion = RcBlock::new(move |response: NSModalResponse| {
        let _ = send.try_send(response);
    });
    alert.beginSheetModalForWindow_completionHandler(owner, Some(&completion));
    let response = result.recv().await?;
    sheet.completed = true;
    let values = (response == NSAlertFirstButtonReturn).then(|| {
        fields
            .into_iter()
            .map(|(id, button)| (id, button.state() == NSControlStateValueOn))
            .collect()
    });
    drop(sheet);
    Ok(values)
}

fn frame(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
