use adapter_review::{detect, queue};
use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use winio_adapter_review as adapter_review;

const HELP: &str = "\
winio-adapter-review finish-git ADAPTER_DIRECTORY BASE_REVISION [--studio-queue DIRECTORY]
winio-adapter-review record ADAPTER_DIRECTORY BASE_REVISION BASELINE_DIRECTORY
winio-adapter-review finish-copy ADAPTER_DIRECTORY BASELINE_DIRECTORY [--studio-queue DIRECTORY]
winio-adapter-review install-hook ADAPTER_DIRECTORY BASE_REVISION [--studio-queue DIRECTORY]
winio-adapter-review install-copy-hook ADAPTER_DIRECTORY BASELINE_DIRECTORY [--studio-queue DIRECTORY]
";

fn text(value: &OsStr) -> Result<&str, String> {
    value
        .to_str()
        .ok_or_else(|| "The revision must be Unicode.".into())
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(|error| error.to_string())
}

fn commit(root: &Path, revision: &OsStr) -> Result<String, String> {
    let revision = format!("{}^{{commit}}", text(revision)?);
    git(
        root,
        &["rev-parse", "--verify", "--end-of-options", &revision],
    )
}

fn shell_word(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn executable_command(value: &Path) -> Result<String, String> {
    let path = text(value.as_os_str())?;
    let path = if cfg!(windows) {
        path.trim_start_matches(r"\\?\").replace('\\', "/")
    } else {
        path.to_owned()
    };
    if path.contains(['\r', '\n']) {
        return Err("Hook paths cannot contain a line break.".into());
    }
    Ok(shell_word(&path))
}

fn install_hook(
    root: &Path,
    base: &OsStr,
    copy: bool,
    studio_queue: Option<&Path>,
) -> Result<(), String> {
    let actual = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    let repository = std::fs::canonicalize(git(root, &["rev-parse", "--show-toplevel"])?)
        .map_err(|error| error.to_string())?;
    let (verb, baseline) = if copy {
        let baseline = std::fs::canonicalize(Path::new(base)).map_err(|error| error.to_string())?;
        ("finish-copy", executable_command(&baseline)?)
    } else {
        if actual != repository {
            return Err(
                "Use install-copy-hook for adapters contained in another Git repository.".into(),
            );
        }
        ("finish-git", shell_word(&commit(root, base)?))
    };
    let directory = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    )?;
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = format!(
        "{} {verb} {} {baseline}",
        executable_command(&executable)?,
        executable_command(&actual)?,
    );
    if let Some(path) = studio_queue {
        if !path.is_absolute() {
            return Err("The Studio will-call directory must be an absolute path.".into());
        }
        command.push_str(&format!(" --studio-queue {}", executable_command(path)?));
    }
    let script = format!(
        "#!/bin/sh\n# Installed by winio-adapter-review.\nif [ -t 1 ] && ( : </dev/tty ) 2>/dev/null; then\n    exec {command} </dev/tty\nfi\nexec {command}\n"
    );
    let common = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if Path::new(&directory) != Path::new(&common).join("hooks") {
        return Err(format!(
            "The repository uses a custom hooks path. Add this command to its existing post-commit hook:\n{command}"
        ));
    }
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let path = Path::new(&directory).join("post-commit");
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o755);
    }
    let mut file = options.open(&path).map_err(|error| {
        format!(
            "{error}. To preserve an existing post-commit hook, add this command to it:\n{command}"
        )
    })?;
    file.write_all(script.as_bytes())
        .map_err(|error| error.to_string())?;
    println!("Adapter review hook installed at {}", path.display());
    Ok(())
}

fn display(review: Option<detect::Review>, studio_queue: Option<&Path>) -> Result<(), String> {
    let Some(review) = review else {
        println!("No adapter changes since the recorded baseline.");
        return Ok(());
    };
    println!(
        "Slint Winio Adapter {}\nGitHub destination {}\n\nChanged files\n{}\n\n{}",
        review.base,
        detect::DESTINATION,
        review.files,
        review.patch
    );
    if let Some(directory) = studio_queue {
        if queue::save(directory, &review)? {
            println!("{}", queue::REMINDER);
        }
    } else {
        println!("Submit these adapter changes back to improve next version");
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            print!("Press Enter to continue.");
            io::stdout().flush().map_err(|error| error.to_string())?;
            io::stdin()
                .read_line(&mut String::new())
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn run(args: Vec<OsString>) -> Result<(), String> {
    let [command, directory, baseline, options @ ..] = args.as_slice() else {
        return Err(HELP.into());
    };
    let root = Path::new(directory);
    match (text(command)?, options) {
        ("record", [target]) => {
            let rev = text(baseline)?;
            let base = if matches!(rev.len(), 40 | 64)
                && rev.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                rev.to_owned()
            } else {
                commit(root, baseline)?
            };
            detect::record_baseline(root, Path::new(target), &base)
        }
        ("finish-git" | "finish-copy" | "install-hook" | "install-copy-hook", options) => {
            let studio_queue = match options {
                [] => None,
                [flag, folder] if flag == "--studio-queue" => Some(PathBuf::from(folder)),
                _ => return Err(HELP.into()),
            };
            match text(command)? {
                "finish-git" => display(
                    detect::diff_git(root, text(baseline)?)?,
                    studio_queue.as_deref(),
                ),
                "finish-copy" => display(
                    detect::diff_baseline(root, Path::new(baseline))?,
                    studio_queue.as_deref(),
                ),
                verb => install_hook(
                    root,
                    baseline,
                    verb == "install-copy-hook",
                    studio_queue.as_deref(),
                ),
            }
        }
        _ => Err(HELP.into()),
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--help" {
        print!("{HELP}");
        return;
    }
    if let Err(error) = run(args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
