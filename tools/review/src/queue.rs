//! Per-user pending reviews. A confirmed pull request records a receipt before clearing a review.

use crate::adapter_review::detect::{Review, review_id};
use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

const MAX_REVIEW_SIZE: u64 = 16 * 1024 * 1024;

pub const DIRECTORY: &str = "winio-adapter-will-call";
pub const REMINDER: &str = "Please go to Tools and submit back Slint Winio Adapter Changes to improve next version when changes are complete.";

pub fn check(review: &Review) -> Result<(), String> {
    if !matches!(review.base.len(), 40 | 64)
        || !review.base.bytes().all(|byte| byte.is_ascii_hexdigit())
        || review.patch.is_empty()
        || review.files.is_empty()
        || review.patch.len() as u64 > MAX_REVIEW_SIZE
        || review.id != review_id(&review.base, &review.patch)
    {
        return Err("The adapter review is incomplete or its recorded patch has changed.".into());
    }
    Ok(())
}

fn pending(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}.json"))
}

fn receipt(directory: &Path, id: &str) -> PathBuf {
    directory.join("submitted").join(format!("{id}.txt"))
}

fn atomic_write(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("The will-call folder is missing.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let temporary = parent.join(format!(".review-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result.map_err(|error| error.to_string())
}

pub fn save(directory: &Path, review: &Review) -> Result<bool, String> {
    check(review)?;
    if receipt(directory, &review.id)
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        return Ok(false);
    }
    let bytes = serde_json::to_vec(review).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_REVIEW_SIZE {
        return Err("The encoded adapter patch is too large for the will-call file.".into());
    }
    atomic_write(&pending(directory, &review.id), &bytes)?;
    Ok(true)
}

pub fn list(directory: &Path) -> Result<Vec<Review>, String> {
    list_unseen(directory, &BTreeSet::new())
}

pub fn list_unseen(directory: &Path, seen: &BTreeSet<String>) -> Result<Vec<Review>, String> {
    let mut entries = match fs::read_dir(directory) {
        Ok(entries) => entries
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    entries.sort_by_key(|entry| entry.metadata().and_then(|data| data.modified()).ok());

    let mut reviews = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json")
            || path
                .file_stem()
                .and_then(|value| value.to_str())
                .is_some_and(|id| seen.contains(id))
        {
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        if !metadata.is_file() || metadata.len() > MAX_REVIEW_SIZE {
            return Err(format!("Invalid adapter will-call file {}", path.display()));
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let review: Review = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        check(&review)?;
        if path != pending(directory, &review.id) {
            return Err(format!(
                "The adapter will-call filename does not match its patch: {}",
                path.display()
            ));
        }
        if !receipt(directory, &review.id)
            .try_exists()
            .map_err(|error| error.to_string())?
        {
            reviews.push(review);
        }
    }
    Ok(reviews)
}

pub fn confirmed(directory: &Path, review: &Review, url: &str) -> Result<(), String> {
    check(review)?;
    atomic_write(&receipt(directory, &review.id), url.as_bytes())?;
    remove_pending(directory, review)
}

pub fn replace(directory: &Path, previous: &Review, replacement: &Review) -> Result<(), String> {
    check(previous)?;
    if previous.id != replacement.id {
        save(directory, replacement)?;
        remove_pending(directory, previous)?;
    }
    Ok(())
}

fn remove_pending(directory: &Path, review: &Review) -> Result<(), String> {
    match fs::remove_file(pending(directory, &review.id)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(patch: &str) -> Review {
        let base = "a".repeat(40);
        let id = review_id(&base, patch);
        Review {
            base,
            id,
            files: "M\tsrc/lib.rs\n".into(),
            patch: patch.into(),
        }
    }

    #[test]
    fn successful_confirmation_clears_only_its_pending_patch() {
        let directory =
            std::env::temp_dir().join(format!("winio-will-call-{}", uuid::Uuid::new_v4()));
        let first = review("first patch");
        let second = review("second patch");
        assert!(save(&directory, &first).unwrap());
        assert!(save(&directory, &second).unwrap());
        assert_eq!(list(&directory).unwrap().len(), 2);

        confirmed(
            &directory,
            &first,
            "https://github.com/kevin7du-cpu/slint-winio-adapter/pull/123",
        )
        .unwrap();
        assert!(!pending(&directory, &first.id).exists());
        assert!(!save(&directory, &first).unwrap());
        assert_eq!(list(&directory).unwrap()[0].id, second.id);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
