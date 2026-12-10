# Contributing to winio-adapter

Keep the adapter revision your project started from. For an ordinary Git
checkout, use that release tag or commit as BASE. For an editable copy assembled
from a release plus an overlay, keep a baseline of the actual starting files.

From the adapter repository, build the shared review command with Cargo.

    cargo install --locked --path tools/review

Use these commands when you finish editing.

    winio-adapter-review finish-git /path/to/adapter BASE
    winio-adapter-review finish-copy /path/to/adapter /path/to/starting-baseline

To prepare your own copy baseline, record it while the copy contains its starting
files. The adapter directory in this example belongs to the Git checkout that
contains BASE. An extracted copy can use the full release commit SHA as BASE.

    winio-adapter-review record /path/to/adapter BASE /path/to/starting-baseline

A developer can opt in to a local Git post-commit hook. It runs the same review
against the recorded commit. If a hook already exists, the installer prints a
command you can add to it.

    winio-adapter-review install-hook /path/to/adapter BASE

For a copy stored inside another project's Git repository, use the recorded
starting files for its post-commit review.

    winio-adapter-review install-copy-hook /path/to/adapter /path/to/starting-baseline

The review includes the base revision, changed files, exact patch, and
[public GitHub destination](https://github.com/kevin7du-cpu/slint-winio-adapter).
The terminal asks you to press Enter when both input and output are interactive.

## RAD Studio

Studio records the starting adapter files when exporting a Native Automatic
project. Use **Tools â†’ Review Slint Winio Adapter Changes** and select the adapter
working copy or the native export folder after editing. Studio shows and saves
the patch in its per-user winio-adapter-will-call folder. An external command
or hook can also send its review to Studio by supplying
**--studio-queue /absolute/path/to/winio-adapter-will-call**.

Use **Tools â†’ Submit back Slint Winio Adapter Changes** to review a queued patch and
submit a pull request. Studio uses Git and curl with the configured GitHub Git
credential helper and contributor write access to the public repository. If
the proposed diff changes against main, Studio shows it again for approval.
A failed submission leaves the patch queued for retry.

GitHub contributors can also open a reviewed pull request from their fork.
A standalone change for upstream Winio needs its own review and approval.

## Review and release

Include the reproduction steps, affected control, platform, renderer and
adapter version in the pull request. Record the Windows and Ubuntu results
using [the adapter test commands](README.md#verify).

After review, passing Windows and Ubuntu checks, and merge, bump the adapter
package version, regenerate the lockfile, and tag the tested revision. Release
any adapter archive from that tag. Consumers update their dependency pin and
lockfile and rebuild to take the new version.
