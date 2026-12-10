//! Test native command group reordering and stable dispatch.
use slint_winio_adapter::{
    Bindings, Graphics, Node, Options, Result,
    rebar::{Band, Command, Rebar},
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
        title: "Rebar calibration";
        in-out property<string> status: "Choose a band command.";
        Text { text: root.status; horizontal-alignment: center; vertical-alignment: center; }
    }
}

fn band(id: u32, name: &str, commands: &[(u64, &str)]) -> Band {
    Band {
        id,
        name: name.into(),
        commands: commands
            .iter()
            .map(|(id, label)| Command {
                id: *id,
                label: (*label).into(),
            })
            .collect(),
    }
}

#[cfg(target_os = "macos")]
fn appkit_command(window: &slint_winio_adapter::native::Window) -> Result<()> {
    use objc2_app_kit::{NSAccessibility, NSButton, NSStackView};
    use slint_winio_adapter::winio::handle::AsContainer;

    let parent = window.as_container();
    let root = parent
        .as_app_kit()
        .subviews()
        .iter()
        .find_map(|view| {
            let stack = view.downcast::<NSStackView>().ok()?;
            stack
                .accessibilityLabel()
                .is_some_and(|name| name.to_string() == "Invoice command bands")
                .then_some(stack)
        })
        .ok_or("Could not find the AppKit rebar group")?;
    let groups = root.arrangedSubviews();
    let group = groups
        .firstObject()
        .and_then(|view| view.downcast::<NSStackView>().ok())
        .ok_or("The AppKit rebar is missing its first group")?;
    if group
        .accessibilityLabel()
        .is_none_or(|name| name.to_string() != "View")
    {
        return Err("AppKit did not expose View as the reordered first group".into());
    }
    let command = group
        .arrangedSubviews()
        .iter()
        .find_map(|view| {
            let button = view.downcast::<NSButton>().ok()?;
            (button.title().to_string() == "Zoom").then_some(button)
        })
        .ok_or("The moved group lost its Zoom button")?;
    // SAFETY: This button and its target are still owned by the live fixture.
    unsafe { command.performClick(None) };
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
            _ => return Err(format!("Unknown rebar fixture option {arg}").into()),
        }
    }
    if !width.is_finite() || width < 310. {
        return Err("The rebar fixture width must be at least 310 logical pixels".into());
    }
    let outcome = Rc::new(RefCell::new(None));
    run(
        Options {
            application_id: "org.paperdesk.winio.rebarcalibration",
            client_size: Size::new(width, 250.),
            gtk_minimum_size: Some(Size::new(310., 210.)),
            graphics: Graphics::Software,
        },
        Preview::new,
        |ui, form: &Bindings<Preview>| {
            let root = Node::column(8.);
            root.append(&form.label("Invoice command bands"));
            let editor = Rebar::new(
                &*form.window.borrow(),
                "Invoice command bands",
                vec![
                    band(10, "Edit", &[(201, "Copy"), (202, "Paste")]),
                    band(20, "View", &[(301, "Zoom"), (302, "Grid")]),
                ],
            )?;
            let count = Rc::new(Cell::new(0));
            let last = Rc::new(Cell::new(None));
            let count_copy = count.clone();
            let last_copy = last.clone();
            let weak = ui.as_weak();
            editor.on_command(move |command| {
                count_copy.set(count_copy.get() + 1);
                last_copy.set(Some(command));
                if let Some(ui) = weak.upgrade() {
                    ui.set_status(format!("Command {command}").into());
                }
                println!("command {command}");
                Ok(())
            });
            if editor.order()? != vec![10, 20]
                || editor.move_band(99, 0).is_ok()
                || editor.move_band(10, 2).is_ok()
            {
                return Err(
                    "Rebar exposed an invalid initial order or accepted an invalid move".into(),
                );
            }
            root.append(editor.node());
            let outcome = outcome.clone();
            #[cfg(target_os = "macos")]
            let native = form.window.clone();
            slint::Timer::single_shot(Duration::from_millis(900), move || {
                let checks = (|| -> Result<()> {
                    editor.move_band(20, 0)?;
                    if editor.order()? != vec![20, 10] || count.get() != 0 {
                        return Err(
                            "Reordering a native band failed or dispatched a command".into()
                        );
                    }
                    let preferred = editor.node().preferred_size()?;
                    let bounds = editor.node().bounds();
                    println!(
                        "rebar natural {:.2} x {:.2}, allocation {:.2},{:.2} {:.2} x {:.2}; order 20,10",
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
                        return Err("Native rebar bands do not fit the assigned layout".into());
                    }
                    Ok(())
                })();
                #[cfg(target_os = "macos")]
                if smoke && checks.is_ok() {
                    if let Err(error) = appkit_command(&native.borrow()) {
                        *outcome.borrow_mut() = Some(Err(error));
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    slint::Timer::single_shot(Duration::from_millis(250), move || {
                        *outcome.borrow_mut() =
                            Some(if count.get() == 1 && last.get() == Some(301) {
                                Ok(())
                            } else {
                                Err(
                                    "The moved AppKit band did not dispatch the original command"
                                        .into(),
                                )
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
    checks.unwrap_or_else(|| Err("Rebar fixture closed before verification".into()))
}
