//! Check native images, a text-only choice, and duplicate captions by stable ID.
use image::{Rgba, RgbaImage};
use slint_winio_adapter::{
    Bindings, Graphics, Node, Options, Result,
    combo_box_ex::{Choice, ComboBoxEx},
    image_list::ImageList,
    run,
    slint::{self, ComponentHandle},
    winio::primitive::{Layoutable, Size},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

slint::slint! {
    export component Preview inherits Window {
        title: "Image List and ComboBoxEx calibration";
        in-out property<string> status: "Choose an invoice state.";
        Text { text: root.status; horizontal-alignment: center; vertical-alignment: center; }
    }
}

fn icon(fill: [u8; 4], round: bool) -> RgbaImage {
    RgbaImage::from_fn(16, 16, |x, y| {
        let inside = if round {
            let dx = x as i32 - 8;
            let dy = y as i32 - 8;
            dx * dx + dy * dy <= 36
        } else {
            (2..14).contains(&x) && (2..14).contains(&y)
        };
        if inside {
            Rgba(fill)
        } else {
            Rgba([0, 0, 0, 0])
        }
    })
}

fn choice(id: u64, label: &str, image: Option<usize>) -> Choice {
    Choice {
        id,
        label: label.into(),
        image,
    }
}

#[cfg(target_os = "macos")]
fn native_menu_choice(window: &slint_winio_adapter::native::Window) -> Result<()> {
    use objc2_app_kit::{NSAccessibility, NSPopUpButton};
    use slint_winio_adapter::winio::handle::AsContainer;

    let parent = window.as_container();
    let widget = parent
        .as_app_kit()
        .subviews()
        .iter()
        .find_map(|view| {
            let widget = view.downcast::<NSPopUpButton>().ok()?;
            widget
                .accessibilityLabel()
                .is_some_and(|label| label.to_string() == "Invoice state")
                .then_some(widget)
        })
        .ok_or("AppKit did not expose the named image popup")?;
    let first = widget.itemAtIndex(0).ok_or("Missing first AppKit choice")?;
    let second = widget
        .itemAtIndex(1)
        .ok_or("Missing second AppKit choice")?;
    let third = widget
        .itemAtIndex(2)
        .ok_or("Missing optional text-only AppKit choice")?;
    let image = second.image().ok_or("Missing selected menu item's image")?;
    if first.title() != second.title()
        || first.image().is_none()
        || third.image().is_some()
        || image.size().width != 16.
        || image.size().height != 16.
    {
        return Err("AppKit lost a duplicate caption or optional image".into());
    }
    let menu = widget
        .menu()
        .ok_or("AppKit did not create a native popup menu")?;
    menu.performActionForItemAtIndex(1);
    println!("AppKit native menu action and 16 × 16 live image");
    Ok(())
}

fn main() -> Result<()> {
    let mut width: f64 = 600.;
    let mut smoke = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--smoke" => smoke = true,
            "--width" => width = args.next().ok_or("Missing width")?.parse()?,
            _ => return Err(format!("Unknown image-choice option {arg}").into()),
        }
    }
    if !width.is_finite() || width < 310. {
        return Err("The image-choice fixture requires at least 310 logical pixels".into());
    }
    let outcome = Rc::new(RefCell::new(None));
    run(
        Options {
            application_id: "org.paperdesk.winio.imagechoicecalibration",
            client_size: Size::new(width, 280.),
            gtk_minimum_size: Some(Size::new(310., 230.)),
            graphics: Graphics::Software,
        },
        Preview::new,
        |ui, form: &Bindings<Preview>| {
            let root = Node::column(8.);
            root.append(&form.label("Invoice state"));
            if ImageList::new(16, 16, vec![RgbaImage::new(12, 16)]).is_ok() {
                return Err("Image List accepted a mismatched item size".into());
            }
            let images = ImageList::new(
                16,
                16,
                vec![
                    icon([218, 47, 73, 255], false),
                    icon([32, 150, 89, 255], true),
                ],
            )?;
            if images.len() != 2 || images.dimensions() != (16, 16) {
                return Err("The native image list did not retain both assets".into());
            }
            let parent = form.window.borrow();
            if ComboBoxEx::new(
                &*parent,
                "Invalid",
                vec![choice(1, "Bad image", Some(2))],
                images.clone(),
            )
            .is_ok()
            {
                return Err("The image combo accepted an out-of-range image".into());
            }
            let combo = ComboBoxEx::new(
                &*parent,
                "Invoice state",
                vec![
                    choice(201, "Review", Some(0)),
                    choice(202, "Review", Some(1)),
                    choice(203, "No status icon", None),
                ],
                images.clone(),
            )?;
            drop(parent);
            drop(images);
            let count = Rc::new(Cell::new(0));
            let seen = count.clone();
            let weak = ui.as_weak();
            combo.on_selection(move |id| {
                seen.set(seen.get() + 1);
                if let Some(ui) = weak.upgrade() {
                    ui.set_status(format!("Selected {id:?}").into());
                }
                println!("selected {id:?}");
                Ok(())
            });
            if combo.selected().is_some() || combo.set_selected(Some(999)).is_ok() {
                return Err("Expected empty selection and rejection of an unknown choice".into());
            }
            combo.set_selected(Some(202))?;
            if combo.selected() != Some(202) {
                return Err("A duplicate title did not retain its unique ID".into());
            }
            combo.set_selected(None)?;
            combo.set_selected(Some(201))?;
            if combo.selected() != Some(201) {
                return Err("The other duplicate caption was not independently selectable".into());
            }
            let row = Node::row(0.);
            row.append(combo.node());
            root.append(&row);
            root.append(&form.label("Selection status"));
            let outcome = outcome.clone();
            #[cfg(target_os = "macos")]
            let native = form.window.clone();
            slint::Timer::single_shot(Duration::from_millis(900), move || {
                let checks = (|| -> Result<()> {
                    let preferred = combo.node().preferred_size()?;
                    let bounds = combo.node().bounds();
                    println!(
                        "image choice natural {:.2} x {:.2}, allocation {:.2},{:.2} {:.2} x {:.2}",
                        preferred.width,
                        preferred.height,
                        bounds.origin.x,
                        bounds.origin.y,
                        bounds.size.width,
                        bounds.size.height
                    );
                    if preferred.width <= 16.
                        || preferred.height <= 16.
                        || bounds.size.width + 0.5 < preferred.width
                        || bounds.size.height + 0.5 < preferred.height
                    {
                        return Err("The native image choice did not fit its text and icon".into());
                    }
                    if smoke && count.get() != 0 {
                        return Err("Programmatically selecting a row emitted a user event".into());
                    }
                    Ok(())
                })();
                #[cfg(target_os = "macos")]
                if smoke && checks.is_ok() {
                    if let Err(error) = native_menu_choice(&native.borrow()) {
                        *outcome.borrow_mut() = Some(Err(error));
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    slint::Timer::single_shot(Duration::from_millis(250), move || {
                        *outcome.borrow_mut() =
                            Some(if count.get() == 1 && combo.selected() == Some(202) {
                                Ok(())
                            } else {
                                Err("The AppKit native menu did not select its second stable ID"
                                    .into())
                            });
                        let _ = slint::quit_event_loop();
                    });
                    return;
                }
                *outcome.borrow_mut() = Some(checks);
                if smoke {
                    let _ = slint::quit_event_loop();
                }
            });
            Ok(root)
        },
    )?;
    let checks = outcome.borrow_mut().take();
    checks.unwrap_or_else(|| Err("The image-choice fixture closed before verification".into()))
}
