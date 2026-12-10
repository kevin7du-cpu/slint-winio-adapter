//! Submit an approved adapter patch to a review branch in the public adapter repository.

use crate::adapter_review::detect::{DESTINATION, Review, review_git_trees};
use crate::adapter_review::queue;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const REPOSITORY: &str = "kevin7du-cpu/slint-winio-adapter";
const GITHUB_API: &str = "https://api.github.com";

pub enum Outcome {
    Submitted(String),
    Changed(Review),
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("winio-review-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).map_err(|error| error.to_string())?;
        Ok(Self(path))
    }

    fn git_remote(&self, args: &[&str], token: &str) -> Result<String, String> {
        let config = self.0.join("empty-git-config");
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&config)
            .map_err(|error| error.to_string())?;
        let basic = STANDARD.encode(format!("x-access-token:{token}"));
        let mut command = tool("git", &self.0);
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", config)
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_SSL_NO_VERIFY")
            .env_remove("GIT_TRACE")
            .env_remove("GIT_TRACE_PACKET")
            .env_remove("GIT_TRACE_CURL")
            .env_remove("GIT_CURL_VERBOSE")
            .env_remove("GIT_TRACE2_ENV_VARS")
            .env_remove("GIT_TRACE2_CONFIG_PARAMS")
            .env("GIT_ALLOW_PROTOCOL", "https")
            .env("GIT_CONFIG_COUNT", "4")
            .env("GIT_CONFIG_KEY_0", "http.https://github.com/.extraHeader")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: Basic {basic}"),
            )
            .env("GIT_CONFIG_KEY_1", "http.followRedirects")
            .env("GIT_CONFIG_VALUE_1", "false")
            .env("GIT_CONFIG_KEY_2", "http.lowSpeedLimit")
            .env("GIT_CONFIG_VALUE_2", "1024")
            .env("GIT_CONFIG_KEY_3", "http.lowSpeedTime")
            .env("GIT_CONFIG_VALUE_3", "30")
            .args(args);
        run(command, None, "GitHub Git")
    }

    fn git(&self, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
        let mut command = tool("git", &self.0);
        command.args([
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.safecrlf=false",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.quotepath=true",
            "-c",
            "color.ui=false",
            "-c",
            "diff.algorithm=myers",
        ]);
        command.args(args);
        run(command, input, "Git")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tool(name: &str, directory: &Path) -> Command {
    let mut command = Command::new(name);
    command.current_dir(directory);
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(variable);
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

fn run(mut command: Command, input: Option<&[u8]>, label: &str) -> Result<String, String> {
    if input.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{label}: {error}"))?;
    let pipe = child.stdin.take();
    let (output, sent) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || match (pipe, input) {
            (Some(mut stdin), Some(bytes)) => stdin.write_all(bytes),
            _ => Ok(()),
        });
        let output = child.wait_with_output();
        (output, writer.join())
    });
    let output = output.map_err(|error| format!("{label}: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim().chars().take(3000).collect::<String>();
        return Err(format!("{label}: {detail}"));
    }
    sent.map_err(|_| format!("{label}: Could not send the request."))?
        .map_err(|error| format!("{label}: {error}"))?;
    String::from_utf8(output.stdout).map_err(|error| format!("{label}: {error}"))
}

fn credentials(scratch: &Scratch) -> Result<String, String> {
    let input = format!("protocol=https\nhost=github.com\npath={REPOSITORY}.git\n\n");
    let output = scratch
        .git(&["credential", "fill"], Some(input.as_bytes()))
        .map_err(|_| {
            "Sign in to GitHub with the configured Git credential helper and try again.".to_owned()
        })?;
    let token = output
        .lines()
        .find_map(|line| line.strip_prefix("password="))
        .filter(|token| {
            !token.is_empty()
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\'))
        })
        .ok_or("The Git credential helper did not supply a GitHub credential.")?;
    Ok(token.to_owned())
}

fn github(
    scratch: &Scratch,
    token: &str,
    method: &str,
    path: &str,
    value: Option<Value>,
) -> Result<Value, String> {
    let url = format!("{GITHUB_API}{path}");
    let config = format!("header = \"Authorization: Bearer {token}\"\n");
    let mut command = tool("curl", &scratch.0);
    command.args([
        "-q",
        "--silent",
        "--show-error",
        "--fail-with-body",
        "--connect-timeout",
        "12",
        "--max-time",
        "35",
        "--max-filesize",
        "2097152",
        "--config",
        "-",
        "--request",
        method,
        "--header",
        "Accept: application/vnd.github+json",
        "--header",
        "X-GitHub-Api-Version: 2022-11-28",
        "--url",
        &url,
    ]);
    let payload = scratch.0.join("request.json");
    if let Some(value) = value {
        std::fs::write(&payload, value.to_string()).map_err(|error| error.to_string())?;
        command.args([
            "--header",
            "Content-Type: application/json",
            "--data-binary",
            "@request.json",
        ]);
    }
    let result = run(command, Some(config.as_bytes()), "GitHub");
    if payload.is_file() {
        let _ = std::fs::remove_file(&payload);
    }
    serde_json::from_str(&result?).map_err(|error| format!("Invalid GitHub response: {error}"))
}

fn fetch(scratch: &Scratch, url: &str, reference: &str, token: &str) -> Result<String, String> {
    scratch.git_remote(
        &["fetch", "--quiet", "--no-tags", "--depth=2", url, reference],
        token,
    )?;
    Ok(scratch
        .git(&["rev-parse", "FETCH_HEAD"], None)?
        .trim()
        .to_owned())
}

fn validate_commit(scratch: &Scratch, tip: &str, review: &Review) -> Result<(), String> {
    let parent = scratch.git(&["rev-parse", &format!("{tip}^")], None)?;
    let actual = review_git_trees(&scratch.0, parent.trim(), tip)?
        .ok_or("The GitHub submission branch has no adapter changes.")?;
    if actual.patch != review.patch || actual.files.trim_end() != review.files.trim_end() {
        return Err("The GitHub submission branch differs from the approved patch.".into());
    }
    Ok(())
}

struct Pull {
    url: String,
    sha: String,
    number: u64,
    merged: bool,
}

fn existing_pull(scratch: &Scratch, token: &str, branch: &str) -> Result<Option<Pull>, String> {
    let query = format!(
        "/repos/{REPOSITORY}/pulls?state=all&head=kevin7du-cpu:{}&base=main&per_page=5",
        branch.replace('/', "%2F")
    );
    let result = github(scratch, token, "GET", &query, None)?;
    let entries = result
        .as_array()
        .ok_or("GitHub did not return pull requests.")?;
    match entries.as_slice() {
        [] => Ok(None),
        [entry] => {
            if entry["head"]["ref"].as_str() != Some(branch)
                || entry["base"]["repo"]["full_name"].as_str() != Some(REPOSITORY)
            {
                return Err(
                    "GitHub returned a pull request with an unexpected source or destination."
                        .into(),
                );
            }
            let number = entry["number"]
                .as_u64()
                .ok_or("The GitHub pull request number is missing.")?;
            let sha = entry["head"]["sha"]
                .as_str()
                .ok_or("The GitHub pull request commit is missing.")?;
            let merged = entry["merged_at"].as_str().is_some();
            if entry["state"].as_str() == Some("closed") && !merged {
                return Err(format!(
                    "Pull request #{number} was closed without merging. The review is still queued."
                ));
            }
            Ok(Some(Pull {
                url: format!("{DESTINATION}/pull/{number}"),
                sha: sha.to_owned(),
                number,
                merged,
            }))
        }
        _ => Err("GitHub returned more than one matching pull request.".into()),
    }
}

fn verify_merge_base(scratch: &Scratch, token: &str, tip: &str, base: &str) -> Result<(), String> {
    let compare = github(
        scratch,
        token,
        "GET",
        &format!("/repos/{REPOSITORY}/compare/main...{tip}?per_page=1"),
        None,
    )?;
    if compare["merge_base_commit"]["sha"].as_str() != Some(base)
        || compare["ahead_by"].as_u64() != Some(1)
    {
        return Err(
            "The proposed GitHub pull request has changed. The reviewed patch is still queued."
                .into(),
        );
    }
    Ok(())
}

fn verify_pull(
    scratch: &Scratch,
    url: &str,
    pull: &Pull,
    token: &str,
    approved: &Review,
) -> Result<(), String> {
    let head = fetch(
        scratch,
        url,
        &format!("refs/pull/{}/head", pull.number),
        token,
    )?;
    if head != pull.sha {
        return Err("The GitHub pull request head changed during verification.".into());
    }
    validate_commit(scratch, &head, approved)?;
    if !pull.merged {
        let parent = scratch.git(&["rev-parse", &format!("{head}^")], None)?;
        verify_merge_base(scratch, token, &head, parent.trim())?;
    }
    Ok(())
}

enum Stage {
    Ready { tree: String },
    Changed(Review),
}

fn stage(scratch: &Scratch, head: &str, approved: &Review) -> Result<Stage, String> {
    scratch.git(&["read-tree", head], None)?;
    scratch
        .git(&["apply", "--cached", "--binary", "--whitespace=nowarn", "-"], Some(approved.patch.as_bytes()))
        .map_err(|error| format!("The approved patch cannot be applied to current main. Refresh the adapter working copy and review again. {error}"))?;
    let tree = scratch.git(&["write-tree"], None)?.trim().to_owned();
    let proposed = review_git_trees(&scratch.0, head, &tree)?
        .ok_or("There are no new adapter changes to submit against current main.")?;
    if proposed.patch != approved.patch || proposed.files.trim_end() != approved.files.trim_end() {
        return Ok(Stage::Changed(proposed));
    }

    Ok(Stage::Ready { tree })
}

pub fn submit(approved: &Review) -> Result<Outcome, String> {
    queue::check(approved)?;
    let scratch = Scratch::new()?;
    scratch.git(&["init", "--bare", "--quiet", "--template="], None)?;
    let token = credentials(&scratch)?;
    let endpoint = format!("/repos/{REPOSITORY}");
    let repo = github(&scratch, &token, "GET", &endpoint, None)?;
    if repo["full_name"].as_str() != Some(REPOSITORY)
        || repo["visibility"].as_str() != Some("public")
        || repo["default_branch"].as_str() != Some("main")
        || repo["permissions"]["push"].as_bool() != Some(true)
        || repo["archived"].as_bool() != Some(false)
    {
        return Err(
            "The public slint-winio-adapter repository must be available with contributor write access."
                .into(),
        );
    }

    let url = format!("{DESTINATION}.git");
    let branch = format!("codex/winio-review-{}", approved.id);
    if let Some(pull) = existing_pull(&scratch, &token, &branch)? {
        verify_pull(&scratch, &url, &pull, &token, approved)?;
        return Ok(Outcome::Submitted(pull.url));
    }

    let remote_branch = format!("refs/heads/{branch}");
    let existing = scratch.git_remote(&["ls-remote", "--refs", &url, &remote_branch], &token)?;
    let tip = if existing.trim().is_empty() {
        let main = fetch(&scratch, &url, "refs/heads/main", &token)?;
        let tree = match stage(&scratch, &main, approved)? {
            Stage::Ready { tree } => tree,
            Stage::Changed(review) => return Ok(Outcome::Changed(review)),
        };
        let account = github(&scratch, &token, "GET", "/user", None)?;
        let name = account["login"]
            .as_str()
            .ok_or("GitHub did not identify the contributor.")?;
        let user_id = account["id"]
            .as_u64()
            .ok_or("The GitHub account ID is missing.")?;
        let author = format!("{user_id}+{name}@users.noreply.github.com");
        let name = format!("user.name={name}");
        let email = format!("user.email={author}");
        let heading = "Review Winio adapter changes";
        let commit = scratch.git(
            &[
                "-c",
                &name,
                "-c",
                &email,
                "commit-tree",
                &tree,
                "-p",
                &main,
                "-m",
                heading,
            ],
            None,
        )?;
        let tip = commit.trim().to_owned();
        validate_commit(&scratch, &tip, approved)?;
        let latest =
            scratch.git_remote(&["ls-remote", "--refs", &url, "refs/heads/main"], &token)?;
        if latest.split_whitespace().next() != Some(main.as_str()) {
            return Err(
                "GitHub main changed before upload. Submit again to refresh the comparison.".into(),
            );
        }
        let lease = format!("--force-with-lease={remote_branch}:");
        let refspec = format!("{tip}:{remote_branch}");
        if let Err(error) =
            scratch.git_remote(&["push", "--porcelain", &lease, &url, &refspec], &token)
        {
            let pushed =
                scratch.git_remote(&["ls-remote", "--refs", &url, &remote_branch], &token)?;
            if pushed.split_whitespace().next() != Some(tip.as_str()) {
                return Err(error);
            }
        }
        tip
    } else {
        let tip = fetch(&scratch, &url, &remote_branch, &token)?;
        validate_commit(&scratch, &tip, approved)?;
        tip
    };

    let parent = scratch.git(&["rev-parse", &format!("{tip}^")], None)?;
    verify_merge_base(&scratch, &token, &tip, parent.trim())?;
    let body = format!(
        "Reviewed adapter changes. The working copy started from {}.",
        approved.base
    );
    let creation = github(
        &scratch,
        &token,
        "POST",
        &format!("{endpoint}/pulls"),
        Some(json!({
            "title": "Review Winio adapter changes",
            "body": body,
            "head": branch,
            "base": "main"
        })),
    );
    let found = existing_pull(&scratch, &token, &branch)?;
    let Some(pull) = found else {
        creation?;
        return Err(
            "GitHub has not confirmed the pull request. The reviewed patch is still pending."
                .into(),
        );
    };
    if pull.sha != tip {
        return Err("The GitHub pull request head does not match the uploaded patch.".into());
    }
    verify_pull(&scratch, &url, &pull, &token, approved)?;
    Ok(Outcome::Submitted(pull.url))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(scratch: &Scratch, tree: &str, parent: Option<&str>) -> String {
        let mut args = vec![
            "-c",
            "user.name=Adapter Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit-tree",
            tree,
            "-m",
            "Synthetic winio review",
        ];
        if let Some(parent) = parent {
            args.extend(["-p", parent]);
        }
        scratch.git(&args, None).unwrap().trim().to_owned()
    }

    fn file_in_index(scratch: &Scratch, file: &str, text: &[u8]) -> String {
        let id = scratch
            .git(&["hash-object", "-w", "--stdin"], Some(text))
            .unwrap();
        let entry = format!("100644,{},{}", id.trim(), file);
        scratch
            .git(&["update-index", "--add", "--cacheinfo", &entry], None)
            .unwrap();
        scratch
            .git(&["write-tree"], None)
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    fn exact_reviewed_patch_can_be_pushed_to_a_throwaway_review_branch() {
        let scratch = Scratch::new().unwrap();
        let destination = Scratch::new().unwrap();
        for repo in [&scratch, &destination] {
            repo.git(&["init", "--bare", "--quiet", "--template="], None)
                .unwrap();
        }
        let base_tree = file_in_index(&scratch, "src/lib.rs", b"const VALUE: i32 = 1;\n");
        let base = commit(&scratch, &base_tree, None);
        let edited_tree = file_in_index(&scratch, "src/lib.rs", b"const VALUE: i32 = 2;\n");
        let review = review_git_trees(&scratch.0, &base, &edited_tree)
            .unwrap()
            .unwrap();

        scratch.git(&["read-tree", &base], None).unwrap();
        let current = file_in_index(&scratch, "README.md", b"Unrelated documentation\n");
        let main = commit(&scratch, &current, Some(&base));
        let Stage::Ready { tree } = stage(&scratch, &main, &review).unwrap() else {
            panic!("The unrelated README changed the candidate patch");
        };
        let tip = commit(&scratch, &tree, Some(&main));
        validate_commit(&scratch, &tip, &review).unwrap();

        let destination_path = destination.0.to_str().unwrap();
        let branch = "refs/heads/codex/adapter-review-fixture";
        let reference = format!("{tip}:{branch}");
        scratch
            .git(&["push", "--quiet", destination_path, &reference], None)
            .unwrap();
        let received = destination.git(&["rev-parse", branch], None).unwrap();
        assert_eq!(received.trim(), tip);
        validate_commit(&destination, &tip, &review).unwrap();
    }
}
