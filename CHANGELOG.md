# Changelog

## Unreleased

### Changed

- `platform::set_modal` takes `&native::Window` on Windows, GTK4, and macOS.
  Direct calls that pass `&mut Window` still compile. A spawned dialog task
  can now disable its owner while the event loop holds a shared borrow of it,
  avoiding the borrow panic reported in Folder Copy incident 69.
