# winio-adapter

This Rust library gives Slint applications the calibrated native controls used
by PaperDesk on Windows and GTK4 Linux. Use Winio controls for the generated
toolbar and simple fields, and use the embedded Slint component for grids,
previews, and other complex UI. The library includes a small generated form
that exercises both paths without a scanner or a PaperDesk installation.

For the Slint RAD designer's generator, build settings, and first test project,
see [the RAD designer handoff](RAD-DESIGNER-HANDOFF.md).

See [the shared review workflow](CONTRIBUTING.md) to submit adapter changes.

## Add it to a generated project

Copy this directory into the project, for example under `crates/`. For a
generated application with a Uniform mode and an optional Native Automatic mode,
wire the dependency into a Cargo feature:

```toml
[features]
native-automatic = ["dep:paperdesk-winio-adapter"]

[target.'cfg(any(windows, target_os = "linux"))'.dependencies]
paperdesk-winio-adapter = { path = "crates/paperdesk-winio-adapter", optional = true }
```

Keep a single definition of each form in the designer. For Native Automatic,
generate a Rust call to `paperdesk_winio_adapter::run`. Pass the Slint component
constructor and a closure that builds a `Node` using `Bindings`. Bind native
fields to the same generated Slint properties and callbacks used by the rest
of the application. For Uniform, launch the normal generated Slint window. If
the generated project already depends on Slint, pin it to `=1.18.1` to match
the adapter. See [the complete runnable example](examples/calibrated_form.rs).

- `Bindings<U>` binds buttons, labels, text fields, checkboxes, radio buttons,
  static and model-backed dropdowns, and conditional enabled states. Each
  registered ID is unique within a form. Call `finish` before waiting for
  events when using the lower-level APIs.
- `Node` provides measured rows, columns, groups, and field layouts. It sizes
  widgets in logical units and grows labels to fit their content.
- `Viewer`, `rendering::Surface`, and `platform` are the lower-level APIs used
  by PaperDesk. They allow a custom Winio event loop with multiple native forms
  or dialogs alongside one Slint viewer. For a native dialog use
  `configure_dialog`, `set_dialog_minimum`, and `set_modal`. The owner must
  be re-enabled when its dialog closes. `style_form_window` also applies the
  calibrated form appearance to a standalone native window.
- `Graphics::Automatic` prefers hardware wgpu and falls back to software.
  `Wgpu` and `Software` explicitly select the Slint renderer. These settings
  are independent of native field selection.

Run the native event loop on the GUI thread. Install the adapter before
constructing the first Slint component. The host supports one Slint viewer per
process. Native dialogs use their own Winio windows. PaperDesk's scanner
business logic and PDF editing are application consumers of this library.

## Versions and calibration

- Winio `0.13.0-beta.3`, Win32 and GTK4 backends `0.7.0-beta.3`, Slint
  `1.18.1`, and wgpu 30 through Slint's pinned renderer API.
- Rust 1.95 or newer, the Windows native build toolchain, or GTK 4.16+
  development files and pkg-config on Linux. For the Linux GPU mode install
  Vulkan and a working driver. The example accepts `--software`.
- Windows uses a normal-weight system face at 15 logical px, scaled for the
  window DPI, with calibrated field and button minimums, dropdown row/list
  sizing, accent borders that respect high-contrast mode, and native event
  routing through Winio's inner control container.
- GTK4 uses 14 logical px in normal weight, with dark text and white dropdown
  fields and lists. The calibration retains GTK control minimums, prevents
  clipped text from ligatures in the font used by the prototype, relays out
  after the viewport allocation changes, and lets GNOME move a dialog
  independently of its owner.
- The Slint rendering bridge preserves color across Win32 sRGB and GTK4 UNORM
  surfaces, and retries temporarily unavailable surfaces without a busy loop.

Native fonts and DPI can vary by machine. The checked-in calibration is the
Windows and Ubuntu GNOME reference. Compare generated forms with long labels,
desktop scaling, keyboard navigation, and dropdown popup geometry.

## Verify

Run these commands from the extracted library directory. From the PaperDesk
workspace root, add `-p paperdesk-winio-adapter` to each command.

```sh
cargo test --locked --all-targets
cargo run --locked --example calibrated_form
cargo run --locked --example calibrated_form -- --software --smoke
cargo run --locked --example calibrated_form -- --wgpu --smoke
cargo run --locked --example viewer_colors -- --software software-colors
cargo run --locked --example viewer_colors -- --wgpu gpu-colors
```

The desktop checks need an interactive Windows or GTK4 session. They measure
the dropdown on the actual OS, open its list, change the selection, and check
that both its selection and a native button click reach the Slint component.
The color fixture checks a known blue against the software renderer or both
GPU texture formats. Give it a fresh directory for the resulting readbacks.
Unit tests cover measured layout, change-only model reflection, bounded
frame allocation, repaint backoff, and Win32 dialog centering.

PaperDesk's larger synthetic scan and viewer color harness consumes the
same crate and lives with PaperDesk. It covers scanner form transitions,
progress, saved settings, and presentation of both sRGB and UNORM colors.

## Source and license

Extracted from the local PaperDesk Slint Winio adapter. The extracted code
retains PaperDesk's GPL-3.0-only license. [License text](LICENSE).
