//! Parented folder selection for GTK4 native windows.

use gtk4::{DialogError, FileDialog, Window, gio, prelude::*};
use std::path::PathBuf;

pub(super) async fn select_folder(
    parent: Window,
    title: String,
    initial: PathBuf,
) -> crate::Result<Option<PathBuf>> {
    let mut builder = FileDialog::builder().title(title).modal(true);
    if !initial.as_os_str().is_empty() {
        builder = builder.initial_folder(&gio::File::for_path(initial));
    }
    let dialog = builder.build();

    match dialog.select_folder_future(Some(&parent)).await {
        Ok(file) => file
            .path()
            .filter(|path| file.is_native() && path.is_absolute())
            .map(Some)
            .ok_or_else(|| "Choose a local folder for installer output.".into()),
        Err(error)
            if error.matches(DialogError::Dismissed)
                || error.matches(DialogError::Cancelled)
                || error.matches(gio::IOErrorEnum::Cancelled) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}
