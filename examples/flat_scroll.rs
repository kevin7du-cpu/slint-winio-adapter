//! Calibrate both native scroller axes and verify a nonzero content minimum.
use slint_winio_adapter::{
    Bindings, Graphics, Node, Options, Result,
    flat_scroll::{FlatScrollBar, ScrollRange},
    run,
    slint::{self, ComponentHandle},
    winio::primitive::{Layoutable, Orient, Size},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

slint::slint! {
    export component Preview inherits Window {
        title: "Flat Scroll Bar calibration";
        in-out property<string> status: "Move either scrollbar.";
        Text { text: root.status; horizontal-alignment: center; vertical-alignment: center; }
    }
}

#[cfg(target_os = "macos")]
fn drag_native_thumb(window: &slint_winio_adapter::native::Window) -> Result<()> {
    use objc2_app_kit::{
        NSAccessibility, NSEvent, NSEventModifierFlags, NSEventType, NSScroller, NSScrollerPart,
    };
    use objc2_foundation::NSPoint;
    use slint_winio_adapter::winio::handle::AsContainer;

    let parent = window.as_container();
    let bars: Vec<_> = parent
        .as_app_kit()
        .subviews()
        .iter()
        .filter_map(|view| view.downcast::<NSScroller>().ok())
        .collect();
    let bar = bars
        .iter()
        .find(|bar| {
            bar.accessibilityLabel()
                .is_some_and(|label| label.to_string() == "Horizontal viewport")
        })
        .ok_or("AppKit could not find the named native horizontal scrollbar")?;
    let vertical = bars
        .iter()
        .find(|bar| {
            bar.accessibilityLabel()
                .is_some_and(|label| label.to_string() == "Vertical viewport")
        })
        .ok_or("AppKit could not find the named native vertical scrollbar")?;
    if bars.len() != 2
        || bar
            .accessibilityRole()
            .is_none_or(|role| role.to_string() != "AXScrollBar")
        || vertical
            .accessibilityRole()
            .is_none_or(|role| role.to_string() != "AXScrollBar")
        || !bar.isEnabled()
        || !vertical.isEnabled()
    {
        return Err("The native scroller roles or enabled state are incorrect".into());
    }

    let drag = |bar: &NSScroller, horizontal: bool| -> Result<f64> {
        let native = bar
            .window()
            .ok_or("The AppKit scroller is outside the fixture window")?;
        let knob = bar.rectForPart(NSScrollerPart::Knob);
        let knob_length = if horizontal {
            knob.size.width
        } else {
            knob.size.height
        };
        if knob_length <= 1. {
            return Err("The AppKit viewport knob was not laid out".into());
        }
        let point = |offset| {
            let dx = if horizontal { offset } else { 0. };
            let dy = if horizontal {
                0.
            } else if bar.isFlipped() {
                offset
            } else {
                -offset
            };
            bar.convertPoint_toView(
                NSPoint::new(
                    knob.origin.x + knob.size.width / 2. + dx,
                    knob.origin.y + knob.size.height / 2. + dy,
                ),
                None,
            )
        };
        let event = |kind, offset, pressure| {
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, point(offset), NSEventModifierFlags::empty(), 0., native.windowNumber(),
            None, 0, 1, pressure,
        ).ok_or("Could not create AppKit thumb tracking input")
        };
        let down = event(NSEventType::LeftMouseDown, 0., 1.)?;
        let distance = if horizontal { 80. } else { 27. };
        let drag = event(NSEventType::LeftMouseDragged, distance, 1.)?;
        let up = event(NSEventType::LeftMouseUp, distance, 0.)?;
        native.postEvent_atStart(&up, true);
        native.postEvent_atStart(&drag, true);
        bar.mouseDown(&down);
        Ok(knob_length)
    };
    let horizontal_knob = drag(bar, true)?;
    let vertical_knob = drag(vertical, false)?;
    println!(
        "AppKit AXScrollBar roles, both native thumb drags, starting knobs {horizontal_knob:.2} and {vertical_knob:.2} px"
    );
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
            _ => return Err(format!("Unknown Flat Scroll Bar fixture option {arg}").into()),
        }
    }
    if !width.is_finite() || width < 310. {
        return Err("The scroller fixture width must be at least 310 logical pixels".into());
    }
    let outcome = Rc::new(RefCell::new(None));
    run(
        Options {
            application_id: "org.paperdesk.winio.scrollcalibration",
            client_size: Size::new(width, 350.),
            gtk_minimum_size: Some(Size::new(310., 290.)),
            graphics: Graphics::Software,
        },
        Preview::new,
        |ui, form: &Bindings<Preview>| {
            let root = Node::column(8.);
            let parent = form.window.borrow();
            let range = ScrollRange::new(20, 120, 20)?;
            let horizontal =
                FlatScrollBar::new(&*parent, "Horizontal viewport", Orient::Horizontal, range)?;
            let vertical =
                FlatScrollBar::new(&*parent, "Vertical viewport", Orient::Vertical, range)?;
            drop(parent);
            let count = Rc::new(Cell::new(0));
            for (name, bar) in [("horizontal", &horizontal), ("vertical", &vertical)] {
                let seen = count.clone();
                let weak = ui.as_weak();
                bar.on_scroll(move |position| {
                    seen.set(seen.get() + 1);
                    if let Some(ui) = weak.upgrade() {
                        ui.set_status(format!("{name}: {position}").into());
                    }
                    println!("{name} scroll {position}");
                    Ok(())
                });
                bar.set_position(100_000)?;
                if bar.position()? != 100 {
                    return Err("Position must clamp to the last complete page".into());
                }
                bar.set_range(ScrollRange::new(40, 55, 15)?)?;
                if bar.position()? != 40 {
                    return Err("A full-page viewport must clamp to its nonzero minimum".into());
                }
                bar.set_range(range)?;
                bar.set_position(0)?;
                if bar.position()? != 20 || ScrollRange::new(20, 120, 0).is_ok() {
                    return Err(
                        "Expected minimum position and rejection of a zero page size".into(),
                    );
                }
                bar.node().set_sensitive(false)?;
                bar.node().set_sensitive(true)?;
                bar.set_position(40)?;
            }
            root.append(&form.label("Horizontal viewport"));
            root.append(horizontal.node());
            root.append(&form.label("Vertical viewport"));
            let vertical_row = Node::row(0.);
            vertical_row.append(vertical.node());
            root.append(&vertical_row);

            let outcome = outcome.clone();
            #[cfg(target_os = "macos")]
            let native = form.window.clone();
            slint::Timer::single_shot(Duration::from_millis(850), move || {
                let checks = (|| -> Result<()> {
                    for (name, bar) in [("horizontal", &horizontal), ("vertical", &vertical)] {
                        let preferred = bar.node().preferred_size()?;
                        let bounds = bar.node().bounds();
                        println!(
                            "{name} natural {:.2} x {:.2}, allocation {:.2},{:.2} {:.2} x {:.2}",
                            preferred.width,
                            preferred.height,
                            bounds.origin.x,
                            bounds.origin.y,
                            bounds.size.width,
                            bounds.size.height
                        );
                        if preferred.width <= 0.
                            || preferred.height <= 0.
                            || bounds.size.width + 0.5 < preferred.width
                            || bounds.size.height + 0.5 < preferred.height
                        {
                            return Err("Scrollbar did not fit the native measurement".into());
                        }
                        let axis_is_correct = if name == "horizontal" {
                            preferred.width > preferred.height
                        } else {
                            preferred.height > preferred.width
                        };
                        if !axis_is_correct {
                            return Err(
                                format!("{name} preferred geometry uses the wrong axis").into()
                            );
                        }
                    }
                    if smoke && count.get() != 0 {
                        return Err(
                            "Changing the viewport programmatically produced a user event".into(),
                        );
                    }
                    Ok(())
                })();
                #[cfg(target_os = "macos")]
                if smoke && checks.is_ok() {
                    if let Err(error) = drag_native_thumb(&native.borrow()) {
                        *outcome.borrow_mut() = Some(Err(error));
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    slint::Timer::single_shot(Duration::from_millis(250), move || {
                        let checks = horizontal.position().and_then(|position| {
                            if position > 40
                                && position <= 100
                                && count.get() > 0
                                && vertical.position()? > 40
                            {
                                Ok(())
                            } else {
                                Err(format!("Unexpected AppKit scrolling position {position}")
                                    .into())
                            }
                        });
                        *outcome.borrow_mut() = Some(checks);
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
    checks.unwrap_or_else(|| Err("Scrollbar fixture closed before verification".into()))
}
