use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

pub use crate::install_path::BUNDLE_ID;

pub const AGENT_LABEL: &str = BUNDLE_ID;

const LEGACY_AGENT_LABELS: &[&str] = &["io.nolive.agent", "io.nolive.app"];
const LEGACY_CACHE_NAME: &str = "io.nolive.app";
const LEGACY_LOG_NAMES: &[&str] = &["io.nolive.agent.log", "io.nolive.app.log"];
const LOG_NAME: &str = "NoLive.log";

fn home_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .ok_or_else(|| "HOME environment variable is not set".to_owned())?;
    let path = PathBuf::from(&home);
    if !path.is_absolute() || path == Path::new("/") {
        return Err("HOME must be an absolute path other than /".to_owned());
    }
    Ok(path)
}

pub fn plist_path() -> Result<PathBuf, String> {
    Ok(home_dir()?
        .join("Library/LaunchAgents")
        .join(format!("{AGENT_LABEL}.plist")))
}

pub fn log_path() -> Result<PathBuf, String> {
    Ok(home_dir()?.join("Library/Logs").join(LOG_NAME))
}

fn legacy_plist_path(label: &str) -> Result<PathBuf, String> {
    Ok(home_dir()?
        .join("Library/LaunchAgents")
        .join(format!("{label}.plist")))
}

pub fn is_installed() -> bool {
    plist_path().map(|p| p.exists()).unwrap_or(false)
}

fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

fn service_target(label: &str) -> String {
    format!("gui/{}/{label}", current_uid())
}

// launchctl print succeeds for registered jobs even after their process exits.
// Nested resource groups have their own, more deeply indented state fields.
fn job_running(report: &str) -> bool {
    report.lines().any(|line| line == "\tstate = running")
}

pub fn is_running() -> bool {
    let target = service_target(AGENT_LABEL);
    Command::new("/bin/launchctl")
        .args(["print", &target])
        .output()
        .is_ok_and(|out| out.status.success() && job_running(&String::from_utf8_lossy(&out.stdout)))
}

fn launchctl(args: &[&str]) -> bool {
    Command::new("/bin/launchctl")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn is_loaded() -> bool {
    let target = service_target(AGENT_LABEL);
    launchctl(&["print", &target])
}

pub fn kickstart_if_loaded() -> bool {
    if !is_loaded() {
        return false;
    }
    let target = service_target(AGENT_LABEL);
    launchctl(&["kickstart", "-k", &target])
}

pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Extracts `--exclude <BUNDLE_ID>` values recorded in a LaunchAgent plist.
/// Values that are not safe bundle identifiers are dropped.
pub fn extract_excluded_bundles_from_plist(xml: &str) -> Vec<String> {
    let Some(key_pos) = xml.find("<key>ProgramArguments</key>") else {
        return Vec::new();
    };
    let after_key = &xml[key_pos..];
    let Some(arr_start) = after_key.find("<array>") else {
        return Vec::new();
    };
    let after_arr = &after_key[arr_start + "<array>".len()..];
    let Some(arr_end) = after_arr.find("</array>") else {
        return Vec::new();
    };
    let body = &after_arr[..arr_end];

    let mut args = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<string>") {
        let content = &rest[start + "<string>".len()..];
        let Some(end) = content.find("</string>") else {
            break;
        };
        args.push(xml_unescape(&content[..end]));
        rest = &content[end + "</string>".len()..];
    }

    let mut excluded = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--exclude"
            && let Some(bundle_id) = args.get(i + 1)
            && crate::install_path::is_safe_bundle_id(bundle_id)
            && !excluded.iter().any(|b| b == bundle_id)
        {
            excluded.push(bundle_id.clone());
            i += 2;
            continue;
        }
        i += 1;
    }
    excluded
}

pub fn read_installed_excluded_bundles() -> Vec<String> {
    let Ok(path) = plist_path() else {
        return Vec::new();
    };
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return Vec::new();
    };
    if !meta.is_file() {
        return Vec::new();
    }
    fs::read_to_string(path)
        .ok()
        .map(|xml| extract_excluded_bundles_from_plist(&xml))
        .unwrap_or_default()
}

fn wait_until_unloaded() {
    for _ in 0..20 {
        if !is_loaded() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn path_is_safe_text(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    text.starts_with('/') && text.chars().all(|c| c >= ' ' && c != '\u{7f}')
}

pub(crate) fn executable_is_app_binary(path: &Path) -> bool {
    path.is_absolute()
        && path_is_safe_text(path)
        && crate::install_path::app_bundle_containing(path).is_some()
}

pub fn render_plist(exec_path: &Path, daemon_args: &[String], log_file: &Path) -> String {
    let mut program_args = String::new();
    program_args.push_str(&format!(
        "        <string>{}</string>\n",
        xml_escape(&exec_path.to_string_lossy())
    ));
    program_args.push_str("        <string>daemon</string>\n");
    for arg in daemon_args {
        program_args.push_str(&format!("        <string>{}</string>\n", xml_escape(arg)));
    }

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{program_args}    </array>
    <key>LimitLoadToSessionType</key>
    <array>
        <string>Aqua</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>StandardErrorPath</key>
    <string>{log}</string>
    <key>StandardOutPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        label = AGENT_LABEL,
        program_args = program_args,
        log = xml_escape(&log_file.to_string_lossy()),
    )
}

fn remove_symlink_or_tree(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        let _ = fs::remove_file(path);
        return;
    }
    if meta.is_dir() {
        let _ = fs::remove_dir_all(path);
    }
}

fn remove_known_cache(path: &Path) -> Result<(), String> {
    let home = home_dir()?;
    let allowed = [
        home.join("Library/Caches").join(BUNDLE_ID),
        home.join("Library/Caches").join(LEGACY_CACHE_NAME),
    ];
    if !allowed.iter().any(|candidate| candidate == path) {
        return Err(format!(
            "refusing to remove unexpected cache path {}",
            path.display()
        ));
    }
    remove_symlink_or_tree(path);
    Ok(())
}

fn remove_known_file(path: &Path, allowed: &[PathBuf]) -> Result<(), String> {
    if !allowed.iter().any(|candidate| candidate == path) {
        return Err(format!(
            "refusing to remove unexpected path {}",
            path.display()
        ));
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.is_file() || meta.file_type().is_symlink() {
        fs::remove_file(path).map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn migrate_support_files() -> Result<(), String> {
    let home = home_dir()?;
    let caches = home.join("Library/Caches");
    let new_cache = caches.join(BUNDLE_ID);
    let old_cache = caches.join(LEGACY_CACHE_NAME);
    if fs::symlink_metadata(&old_cache)
        .map(|meta| meta.is_dir() && !meta.file_type().is_symlink())
        .unwrap_or(false)
        && !new_cache.exists()
    {
        let _ = fs::create_dir_all(&caches);
        let _ = fs::rename(&old_cache, &new_cache);
    }
    if fs::symlink_metadata(&old_cache).is_ok() {
        remove_known_cache(&old_cache)?;
    }

    let logs = home.join("Library/Logs");
    let new_log = logs.join(LOG_NAME);
    for name in LEGACY_LOG_NAMES {
        let old_log = logs.join(name);
        if fs::symlink_metadata(&old_log)
            .map(|meta| meta.is_file())
            .unwrap_or(false)
            && !new_log.exists()
        {
            let _ = fs::rename(&old_log, &new_log);
        }
        if fs::symlink_metadata(&old_log).is_ok() {
            remove_known_file(&old_log, &[logs.join(name)])?;
        }
    }
    Ok(())
}

pub fn retire_legacy_agents() -> Result<(), String> {
    for label in LEGACY_AGENT_LABELS {
        let target = service_target(label);
        let _ = launchctl(&["disable", &target]);
        let _ = launchctl(&["bootout", &target]);
        let plist = legacy_plist_path(label)?;
        if fs::symlink_metadata(&plist).is_ok() {
            remove_symlink_or_tree(&plist);
            if plist.exists() {
                return Err(format!("failed to remove {}", plist.display()));
            }
        }
    }
    Ok(())
}

pub fn install(exec_path: &Path, daemon_args: &[String]) -> Result<PathBuf, String> {
    if !executable_is_app_binary(exec_path) {
        return Err("LaunchAgent executable must be NoLive.app/Contents/MacOS/nolive".to_owned());
    }
    let exec_text = exec_path
        .to_str()
        .ok_or_else(|| "executable path is not valid UTF-8".to_owned())?;
    for arg in daemon_args {
        if arg.chars().any(|c| c < ' ' || c == '\u{7f}') {
            return Err("daemon arguments contain unsupported characters".to_owned());
        }
    }

    retire_legacy_agents()?;
    migrate_support_files()?;

    let plist = plist_path()?;
    let log = log_path()?;
    if let Some(parent) = plist.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    if let Some(parent) = log.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let log_text = log
        .to_str()
        .ok_or_else(|| "log path is not valid UTF-8".to_owned())?;
    let content = render_plist(Path::new(exec_text), daemon_args, Path::new(log_text));
    let tmp = plist.with_extension("plist.tmp");
    fs::write(&tmp, content).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &plist).map_err(|e| format!("failed to install {}: {e}", plist.display()))?;

    let uid = current_uid();
    let domain = format!("gui/{uid}");
    let service = format!("{domain}/{AGENT_LABEL}");

    let _ = launchctl(&["enable", &service]);
    let _ = launchctl(&["bootout", &service]);

    let status = Command::new("/bin/launchctl")
        .args(["bootstrap", &domain])
        .arg(&plist)
        .stdout(Stdio::null())
        .status()
        .map_err(|e| format!("failed to run launchctl bootstrap: {e}"))?;
    if !status.success() {
        return Err(format!(
            "launchctl bootstrap failed with status {status} (plist written to {})",
            plist.display()
        ));
    }
    Ok(plist)
}

/// Stops and disables the LaunchAgent without removing its plist or restoring defaults.
/// Returns `Ok(true)` if the daemon was running, `Ok(false)` if already stopped.
pub fn stop() -> Result<bool, String> {
    let was_running = is_loaded();
    let service = service_target(AGENT_LABEL);
    let _ = launchctl(&["disable", &service]);
    let _ = launchctl(&["bootout", &service]);
    wait_until_unloaded();
    Ok(was_running)
}

pub fn uninstall() -> Result<Option<PathBuf>, String> {
    let plist = plist_path()?;
    let service = service_target(AGENT_LABEL);
    let _ = launchctl(&["bootout", &service]);
    let _ = launchctl(&["disable", &service]);
    wait_until_unloaded();
    retire_legacy_agents()?;

    let home = home_dir()?;
    remove_known_cache(&home.join("Library/Caches").join(BUNDLE_ID))?;
    remove_known_cache(&home.join("Library/Caches").join(LEGACY_CACHE_NAME))?;

    let logs = home.join("Library/Logs");
    let mut log_paths = vec![logs.join(LOG_NAME)];
    for name in LEGACY_LOG_NAMES {
        log_paths.push(logs.join(name));
    }
    for path in &log_paths {
        remove_known_file(path, &log_paths)?;
    }

    let preferences = home.join("Library/Preferences");
    let pref_paths = [
        preferences.join(format!("{BUNDLE_ID}.plist")),
        preferences.join("io.nolive.app.plist"),
    ];
    for path in &pref_paths {
        remove_known_file(path, &pref_paths)?;
    }

    if fs::symlink_metadata(&plist).is_ok() {
        remove_symlink_or_tree(&plist);
        if plist.exists() {
            return Err(format!("failed to remove {}", plist.display()));
        }
        Ok(Some(plist))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_registered_jobs_from_running_processes() {
        assert!(!job_running(
            "gui/501/test = {\n\tstate = not running\n\tresource = {\n\t\tstate = active\n\t}\n}"
        ));
        assert!(job_running("gui/501/test = {\n\tstate = running\n\tpid = 42\n}"));
        assert!(!job_running("gui/501/test = {\n\tstate = waiting\n}"));
        assert!(!job_running(""));
    }

    #[test]
    fn escapes_xml_special_chars() {
        assert_eq!(
            xml_escape(r#"a&b<c>"d"'e'"#),
            "a&amp;b&lt;c&gt;&quot;d&quot;&apos;e&apos;"
        );
    }

    #[test]
    fn renders_valid_launchagent_plist() {
        let plist = render_plist(
            Path::new("/Applications/NoLive.app/Contents/MacOS/nolive"),
            &["--exclude".to_owned(), "com.example.foo".to_owned()],
            Path::new("/Users/test/Library/Logs/NoLive.log"),
        );
        assert!(plist.contains("<string>com.ctrlcmdshft.NoLive</string>"));
        assert!(!plist.contains("io.nolive"));
        assert!(plist.contains("<string>/Applications/NoLive.app/Contents/MacOS/nolive</string>"));
        assert!(plist.contains("<string>daemon</string>"));
        assert!(plist.contains("<string>--exclude</string>"));
        assert!(plist.contains("<string>com.example.foo</string>"));
        assert!(plist.contains("<key>SuccessfulExit</key>"));
    }

    #[test]
    fn extracts_only_safe_excluded_bundles() {
        let plist = render_plist(
            Path::new("/Applications/NoLive.app/Contents/MacOS/nolive"),
            &[
                "--exclude".to_owned(),
                "com.example.foo".to_owned(),
                "--verbose".to_owned(),
                "--exclude".to_owned(),
                "com.example.bar".to_owned(),
                "--exclude".to_owned(),
                "com.example.foo".to_owned(),
                "--exclude".to_owned(),
                "/usr/libexec/GamePolicyAgent".to_owned(),
                "--exclude".to_owned(),
                "com.example.bad id".to_owned(),
            ],
            Path::new("/Users/test/Library/Logs/NoLive.log"),
        );
        assert_eq!(
            extract_excluded_bundles_from_plist(&plist),
            vec!["com.example.foo", "com.example.bar"]
        );

        let plain = render_plist(
            Path::new("/Applications/NoLive.app/Contents/MacOS/nolive"),
            &[],
            Path::new("/Users/test/Library/Logs/NoLive.log"),
        );
        assert!(extract_excluded_bundles_from_plist(&plain).is_empty());
    }

    #[test]
    fn accepts_only_the_app_executable() {
        assert!(executable_is_app_binary(Path::new(
            "/Applications/NoLive.app/Contents/MacOS/nolive"
        )));
        assert!(!executable_is_app_binary(Path::new("/tmp/nolive")));
        assert!(!executable_is_app_binary(Path::new(
            "NoLive.app/Contents/MacOS/nolive"
        )));
    }
}
