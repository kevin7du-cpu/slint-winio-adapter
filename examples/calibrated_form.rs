//! A small generated form, with an optional desktop regression run.
#[path = "calibrated_form/probe.rs"]
mod probe;

use paperdesk_winio_adapter::{
    Bindings, Graphics, Node, Options, Result, platform, run,
    slint::{self, ComponentHandle},
    winio::primitive::Size,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

slint::slint! {
    export component Preview inherits Window {
        title: "Native control calibration";
        in-out property <string> name: "Example document";
        in-out property <int> quality: 0;
        in-out property <bool> include-notes: true;
        in-out property <int> applied: 0;
        background: #e9edf2;
        Rectangle {
            x: 12px;
            y: 12px;
            width: parent.width - 24px;
            height: parent.height - 24px;
            background: white;
            Text {
                color: #2767aa;
                text: "Slint viewer\n" + root.name + "\nQuality index " + root.quality + " · Applied " + root.applied;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }
    }
}

fn main() -> Result<()> {
    let smoke = std::env::args().any(|arg| arg == "--smoke");
    let graphics = if std::env::args().any(|arg| arg == "--software") {
        Graphics::Software
    } else if std::env::args().any(|arg| arg == "--wgpu") {
        Graphics::Wgpu
    } else {
        Graphics::Automatic
    };
    let outcome = Rc::new(RefCell::new(None));
    let report = outcome.clone();
    run(
        Options {
            application_id: "org.paperdesk.winio.calibration",
            client_size: Size::new(680., 460.),
            gtk_minimum_size: Some(Size::new(400., 320.)),
            graphics,
        },
        Preview::new,
        |ui, form: &Bindings<Preview>| {
            platform::style_form_window(&form.window.borrow());
            let root = Node::column(6.);
            let name = form.entry("name", Preview::get_name, Preview::set_name);
            let quality = form.choice(
                "quality",
                &["Standard", "High", "Maximum"],
                Preview::get_quality,
                Preview::set_quality,
            );
            let notes = form.check(
                "notes",
                "Include notes",
                Preview::get_include_notes,
                Preview::set_include_notes,
            );
            let apply = form.button("apply", "Apply", |ui| ui.set_applied(ui.get_applied() + 1));
            root.append(&form.field("Document name", &name));
            root.append(&form.field("Configure quality", &quality));
            let footer = Node::row(8.);
            footer.append(&notes);
            footer.append(&apply);
            root.append(&footer);

            if smoke {
                let ui = ui.as_weak();
                slint::Timer::single_shot(Duration::from_millis(950), move || {
                    let result = probe::open(&quality);
                    slint::Timer::single_shot(Duration::from_millis(300), move || {
                        let result = result.and_then(|()| probe::select(&quality, &apply));
                        slint::Timer::single_shot(Duration::from_millis(300), move || {
                            let result = result.and_then(|()| {
                                let ui = ui.upgrade().ok_or("Slint preview was destroyed")?;
                                if ui.get_quality() != 1 || ui.get_applied() != 1 {
                                    return Err(
                                        "Native choice/button events did not reach Slint".into()
                                    );
                                }
                                Ok(())
                            });
                            *report.borrow_mut() = Some(result);
                            let _ = slint::quit_event_loop();
                        });
                    });
                });
            }
            Ok(root)
        },
    )?;
    if smoke {
        outcome
            .borrow_mut()
            .take()
            .ok_or("Desktop regression did not finish")??;
        println!("Native calibration and Slint event routing passed");
    }
    Ok(())
}
