use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

pub use crate::install_path::DEFAULT_EXCLUDED_BUNDLE_ID;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedClient {
    pub id: String,
    pub display_name: String,
    pub is_hidden: bool,
}

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub verbose: bool,
    pub excluded_bundles: Vec<String>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            verbose: false,
            excluded_bundles: vec![DEFAULT_EXCLUDED_BUNDLE_ID.to_owned()],
        }
    }
}

#[repr(C)]
struct RawDaemonConfig {
    verbose: bool,
    excluded_bundles: *const *const c_char,
    excluded_bundles_len: usize,
}

type ClientCallback = extern "C" fn(*const c_char, *const c_char, bool, *mut c_void);

unsafe extern "C" {
    fn nolive_live_activity_api_available() -> bool;
    fn nolive_universalaccess_writable() -> bool;
    fn nolive_controlcenter_access_granted() -> bool;
    fn nolive_request_required_access() -> bool;
    fn nolive_allowlist_is_disallowed(bundle_id: *const c_char) -> i32;
    fn nolive_allowlist_restore(bundle_ids: *const *const c_char, bundle_ids_len: usize) -> usize;
    fn nolive_restore_live_activities() -> i32;
    fn nolive_migrate_legacy_preferences();
    fn nolive_remove_saved_access();
    #[cfg(test)]
    fn nolive_tracked_apps_mutate_for_test(
        input: *const u8,
        input_len: usize,
        bundle_id: *const c_char,
        op: i32,
        out_buf: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
        out_changed: *mut bool,
    ) -> i32;
    fn nolive_macos_version(buf: *mut c_char, cap: usize);
    fn nolive_bundle_identifier(buf: *mut c_char, cap: usize);
    fn nolive_live_activity_is_hidden(client_id: *const c_char) -> bool;
    fn nolive_universalaccess_scope_enter() -> *mut c_void;
    fn nolive_universalaccess_scope_leave(handle: *mut c_void);
    fn nolive_live_activity_set_hidden_in_scope(client_id: *const c_char, hidden: bool) -> bool;
    fn nolive_enumerate_clients(cb: ClientCallback, ctx: *mut c_void);
    fn nolive_daemon_run(cfg: *const RawDaemonConfig) -> i32;
}

/// Holds a temporary Universal Access security-scoped bookmark active across
/// batched `hide` / `show` / `uninstall` mutations so we resolve it once instead
/// of once per client.
pub struct UniversalAccessScope {
    handle: *mut c_void,
}

impl UniversalAccessScope {
    pub fn enter() -> Self {
        Self {
            handle: unsafe { nolive_universalaccess_scope_enter() },
        }
    }

    pub fn set_live_activity_hidden(&self, client_id: &str, hidden: bool) -> bool {
        let Ok(c_id) = CString::new(client_id) else {
            return false;
        };
        unsafe { nolive_live_activity_set_hidden_in_scope(c_id.as_ptr(), hidden) }
    }
}

impl Drop for UniversalAccessScope {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { nolive_universalaccess_scope_leave(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

pub fn live_activity_api_available() -> bool {
    unsafe { nolive_live_activity_api_available() }
}

pub fn is_universalaccess_writable() -> bool {
    unsafe { nolive_universalaccess_writable() }
}

pub fn is_controlcenter_access_granted() -> bool {
    unsafe { nolive_controlcenter_access_granted() }
}

pub fn request_required_access() -> bool {
    unsafe { nolive_request_required_access() }
}

/// Returns `Some(true)` if disallowed in Control Center's trackedApplications,
/// `Some(false)` if allowed or absent, or `None` if inaccessible.
pub fn is_allowlist_disallowed(bundle_id: &str) -> Option<bool> {
    let c_id = CString::new(bundle_id).ok()?;
    match unsafe { nolive_allowlist_is_disallowed(c_id.as_ptr()) } {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

/// Restores only entries currently marked `isAllowed == false` in a single pass.
/// Returns the number of restored entries.
pub fn restore_allowlist_entries(bundle_ids: &[String]) -> usize {
    let c_ids: Vec<CString> = bundle_ids
        .iter()
        .filter_map(|s| CString::new(s.as_str()).ok())
        .collect();
    if c_ids.is_empty() {
        return 0;
    }
    let ptrs: Vec<*const c_char> = c_ids.iter().map(|s| s.as_ptr()).collect();
    unsafe { nolive_allowlist_restore(ptrs.as_ptr(), ptrs.len()) }
}

/// `1` if at least one Live Activity was shown again, `0` if there was nothing
/// to change, and `-1` if the preference was not writable.
pub fn restore_live_activities() -> i32 {
    unsafe { nolive_restore_live_activities() }
}

pub fn migrate_legacy_preferences() {
    unsafe { nolive_migrate_legacy_preferences() }
}

pub fn remove_saved_access() {
    unsafe { nolive_remove_saved_access() }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub enum TrackedAppsOp {
    Disallow = 0,
    Allow = 1,
    Remove = 2,
    RemoveIfDisallowed = 3,
}

#[cfg(test)]
pub fn mutate_tracked_apps_for_test(
    input: Option<&[u8]>,
    bundle_id: &str,
    op: TrackedAppsOp,
) -> Result<(Vec<u8>, bool), i32> {
    let c_id = CString::new(bundle_id).unwrap();
    let (in_ptr, in_len) = match input {
        Some(b) => (b.as_ptr(), b.len()),
        None => (ptr::null(), 0),
    };
    let mut out = vec![0u8; 64 * 1024];
    let mut out_len: usize = 0;
    let mut changed = false;
    let rc = unsafe {
        nolive_tracked_apps_mutate_for_test(
            in_ptr,
            in_len,
            c_id.as_ptr(),
            op as i32,
            out.as_mut_ptr(),
            out.len(),
            &raw mut out_len,
            &raw mut changed,
        )
    };
    if rc == 0 {
        out.truncate(out_len);
        Ok((out, changed))
    } else {
        Err(rc)
    }
}

pub fn macos_version() -> String {
    let mut buf = [0u8; 256];
    unsafe {
        nolive_macos_version(buf.as_mut_ptr().cast::<c_char>(), buf.len());
        CStr::from_ptr(buf.as_ptr().cast::<c_char>())
            .to_string_lossy()
            .into_owned()
    }
}

pub fn bundle_identifier() -> String {
    let mut buf = [0u8; 256];
    unsafe {
        nolive_bundle_identifier(buf.as_mut_ptr().cast::<c_char>(), buf.len());
        CStr::from_ptr(buf.as_ptr().cast::<c_char>())
            .to_string_lossy()
            .into_owned()
    }
}

pub fn is_live_activity_hidden(client_id: &str) -> bool {
    let Ok(c_id) = CString::new(client_id) else {
        return false;
    };
    unsafe { nolive_live_activity_is_hidden(c_id.as_ptr()) }
}

extern "C" fn collect_client_cb(
    client_id: *const c_char,
    display_name: *const c_char,
    hidden: bool,
    ctx: *mut c_void,
) {
    if client_id.is_null() || display_name.is_null() || ctx.is_null() {
        return;
    }
    unsafe {
        let out = &mut *(ctx.cast::<Vec<DetectedClient>>());
        let id = CStr::from_ptr(client_id).to_string_lossy().into_owned();
        let name = CStr::from_ptr(display_name).to_string_lossy().into_owned();
        out.push(DetectedClient {
            id,
            display_name: name,
            is_hidden: hidden,
        });
    }
}

pub fn enumerate_clients() -> Vec<DetectedClient> {
    let mut out = Vec::new();
    unsafe {
        nolive_enumerate_clients(collect_client_cb, (&raw mut out).cast::<c_void>());
    }
    out
}

pub fn run_daemon(cfg: &DaemonConfig) -> i32 {
    let excluded_c: Vec<CString> = cfg
        .excluded_bundles
        .iter()
        .filter_map(|s| CString::new(s.as_str()).ok())
        .collect();
    let excluded_ptrs: Vec<*const c_char> = excluded_c.iter().map(|s| s.as_ptr()).collect();

    let raw = RawDaemonConfig {
        verbose: cfg.verbose,
        excluded_bundles: if excluded_ptrs.is_empty() {
            ptr::null()
        } else {
            excluded_ptrs.as_ptr()
        },
        excluded_bundles_len: excluded_ptrs.len(),
    };

    unsafe { nolive_daemon_run(&raw) }
}

#[cfg(test)]
mod security_tests {
    use std::ffi::{CString, c_char};
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    unsafe extern "C" {
        fn nolive_path_is_exact_target(
            candidate: *const c_char,
            expected: *const c_char,
            expect_directory: bool,
        ) -> bool;
        fn nolive_menubar_agent_resolved_path_ok(path: *const c_char) -> bool;
    }

    fn matches(candidate: &PathBuf, expected: &PathBuf, directory: bool) -> bool {
        let left = CString::new(candidate.to_str().unwrap()).unwrap();
        let right = CString::new(expected.to_str().unwrap()).unwrap();
        unsafe { nolive_path_is_exact_target(left.as_ptr(), right.as_ptr(), directory) }
    }

    #[test]
    fn menubar_agent_path_accepts_only_the_system_executable() {
        let check = |path: &str| {
            let value = CString::new(path).unwrap();
            unsafe { nolive_menubar_agent_resolved_path_ok(value.as_ptr()) }
        };
        assert!(check(
            "/System/Library/CoreServices/MenuBarAgent.app/Contents/MacOS/MenuBarAgent"
        ));
        assert!(check(
            "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/MenuBarAgent"
        ));
        assert!(!check(
            "/System/Library/CoreServices/Foo/MenuBarAgent.app/Contents/MacOS/MenuBarAgent"
        ));
        assert!(!check("/tmp/MenuBarAgent"));
        assert!(!check(
            "/System/Library/CoreServices/../CoreServices/MenuBarAgent.app/Contents/MacOS/MenuBarAgent"
        ));
        assert!(!check(
            "/System/Library/CoreServices/MenuBarAgent.app/Contents/MacOS/Other"
        ));
    }

    #[test]
    fn exact_path_match_resolves_symlinks_and_rejects_neighbors() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("nolive-path-{nanos}"));
        let prefs = root.join("Preferences");
        let other = root.join("Other");
        fs::create_dir_all(&prefs).unwrap();
        fs::create_dir_all(&other).unwrap();
        let plist = prefs.join("com.apple.universalaccess.plist");
        fs::write(&plist, b"test").unwrap();
        let link = root.join("PrefsLink");
        symlink(&prefs, &link).unwrap();
        let file_link = root.join("plist-link");
        symlink(&plist, &file_link).unwrap();
        let inside = prefs.join("other.plist");
        fs::write(&inside, b"no").unwrap();
        let _cleanup = scopeguard_remove(&root);

        assert!(!matches(&link, &prefs, true));
        assert!(!matches(&other, &prefs, true));
        assert!(!matches(&inside, &prefs, true));
        assert!(!matches(&prefs, &prefs, false));
        assert!(matches(&prefs, &prefs, true));
        assert!(matches(&plist, &plist, false));
        assert!(!matches(&file_link, &plist, false));
        assert!(!matches(&inside, &plist, false));
        let via_dotdot = prefs.join("../Preferences");
        assert!(matches(&via_dotdot, &prefs, true));
        let different_case = prefs.join("COM.APPLE.UNIVERSALACCESS.PLIST");
        assert!(matches(&different_case, &plist, false));
        let prefs_alias = root.join("Prefs2");
        fs::create_dir(&prefs_alias).unwrap();
        let linked_plist = prefs_alias.join("com.apple.universalaccess.plist");
        symlink(&plist, &linked_plist).unwrap();
        assert!(!matches(&linked_plist, &plist, false));
        assert!(!matches(&linked_plist, &linked_plist, false));
    }

    struct RemoveOnDrop(PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scopeguard_remove(path: &PathBuf) -> RemoveOnDrop {
        RemoveOnDrop(path.clone())
    }
}
