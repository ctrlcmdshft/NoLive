//! Resolve and fast-forward a trusted local checkout of this repository.
//!
//! Git is invoked directly, never through a shell. Signature checks pin
//! `/usr/bin/ssh-keygen` so a configured replacement cannot approve a commit.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

const SSH_KEYGEN: &str = "/usr/bin/ssh-keygen";

pub const TRUSTED_ORIGIN_URLS: &[&str] = &[
    "https://github.com/ctrlcmdshft/NoLive",
    "https://github.com/ctrlcmdshft/NoLive.git",
    "git@github.com:ctrlcmdshft/NoLive",
    "git@github.com:ctrlcmdshft/NoLive.git",
];

pub const PINNED_SIGNER_EMAIL: &str = "61129128+ctrlcmdshft@users.noreply.github.com";
pub const PINNED_SIGNER_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFzV6ziRYFAPl75JEio0r/POY4i2Cf1jCpWexuKC52i4";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, PartialEq, Eq)]
pub enum SyncStatus {
    UpToDate { short_sha: String },
    Updated { short_sha: String },
}

pub fn pinned_signer_line() -> String {
    format!("{PINNED_SIGNER_EMAIL} {PINNED_SIGNER_KEY}")
}

pub fn is_trusted_origin_url(url: &str) -> bool {
    TRUSTED_ORIGIN_URLS.contains(&url)
}

pub fn missing_checkout_message(path: &Path) -> String {
    format!(
        "NoLive source checkout was not found at {}\n\
Clone https://github.com/ctrlcmdshft/NoLive into ~/Developer/NoLive (or set NOLIVE_SOURCE_DIR) and run scripts/install.sh.",
        path.display()
    )
}

pub fn resolve_source_dir(
    source_env: Option<&str>,
    home: Option<&Path>,
) -> Result<PathBuf, String> {
    if let Some(raw) = source_env {
        return parse_source_override(raw);
    }
    let home = home.ok_or_else(|| "HOME environment variable is not set".to_owned())?;
    if !home.is_absolute() || home == Path::new("/") {
        return Err("HOME must be an absolute path other than /".to_owned());
    }
    validate_absolute_path(home, "HOME")?;
    Ok(home.join("Developer").join("NoLive"))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn source_dir_from_environment() -> Result<PathBuf, String> {
    let source = match std::env::var("NOLIVE_SOURCE_DIR") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("NOLIVE_SOURCE_DIR must be a non-empty absolute path".to_owned());
        }
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    resolve_source_dir(source.as_deref(), home.as_deref())
}

pub fn short_commit_sha(full: &str) -> Option<String> {
    if is_full_sha(full) {
        Some(full[..7].to_owned())
    } else {
        None
    }
}

pub fn validate_source_checkout(path: &Path) -> Result<(), String> {
    validate_absolute_path(path, "source checkout")?;
    if !path.exists() {
        return Err(missing_checkout_message(path));
    }
    if !path.is_dir() {
        return Err(format!(
            "NoLive source path is not a directory: {}",
            path.display()
        ));
    }

    let inside = match git_line(path, &["rev-parse", "--is-inside-work-tree"]) {
        Ok(value) => value,
        Err(_) => {
            return Err(format!("{} is not a git worktree", path.display()));
        }
    };
    if inside != "true" {
        return Err(format!("{} is not a git worktree", path.display()));
    }

    let url = match configured_origin_url(path) {
        Ok(url) => url,
        Err(_) => {
            return Err(
                "could not read the origin remote. nolive update only accepts the ctrlcmdshft/NoLive repository"
                    .to_owned(),
            );
        }
    };
    if !is_trusted_origin_url(&url) {
        return Err(untrusted_origin_message(&url));
    }

    let branch = match git_line(path, &["symbolic-ref", "--short", "HEAD"]) {
        Ok(branch) => branch,
        Err(_) => {
            return Err(
                "checkout must be on branch main (a detached HEAD is not accepted)".to_owned(),
            );
        }
    };
    if branch != "main" {
        return Err(format!(
            "checkout is on '{branch}', not main. nolive update only fast-forwards main"
        ));
    }

    let status = git_stdout(path, &["status", "--porcelain"])?;
    if !porcelain_is_clean(&status) {
        return Err(
            "checkout has uncommitted changes. Commit or stash them, then run nolive update again"
                .to_owned(),
        );
    }
    Ok(())
}

pub fn sync_trusted_checkout(path: &Path) -> Result<SyncStatus, String> {
    validate_source_checkout(path)?;
    fetch_origin(path)?;
    verify_origin_main(path)?;
    fast_forward_main(path)
}

fn parse_source_override(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("NOLIVE_SOURCE_DIR must be a non-empty absolute path".to_owned());
    }
    if raw.chars().any(|c| c.is_control()) {
        return Err("NOLIVE_SOURCE_DIR must be a non-empty absolute path".to_owned());
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(format!("NOLIVE_SOURCE_DIR must be an absolute path: {raw}"));
    }
    validate_absolute_path(&path, "NOLIVE_SOURCE_DIR")?;
    Ok(path)
}

fn validate_absolute_path(path: &Path, what: &str) -> Result<(), String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("{what} must be valid UTF-8"))?;
    if !path.is_absolute() || path == Path::new("/") {
        return Err(format!("{what} must be an absolute path other than /"));
    }
    if text.chars().any(|c| c.is_control()) {
        return Err(format!("{what} contains unsupported characters"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(format!("{what} must not contain .."));
    }
    Ok(())
}

fn untrusted_origin_message(found: &str) -> String {
    let shown = if found.len() <= 300 && !found.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        found
    } else {
        "unrecognized value"
    };
    format!(
        "origin remote URL is not the trusted NoLive repository\n\
Expected:\n\
  https://github.com/ctrlcmdshft/NoLive\n\
  https://github.com/ctrlcmdshft/NoLive.git\n\
  git@github.com:ctrlcmdshft/NoLive\n\
  git@github.com:ctrlcmdshft/NoLive.git\n\
Found: {shown}"
    )
}

fn is_full_sha(value: &str) -> bool {
    let bytes = value.as_bytes();
    (bytes.len() == 40 || bytes.len() == 64)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn porcelain_is_clean(stdout: &[u8]) -> bool {
    stdout.iter().all(|byte| matches!(byte, b'\n' | b'\r'))
}

fn one_git_line(stdout: &[u8]) -> Result<String, String> {
    let text =
        std::str::from_utf8(stdout).map_err(|_| "git output was not valid UTF-8".to_owned())?;
    let line = text.trim_end_matches(['\n', '\r']);
    if line.chars().any(|c| c == '\n' || c == '\r') {
        return Err("git output contained multiple lines".to_owned());
    }
    if line != line.trim() {
        return Err("git output contained unexpected whitespace".to_owned());
    }
    Ok(line.to_owned())
}

fn redact_git_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let has_userinfo = line.contains("://") && line.contains('@');
        if lower.contains("x-access-token")
            || lower.contains("ghp_")
            || lower.contains("github_pat_")
            || has_userinfo
        {
            out.push_str("[redacted git error]\n");
        } else {
            out.push_str(line);
        }
    }
    out
}

fn git_command(checkout: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(checkout)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_NAMESPACE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

fn git_output(checkout: &Path, args: &[&str]) -> Result<Output, String> {
    git_command(checkout)
        .args(args)
        .output()
        .map_err(|err| format!("failed to run git {}: {err}", args.join(" ")))
}

fn git_stdout(checkout: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git_output(checkout, args)?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = redact_git_text(&String::from_utf8_lossy(&output.stderr));
        let stderr = stderr.trim();
        if stderr.is_empty() {
            Err(format!("git {} failed", args.join(" ")))
        } else {
            Err(format!("git {} failed: {stderr}", args.join(" ")))
        }
    }
}

fn git_line(checkout: &Path, args: &[&str]) -> Result<String, String> {
    one_git_line(&git_stdout(checkout, args)?)
}

/// Reads `remote.origin.url` from the checkout config. `git remote get-url`
/// applies `url.*.insteadOf`, which can hide the configured URL behind
/// credentials, so the trust check uses the stored value.
fn configured_origin_url(checkout: &Path) -> Result<String, String> {
    let stdout = git_stdout(
        checkout,
        &["config", "--local", "--get-all", "remote.origin.url"],
    )?;
    let text =
        std::str::from_utf8(&stdout).map_err(|_| "origin URL was not valid UTF-8".to_owned())?;
    let lines: Vec<&str> = text
        .split(['\n', '\r'])
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() != 1 || lines[0] != lines[0].trim() {
        return Err("origin remote must have exactly one URL".to_owned());
    }
    Ok(lines[0].to_owned())
}

fn fetch_origin(checkout: &Path) -> Result<(), String> {
    let output = git_output(checkout, &["fetch", "origin"])?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = redact_git_text(&String::from_utf8_lossy(&output.stderr));
        let stderr = stderr.trim();
        if stderr.is_empty() {
            Err("git fetch origin failed".to_owned())
        } else {
            Err(format!("git fetch origin failed: {stderr}"))
        }
    }
}

fn verify_origin_main(checkout: &Path) -> Result<(), String> {
    verify_commit(checkout, "origin/main", &pinned_signer_line())
}

fn is_safe_revision(revision: &str) -> bool {
    !revision.is_empty()
        && !revision.starts_with('-')
        && !revision.contains("..")
        && revision
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '.' | '-'))
}

fn verify_commit(checkout: &Path, revision: &str, signer_line: &str) -> Result<(), String> {
    if !is_safe_revision(revision) {
        return Err("refusing to verify an unexpected git revision".to_owned());
    }
    let signers = AllowedSignersFile::create(signer_line)?;
    let keygen = Path::new(SSH_KEYGEN);
    if !keygen.is_file() {
        return Err("system ssh-keygen is not available at /usr/bin/ssh-keygen".to_owned());
    }
    let allowed = format!(
        "gpg.ssh.allowedSignersFile={}",
        signers.path_for_git_config()?
    );
    let output = git_command(checkout)
        .arg("-c")
        .arg("gpg.format=ssh")
        .arg("-c")
        .arg(format!("gpg.ssh.program={SSH_KEYGEN}"))
        .arg("-c")
        .arg(allowed)
        .arg("verify-commit")
        .arg(revision)
        .output()
        .map_err(|err| format!("failed to run git verify-commit: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = redact_git_text(&String::from_utf8_lossy(&output.stderr));
        let stderr = stderr.trim();
        if stderr.is_empty() {
            Err(format!(
                "SSH signature verification failed for {revision}. Refusing to update"
            ))
        } else {
            Err(format!(
                "SSH signature verification failed for {revision}. Refusing to update\n{stderr}"
            ))
        }
    }
}

fn parse_commit_sha(stdout: &[u8]) -> Result<String, String> {
    let line = one_git_line(stdout)?;
    if is_full_sha(&line) {
        Ok(line)
    } else {
        Err("git rev-parse did not return a commit SHA".to_owned())
    }
}

fn fast_forward_main(checkout: &Path) -> Result<SyncStatus, String> {
    let head = parse_commit_sha(&git_stdout(checkout, &["rev-parse", "HEAD"])?)?;
    let upstream = parse_commit_sha(&git_stdout(checkout, &["rev-parse", "origin/main"])?)?;
    if head == upstream {
        let short_sha =
            short_commit_sha(&head).ok_or_else(|| "origin/main is not a commit SHA".to_owned())?;
        return Ok(SyncStatus::UpToDate { short_sha });
    }

    let merged = git_output(checkout, &["merge", "--ff-only", "origin/main"])?;
    if !merged.status.success() {
        let stderr = redact_git_text(&String::from_utf8_lossy(&merged.stderr));
        let stderr = stderr.trim();
        if stderr.is_empty() {
            return Err(
                "cannot fast-forward main to origin/main. The histories have diverged. Refusing to reset"
                    .to_owned(),
            );
        }
        return Err(format!(
            "cannot fast-forward main to origin/main. The histories have diverged. Refusing to reset\n{stderr}"
        ));
    }

    let new_head = parse_commit_sha(&git_stdout(checkout, &["rev-parse", "HEAD"])?)?;
    if new_head != upstream {
        return Err(
            "fast-forward did not leave main at the verified origin/main commit. Refusing to continue"
                .to_owned(),
        );
    }
    let short_sha =
        short_commit_sha(&new_head).ok_or_else(|| "updated HEAD is not a commit SHA".to_owned())?;
    Ok(SyncStatus::Updated { short_sha })
}

struct AllowedSignersFile {
    path: PathBuf,
}

impl AllowedSignersFile {
    fn create(line: &str) -> Result<Self, String> {
        let bytes = signer_file_bytes(line)?;
        let path = allowed_signers_path()?;
        let file = Self { path };
        let mut handle = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file.path)
            .map_err(|err| format!("failed to create allowed signers file: {err}"))?;
        handle
            .write_all(&bytes)
            .map_err(|err| format!("failed to write allowed signers file: {err}"))?;
        handle
            .flush()
            .map_err(|err| format!("failed to write allowed signers file: {err}"))?;
        fs::set_permissions(&file.path, fs::Permissions::from_mode(0o600))
            .map_err(|err| format!("failed to restrict allowed signers file: {err}"))?;
        let mode = fs::metadata(&file.path)
            .map_err(|err| format!("failed to read allowed signers file: {err}"))?
            .permissions()
            .mode()
            & 0o777;
        if mode != 0o600 {
            return Err(format!(
                "allowed signers file mode is {mode:o}, expected 600"
            ));
        }
        Ok(file)
    }

    fn path_for_git_config(&self) -> Result<&str, String> {
        let text = self
            .path
            .to_str()
            .ok_or_else(|| "allowed signers path is not valid UTF-8".to_owned())?;
        if !text.starts_with('/')
            || text
                .chars()
                .any(|c| c.is_whitespace() || c == '=' || c.is_control())
        {
            return Err("refusing to use an unsafe allowed signers path".to_owned());
        }
        Ok(text)
    }
}

impl Drop for AllowedSignersFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn signer_file_bytes(line: &str) -> Result<Vec<u8>, String> {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err("allowed signer entry must be a single line".to_owned());
    }
    let mut bytes = trimmed.as_bytes().to_vec();
    bytes.push(b'\n');
    Ok(bytes)
}

fn allowed_signers_path() -> Result<PathBuf, String> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let name = format!(
        "nolive-allowed-signers-{}-{nanos}-{seq}",
        std::process::id()
    );
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("internal allowed signers name was not safe".to_owned());
    }
    let path = std::env::temp_dir().join(name);
    let text = path
        .to_str()
        .ok_or_else(|| "temp directory is not valid UTF-8".to_owned())?;
    if !text.starts_with('/')
        || text
            .chars()
            .any(|c| c.is_whitespace() || c == '=' || c.is_control())
    {
        return Err("temp directory is not safe for an allowed signers file".to_owned());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn assert_err_contains<T: std::fmt::Debug>(result: Result<T, String>, needle: &str) {
        let err = result.expect_err("expected an error");
        assert!(
            err.contains(needle),
            "error did not contain {needle:?}: {err}"
        );
    }

    #[test]
    fn accepts_only_the_four_origin_urls() {
        for url in TRUSTED_ORIGIN_URLS {
            assert!(is_trusted_origin_url(url), "{url}");
        }
        let rejected = [
            "",
            "https://github.com/ctrlcmdshft/NoLive/",
            "https://github.com/ctrlcmdshft/NoLive.git/",
            "https://github.com/ctrlcmdshft/NoLive.git.git",
            "http://github.com/ctrlcmdshft/NoLive.git",
            "https://github.com/ctrlcmdshft/nolive.git",
            "https://github.com/syscl/NoLive.git",
            "https://user:token@github.com/ctrlcmdshft/NoLive.git",
            "ssh://git@github.com/ctrlcmdshft/NoLive.git",
            "git://github.com/ctrlcmdshft/NoLive.git",
            "git@github.com:ctrlcmdshft/NoLive.git.extra",
            "https://github.com/ctrlcmdshft/NoLive.git\n",
            " https://github.com/ctrlcmdshft/NoLive.git",
            "file:///tmp/NoLive",
            "/tmp/NoLive",
            "HTTPS://github.com/ctrlcmdshft/NoLive.git",
        ];
        for url in rejected {
            assert!(!is_trusted_origin_url(url), "{url:?}");
        }
    }

    #[test]
    fn pinned_signer_line_is_the_published_key() {
        assert_eq!(
            pinned_signer_line(),
            "61129128+ctrlcmdshft@users.noreply.github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFzV6ziRYFAPl75JEio0r/POY4i2Cf1jCpWexuKC52i4"
        );
    }

    #[test]
    fn short_sha_uses_seven_hex_characters() {
        let full = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(short_commit_sha(full).as_deref(), Some("0123456"));
        assert!(short_commit_sha("0123456").is_none());
        assert!(short_commit_sha(&format!("{full}\n")).is_none());
        assert!(short_commit_sha("0123456789ABCDEF0123456789abcdef01234567").is_none());
    }

    #[test]
    fn resolves_source_dir_from_override_or_home() {
        let home = Path::new("/Users/chris");
        assert_eq!(
            resolve_source_dir(None, Some(home)).unwrap(),
            PathBuf::from("/Users/chris/Developer/NoLive")
        );
        assert_eq!(
            resolve_source_dir(Some("/opt/src/NoLive"), Some(home)).unwrap(),
            PathBuf::from("/opt/src/NoLive")
        );
        assert!(
            resolve_source_dir(Some(""), Some(home))
                .unwrap_err()
                .contains("non-empty absolute path")
        );
        assert!(
            resolve_source_dir(Some("Developer/NoLive"), Some(home))
                .unwrap_err()
                .contains("absolute path")
        );
        assert!(
            resolve_source_dir(Some("/tmp/../NoLive"), Some(home))
                .unwrap_err()
                .contains("..")
        );
        assert!(resolve_source_dir(Some("/"), Some(home)).is_err());
        assert!(resolve_source_dir(None, None).unwrap_err().contains("HOME"));
        assert!(resolve_source_dir(None, Some(Path::new("relative"))).is_err());
        assert!(resolve_source_dir(None, Some(Path::new("/"))).is_err());
    }

    #[test]
    fn missing_checkout_tells_the_user_to_clone_and_install() {
        let message = missing_checkout_message(Path::new("/Users/chris/Developer/NoLive"));
        assert!(message.contains("https://github.com/ctrlcmdshft/NoLive"));
        assert!(message.contains("~/Developer/NoLive"));
        assert!(message.contains("NOLIVE_SOURCE_DIR"));
        assert!(message.contains("scripts/install.sh"));
        let lower = message.to_ascii_lowercase();
        assert!(!lower.contains("curl"));
        assert!(!lower.contains("wget"));
        assert!(!message.contains("releases/download"));
    }

    #[test]
    fn allowed_signers_file_is_private_and_removed() {
        let line = pinned_signer_line();
        let file = AllowedSignersFile::create(&line).unwrap();
        let path = file.path.clone();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{line}\n"));
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn redacts_credential_material_in_git_errors() {
        let text =
            "failed https://x-access-token:secret@github.com/ctrlcmdshft/NoLive.git\nplain\n";
        let redacted = redact_git_text(text);
        assert!(!redacted.contains("secret"));
        assert!(!redacted.contains("x-access-token"));
        assert!(redacted.contains("plain"));
        assert!(redacted.contains("[redacted git error]"));
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("nolive-update-test-{}-{seq}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_AUTHOR_NAME", "NoLive Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "NoLive Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_identity(dir: &Path) {
        run_git(dir, &["config", "user.name", "NoLive Test"]);
        run_git(dir, &["config", "user.email", "test@example.com"]);
        run_git(dir, &["config", "commit.gpgsign", "false"]);
    }

    fn trusted_repo() -> TempDir {
        let dir = TempDir::new();
        run_git(&dir.0, &["init", "-b", "main"]);
        init_identity(&dir.0);
        fs::write(dir.0.join("README"), "test\n").unwrap();
        run_git(&dir.0, &["add", "README"]);
        run_git(&dir.0, &["commit", "-m", "initial"]);
        run_git(
            &dir.0,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/ctrlcmdshft/NoLive.git",
            ],
        );
        dir
    }

    #[test]
    fn validates_a_clean_main_checkout_and_rejects_the_rest() {
        let repo = trusted_repo();
        validate_source_checkout(&repo.0).unwrap();

        fs::write(repo.0.join("dirty"), "x\n").unwrap();
        assert_err_contains(validate_source_checkout(&repo.0), "uncommitted");
        fs::remove_file(repo.0.join("dirty")).unwrap();
        validate_source_checkout(&repo.0).unwrap();

        run_git(&repo.0, &["checkout", "-b", "other"]);
        assert_err_contains(validate_source_checkout(&repo.0), "not main");
        run_git(&repo.0, &["checkout", "main"]);

        run_git(&repo.0, &["checkout", "--detach"]);
        assert_err_contains(validate_source_checkout(&repo.0), "detached HEAD");
        run_git(&repo.0, &["checkout", "main"]);

        run_git(
            &repo.0,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/syscl/NoLive.git",
            ],
        );
        assert_err_contains(validate_source_checkout(&repo.0), "not the trusted");
        assert_err_contains(sync_trusted_checkout(&repo.0), "not the trusted");

        let missing = repo.0.join("missing");
        let err = validate_source_checkout(&missing).unwrap_err();
        assert!(err.contains("scripts/install.sh"));
        assert!(err.contains("https://github.com/ctrlcmdshft/NoLive"));

        let file = repo.0.join("README");
        assert_err_contains(validate_source_checkout(&file), "not a directory");

        let plain = TempDir::new();
        assert_err_contains(validate_source_checkout(&plain.0), "not a git worktree");
    }

    #[test]
    fn fast_forward_updates_and_divergence_does_not_reset() {
        let root = TempDir::new();
        let bare = root.0.join("origin.git");
        let first = root.0.join("first");
        let second = root.0.join("second");
        fs::create_dir(&first).unwrap();
        run_git(
            &root.0,
            &["init", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        run_git(&first, &["init", "-b", "main"]);
        init_identity(&first);
        run_git(&first, &["remote", "add", "origin", bare.to_str().unwrap()]);
        fs::write(first.join("README"), "one\n").unwrap();
        run_git(&first, &["add", "README"]);
        run_git(&first, &["commit", "-m", "one"]);
        run_git(&first, &["push", "origin", "main"]);
        run_git(
            &root.0,
            &["clone", bare.to_str().unwrap(), second.to_str().unwrap()],
        );
        init_identity(&second);

        fs::write(first.join("README"), "two\n").unwrap();
        run_git(&first, &["add", "README"]);
        run_git(&first, &["commit", "-m", "two"]);
        run_git(&first, &["push", "origin", "main"]);

        fetch_origin(&second).unwrap();
        match fast_forward_main(&second).unwrap() {
            SyncStatus::Updated { short_sha } => {
                assert_eq!(short_sha.len(), 7);
                let head = git_line(&second, &["rev-parse", "HEAD"]).unwrap();
                assert!(head.starts_with(&short_sha));
            }
            other => panic!("expected an update, got {other:?}"),
        }
        match fast_forward_main(&second).unwrap() {
            SyncStatus::UpToDate { short_sha } => assert_eq!(short_sha.len(), 7),
            other => panic!("expected up to date, got {other:?}"),
        }

        fs::write(second.join("README"), "local\n").unwrap();
        run_git(&second, &["add", "README"]);
        run_git(&second, &["commit", "-m", "local"]);
        let before = git_line(&second, &["rev-parse", "HEAD"]).unwrap();
        fs::write(first.join("README"), "remote\n").unwrap();
        run_git(&first, &["add", "README"]);
        run_git(&first, &["commit", "-m", "remote"]);
        run_git(&first, &["push", "origin", "main"]);
        fetch_origin(&second).unwrap();
        let err = fast_forward_main(&second).unwrap_err();
        assert!(err.contains("Refusing to reset"), "{err}");
        assert_eq!(git_line(&second, &["rev-parse", "HEAD"]).unwrap(), before);
    }

    #[test]
    fn signature_check_accepts_only_the_configured_signer() {
        let root = TempDir::new();
        let repo = root.0.join("repo");
        let key = root.0.join("id_ed25519");
        fs::create_dir(&repo).unwrap();
        let keygen = Command::new(SSH_KEYGEN)
            .args([
                "-q",
                "-t",
                "ed25519",
                "-N",
                "",
                "-C",
                "tester@example.com",
                "-f",
            ])
            .arg(&key)
            .output()
            .expect("ssh-keygen");
        assert!(
            keygen.status.success(),
            "{}",
            String::from_utf8_lossy(&keygen.stderr)
        );
        let public = fs::read_to_string(key.with_extension("pub")).unwrap();
        let mut parts = public.split_whitespace();
        let key_type = parts.next().unwrap();
        let key_data = parts.next().unwrap();
        let signer_line = format!("tester@example.com {key_type} {key_data}");

        run_git(&repo, &["init", "-b", "main"]);
        run_git(&repo, &["config", "user.name", "NoLive Test"]);
        run_git(&repo, &["config", "user.email", "tester@example.com"]);
        run_git(&repo, &["config", "gpg.format", "ssh"]);
        run_git(&repo, &["config", "gpg.ssh.program", SSH_KEYGEN]);
        run_git(&repo, &["config", "user.signingkey", key.to_str().unwrap()]);
        run_git(&repo, &["config", "commit.gpgsign", "true"]);
        fs::write(repo.join("README"), "signed\n").unwrap();
        run_git(&repo, &["add", "README"]);
        let commit = Command::new("git")
            .current_dir(&repo)
            .args(["commit", "-m", "signed"])
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_AUTHOR_NAME", "NoLive Test")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "NoLive Test")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .output()
            .unwrap();
        assert!(
            commit.status.success(),
            "{}",
            String::from_utf8_lossy(&commit.stderr)
        );
        run_git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);

        verify_commit(&repo, "origin/main", &signer_line).unwrap();
        assert_err_contains(
            verify_commit(&repo, "origin/main", &pinned_signer_line()),
            "SSH signature verification failed",
        );

        let unsigned = trusted_repo();
        run_git(
            &unsigned.0,
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        );
        assert_err_contains(
            verify_origin_main(&unsigned.0),
            "SSH signature verification failed",
        );
    }
}
