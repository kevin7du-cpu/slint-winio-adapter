//! Verify identical synthetic frame playback and Stop on three native controls.
use image::{Rgba, RgbaImage};
use slint_winio_adapter::{
    Bindings, Graphics, Node, Options, Result,
    animation::{Animation, Clip},
    run, slint,
    winio::primitive::{Layoutable, Size},
};
use std::{cell::RefCell, rc::Rc, time::Duration};

slint::slint! {
    export component Preview inherits Window {
        title: "Animation calibration";
        Text { text: "Synthetic animation"; horizontal-alignment: center; vertical-alignment: center; }
    }
}

fn frames() -> Vec<RgbaImage> {
    (0..7)
        .map(|index| {
            RgbaImage::from_fn(184, 36, |x, y| {
                let dx = x as i32 - (16 + 25 * index);
                let dy = y as i32 - 18;
                if dx * dx + dy * dy <= 64 {
                    Rgba([25, 109, 220, 255])
                } else {
                    Rgba([255, 255, 255, 255])
                }
            })
        })
        .collect()
}

#[cfg(not(windows))]
fn native_frame(window: &slint_winio_adapter::native::Window) -> Result<usize> {
    use slint_winio_adapter::winio::handle::AsContainer;
    let container = window.as_container();
    #[cfg(target_os = "macos")]
    {
        use objc2::rc::Retained;
        use objc2_app_kit::{NSAccessibility, NSImageView};
        let view = container
            .as_app_kit()
            .subviews()
            .iter()
            .find_map(|view| view.downcast::<NSImageView>().ok())
            .ok_or("Missing native AppKit frame view")?;
        if view
            .accessibilityLabel()
            .is_none_or(|label| label.to_string() != "Invoice processing animation")
        {
            return Err("Animation view is unnamed in AppKit".into());
        }
        let image = view
            .image()
            .ok_or("AppKit did not render an animation frame")?;
        Ok(Retained::as_ptr(&image) as usize)
    }
    #[cfg(target_os = "linux")]
    {
        use gtk4::prelude::*;
        let parent = container.to_gtk();
        let mut child = parent.first_child();
        while let Some(view) = child {
            child = view.next_sibling();
            if let Ok(picture) = view.downcast::<gtk4::Picture>() {
                let image = picture
                    .paintable()
                    .ok_or("GTK4 did not render an animation frame")?;
                return Ok(image.as_ptr() as usize);
            }
        }
        Err("Missing native GTK4 frame view".into())
    }
}

fn main() -> Result<()> {
    let mut width: f64 = 600.;
    let mut smoke = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--smoke" => smoke = true,
            "--width" => width = args.next().ok_or("Missing width")?.parse()?,
            _ => return Err(format!("Unknown animation option {arg}").into()),
        }
    }
    if !width.is_finite() || width < 310. {
        return Err("Animation fixture width must be at least 310 logical pixels".into());
    }
    if Clip::new(
        vec![RgbaImage::new(4, 4), RgbaImage::new(4, 4)],
        Duration::from_millis(150),
    )
    .is_ok()
    {
        return Err("An unsupported transparent animation clip was accepted".into());
    }
    let clip = Clip::new(frames(), Duration::from_millis(175))?;
    let outcome = Rc::new(RefCell::new(None));
    run(
        Options {
            application_id: "org.paperdesk.winio.animationcalibration",
            client_size: Size::new(width, 250.),
            gtk_minimum_size: Some(Size::new(310., 200.)),
            graphics: Graphics::Software,
        },
        Preview::new,
        |_, form: &Bindings<Preview>| {
            let root = Node::column(8.);
            root.append(&form.label("Invoice processing"));
            let animation =
                Animation::new(&*form.window.borrow(), "Invoice processing animation", clip)?;
            let row = Node::row(0.);
            row.append(animation.node());
            root.append(&row);
            let outcome = outcome.clone();
            #[cfg(not(windows))]
            let native = form.window.clone();
            slint::Timer::single_shot(Duration::from_millis(600), move || {
                let started = (|| -> Result<()> {
                    if animation.is_playing() {
                        return Err("Animation should start in the stopped state".into());
                    }
                    let preferred = animation.node().preferred_size()?;
                    let allocation = animation.node().bounds();
                    println!(
                        "animation natural {:.2} x {:.2}, allocation {:.2},{:.2} {:.2} x {:.2}",
                        preferred.width,
                        preferred.height,
                        allocation.origin.x,
                        allocation.origin.y,
                        allocation.size.width,
                        allocation.size.height
                    );
                    if allocation.size.width + 0.5 < preferred.width
                        || allocation.size.height + 0.5 < preferred.height
                    {
                        return Err("The animation clipped its native frame".into());
                    }
                    animation.play()?;
                    println!("play requested");
                    Ok(())
                })();
                if let Err(error) = started {
                    *outcome.borrow_mut() = Some(Err(error));
                    let _ = slint::quit_event_loop();
                    return;
                }

                #[cfg(not(windows))]
                let initial = native_frame(&native.borrow());
                let play_for = if smoke { 420 } else { 3200 };
                slint::Timer::single_shot(Duration::from_millis(play_for), move || {
                    let was_playing = animation.is_playing();
                    #[cfg(not(windows))]
                    let frame_changed = initial.and_then(|first| {
                        let current = native_frame(&native.borrow())?;
                        Ok(first != current)
                    });
                    animation.stop();
                    println!("stop requested");
                    if !was_playing || animation.is_playing() {
                        *outcome.borrow_mut() =
                            Some(Err("The native animation did not play or stop".into()));
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    #[cfg(not(windows))]
                    let stopped = match frame_changed {
                        Ok(true) => native_frame(&native.borrow()),
                        Ok(false) => {
                            Err("The displayed native animation frame did not advance".into())
                        }
                        Err(error) => Err(error),
                    };
                    slint::Timer::single_shot(Duration::from_millis(383), move || {
                        let checks = (|| -> Result<()> {
                            if animation.is_playing() {
                                return Err("Playback restarted after Stop".into());
                            }
                            #[cfg(not(windows))]
                            if native_frame(&native.borrow())? != stopped? {
                                return Err("The native animation frame changed after Stop".into());
                            }
                            println!("playback stopped and held");
                            Ok(())
                        })();
                        *outcome.borrow_mut() = Some(checks);
                        if smoke {
                            let _ = slint::quit_event_loop();
                        }
                    });
                });
            });
            Ok(root)
        },
    )?;
    let checks = outcome.borrow_mut().take();
    checks.unwrap_or_else(|| Err("Animation fixture closed before verification".into()))
}
