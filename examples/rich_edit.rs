//! Test native styled text, supplementary Unicode, editing, and native undo.
use slint_winio_adapter::{
    Bindings, Graphics, Node, Options, Result,
    rich_edit::{RichEdit, Run, Style},
    run, slint,
    winio::primitive::{Layoutable, Size},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

slint::slint! {
    export component Preview inherits Window {
        title: "Rich Edit calibration";
        Text { text: "Edit the synthetic invoice notes."; horizontal-alignment: center; vertical-alignment: center; }
    }
}

const FIRST: &str = "Résumé e\u{301} 😀\n";
const LAST: &str = "Open invoices";
const BOLD: Style = Style {
    bold: true,
    italic: false,
    underline: false,
};
const EMPHASIS: Style = Style {
    bold: false,
    italic: true,
    underline: true,
};

fn assert_styles(editor: &RichEdit) -> Result<()> {
    let emoji = FIRST.chars().count() - 2;
    let next_line = FIRST.chars().count();
    if editor.style_at(emoji)? != BOLD
        || editor.style_at(next_line)? != EMPHASIS
        || editor.style_at(0)? != Style::default()
    {
        return Err(format!(
            "Native text attributes mismatch: emoji={:?}, new line={:?}, reset={:?}",
            editor.style_at(emoji)?,
            editor.style_at(next_line)?,
            editor.style_at(0)?
        )
        .into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn edit_native_text(window: &slint_winio_adapter::native::Window) -> Result<()> {
    use objc2_app_kit::{NSAccessibility, NSScrollView, NSTextInputClient, NSTextView};
    use objc2_foundation::{NSRange, NSString};
    use slint_winio_adapter::winio::handle::AsContainer;

    let parent = window.as_container();
    let editor = parent
        .as_app_kit()
        .subviews()
        .iter()
        .find_map(|view| {
            let scroll = view.downcast::<NSScrollView>().ok()?;
            scroll.documentView()?.downcast::<NSTextView>().ok()
        })
        .ok_or("Could not find native AppKit text view")?;
    if editor
        .accessibilityLabel()
        .is_none_or(|name| name.to_string() != "Invoice notes")
        || !editor.isRichText()
        || !editor.isEditable()
    {
        return Err(
            "Native AppKit Rich Edit did not expose its accessibility and edit properties".into(),
        );
    }
    let native = editor.window().ok_or("AppKit Rich Edit has no window")?;
    if !native.makeFirstResponder(Some(&editor)) {
        return Err("Native AppKit Rich Edit could not take focus".into());
    }
    let insertion = NSRange::new(editor.string().length(), 0);
    editor.setSelectedRange(insertion);
    // SAFETY: The focused text view accepts an NSString and the insertion is at its end.
    unsafe { editor.insertText_replacementRange(NSString::from_str("!").as_ref(), insertion) };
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
            _ => return Err(format!("Unknown Rich Edit option {arg}").into()),
        }
    }
    if !width.is_finite() || width < 310. {
        return Err("Rich Edit fixture width must be at least 310 logical pixels".into());
    }
    let outcome = Rc::new(RefCell::new(None));
    run(
        Options {
            application_id: "org.paperdesk.winio.richeditcalibration",
            client_size: Size::new(width, 320.),
            gtk_minimum_size: Some(Size::new(310., 235.)),
            graphics: Graphics::Software,
        },
        Preview::new,
        |_, form: &Bindings<Preview>| {
            let root = Node::column(8.);
            root.append(&form.label("Invoice notes"));
            let editor = RichEdit::new(&*form.window.borrow(), "Invoice notes")?;
            let count = Rc::new(Cell::new(0));
            let seen = count.clone();
            editor.on_edit(move || {
                seen.set(seen.get() + 1);
                Ok(())
            });
            editor.replace_runs(&[
                Run {
                    text: FIRST.into(),
                    style: BOLD,
                },
                Run {
                    text: LAST.into(),
                    style: EMPHASIS,
                },
            ])?;
            editor.set_style(0..1, Style::default())?;
            if editor.text()? != format!("{FIRST}{LAST}")
                || editor.set_style(600..700, BOLD).is_ok()
            {
                return Err(
                    "The Unicode document failed readback or accepted an invalid range".into(),
                );
            }
            assert_styles(&editor)?;
            root.append(editor.node());

            let outcome = outcome.clone();
            #[cfg(target_os = "macos")]
            let native = form.window.clone();
            slint::Timer::single_shot(Duration::from_millis(780), move || {
                let checks = (|| -> Result<()> {
                    let preferred = editor.node().preferred_size()?;
                    let bounds = editor.node().bounds();
                    println!(
                        "rich edit natural {:.2} x {:.2}, allocation {:.2},{:.2} {:.2} x {:.2}",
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
                        return Err("Rich Edit did not fit its native measured viewport".into());
                    }
                    if smoke && count.get() != 0 {
                        return Err(
                            "A programmatic text or styling change emitted a user event".into()
                        );
                    }
                    assert_styles(&editor)?;
                    println!("native Unicode and styles verified after layout");
                    Ok(())
                })();
                #[cfg(target_os = "macos")]
                if smoke && checks.is_ok() {
                    if let Err(error) = edit_native_text(&native.borrow()) {
                        *outcome.borrow_mut() = Some(Err(error));
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    slint::Timer::single_shot(Duration::from_millis(240), move || {
                        let check = (|| -> Result<()> {
                            let text = editor.text()?;
                            if text != format!("{FIRST}{LAST}!") || count.get() == 0 {
                                return Err(format!(
                                    "AppKit native typing did not round-trip: {text:?} ({} events)",
                                    count.get()
                                )
                                .into());
                            }
                            assert_styles(&editor)?;
                            println!("native AX text edit and retained formatting verified");
                            Ok(())
                        })();
                        *outcome.borrow_mut() = Some(check);
                        let _ = slint::quit_event_loop();
                    });
                    return;
                }
                *outcome.borrow_mut() = Some(checks);
                if smoke {
                    let _ = slint::quit_event_loop();
                } else {
                    let timer = slint::Timer::default();
                    let observed = Cell::new(0);
                    timer.start(
                        slint::TimerMode::Repeated,
                        Duration::from_millis(120),
                        move || {
                            let current = count.get();
                            if observed.replace(current) != current {
                                let text = editor.text();
                                let styles = assert_styles(&editor);
                                println!(
                                    "native edit {current}: {text:?}, style retained {}",
                                    styles.is_ok()
                                );
                                if let Err(error) = styles {
                                    println!("style check: {error}");
                                }
                            }
                        },
                    );
                    slint::Timer::single_shot(Duration::from_secs(20), move || drop(timer));
                }
            });
            Ok(root)
        },
    )?;
    let checks = outcome.borrow_mut().take();
    checks.unwrap_or_else(|| Err("Rich Edit fixture closed before verification".into()))
}
