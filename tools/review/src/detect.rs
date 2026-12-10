//! Detects and freezes adapter source changes for the terminal and Studio review UI.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File, Metadata};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use uuid::Uuid;

pub const DESTINATION: &str = "https://github.com/kevin7du-cpu/slint-winio-adapter";
pub const PATCH_OPTIONS: &[&str] = &[
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--binary",
    "--full-index",
];
pub const NAME_STATUS_OPTIONS: &[&str] = &["--name-status", "--no-renames"];

const MAX_FILES: usize = 3000;
const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TREE_BYTES: usize = 32 * 1024 * 1024;
const MAX_PATCH_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub base: String,
    pub files: String,
    pub patch: String,
    pub id: String,
}

struct SourceFile {
    path: String,
    contents: Vec<u8>,
    executable: bool,
}

struct PrivateDirectory {
    path: PathBuf,
    owned: bool,
}

impl PrivateDirectory {
    fn create(parent: &Path) -> Result<Self, String> {
        let path = parent.join(format!("winio-adapter-review-{}", Uuid::new_v4()));
        let builder = DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder
            .create(&path)
            .map_err(|err| local_error(&path, err))?;
        Ok(Self { path, owned: true })
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        if self.owned {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn local_error(path: &Path, err: std::io::Error) -> String {
    format!("{}: {err}", path.display())
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn checked_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|err| local_error(path, err))?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(format!(
            "Expected a regular adapter directory at {}",
            path.display()
        ));
    }
    Ok(())
}

fn checked_bytes(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path).map_err(|err| local_error(path, err))?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(format!(
            "Expected a regular adapter file at {}",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|err| local_error(path, err))?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| local_error(path, err))?;
    if bytes.len() > limit {
        return Err(format!(
            "Adapter file {} exceeds the review size limit",
            path.display()
        ));
    }
    Ok(bytes)
}

fn valid_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Identifies the exact patch and release base shown to the developer.
pub fn review_id(base: &str, patch: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"winio-adapter-review/v1\0");
    hash.update(base.as_bytes());
    hash.update(b"\0");
    hash.update(patch.as_bytes());
    format!("{:x}", hash.finalize())
}

/// Checks that the stored patch still matches the content identifier.
pub fn persisted_review_is_valid(review: &Review) -> bool {
    valid_sha(&review.base)
        && !review.files.trim().is_empty()
        && review.files.len() <= MAX_PATCH_BYTES
        && review.patch.starts_with("diff --git ")
        && review.patch.len() <= MAX_PATCH_BYTES
        && review.id == review_id(&review.base, &review.patch)
}

fn root_file(name: &str) -> bool {
    matches!(
        name,
        "Cargo.toml"
            | "Cargo.lock"
            | "LICENSE"
            | "README"
            | "README.md"
            | "CHANGELOG.md"
            | "CONTRIBUTING.md"
            | "RAD-DESIGNER-HANDOFF.md"
            | ".gitattributes"
            | ".gitignore"
    )
}

fn source_root(name: &str) -> bool {
    matches!(name, "src" | "examples" | "tests" | "tools" | ".github")
}

fn excluded_segment(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.starts_with('.')
        && !matches!(lower.as_str(), ".github" | ".gitignore" | ".gitattributes"))
        || matches!(
            lower.as_str(),
            "target" | "node_modules" | "__pycache__" | "credentials" | "credentials.json"
        )
        || [".pfx", ".p12", ".pem", ".key", ".db", ".sqlite", ".sqlite3"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

fn scope(path: &str) -> bool {
    let mut parts = path.split('/');
    let Some(first) = parts.next() else {
        return false;
    };
    match parts.next() {
        None => root_file(first),
        Some(second) => {
            source_root(first)
                && (first != ".github" || second == "workflows")
                && !excluded_segment(second)
                && parts.all(|part| !excluded_segment(part))
        }
    }
}

fn checked_path(path: &str) -> Result<(), String> {
    if path.len() > 1024
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.split('/').any(|name| matches!(name, "" | "." | ".."))
    {
        return Err("The adapter contains a source path Git cannot safely review".into());
    }
    Ok(())
}

fn check_tree_limits(file_count: usize, bytes: usize) -> Result<(), String> {
    if file_count > MAX_FILES || bytes > MAX_TREE_BYTES {
        return Err("The adapter source tree exceeds the review size limit".into());
    }
    Ok(())
}

fn platform_executable(metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

fn snapshot(
    root: &Path,
    selected: Option<&BTreeSet<String>>,
    modes: Option<&BTreeMap<String, bool>>,
) -> Result<Vec<SourceFile>, String> {
    checked_directory(root)?;
    let mut files = Vec::new();
    let mut directories = vec![String::new()];
    let mut bytes = 0;
    let mut visited = 0;
    while let Some(relative) = directories.pop() {
        let folder = root.join(&relative);
        for entry in fs::read_dir(&folder).map_err(|err| local_error(&folder, err))? {
            let entry = entry.map_err(|err| local_error(&folder, err))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Err(format!(
                    "The adapter contains a non-UTF-8 path in {}",
                    folder.display()
                ));
            };
            let path = if relative.is_empty() {
                name.to_owned()
            } else {
                format!("{relative}/{name}")
            };
            if excluded_segment(name) {
                continue;
            }
            let candidate_directory = (relative.is_empty() && source_root(name))
                || path == ".github/workflows"
                || (relative != ".github" && scope(&path));
            let include_file = scope(&path) && selected.is_none_or(|names| names.contains(&path));
            if !candidate_directory && !include_file {
                continue;
            }
            visited += 1;
            if visited > 2 * MAX_FILES {
                return Err("The adapter has too many paths to review".into());
            }
            checked_path(&path)?;
            let location = entry.path();
            let metadata =
                fs::symlink_metadata(&location).map_err(|err| local_error(&location, err))?;
            if is_link(&metadata) {
                return Err(format!("Cannot review a linked adapter path: {path}"));
            }
            if metadata.is_dir() && candidate_directory {
                directories.push(path);
            } else if include_file {
                let contents = checked_bytes(&location, MAX_FILE_BYTES)?;
                bytes += contents.len();
                check_tree_limits(files.len() + 1, bytes)?;
                let executable = modes
                    .and_then(|entry_modes| entry_modes.get(&path).copied())
                    .unwrap_or_else(|| platform_executable(&metadata));
                files.push(SourceFile {
                    path,
                    contents,
                    executable,
                });
            }
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn write_tree(root: &Path, files: &[SourceFile]) -> Result<(), String> {
    for file in files {
        let location = root.join(&file.path);
        if let Some(parent) = location.parent() {
            fs::create_dir_all(parent).map_err(|err| local_error(parent, err))?;
        }
        fs::write(&location, &file.contents).map_err(|err| local_error(&location, err))?;
        #[cfg(unix)]
        if file.executable {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&location, fs::Permissions::from_mode(0o755))
                .map_err(|err| local_error(&location, err))?;
        }
    }
    Ok(())
}

fn baseline_sha(baseline: &Path) -> Result<String, String> {
    checked_directory(baseline)?;
    let path = baseline.join("base");
    let text = String::from_utf8(checked_bytes(&path, 128)?)
        .map_err(|_| "The adapter baseline has an invalid base revision".to_owned())?;
    if !valid_sha(text.trim()) {
        return Err("The adapter baseline has an invalid base revision".into());
    }
    Ok(text.trim().into())
}

/// Captures the first assembled source tree for an export. An existing baseline
/// for the same release is preserved so later edits remain detectable.
pub fn record_baseline(editable: &Path, baseline: &Path, base_sha: &str) -> Result<(), String> {
    if !valid_sha(base_sha) {
        return Err("A pinned adapter commit is required to record a baseline".into());
    }
    let matches = || {
        if baseline_sha(baseline)?.eq_ignore_ascii_case(base_sha) {
            checked_directory(&baseline.join("tree"))
        } else {
            Err("This adapter baseline belongs to a different release".into())
        }
    };
    match fs::symlink_metadata(baseline) {
        Ok(_) => return matches(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(local_error(baseline, err)),
    }
    let parent = baseline
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or("The adapter baseline needs a parent directory")?;
    let files = snapshot(editable, None, None)?;
    let mut stage = PrivateDirectory::create(parent)?;
    let tree = stage.path.join("tree");
    fs::create_dir(&tree).map_err(|err| local_error(&tree, err))?;
    write_tree(&tree, &files)?;
    let marker = stage.path.join("base");
    fs::write(&marker, format!("{base_sha}\n")).map_err(|err| local_error(&marker, err))?;
    match fs::rename(&stage.path, baseline) {
        Ok(()) => {
            stage.owned = false;
            Ok(())
        }
        Err(_) if fs::symlink_metadata(baseline).is_ok() => matches(),
        Err(err) => Err(local_error(baseline, err)),
    }
}

fn git(root: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(root).env("GIT_TERMINAL_PROMPT", "0");
    for key in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_ATTR_SOURCE",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_QUARANTINE_PATH",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        command.env_remove(key);
    }
    command.arg("--no-replace-objects");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn scratch_git(root: &Path) -> Command {
    let mut command = git(root);
    command
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join(".configuration-disabled"))
        .args([
            "-c",
            "core.attributesFile=.attributes-disabled",
            "-c",
            "core.quotePath=true",
        ]);
    command
}

fn run(mut command: Command, args: &[&str], input: Option<&[u8]>) -> Result<Output, String> {
    command.args(args);
    match input {
        Some(input) => {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|err| format!("Could not start Git: {err}"))?;
            let Some(mut pipe) = child.stdin.take() else {
                return Err("Could not open Git input".into());
            };
            std::thread::scope(|scope| {
                let writer = scope.spawn(move || pipe.write_all(input));
                let result = child.wait_with_output();
                let written = writer.join().map_err(|_| "Could not write Git input")?;
                let output = result.map_err(|err| format!("Git failed: {err}"))?;
                if output.status.success() {
                    written.map_err(|err| format!("Could not write Git input: {err}"))?;
                }
                Ok(output)
            })
        }
        None => command
            .output()
            .map_err(|err| format!("Could not start Git: {err}")),
    }
}

fn succeed(output: Output, operation: &str) -> Result<Vec<u8>, String> {
    if output.status.success() {
        return Ok(output.stdout);
    }
    let end = output.stderr.len().min(4096);
    let detail = String::from_utf8_lossy(&output.stderr[..end]);
    Err(format!("Git {operation} failed: {}", detail.trim()))
}

fn git_bytes(command: Command, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    succeed(run(command, args, input)?, args[0])
}

fn git_text(command: Command, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
    String::from_utf8(git_bytes(command, args, input)?)
        .map_err(|_| format!("Git {} returned non-UTF-8 data", args[0]))
}

fn git_entry(entry: &[u8]) -> Result<(&str, &str), String> {
    let entry = std::str::from_utf8(entry).map_err(|_| "Git returned a non-UTF-8 adapter path")?;
    entry
        .split_once('\t')
        .ok_or_else(|| "Invalid Git adapter entry".into())
}

fn mode_executable(mode: &str, path: &str) -> Result<bool, String> {
    match mode {
        "100644" => Ok(false),
        "100755" => Ok(true),
        _ => Err(format!(
            "Cannot review a linked or unsupported Git adapter path: {path}"
        )),
    }
}

fn git_tree(root: &Path, sha: &str) -> Result<Vec<SourceFile>, String> {
    let entries = git_bytes(
        git(root),
        &["ls-tree", "-r", "-z", "--long", "--full-tree", sha],
        None,
    )?;
    let mut requests = Vec::new();
    let mut files = Vec::new();
    let mut total = 0;
    for entry in entries
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let (header, path) = git_entry(entry)?;
        if !scope(path) {
            continue;
        }
        checked_path(path)?;
        let values = header.split_whitespace().collect::<Vec<_>>();
        let [mode, kind, oid, size] = values.as_slice() else {
            return Err("Invalid Git adapter tree entry".into());
        };
        let executable = mode_executable(mode, path)?;
        if *kind != "blob" || !valid_sha(oid) {
            return Err("Invalid Git adapter object".into());
        }
        let size = size
            .parse::<usize>()
            .map_err(|_| "Invalid Git adapter blob size")?;
        if size > MAX_FILE_BYTES {
            return Err(format!("Adapter file {path} exceeds the review size limit"));
        }
        total += size;
        check_tree_limits(files.len() + 1, total)?;
        writeln!(requests, "{oid}").map_err(|err| err.to_string())?;
        files.push((path.to_owned(), *oid, size, executable));
    }
    let bytes = git_bytes(git(root), &["cat-file", "--batch"], Some(&requests))?;
    let mut reply = bytes.as_slice();
    let mut result = Vec::with_capacity(files.len());
    for (path, oid, size, executable) in files {
        let end = reply
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or("Missing Git adapter blob")?;
        let expected = format!("{oid} blob {size}");
        let (header, body) = reply.split_at(end + 1);
        if &header[..end] != expected.as_bytes() || body.get(size) != Some(&b'\n') {
            return Err("Git returned an unexpected adapter blob".into());
        }
        result.push(SourceFile {
            path,
            contents: body[..size].to_vec(),
            executable,
        });
        reply = &body[size + 1..];
    }
    Ok(result)
}

fn git_config(root: &Path, key: &str) -> Result<Option<String>, String> {
    let output = run(git(root), &["config", "--get", key], None)?;
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(None);
    }
    String::from_utf8(succeed(output, "config")?)
        .map(|value| Some(value.trim().to_ascii_lowercase()))
        .map_err(|_| format!("Git setting {key} is not UTF-8"))
}

fn git_selection(root: &Path) -> Result<(BTreeSet<String>, BTreeMap<String, bool>), String> {
    let tracked = git_bytes(git(root), &["ls-files", "-z", "--stage"], None)?;
    let others = git_bytes(
        git(root),
        &["ls-files", "-z", "--others", "--exclude-standard"],
        None,
    )?;
    let mut names = BTreeSet::new();
    let mut modes = BTreeMap::new();
    for entry in tracked
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let (header, path) = git_entry(entry)?;
        if !scope(path) {
            continue;
        }
        let mut fields = header.split_whitespace();
        let mode = fields.next().ok_or("Missing Git adapter index mode")?;
        let stage = fields.nth(1).ok_or("Missing Git adapter index stage")?;
        if stage != "0" {
            return Err(format!(
                "Resolve the Git merge conflict in {path} before review"
            ));
        }
        modes.insert(path.to_owned(), mode_executable(mode, path)?);
        names.insert(path.to_owned());
    }
    for path in others
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        let path = std::str::from_utf8(path).map_err(|_| "Non-UTF-8 untracked adapter path")?;
        if scope(path) {
            names.insert(path.to_owned());
        }
    }
    Ok((names, modes))
}

fn check_filters(root: &Path, files: &[SourceFile]) -> Result<(), String> {
    let mut paths = Vec::new();
    for file in files {
        paths.extend_from_slice(file.path.as_bytes());
        paths.push(0);
    }
    let response = git_text(
        git(root),
        &[
            "check-attr",
            "-z",
            "--stdin",
            "filter",
            "working-tree-encoding",
        ],
        Some(&paths),
    )?;
    let mut fields = response.trim_end_matches('\0').split('\0');
    while let (Some(path), Some(key), Some(value)) = (fields.next(), fields.next(), fields.next()) {
        if !matches!(value, "unspecified" | "unset") {
            return Err(format!(
                "The adapter path {path} uses a Git {key} rule that needs manual review"
            ));
        }
    }
    Ok(())
}

fn quote_path(path: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in path.chars() {
        if matches!(ch, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

fn import(root: &Path, branch: &str, files: &[SourceFile]) -> Result<(), String> {
    let mut input = Vec::new();
    for (index, file) in files.iter().enumerate() {
        write!(
            input,
            "blob\nmark :{}\ndata {}\n",
            index + 1,
            file.contents.len()
        )
        .map_err(|err| err.to_string())?;
        input.extend_from_slice(&file.contents);
        input.push(b'\n');
    }
    write!(input, "commit refs/heads/{branch}\ncommitter Winio review <review@invalid.example> 0 +0000\ndata 0\n\ndeleteall\n")
        .map_err(|err| err.to_string())?;
    for (index, file) in files.iter().enumerate() {
        let mode = if file.executable { "100755" } else { "100644" };
        writeln!(input, "M {mode} :{} {}", index + 1, quote_path(&file.path))
            .map_err(|err| err.to_string())?;
    }
    input.extend_from_slice(b"\ndone\n");
    git_bytes(
        scratch_git(root),
        &["fast-import", "--quiet", "--done"],
        Some(&input),
    )?;
    Ok(())
}

fn init_scratch() -> Result<PrivateDirectory, String> {
    let scratch = PrivateDirectory::create(&std::env::temp_dir())?;
    git_bytes(
        scratch_git(&scratch.path),
        &["init", "--quiet", "--template=", "--object-format=sha1"],
        None,
    )?;
    Ok(scratch)
}

fn mark_binary(root: &Path, before: &[SourceFile], after: &[SourceFile]) -> Result<(), String> {
    let mut lines = String::new();
    let mut marked = BTreeSet::new();
    for file in before.iter().chain(after) {
        if std::str::from_utf8(&file.contents).is_ok() || !marked.insert(&file.path) {
            continue;
        }
        // Attributes patterns treat wildcards specially even inside quotes.
        let mut pattern = String::from("/");
        for ch in file.path.chars() {
            if matches!(ch, '*' | '?' | '[' | ']') {
                pattern.push('\\');
            }
            pattern.push(ch);
        }
        writeln!(lines, "{} -diff", quote_path(&pattern)).map_err(|err| err.to_string())?;
    }
    if !lines.is_empty() {
        let git_dir = git_text(
            scratch_git(root),
            &["rev-parse", "--absolute-git-dir"],
            None,
        )?;
        let path = Path::new(git_dir.trim_end_matches(['\r', '\n'])).join("info/attributes");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| local_error(parent, err))?;
        }
        fs::write(&path, lines).map_err(|err| local_error(&path, err))?;
    }
    Ok(())
}

fn compare(
    root: &Path,
    base: &str,
    old_tree: &str,
    new_tree: &str,
) -> Result<Option<Review>, String> {
    let mut args = vec!["diff"];
    args.extend(PATCH_OPTIONS);
    args.extend([old_tree, new_tree, "--"]);
    // Review output should not depend on a machine's attributes or on the
    // candidate's own instructions. The scratch info attributes still mark
    // byte sequences that cannot be represented in a text review.
    let empty_tree = git_text(
        scratch_git(root),
        &["hash-object", "-t", "tree", "--stdin"],
        Some(b""),
    )?;
    let mut git = scratch_git(root);
    git.env("GIT_ATTR_SOURCE", empty_tree.trim());
    let patch = git_bytes(git, &args, None)?;
    if patch.is_empty() {
        return Ok(None);
    }
    if patch.len() > MAX_PATCH_BYTES {
        return Err("The adapter patch exceeds the review size limit".into());
    }
    let patch = String::from_utf8(patch).map_err(|_| "The adapter patch is not UTF-8")?;
    let mut args = vec!["diff"];
    args.extend(NAME_STATUS_OPTIONS);
    args.extend([old_tree, new_tree, "--"]);
    let files = git_text(scratch_git(root), &args, None)?;
    Ok(Some(Review {
        base: base.into(),
        files,
        id: review_id(base, &patch),
        patch,
    }))
}

/// Compares an exported adapter with the exact assembled tree it started from.
pub fn diff_baseline(editable: &Path, baseline: &Path) -> Result<Option<Review>, String> {
    let base = baseline_sha(baseline)?;
    let before = snapshot(&baseline.join("tree"), None, None)?;
    let after = snapshot(editable, None, None)?;
    let scratch = init_scratch()?;
    import(&scratch.path, "baseline", &before)?;
    import(&scratch.path, "candidate", &after)?;
    mark_binary(&scratch.path, &before, &after)?;
    compare(
        &scratch.path,
        &base,
        "refs/heads/baseline",
        "refs/heads/candidate",
    )
}

/// Compares an adapter repository working copy to a release revision using
/// Git's built-in line-ending normalization. The source index stays intact.
pub fn diff_git(editable: &Path, revision: &str) -> Result<Option<Review>, String> {
    checked_directory(editable)?;
    if !git_text(git(editable), &["rev-parse", "--show-prefix"], None)?
        .trim()
        .is_empty()
    {
        return Err("Select the adapter repository root for review".into());
    }
    if git_config(editable, "core.sparseCheckout")?.as_deref() == Some("true") {
        return Err("Run adapter review from a full Git checkout".into());
    }
    let base = git_text(
        git(editable),
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ],
        None,
    )?;
    let base = base.trim();
    if !valid_sha(base) {
        return Err("Git did not resolve the adapter release commit".into());
    }
    let before = git_tree(editable, base)?;
    let (names, index_modes) = git_selection(editable)?;
    let use_index_modes =
        cfg!(not(unix)) || git_config(editable, "core.filemode")?.as_deref() == Some("false");
    let after = snapshot(
        editable,
        Some(&names),
        use_index_modes.then_some(&index_modes),
    )?;
    check_filters(editable, &after)?;

    let scratch = init_scratch()?;
    let root = &scratch.path;
    import(root, "baseline", &before)?;
    git_bytes(
        scratch_git(root),
        &["read-tree", "refs/heads/baseline"],
        None,
    )?;
    write_tree(root, &after)?;
    let autocrlf = git_config(editable, "core.autocrlf")?.unwrap_or_else(|| "false".to_owned());
    let eof = git_config(editable, "core.eol")?.unwrap_or_else(|| "native".to_owned());
    git_bytes(
        scratch_git(root),
        &[
            "-c",
            &format!("core.autocrlf={autocrlf}"),
            "-c",
            &format!("core.eol={eof}"),
            "-c",
            "core.filemode=true",
            "add",
            "--all",
            "--force",
            "--",
            ".",
        ],
        None,
    )?;
    // On Windows executable modes are recorded by Git instead of filesystem permissions.
    // Apply the captured modes to the scratch index only.
    if cfg!(not(unix)) {
        for file in &after {
            if file.executable {
                git_bytes(
                    scratch_git(root),
                    &["update-index", "--chmod=+x", "--", &file.path],
                    None,
                )?;
            }
        }
    }
    let candidate = git_text(scratch_git(root), &["write-tree"], None)?;
    mark_binary(root, &before, &after)?;
    compare(root, base, "refs/heads/baseline", candidate.trim())
}

/// Produces the same review after applying a queued patch to a destination tree.
/// The repository must be disposable since its local binary diff attributes may
/// be written to preserve the exact bytes of non-UTF-8 files.
pub fn review_git_trees(
    disposable_repo: &Path,
    base_sha: &str,
    new_tree_sha: &str,
) -> Result<Option<Review>, String> {
    if !valid_sha(base_sha) || !valid_sha(new_tree_sha) {
        return Err("Full commit and tree IDs are required to verify an adapter patch".into());
    }
    let before = git_tree(disposable_repo, base_sha)?;
    let after = git_tree(disposable_repo, new_tree_sha)?;
    mark_binary(disposable_repo, &before, &after)?;
    compare(disposable_repo, base_sha, base_sha, new_tree_sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_handles_binary_and_source_changes_without_unrelated_files() {
        let work = PrivateDirectory::create(&std::env::temp_dir()).unwrap();
        let editable = work.path.join("adapter");
        fs::create_dir_all(editable.join("src")).unwrap();
        fs::write(editable.join("src/old.rs"), b"old\r\n").unwrap();
        fs::write(editable.join("src/asset[1].dat"), b"\x80old").unwrap();
        let baseline = work.path.join("baseline");
        let base = "123456789abcdef0123456789abcdef012345678";
        record_baseline(&editable, &baseline, base).unwrap();
        fs::write(editable.join("src/secret.key"), b"private").unwrap();
        assert!(diff_baseline(&editable, &baseline).unwrap().is_none());
        fs::remove_file(editable.join("src/old.rs")).unwrap();
        fs::write(editable.join("src/new.rs"), b"new\r\n").unwrap();
        fs::write(editable.join("src/asset[1].dat"), b"\x80new").unwrap();
        record_baseline(&editable, &baseline, base).unwrap();
        let review = diff_baseline(&editable, &baseline).unwrap().unwrap();
        assert!(persisted_review_is_valid(&review));
        assert!(review.files.contains("A\tsrc/new.rs"));
        assert!(review.files.contains("D\tsrc/old.rs"));
        assert!(review.patch.contains("+new\r\n"));
        assert!(review.patch.contains("GIT binary patch"));
        assert!(!review.patch.contains("secret.key"));
    }

    #[test]
    fn git_checkout_ignores_checkout_crlf_and_preserves_the_real_index() {
        let work = init_scratch().unwrap();
        let root = &work.path;
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), b"before\r\n").unwrap();
        fs::write(root.join(".gitignore"), b"src/local.rs\n").unwrap();
        git_bytes(
            scratch_git(root),
            &["config", "core.autocrlf", "true"],
            None,
        )
        .unwrap();
        git_bytes(scratch_git(root), &["add", "."], None).unwrap();
        git_bytes(
            scratch_git(root),
            &[
                "-c",
                "user.name=Reviewer",
                "-c",
                "user.email=review@invalid.example",
                "commit",
                "--quiet",
                "-m",
                "start",
            ],
            None,
        )
        .unwrap();
        fs::write(root.join("src/local.rs"), b"not for review").unwrap();
        let origin = fs::read(root.join(".git/index")).unwrap();
        assert!(diff_git(root, "HEAD").unwrap().is_none());
        fs::write(root.join("src/lib.rs"), b"after\r\n").unwrap();
        let review = diff_git(root, "HEAD").unwrap().unwrap();
        assert_eq!(review.files.trim(), "M\tsrc/lib.rs");
        assert!(review.patch.contains("+after\n"));
        assert!(!review.patch.contains("local.rs"));
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), origin);
    }

    #[test]
    fn bare_submission_recreates_the_reviewed_patch() {
        let work = init_scratch().unwrap();
        let root = &work.path;
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/asset[1].dat"), b"\x80original").unwrap();
        fs::write(root.join("src/lib.rs"), b"baseline\n").unwrap();
        git_bytes(scratch_git(root), &["add", "."], None).unwrap();
        git_bytes(
            scratch_git(root),
            &[
                "-c",
                "user.name=Reviewer",
                "-c",
                "user.email=review@invalid.example",
                "commit",
                "--quiet",
                "-m",
                "start",
            ],
            None,
        )
        .unwrap();
        fs::write(root.join("src/asset[1].dat"), b"\x81update").unwrap();
        fs::write(root.join("src/lib.rs"), b"updated\n").unwrap();
        fs::write(root.join(".gitattributes"), b"src/lib.rs -diff\n").unwrap();
        let review = diff_git(root, "HEAD").unwrap().unwrap();
        assert!(review.patch.contains("GIT binary patch"));
        assert!(review.patch.contains("+updated\n"));

        let bare = PrivateDirectory::create(&std::env::temp_dir()).unwrap();
        git_bytes(
            scratch_git(&bare.path),
            &["init", "--bare", "--quiet", "--template="],
            None,
        )
        .unwrap();
        git_bytes(
            scratch_git(&bare.path),
            &["fetch", "--quiet", root.to_str().unwrap(), "HEAD"],
            None,
        )
        .unwrap();
        git_bytes(scratch_git(&bare.path), &["read-tree", &review.base], None).unwrap();
        git_bytes(
            scratch_git(&bare.path),
            &["apply", "--cached", "--binary", "--whitespace=nowarn", "--"],
            Some(review.patch.as_bytes()),
        )
        .unwrap();
        let tree = git_text(scratch_git(&bare.path), &["write-tree"], None).unwrap();
        let reproduced = review_git_trees(&bare.path, &review.base, tree.trim())
            .unwrap()
            .unwrap();
        assert_eq!(reproduced.patch, review.patch);
        assert_eq!(reproduced.files, review.files);
        assert_eq!(reproduced.id, review.id);
    }
}
