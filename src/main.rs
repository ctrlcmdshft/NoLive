//! NoLive — Hide macOS 27.3+ Protection Override Live Activities and fallback
//! menu bar indicator natively in Rust with a minimal Objective-C shim (zero Xcode).

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod allowlist_fsm;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod live_sweep_fsm;

mod install_path {
    use std::path::Path;

    pub const BUNDLE_ID: &str = "com.ctrlcmdshft.NoLive";
    pub const DEFAULT_EXCLUDED_BUNDLE_ID: &str = "com.apple.accessibility.AXVisualSupportAgent";

    pub fn is_safe_bundle_id(value: &str) -> bool {
        let bytes = value.as_bytes();
        if bytes.is_empty() || bytes.len() > 255 {
            return false;
        }
        if bytes[0] == b'.' || bytes[bytes.len() - 1] == b'.' {
            return false;
        }
        let mut prev_dot = false;
        for &byte in bytes {
            let ok = byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'.';
            if !ok {
                return false;
            }
            if byte == b'.' {
                if prev_dot {
                    return false;
                }
                prev_dot = true;
            } else {
                prev_dot = false;
            }
        }
        true
    }

    pub fn plist_string_value(text: &str, key: &str) -> Option<String> {
        let marker = format!("<key>{key}</key>");
        let after = text.split_once(&marker)?.1;
        let after_string = after.split_once("<string>")?.1;
        let value = after_string.split_once("</string>")?.0.trim();
        if value.is_empty() {
            None
        } else {
            Some(value.to_owned())
        }
    }

    pub fn app_bundle_containing(exe: &Path) -> Option<&Path> {
        if exe.file_name()? != "nolive" {
            return None;
        }
        let macos = exe.parent()?;
        if macos.file_name()? != "MacOS" {
            return None;
        }
        let contents = macos.parent()?;
        if contents.file_name()? != "Contents" {
            return None;
        }
        let app = contents.parent()?;
        if app.file_name()? != "NoLive.app" {
            return None;
        }
        Some(app)
    }
}

mod checkout;

mod cli_args {
    use crate::install_path::DEFAULT_EXCLUDED_BUNDLE_ID;

    pub const VERSION: &str = match option_env!("NOLIVE_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    };
    pub const USAGE_EXIT_CODE: i32 = 2;

    #[derive(Debug, PartialEq, Eq)]
    pub enum Command {
        Status {
            json: bool,
        },
        Hide {
            clients: Vec<String>,
        },
        Show {
            clients: Vec<String>,
        },
        Daemon {
            verbose: bool,
            excluded_bundles: Vec<String>,
        },
        Grant {
            direct_ui: bool,
        },
        Install {
            daemon_args: Vec<String>,
        },
        Update,
        Stop,
        Uninstall,
        VerifyHidden {
            client_id: String,
        },
        Help,
        Version,
    }

    pub fn usage_text() -> String {
        format!(
            "\
NoLive {VERSION} — Hide macOS 27.3+ Protection Override Live Activities and fallback menu bar icon

USAGE:
    nolive <COMMAND> [OPTIONS]

COMMANDS:
    install [OPTIONS]         Install and start background LaunchAgent
    update                    Fast-forward the trusted checkout, verify its SSH signature, and reinstall
    grant                     Grant App Data access to Control Center prefs (no Full Disk Access)
    status [--json]           Show macOS API, Control Center allowlist, LaunchAgent, and app status
    stop                      Stop the background LaunchAgent daemon
    uninstall                 Stop LaunchAgent and restore Control Center allowlist default
    hide [CLIENT_ID ...]      Hide Live Activity for all detected apps (or specified IDs)
    show [CLIENT_ID ...]      Restore Live Activity for all detected apps (or specified IDs)
    daemon [OPTIONS]          Run background agent in the foreground

UPDATE:
    nolive update             Also accepted as nolive -update and nolive --update
                              Uses NOLIVE_SOURCE_DIR, or ~/Developer/NoLive
                              Extra arguments are rejected

DAEMON OPTIONS:
    --exclude <BUNDLE_ID>     Hide an additional menu bar bundle ID (repeatable)
    --verbose                 Print daemon events to stderr

EXAMPLES:
    nolive install
    nolive update
    nolive grant
    nolive status
    nolive stop
    nolive uninstall
"
        )
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn print_usage() {
        println!("{}", usage_text());
    }

    struct ParsedDaemonFlags {
        verbose: bool,
        excluded_bundles: Vec<String>,
    }

    fn parse_daemon_flags(args: &[String]) -> Result<ParsedDaemonFlags, String> {
        let mut verbose = false;
        let mut excluded_bundles = vec![DEFAULT_EXCLUDED_BUNDLE_ID.to_owned()];

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--verbose" | "-v" => {
                    verbose = true;
                }
                "--exclude" => {
                    i += 1;
                    let val = args
                        .get(i)
                        .ok_or_else(|| "--exclude requires a bundle identifier".to_owned())?;
                    if !crate::install_path::is_safe_bundle_id(val) {
                        return Err(format!("invalid bundle identifier: {val}"));
                    }
                    if !excluded_bundles.iter().any(|b| b == val) {
                        excluded_bundles.push(val.clone());
                    }
                }
                other => {
                    return Err(format!("unknown daemon option: {other}"));
                }
            }
            i += 1;
        }

        Ok(ParsedDaemonFlags {
            verbose,
            excluded_bundles,
        })
    }

    pub fn parse_args(args: &[String]) -> Result<Command, String> {
        let Some(first) = args.first().map(String::as_str) else {
            return Ok(Command::Help);
        };
        let rest = &args[1..];

        match first {
            "-h" | "--help" | "help" => Ok(Command::Help),
            "-V" | "--version" | "version" => Ok(Command::Version),
            "status" => {
                let mut json = false;
                for arg in rest {
                    match arg.as_str() {
                        "--json" => json = true,
                        other => return Err(format!("unknown status option: {other}")),
                    }
                }
                Ok(Command::Status { json })
            }
            "hide" => Ok(Command::Hide {
                clients: rest.to_vec(),
            }),
            "show" => Ok(Command::Show {
                clients: rest.to_vec(),
            }),
            "daemon" => {
                let f = parse_daemon_flags(rest)?;
                Ok(Command::Daemon {
                    verbose: f.verbose,
                    excluded_bundles: f.excluded_bundles,
                })
            }
            "grant" => {
                if !rest.is_empty() {
                    return Err(format!(
                        "unexpected arguments for grant: {}",
                        rest.join(" ")
                    ));
                }
                Ok(Command::Grant { direct_ui: false })
            }
            "--_grant-ui" => Ok(Command::Grant { direct_ui: true }),
            "install" => {
                let _ = parse_daemon_flags(rest)?;
                Ok(Command::Install {
                    daemon_args: rest.to_vec(),
                })
            }
            "update" | "-update" | "--update" => {
                if !rest.is_empty() {
                    return Err(format!(
                        "unexpected arguments for update: {} (usage: nolive update)",
                        rest.join(" ")
                    ));
                }
                Ok(Command::Update)
            }
            "stop" => {
                if !rest.is_empty() {
                    return Err(format!("unexpected arguments for stop: {}", rest.join(" ")));
                }
                Ok(Command::Stop)
            }
            "uninstall" => {
                if !rest.is_empty() {
                    return Err(format!(
                        "unexpected arguments for uninstall: {}",
                        rest.join(" ")
                    ));
                }
                Ok(Command::Uninstall)
            }
            "--_verify-hidden" => {
                let client_id = rest
                    .first()
                    .ok_or_else(|| "--_verify-hidden requires a client ID".to_owned())?
                    .clone();
                Ok(Command::VerifyHidden { client_id })
            }
            other => Err(format!("unknown command: {other} (run `nolive --help`)")),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn s(items: &[&str]) -> Vec<String> {
            items.iter().map(|x| (*x).to_owned()).collect()
        }

        #[test]
        fn parses_basic_commands() {
            assert_eq!(parse_args(&[]).unwrap(), Command::Help);
            assert_eq!(
                parse_args(&s(&["status"])).unwrap(),
                Command::Status { json: false }
            );
            assert_eq!(
                parse_args(&s(&["status", "--json"])).unwrap(),
                Command::Status { json: true }
            );
            assert_eq!(
                parse_args(&s(&["grant"])).unwrap(),
                Command::Grant { direct_ui: false }
            );
            assert_eq!(parse_args(&s(&["stop"])).unwrap(), Command::Stop);
            assert_eq!(parse_args(&s(&["uninstall"])).unwrap(), Command::Uninstall);
            assert_eq!(
                parse_args(&s(&["hide", "com.foo.bar"])).unwrap(),
                Command::Hide {
                    clients: s(&["com.foo.bar"])
                }
            );
        }

        #[test]
        fn parses_update_aliases_and_rejects_extra_arguments() {
            assert_eq!(parse_args(&s(&["update"])).unwrap(), Command::Update);
            assert_eq!(parse_args(&s(&["-update"])).unwrap(), Command::Update);
            assert_eq!(parse_args(&s(&["--update"])).unwrap(), Command::Update);
            assert_eq!(USAGE_EXIT_CODE, 2);

            for args in [
                ["update", "--force"].as_slice(),
                ["-update", "main"].as_slice(),
                ["--update", "--exclude", "com.example.extra"].as_slice(),
                ["update", "--help"].as_slice(),
            ] {
                let err = parse_args(&s(args)).unwrap_err();
                assert!(
                    err.contains("unexpected arguments for update"),
                    "{args:?} -> {err}"
                );
                assert!(err.contains("usage: nolive update"), "{err}");
            }
        }

        #[test]
        fn usage_documents_update_aliases() {
            let usage = usage_text();
            assert!(usage.contains("\n    update "));
            assert!(usage.contains("nolive -update"));
            assert!(usage.contains("nolive --update"));
            assert!(usage.contains("NOLIVE_SOURCE_DIR"));
        }

        #[test]
        fn parses_daemon_flags_and_excludes() {
            assert_eq!(
                parse_args(&s(&["daemon"])).unwrap(),
                Command::Daemon {
                    verbose: false,
                    excluded_bundles: s(&[DEFAULT_EXCLUDED_BUNDLE_ID]),
                }
            );

            assert_eq!(
                parse_args(&s(&[
                    "daemon",
                    "--exclude",
                    "com.example.extra",
                    "--verbose",
                ]))
                .unwrap(),
                Command::Daemon {
                    verbose: true,
                    excluded_bundles: s(&[DEFAULT_EXCLUDED_BUNDLE_ID, "com.example.extra"]),
                }
            );

            assert!(parse_args(&s(&["daemon", "--live-only"])).is_err());
            assert!(parse_args(&s(&["daemon", "--menubar-only"])).is_err());
            assert!(
                parse_args(&s(&["daemon", "--exclude", "/usr/libexec/GamePolicyAgent"])).is_err()
            );
            assert!(parse_args(&s(&["daemon", "--unknown"])).is_err());
            assert!(parse_args(&s(&["daemon", "--exclude", "com..bad"])).is_err());
            assert!(parse_args(&s(&["daemon", "--exclude", "com.foo bar"])).is_err());
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("nolive is macOS 27.3+ only.");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
mod bridge;
#[cfg(target_os = "macos")]
mod launchagent;

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(cli::run());
}

#[cfg(target_os = "macos")]
mod cli {
    use std::path::{Path, PathBuf};
    use std::process::{Command as ProcessCommand, Stdio};

    use crate::bridge::{self, DEFAULT_EXCLUDED_BUNDLE_ID, DaemonConfig};
    use crate::checkout::{self, SyncStatus};
    use crate::cli_args::{self, Command, USAGE_EXIT_CODE, VERSION};
    use crate::launchagent;

    fn json_escape(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    out.push_str(&format!("\\u{:04x}", c as u32));
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    fn cmd_status(json: bool) -> i32 {
        let macos = bridge::macos_version();
        let bundle_id = bridge::bundle_identifier();
        let live_api = bridge::live_activity_api_available();
        let ua_writable = bridge::is_universalaccess_writable();
        let cc_access = bridge::is_controlcenter_access_granted();
        let allowlist_applied = if cc_access {
            bridge::is_allowlist_disallowed(DEFAULT_EXCLUDED_BUNDLE_ID).unwrap_or(false)
        } else {
            false
        };
        let agent_installed = launchagent::is_installed();
        let agent_running = launchagent::is_running();
        let clients = bridge::enumerate_clients();

        if json {
            let mut items = Vec::with_capacity(clients.len());
            for c in &clients {
                items.push(format!(
                    r#"{{"id":{},"display_name":{},"hidden":{}}}"#,
                    json_escape(&c.id),
                    json_escape(&c.display_name),
                    c.is_hidden
                ));
            }
            println!(
                r#"{{"version":{},"macos":{},"bundle_id":{},"live_activity_api":{},"live_activity_writable":{},"controlcenter_access":{},"allowlist_applied":{},"launchagent_installed":{},"launchagent_running":{},"clients":[{}]}}"#,
                json_escape(VERSION),
                json_escape(&macos),
                json_escape(&bundle_id),
                live_api,
                ua_writable,
                cc_access,
                allowlist_applied,
                agent_installed,
                agent_running,
                items.join(",")
            );
            return 0;
        }

        println!("NoLive {VERSION}");
        println!("  macOS:           {macos}");
        println!(
            "  Bundle ID:       {}",
            if bundle_id.is_empty() {
                "(none)"
            } else {
                &bundle_id
            }
        );
        println!(
            "  Live Activity:   {}",
            if !live_api {
                "unavailable"
            } else if ua_writable {
                "available (granted)"
            } else {
                "available (not granted — run `nolive grant`)"
            }
        );
        println!(
            "  Control Center:  {}",
            if cc_access {
                if allowlist_applied {
                    "granted (allowlist applied)"
                } else {
                    "granted (not yet applied)"
                }
            } else {
                "not granted (run `nolive grant`)"
            }
        );
        println!(
            "  LaunchAgent:     {} ({})",
            if agent_installed {
                "installed"
            } else {
                "not installed"
            },
            if agent_running { "running" } else { "stopped" }
        );
        println!();

        if clients.is_empty() {
            println!("Detected Protection Override clients: none");
        } else {
            let hidden_count = clients.iter().filter(|c| c.is_hidden).count();
            println!(
                "Detected Protection Override clients ({hidden_count}/{} hidden):",
                clients.len()
            );
            for c in &clients {
                let state = if c.is_hidden { "HIDDEN " } else { "VISIBLE" };
                println!("  [{state}] {:<24} ({})", c.display_name, c.id);
            }
        }
        0
    }

    /// Verify persisted state in a fresh child process so we aren't fooled by
    /// `CFPreferences`'s dirty in-process cache when `cfprefsd` rejects a write
    /// under macOS System Policy (`kTCCServiceSystemPolicyPrivateFolders`).
    fn verify_persisted_hidden(client_id: &str) -> Option<bool> {
        let exe = std::env::current_exe().ok()?;
        let status = std::process::Command::new(exe)
            .args(["--_verify-hidden", client_id])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?;
        match status.code() {
            Some(0) => Some(true),
            Some(10) => Some(false),
            _ => None,
        }
    }

    fn print_cfprefsd_denied_hint() {
        eprintln!(
            "error: macOS System Policy (cfprefsd) rejected writing com.apple.universalaccess."
        );
        eprintln!(
            "  This usually happens when running inside an IDE/terminal without App Data / Full Disk Access."
        );
        eprintln!(
            "  Fix: run from Terminal.app, or install `/Applications/NoLive.app` via `scripts/install-macos.sh`."
        );
    }

    fn cmd_set_live_activity(clients: &[String], hidden: bool) -> i32 {
        if !bridge::live_activity_api_available() {
            eprintln!(
                "error: libAccessibility private Live Activity API is unavailable on this macOS version."
            );
            return 1;
        }

        let verb = if hidden { "Hidden" } else { "Shown" };
        let mut had_failure = false;
        let mut mutated: Vec<(String, Option<String>)> = Vec::new();
        let ua_scope = bridge::UniversalAccessScope::enter();

        if clients.is_empty() {
            let detected = bridge::enumerate_clients();
            if detected.is_empty() {
                println!("No Protection Override clients detected.");
                return 0;
            }
            for client in &detected {
                if client.is_hidden == hidden {
                    continue;
                }
                if ua_scope.set_live_activity_hidden(&client.id, hidden) {
                    mutated.push((client.id.clone(), Some(client.display_name.clone())));
                } else {
                    had_failure = true;
                    eprintln!(
                        "  error: failed to update {} ({})",
                        client.display_name, client.id
                    );
                }
            }
            if mutated.is_empty() && !had_failure {
                println!(
                    "All {} detected client(s) already {}.",
                    detected.len(),
                    if hidden { "hidden" } else { "visible" }
                );
                return 0;
            }
        } else {
            for id in clients {
                let current = bridge::is_live_activity_hidden(id);
                if current == hidden {
                    println!(
                        "  Unchanged: {id} (already {})",
                        if hidden { "hidden" } else { "visible" }
                    );
                    continue;
                }
                if ua_scope.set_live_activity_hidden(id, hidden) {
                    mutated.push((id.clone(), None));
                } else {
                    had_failure = true;
                    eprintln!("  error: failed to update {id}");
                }
            }
        }
        drop(ua_scope);

        if let Some((sample_id, _)) = mutated.first()
            && verify_persisted_hidden(sample_id) == Some(!hidden)
        {
            print_cfprefsd_denied_hint();
            return 1;
        }

        for (id, name) in &mutated {
            match name {
                Some(display_name) => println!("  {verb}: {display_name} ({id})"),
                None => println!("  {verb}: {id}"),
            }
        }

        if !hidden && !mutated.is_empty() && launchagent::is_loaded() {
            println!(
                "Note: LaunchAgent is running and will re-hide Live Activities automatically. Run `nolive stop` first to keep them visible."
            );
        }

        if had_failure { 1 } else { 0 }
    }

    fn app_bundle_is_trusted(app: &std::path::Path) -> bool {
        let Ok(meta) = std::fs::symlink_metadata(app) else {
            return false;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return false;
        }
        let Ok(text) = std::fs::read_to_string(app.join("Contents/Info.plist")) else {
            return false;
        };
        crate::install_path::plist_string_value(&text, "CFBundleIdentifier").as_deref()
            == Some(crate::install_path::BUNDLE_ID)
    }

    fn resolve_install_executable() -> Result<PathBuf, String> {
        if let Ok(current) = std::env::current_exe() {
            if let Ok(canon) = current.canonicalize() {
                if let Some(app) = crate::install_path::app_bundle_containing(&canon) {
                    if app_bundle_is_trusted(app) {
                        return Ok(canon);
                    }
                }
            }
        }
        if let Some(app) = find_installed_app_bundle() {
            let exe = app.join("Contents/MacOS/nolive");
            if exe.is_file() {
                return exe
                    .canonicalize()
                    .map_err(|e| format!("failed to resolve executable: {e}"));
            }
        }
        Err(
            "run scripts/install-macos.sh to install NoLive.app before starting the LaunchAgent"
                .to_owned(),
        )
    }

    fn find_installed_app_bundle() -> Option<PathBuf> {
        let mut candidates = vec![PathBuf::from("/Applications/NoLive.app")];
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            if home.is_absolute() && home != PathBuf::from("/") {
                candidates.push(home.join("Applications/NoLive.app"));
            }
        }
        candidates
            .into_iter()
            .find(|path| app_bundle_is_trusted(path))
    }

    fn installed_excludes() -> Vec<String> {
        launchagent::read_installed_excluded_bundles()
            .into_iter()
            .filter(|bundle_id| crate::install_path::is_safe_bundle_id(bundle_id))
            .collect()
    }

    fn run_install_script(checkout: &Path) -> Result<(), String> {
        let script = checkout.join("scripts").join("install.sh");
        if !script.is_file() {
            return Err(format!("missing installer at {}", script.display()));
        }
        let status = ProcessCommand::new("/bin/bash")
            .arg(&script)
            .current_dir(checkout)
            .stdin(Stdio::null())
            .status()
            .map_err(|err| format!("failed to run scripts/install.sh: {err}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "scripts/install.sh failed (exit {})",
                status.code().unwrap_or(-1)
            ))
        }
    }

    fn trusted_app_executable(app: &Path) -> Option<PathBuf> {
        if !app_bundle_is_trusted(app) {
            return None;
        }
        let exe = app.join("Contents/MacOS/nolive");
        match std::fs::symlink_metadata(&exe) {
            Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Some(exe),
            _ => None,
        }
    }

    fn applications_nolive_exe() -> Option<PathBuf> {
        if let Some(exe) = trusted_app_executable(Path::new("/Applications/NoLive.app")) {
            return Some(exe);
        }
        let home = std::env::var_os("HOME")?;
        let home = PathBuf::from(home);
        if !home.is_absolute() || home == PathBuf::from("/") {
            return None;
        }
        trusted_app_executable(&home.join("Applications/NoLive.app"))
    }

    fn reapply_excludes(excludes: &[String]) -> Result<(), String> {
        if excludes.is_empty() {
            return Ok(());
        }
        for bundle_id in excludes {
            if !crate::install_path::is_safe_bundle_id(bundle_id) {
                return Err(format!("refusing to reapply unsafe bundle id: {bundle_id}"));
            }
        }
        let Some(exe) = applications_nolive_exe() else {
            return Err(
                "cannot reapply --exclude flags: NoLive.app executable is missing from /Applications or ~/Applications"
                    .to_owned(),
            );
        };
        let mut cmd = ProcessCommand::new(exe);
        cmd.arg("install").stdin(Stdio::null());
        for bundle_id in excludes {
            cmd.arg("--exclude").arg(bundle_id);
        }
        let status = cmd
            .status()
            .map_err(|err| format!("failed to reapply --exclude flags: {err}"))?;
        if status.success() {
            println!("Restored {} excluded bundle id(s).", excludes.len());
            Ok(())
        } else {
            Err(format!(
                "failed to reapply --exclude flags (exit {})",
                status.code().unwrap_or(-1)
            ))
        }
    }

    fn print_installed_status() -> i32 {
        let brew = Path::new("/opt/homebrew/bin/nolive");
        let exe = if let Some(exe) = applications_nolive_exe() {
            exe
        } else if brew.is_file() {
            brew.to_path_buf()
        } else {
            eprintln!("error: could not find nolive to print status");
            return 1;
        };
        match ProcessCommand::new(exe)
            .arg("status")
            .stdin(Stdio::null())
            .status()
        {
            Ok(status) if status.success() => 0,
            Ok(status) => {
                eprintln!(
                    "error: nolive status failed (exit {})",
                    status.code().unwrap_or(-1)
                );
                1
            }
            Err(err) => {
                eprintln!("error: failed to run nolive status: {err}");
                1
            }
        }
    }

    fn reinstall_from_checkout(checkout: &Path) -> i32 {
        let excludes = installed_excludes();
        println!("Rebuilding and reinstalling NoLive...");
        if let Err(err) = run_install_script(checkout) {
            eprintln!("error: {err}");
            return 1;
        }
        if !excludes.is_empty() {
            println!("Restoring excluded bundle IDs: {}", excludes.join(", "));
            if let Err(err) = reapply_excludes(&excludes) {
                eprintln!("error: {err}");
                let _ = print_installed_status();
                return 1;
            }
        }
        print_installed_status()
    }

    fn cmd_update() -> i32 {
        let path = match checkout::source_dir_from_environment() {
            Ok(path) => path,
            Err(err) => {
                eprintln!("error: {err}");
                return 1;
            }
        };
        if !path.exists() {
            eprintln!("error: {}", checkout::missing_checkout_message(&path));
            return 1;
        }
        println!("Updating NoLive from {}", path.display());
        match checkout::sync_trusted_checkout(&path) {
            Ok(SyncStatus::UpToDate { short_sha }) => {
                println!("NoLive is already up to date ({short_sha}).");
                0
            }
            Ok(SyncStatus::Updated { short_sha }) => {
                println!("Fast-forwarded main to {short_sha}.");
                if let Err(err) = checkout::validate_source_checkout(&path) {
                    eprintln!("error: checkout changed during update: {err}");
                    return 1;
                }
                reinstall_from_checkout(&path)
            }
            Err(err) => {
                eprintln!("error: {err}");
                1
            }
        }
    }

    pub fn run() -> i32 {
        let raw_args: Vec<String> = std::env::args().skip(1).collect();
        let cmd = match cli_args::parse_args(&raw_args) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("error: {e}");
                return USAGE_EXIT_CODE;
            }
        };

        match cmd {
            Command::Help => {
                cli_args::print_usage();
                0
            }
            Command::Version => {
                println!("nolive {VERSION}");
                0
            }
            Command::Status { json } => cmd_status(json),
            Command::Hide { clients } => cmd_set_live_activity(&clients, true),
            Command::Show { clients } => cmd_set_live_activity(&clients, false),
            Command::Daemon {
                verbose,
                excluded_bundles,
            } => {
                if let Err(e) = launchagent::retire_legacy_agents() {
                    eprintln!("warning: {e}");
                }
                if let Err(e) = launchagent::migrate_support_files() {
                    eprintln!("warning: {e}");
                }
                bridge::migrate_legacy_preferences();
                let cfg = DaemonConfig {
                    verbose,
                    excluded_bundles,
                };
                bridge::run_daemon(&cfg)
            }
            Command::Grant { direct_ui } => {
                if !direct_ui && let Some(app_bundle) = find_installed_app_bundle() {
                    println!(
                        "Checking & requesting permissions via {}…",
                        app_bundle.display()
                    );
                    println!(
                        "If prompted, approve the single-file/folder dialog(s) (no Full Disk Access required)."
                    );
                    match std::process::Command::new("/usr/bin/open")
                        .args(["-n", "-W", "-a"])
                        .arg(&app_bundle)
                        .args(["--args", "--_grant-ui"])
                        .status()
                    {
                        Ok(st) if st.success() => {
                            if launchagent::kickstart_if_loaded() {
                                println!(
                                    "Done. Applied to running LaunchAgent (run `nolive status` to verify)."
                                );
                            } else {
                                println!("Done. Start the background agent with `nolive install`.");
                            }
                            return 0;
                        }
                        Ok(_) => {
                            eprintln!("Required preferences access was not fully granted.");
                            return 1;
                        }
                        Err(e) => {
                            eprintln!("error: failed to launch NoLive.app for grant: {e}");
                            return 1;
                        }
                    }
                }
                if bridge::request_required_access() {
                    println!("Granted required preferences access.");
                    0
                } else {
                    eprintln!("Required preferences access was not fully granted.");
                    1
                }
            }
            Command::Install { daemon_args } => {
                bridge::migrate_legacy_preferences();
                match resolve_install_executable() {
                    Ok(exec_path) => match launchagent::install(&exec_path, &daemon_args) {
                        Ok(plist) => {
                            println!("Installed and started LaunchAgent: {}", plist.display());
                            println!("  Executable: {}", exec_path.display());
                            0
                        }
                        Err(e) => {
                            eprintln!("error: {e}");
                            1
                        }
                    },
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                }
            }
            Command::Update => cmd_update(),
            Command::Stop => match launchagent::stop() {
                Ok(true) => {
                    println!("Stopped LaunchAgent (run `nolive install` to start again).");
                    0
                }
                Ok(false) => {
                    println!("LaunchAgent is already stopped.");
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            Command::Uninstall => {
                // Read custom excludes before the LaunchAgent plist is removed, then
                // stop the daemon before restoring preferences so its watcher cannot
                // write the allowlist back.
                let mut bundles_to_restore = vec![DEFAULT_EXCLUDED_BUNDLE_ID.to_owned()];
                for extra in launchagent::read_installed_excluded_bundles() {
                    if crate::install_path::is_safe_bundle_id(&extra)
                        && !bundles_to_restore.iter().any(|b| b == &extra)
                    {
                        bundles_to_restore.push(extra);
                    }
                }
                if let Err(e) = launchagent::stop() {
                    eprintln!("error: {e}");
                    return 1;
                }

                match bridge::restore_live_activities() {
                    1 => println!("Restored Live Activity visibility."),
                    0 => {}
                    _ => eprintln!("warning: could not restore Live Activity visibility."),
                }
                let cc_access = bridge::is_controlcenter_access_granted();
                if cc_access {
                    let restored_count = bridge::restore_allowlist_entries(&bundles_to_restore);
                    if restored_count > 0 {
                        println!(
                            "Restored Control Center menu bar allowlist ({restored_count} bundle(s))."
                        );
                    }
                } else {
                    eprintln!(
                        "warning: Control Center access is not granted; the menu bar entry was left unchanged."
                    );
                }
                bridge::remove_saved_access();
                match launchagent::uninstall() {
                    Ok(Some(plist)) => {
                        println!("Stopped and removed LaunchAgent: {}", plist.display());
                        0
                    }
                    Ok(None) => {
                        println!("LaunchAgent was not installed.");
                        0
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                }
            }
            Command::VerifyHidden { client_id } => {
                if bridge::is_live_activity_hidden(&client_id) {
                    0
                } else {
                    10
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn mutates_tracked_applications_binary_plist() {
            use crate::bridge::TrackedAppsOp;

            // Insert into empty plist.
            let (data1, changed1) = bridge::mutate_tracked_apps_for_test(
                None,
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Disallow,
            )
            .unwrap();
            assert!(changed1);
            assert!(data1.starts_with(b"bplist00"));

            // Idempotent when already disallowed.
            let (data2, changed2) = bridge::mutate_tracked_apps_for_test(
                Some(&data1),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Disallow,
            )
            .unwrap();
            assert!(!changed2);
            assert_eq!(data1, data2);

            // Add a second app and flip the first to allowed, then back to disallowed.
            let (data3, changed3) = bridge::mutate_tracked_apps_for_test(
                Some(&data1),
                "com.example.other",
                TrackedAppsOp::Disallow,
            )
            .unwrap();
            assert!(changed3);

            let (data4, changed4) = bridge::mutate_tracked_apps_for_test(
                Some(&data3),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Allow,
            )
            .unwrap();
            assert!(changed4);

            let (data5, changed5) = bridge::mutate_tracked_apps_for_test(
                Some(&data4),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Disallow,
            )
            .unwrap();
            assert!(changed5);

            // Remove the first entry; second entry stays and removing again is a no-op.
            let (data6, changed6) = bridge::mutate_tracked_apps_for_test(
                Some(&data5),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Remove,
            )
            .unwrap();
            assert!(changed6);

            let (_, changed7) = bridge::mutate_tracked_apps_for_test(
                Some(&data6),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Remove,
            )
            .unwrap();
            assert!(!changed7);

            // Corrupted plist returns error instead of clobbering.
            assert!(
                bridge::mutate_tracked_apps_for_test(
                    Some(b"not-a-plist"),
                    DEFAULT_EXCLUDED_BUNDLE_ID,
                    TrackedAppsOp::Disallow
                )
                .is_err()
            );

            // RemoveIfDisallowed leaves isAllowed=true entries intact and only removes isAllowed=false.
            let (allowed_only, _) = bridge::mutate_tracked_apps_for_test(
                None,
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Allow,
            )
            .unwrap();
            let (still_allowed, changed_allowed) = bridge::mutate_tracked_apps_for_test(
                Some(&allowed_only),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::RemoveIfDisallowed,
            )
            .unwrap();
            assert!(!changed_allowed);
            assert_eq!(allowed_only, still_allowed);

            let (disallowed_only, _) = bridge::mutate_tracked_apps_for_test(
                Some(&allowed_only),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::Disallow,
            )
            .unwrap();
            let (_, removed_disallowed) = bridge::mutate_tracked_apps_for_test(
                Some(&disallowed_only),
                DEFAULT_EXCLUDED_BUNDLE_ID,
                TrackedAppsOp::RemoveIfDisallowed,
            )
            .unwrap();
            assert!(removed_disallowed);
        }

        #[test]
        fn escapes_json_strings() {
            assert_eq!(json_escape("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        }
    }
}

#[cfg(test)]
mod source_contract {
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn info_plist_identifies_this_fork() {
        let text = include_str!("../Info.plist");
        assert_eq!(
            crate::install_path::plist_string_value(text, "CFBundleIdentifier").as_deref(),
            Some(crate::install_path::BUNDLE_ID)
        );
        assert_eq!(
            crate::install_path::plist_string_value(text, "LSMinimumSystemVersion").as_deref(),
            Some("27.3")
        );
        assert!(!text.contains("io.nolive"));
    }

    #[test]
    fn bundle_ids_reject_traversal_and_odd_characters() {
        let ok = crate::install_path::is_safe_bundle_id;
        assert!(ok("com.apple.accessibility.AXVisualSupportAgent"));
        assert!(ok(crate::install_path::BUNDLE_ID));
        assert!(!ok(""));
        assert!(!ok(".com.foo"));
        assert!(!ok("com.foo."));
        assert!(!ok("com..foo"));
        assert!(!ok("com.foo bar"));
        assert!(!ok("../etc"));
        assert!(!ok("com.foo/bar"));
        assert!(!ok("com.foo\nbad"));
    }

    #[test]
    fn executable_layout_requires_the_app_bundle() {
        assert!(
            crate::install_path::app_bundle_containing(Path::new(
                "/Applications/NoLive.app/Contents/MacOS/nolive"
            ))
            .is_some()
        );
        assert!(
            crate::install_path::app_bundle_containing(Path::new(
                "/Applications/NoLive.app/Contents/MacOS/other"
            ))
            .is_none()
        );
        assert!(
            crate::install_path::app_bundle_containing(Path::new(
                "/Applications/Other.app/Contents/MacOS/nolive"
            ))
            .is_none()
        );
    }

    #[test]
    fn installer_does_not_download_and_guards_removal() {
        let macos = include_str!("../scripts/install-macos.sh");
        let boot = include_str!("../scripts/install.sh");
        for script in [macos, boot] {
            let lower = script.to_ascii_lowercase();
            assert!(!lower.contains("curl"));
            assert!(!lower.contains("wget"));
            assert!(!script.contains("releases/download"));
        }
        assert!(macos.contains("--locked"));
        assert!(macos.contains("--options runtime"));
        assert!(macos.contains("NOLIVE_CODESIGN_SHA1"));
        assert!(macos.contains("Apple Development"));
        assert!(macos.contains("--entitlements :-"));
        assert!(!macos.contains("entitlements.plist"));

        let bridge = include_str!("macos_bridge.m");
        assert!(!bridge.contains("killall"));
        assert!(!bridge.contains("NSTask"));
        assert!(!bridge.contains("adhocBinary"));
        assert!(bridge.contains("O_NOFOLLOW"));
        assert!(bridge.contains("nolive_path_is_exact_target"));
        assert!(bridge.contains("nolive_menubar_agent_resolved_path_ok"));
        assert!(bridge.contains("/System/Library/CoreServices/"));
        assert!(bridge.contains("CGGetEventTapList"));
        assert!(!bridge.contains("CGEventTapCreate"));
        let attach = bridge
            .split("- (void)setDisplayInUseObserverActive:(BOOL)active {")
            .nth(1)
            .and_then(|rest| rest.split("- (void)observeValueForKeyPath:").next())
            .expect("setDisplayInUseObserverActive");
        assert!(attach.contains("nolive_sweep_fsm_is_locked(self.sweepFsm)"));
        assert!(
            !attach.contains("is_screen_currently_locked"),
            "observer attach must follow the sweep FSM lock state, not a possibly stale session dictionary"
        );
        assert!(bridge.contains("kFsmEvWriteFinished"));
        assert!(bridge.contains("armAXVisualSupportRecreateDetector"));
        let write_op = bridge
            .split("- (BOOL)writeAllowlistOp:(TrackedAppsOp)op didChange:(BOOL * _Nullable)outDidChange {")
            .nth(1)
            .and_then(|rest| rest.split("- (void)stepAllowlistEventKind:").next())
            .expect("writeAllowlistOp");
        assert!(
            write_op.contains("changedCount == 0"),
            "allowlist writes must detect no-op preference updates"
        );
        assert!(
            write_op.contains("armAXVisualSupportRecreateDetector"),
            "a no-op Disallow must still re-arm the VisibleCC recreate detector"
        );
        let detector = bridge
            .split("- (BOOL)isAXVisualSupportMenuExtraRecreated {")
            .nth(1)
            .and_then(|rest| rest.split("- (void)installAllowlistDirVnodeWatcher").next())
            .expect("isAXVisualSupportMenuExtraRecreated");
        assert!(
            detector.contains("ax_visual_support_anyhost_is_visible()"),
            "recreate detection must honor AnyHost VisibleCC even on a fresh daemon"
        );
        let apply = bridge
            .split("- (void)applyAllowlistActions:(NoLiveFsmActions)a {")
            .nth(1)
            .and_then(|rest| rest.split("- (void)onAllowlistCheckTimerFired").next())
            .expect("applyAllowlistActions");
        assert!(
            apply.contains("kFsmEvWriteFinished"),
            "successful allowlist writes must report whether trackedApplications changed"
        );
        assert!(
            apply.contains("kFsmEvFlagPlistChanged"),
            "WriteFinished must carry the did-change bit so a no-op pre-armed Disallow can fall back to a live flip"
        );

        let agent = include_str!("launchagent.rs");
        assert!(agent.contains("com.ctrlcmdshft.NoLive"));
        assert!(agent.contains("io.nolive.agent"));
        assert!(agent.contains("\"/bin/launchctl\""));

        let status = Command::new("/bin/bash")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .arg("-c")
            .arg(
                r#"
set -euo pipefail
NOLIVE_INSTALL_LIB=1
# shellcheck disable=SC1091
source scripts/install-macos.sh
is_sha1 "0123456789abcdef0123456789ABCDEF01234567"
if is_sha1 "0123456789abcdef0123456789ABCDEF0123456"; then exit 1; fi
if is_sha1 "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"; then exit 1; fi
if is_sha1 "0123456789abcdef0123456789ABCDEF012345678"; then exit 1; fi
picked=$(printf '%s\n' \
  '  1) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Developer ID Application: Example (TEAM)"' \
  '  2) BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB "Apple Development: Example (TEAM)"' \
  | pick_apple_development)
sha=$(printf '%s\n' "$picked" | /usr/bin/awk 'NR==1 { print; exit }')
name=$(printf '%s\n' "$picked" | /usr/bin/awk 'NR==2 { print; exit }')
[ "$sha" = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB" ]
[ "$name" = "Apple Development: Example (TEAM)" ]
bad=$(printf '%s\n' '  1) CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC "Apple Developmental: Example"' | pick_apple_development)
[ -z "$bad" ]
tmp=$(/usr/bin/mktemp -d)
HOME="$tmp"
/bin/mkdir -p "$HOME/Library/Caches"
/bin/ln -s "$HOME" "$HOME/Library/Caches/com.ctrlcmdshft.NoLive"
remove_exact "$HOME/Library/Caches/com.ctrlcmdshft.NoLive"
[ -d "$HOME/Library" ]
[ ! -e "$HOME/Library/Caches/com.ctrlcmdshft.NoLive" ]
if remove_exact /etc/passwd 2>/dev/null; then
  echo "removed unexpected path" >&2
  exit 1
fi
/bin/rm -rf "$tmp"
"#,
            )
            .status()
            .expect("bash");
        assert!(status.success(), "installer guard test failed");
    }
}
