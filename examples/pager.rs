//! Exercise the native pager, clipped extent, and separate command actions.
use slint_winio_adapter::{
    Bindings, Graphics, Node, Options, Result,
    pager::{Item, Pager},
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
        title: "Pager calibration";
        in-out property<string> status: "Navigate the command strip.";
        Text { text: root.status; horizontal-alignment: center; vertical-alignment: center; }
    }
}

const COMMANDS: [&str; 9] = [
    "New invoice",
    "Print summary",
    "Archive paid invoices",
    "Open payments",
    "View exceptions",
    "Export audit history",
    "Update accounts",
    "Review balances",
    "Close period",
];

#[cfg(target_os = "macos")]
fn appkit_actions(window: &slint_winio_adapter::native::Window, pager: &Pager) -> Result<()> {
    use objc2_app_kit::{NSAccessibility, NSButton, NSClipView};
    use slint_winio_adapter::winio::handle::AsContainer;

    let parent = window.as_container();
    let root = parent
        .as_app_kit()
        .subviews()
        .iter()
        .find(|view| {
            view.accessibilityLabel()
                .is_some_and(|name| name.to_string() == "Invoice commands")
        })
        .ok_or("Could not find the native accessible AppKit pager")?;
    let next = root
        .subviews()
        .iter()
        .find_map(|view| {
            let button = view.downcast::<NSButton>().ok()?;
            button
                .accessibilityLabel()
                .is_some_and(|name| name.to_string() == "Scroll toward end")
                .then_some(button)
        })
        .ok_or("Could not find the native AppKit next button")?;
    let viewport = root
        .subviews()
        .iter()
        .find_map(|view| view.downcast::<NSClipView>().ok())
        .ok_or("Could not find the AppKit clipped viewport")?;
    let content = viewport
        .documentView()
        .ok_or("The AppKit clip view has no native strip")?;
    if !next.isEnabled() || content.frame().size.width <= viewport.bounds().size.width {
        return Err("The AppKit pager failed to clip the content or enable navigation".into());
    }
    // SAFETY: These are the native actions of live buttons owned by the fixture.
    unsafe { next.performClick(None) };
    let offset = pager.offset();
    if offset <= 1. {
        return Err("The native AppKit navigation button did not scroll the clip view".into());
    }
    println!("AppKit next action moved the clipped strip to {offset:.2}px");
    pager.set_offset(0.)?;
    let first = content
        .subviews()
        .iter()
        .find_map(|view| {
            let button = view.downcast::<NSButton>().ok()?;
            (button.title().to_string() == COMMANDS[0]).then_some(button)
        })
        .ok_or("Could not find the first native AppKit command")?;
    unsafe { first.performClick(None) };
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
            _ => return Err(format!("Unknown Pager fixture option {arg}").into()),
        }
    }
    if !width.is_finite() || width < 310. {
        return Err("Pager fixture width must be at least 310 logical pixels".into());
    }
    let outcome = Rc::new(RefCell::new(None));
    run(
        Options {
            application_id: "org.paperdesk.winio.pagercalibration",
            client_size: Size::new(width, 260.),
            gtk_minimum_size: Some(Size::new(310., 220.)),
            graphics: Graphics::Software,
        },
        Preview::new,
        |ui, form: &Bindings<Preview>| {
            let root = Node::column(8.);
            root.append(&form.label("Invoice commands"));
            let items: Vec<_> = COMMANDS
                .iter()
                .enumerate()
                .map(|(i, label)| Item {
                    id: 101 + i as u64,
                    label: (*label).into(),
                })
                .collect();
            let parent = form.window.borrow();
            if Pager::new(
                &*parent,
                "Bad pager",
                vec![items[0].clone(), items[0].clone()],
            )
            .is_ok()
            {
                return Err("Pager accepted duplicate item IDs".into());
            }
            let pager = Pager::new(&*parent, "Invoice commands", items)?;
            drop(parent);
            let activation = Rc::new(Cell::new(None));
            let count = Rc::new(Cell::new(0));
            let seen = activation.clone();
            let repeated = count.clone();
            let weak = ui.as_weak();
            pager.on_activate(move |id| {
                seen.set(Some(id));
                repeated.set(repeated.get() + 1);
                if let Some(ui) = weak.upgrade() {
                    ui.set_status(format!("Command {id}").into());
                }
                println!("activate {id}");
                Ok(())
            });
            root.append(pager.node());

            let outcome = outcome.clone();
            #[cfg(target_os = "macos")]
            let native = form.window.clone();
            slint::Timer::single_shot(Duration::from_millis(900), move || {
                let checks = (|| -> Result<()> {
                    let preferred = pager.node().preferred_size()?;
                    let bounds = pager.node().bounds();
                    pager.set_offset(100_000.)?;
                    let end = pager.offset();
                    pager.set_offset(-100.)?;
                    println!(
                        "pager natural {:.2} x {:.2}, allocation {:.2},{:.2} {:.2} x {:.2}, end offset {end:.2}",
                        preferred.width,
                        preferred.height,
                        bounds.origin.x,
                        bounds.origin.y,
                        bounds.size.width,
                        bounds.size.height
                    );
                    if preferred.height <= 0.
                        || bounds.size.width + 0.5 < preferred.width
                        || bounds.size.height + 0.5 < preferred.height
                        || end < 1.
                        || end > 1300.
                        || pager.offset() > 0.5
                        || pager.set_offset(f64::NAN).is_ok()
                    {
                        return Err("Pager native allocation or clamped offset is incorrect".into());
                    }
                    if count.get() != 0 {
                        return Err("Changing the viewport activated a command".into());
                    }
                    Ok(())
                })();
                #[cfg(target_os = "macos")]
                if smoke && checks.is_ok() {
                    if let Err(error) = appkit_actions(&native.borrow(), &pager) {
                        *outcome.borrow_mut() = Some(Err(error));
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    slint::Timer::single_shot(Duration::from_millis(250), move || {
                        *outcome.borrow_mut() = Some(
                            if count.get() == 1 && activation.get() == Some(101) {
                                Ok(())
                            } else {
                                Err("The AppKit command action did not reach the stable item handler".into())
                            },
                        );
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
    checks.unwrap_or_else(|| Err("Pager fixture closed before verification".into()))
}
