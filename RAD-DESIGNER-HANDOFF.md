# Slint RAD designer handoff

Use the calibrated Slint Winio Adapter to add **Native Automatic** to the RAD
designer's generated apps. Keep **Uniform** available. Start with one generated
form on Windows, macOS, and Ubuntu before expanding to other forms.

## Get the adapter

- Adapter repository `kevin7du-cpu/slint-winio-adapter`
- Original integration tag [`v0.1.0`](https://github.com/kevin7du-cpu/slint-winio-adapter/tree/v0.1.0)
- [Adapter README and test commands](README.md)

Keep Winio `0.13.0-beta.3`, its Win32 and GTK4 backends `0.7.0-beta.3`, and Slint
`1.18.1` for the first integration. Check the Slint version in the generated
project before wiring it up. Keep the generated app's resolved Cargo lockfile.
The adapter retains PaperDesk's GPL-3.0-only license. [License text](LICENSE)

## Add the build settings

- **Uniform** — Slint draws the entire interface for a consistent appearance
  across operating systems. Keep the existing generated Slint launcher.
- **Native Automatic** — The app uses supported native controls and Slint draws
  the rest. Enable this on Win32, AppKit on macOS, and GTK4 Linux.
  On other targets, build the Uniform edition and report that selection.
- **Advanced Graphics** — Keep this independent of the application UI mode.
  The adapter's `Graphics::Automatic` prefers hardware
  wgpu and can fall back to software. Preserve the existing Uniform renderer
  selection path.

Use the selected UI mode for building, running, and creating the installer.
Label preview with the UI mode it actually uses. Start with a build-time choice
for generated apps. The native host is installed before the first Slint window
is created.

## Wire the generated app

Put this optional dependency in the generated application's Cargo manifest.
For a project that uses a local adapter copy, place the extracted crate in `crates/slint-winio-adapter` and
use a Cargo `path` dependency in the same target section.

```toml
[features]
native-automatic = ["dep:slint-winio-adapter"]

[target.'cfg(any(windows, target_os = "linux", target_os = "macos"))'.dependencies]
slint-winio-adapter = { path = "crates/slint-winio-adapter", optional = true }
```

1. Use one form definition. Generate the Slint component and its model and
   callbacks as usual. For Native Automatic, also generate the native controls
   that fit the native region and bind them to the same model and actions.
   Give each native control a stable, unique ID within the form.
2. For Native Automatic, call `slint_winio_adapter::run` on the GUI thread.
   Pass `Options`, the Slint component constructor, and a closure that builds
   the native region using `Bindings<U>` and `Node`. Use the
   [calibrated form example](examples/calibrated_form.rs) as the template. Gate
   this entry point on both the feature and the supported target.
3. Keep complex grids, previews, and unsupported controls in the Slint region.
   Hide the Slint copies of controls that the native region supplies. The
   current convenience host supports one embedded Slint window and a measured
   native region above it. If a form needs unsupported interleaving inside
   a layout, keep that layout in Slint. Native dialogs use separate Winio
   windows through the lower-level API described in the [README](README.md).

Existing v0.1.0 and v0.1.1 tags retain the original Cargo package name.

Use the adapter's measured sizes, font calibration, and dropdown geometry. The
existing Windows and GTK4 sizes are expressed in logical units. Let each
platform apply its display scaling.

## Contribute calibration fixes

Use the [shared review workflow](CONTRIBUTING.md) for adapter changes that
benefit other projects. Keep form-specific layout edits in the application's
form definition. A standalone fix for upstream Winio needs separate approval.

## Verify the first generated form

1. Run the [adapter unit and desktop checks](README.md#verify) on Windows and
   Ubuntu. GTK4 Linux needs GTK 4.16+ development files and pkg-config.
2. Build the same generated form in both modes. Include a button, text field,
   checkbox, dropdown, a longer label, and one Slint-only grid or preview.
3. In Native Automatic, check font weight and visible size, resize the window,
   open the dropdown, change its selection, and verify that the value and button
   actions reach the shared model. Compare both operating systems at their
   normal display scale.
4. In Uniform, confirm the complete form remains usable through the existing
   Slint path. Check Automatic graphics in each mode, and exercise explicit
   Software and wgpu selections when the environment supports them.
5. Run the generated installer or unpacked app on each target. Record the
   UI mode, requested graphics setting, and any remaining visual differences.
   For a custom host that reports the actual renderer, use
   `rendering::Surface::description`. Review these results before enabling
   Native Automatic for more forms.

The adapter's unit tests, native form checks, viewer color checks, and
PaperDesk's synthetic native UI suite passed on Windows and Ubuntu. Ubuntu
verification used an isolated GNOME session and software Vulkan. The generated
RAD app should run its own first-form checks with the same pinned crate.
