# Slint RAD designer handoff

Use the calibrated PaperDesk adapter to add **Native Automatic** to the RAD
designer's generated apps. Keep **Uniform** available. Start with one generated
form on Windows and Ubuntu before changing how the rest of the designer exports
forms.

## Get the adapter

- Private repository `kevin7du-cpu/paperdesk-winio-adapter`
- Adapter version [`v0.1.0`](https://github.com/kevin7du-cpu/paperdesk-winio-adapter/tree/v0.1.0)
- [Adapter README and test commands](README.md)

Keep Winio `0.13.0-beta.3`, its Win32 and GTK4 backends `0.7.0-beta.3`, and Slint
`1.18.1` for the first integration. Check the Slint version in the generated
project before wiring it up. Keep the generated app's resolved Cargo lockfile.
The adapter retains PaperDesk's GPL-3.0-only license. [License text](LICENSE)

## Add the build settings

- **Uniform** — Slint draws the entire interface for a consistent appearance
  across operating systems. Keep the existing generated Slint launcher.
- **Native Automatic** — The app uses supported native controls and Slint draws
  the rest. Enable this on Windows and GTK4 Linux. On a platform without a
  supported backend, build the Uniform edition and report that selection.
- **Advanced Graphics** — Keep this independent of the application UI mode.
  Default to **Automatic**. The adapter's `Graphics::Automatic` prefers hardware
  wgpu and can fall back to software. Preserve the existing Uniform renderer
  selection path.

Use the selected UI mode for building, running, and creating the installer.
Label preview with the UI mode it actually uses. Start with a build-time choice
for generated apps. The native host is installed before the first Slint window
is created.

## Wire the generated app

Put this optional dependency in the generated application's Cargo manifest.
The build environment needs access to the private repository. For a project
from the ZIP, place the extracted crate in `crates/paperdesk-winio-adapter` and
use a Cargo `path` dependency in the same target section.

```toml
[features]
native-automatic = ["dep:paperdesk-winio-adapter"]

[target.'cfg(any(windows, target_os = "linux"))'.dependencies]
paperdesk-winio-adapter = { git = "https://github.com/kevin7du-cpu/paperdesk-winio-adapter.git", tag = "v0.1.0", optional = true }
```

1. Use one form definition. Generate the Slint component and its model and
   callbacks as usual. For Native Automatic, also generate the native controls
   that fit the native region and bind them to the same model and actions.
   Give each native control a stable, unique ID within the form.
2. For Native Automatic, call `paperdesk_winio_adapter::run` on the GUI thread.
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

Use the adapter's measured sizes, font calibration, and dropdown geometry. The
existing Windows and GTK4 sizes are expressed in logical units. Let each
platform apply its display scaling.

## Contribute calibration fixes

Use the [private PaperDesk Winio adapter repository](https://github.com/kevin7du-cpu/paperdesk-winio-adapter)
as the source for shared calibration. The adapter owns the
[logical sizing defaults](src/calibration.rs),
[Win32 control sizing and fonts](src/platform/windows_controls.rs), and
[GTK4 styling and layout hooks](src/platform/gtk.rs). A fix discovered in
a generated app can become a pull request to this repo. If the reporter needs
repo access, ask the owner to grant it or forward the reproduction.

| What changed | Where to send it |
|---|---|
| A font, DPI, padding, or dropdown fix that benefits other apps using the adapter | Review the changes and approve a pull request to the private adapter repository. |
| A size or spacing choice specific to one form | Change that application's form definition or layout. |
| A bug reproducible in Winio's native backend with a small standalone Winio app | Check [Winio's upstream issues](https://github.com/compio-rs/winio/issues). Submit a focused issue with the reproduction, or a pull request with the fix and a regression test. |

### Review and approve a contribution

Add **Review adapter changes** to the RAD designer's development tools. A
shared command can offer the same workflow in other projects. When the
developer runs it, or when an opt-in developer hook triggers it, compare the
editable adapter copy with the pinned adapter version. Include added, changed,
and deleted adapter files. Compare against the original snapshot for a copy
extracted from the ZIP.

Capture the proposed change as a local patch or commit. Show the adapter
version and base revision, changed files, diff, available test results, and the
destination `kevin7du-cpu/paperdesk-winio-adapter`. Ask **Submit these adapter
changes for review?** and offer both choices.

- **Submit pull request** — On approval, use the exact reviewed snapshot to
  prepare a contribution branch. Check that its proposed pull request diff
  matches the approved preview. If the base or proposed changes have changed,
  show the new diff and ask again before uploading it. Push the branch, open a
  pull request into the private repo's `main` branch, and share its link.
- **Keep local** — Preserve the edits in the working copy. Treat closing or
  dismissing the prompt as this choice. The developer can review and submit
  the changes later.

Use this prompt when developing or exporting an app with edits to its adapter
copy. Installed apps use the adapter included in their build. Approval covers
the displayed diff and the private adapter repository. A public Winio issue
or pull request requires its own approval.

### Land a shared fix

1. Reproduce the problem with the adapter's calibrated form example or a
   small form. Record the OS and backend, UI mode, display scaling, adapter
   and Winio versions, and expected and observed behavior.
2. Add a regression check and run the relevant [adapter tests](README.md#verify)
   on Windows and Ubuntu. Include the results when using the approval step
   above to submit the pull request.
3. After review and merge, bump the adapter version in `Cargo.toml` and
   regenerate the standalone `Cargo.lock`. Release the adapter and calibration
   together from that revision. Tag it, for example `v0.1.1` for a compatible fix,
   and build the ZIP from the same revision. Update the RAD designer template's
   adapter pin and each consuming app's dependency and lockfile when adopting
   the release. Refresh any local copies from that release. Existing generated
   apps pick up the change when their dependency is updated and the app is
   rebuilt.

### Decide when to send a fix to Winio

If a control reports an incorrect size or loses an event, try to reproduce it
using Winio directly with the same backend and version. Check a current upstream
build if practical. Include the smallest standalone example, backend, display
scale, and steps in the upstream report. Keep any temporary adapter workaround
linked to the upstream issue, and retire it after validating the upstream fix
on Windows and Ubuntu. Shared optical choices, such as the 15px Win32 and 14px
GTK4 font sizes, are adapter calibration. Discuss adoption of the full adapter
with the Winio maintainers as a separate proposal.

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
