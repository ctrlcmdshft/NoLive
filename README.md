<p align="center">
  <img src="assets/icon.png" alt="NoLive App Icon" width="112">
</p>

<h1 align="center">NoLive</h1>

<p align="center">
  <strong>Hide macOS Protection Override Live Activities and their persistent menu bar icon natively.</strong>
  <br>
  <sub>macOS 27.3/27.4+ · Rootless · No Full Disk Access · No Accessibility · No SIP changes · Fast · Lightweight · Secure</sub>
</p>

This is [ctrlcmdshft/NoLive](https://github.com/ctrlcmdshft/NoLive), a fork of [syscl/NoLive](https://github.com/syscl/NoLive) for building on your own Mac. Upstream copyright is unchanged; see [NOTICE](NOTICE). The license is GPL-3.0-only ([LICENSE](LICENSE)).

<table>
  <tr>
    <td align="center" width="50%">
      <strong>Before</strong><br>
      <img src="assets/liveactivities_icons.png" alt="macOS 27.3 Now Playing pill next to the persistent Protection Override pill" width="380"><br>
      <sub>Protection Override pill</sub>
    </td>
    <td align="center" width="50%">
      <strong>After</strong><br>
      <img src="assets/now_playing.png" alt="Native macOS 27 Now Playing popover with Protection Override icon hidden" width="380"><br>
      <sub>Indicator hidden, Now Playing intact</sub>
    </td>
  </tr>
</table>

- **Native menu bar:** Updates Control Center's built-in allowlist via `CFPreferences` with no overlays or UI hacks. Now Playing, Focus, Spotlight, VPN, Time Machine, and other Live Activities stay native.
- **Scoped permissions:** `nolive grant` requests the universalaccess plist and the Control Center Preferences folder only. No `sudo`, no Full Disk Access. The panels accept only those exact paths.
- **Tiny & event-driven:** Single Rust + Objective-C binary; zero polling subprocesses, zero wakeups while locked.
- **Cleanly reversible:** Pause anytime with `nolive stop`, or restore macOS defaults with `nolive uninstall` or `scripts/install-macos.sh uninstall`.

---

## Install

Build and install from a clone. This does not download a NoLive binary.

```bash
git clone https://github.com/ctrlcmdshft/NoLive.git && cd NoLive && bash scripts/install-macos.sh
```

Then grant the two preference scopes and approve only the item the panel names:

```bash
nolive grant
```

The script compiles with `cargo build --locked --release` and the Objective-C bridge, signs `NoLive.app`, installs it to `/Applications` (or `~/Applications` if `/Applications` is not writable), links the `nolive` command, and loads a per-user LaunchAgent.

Requires:

- Apple Silicon Mac, macOS 27.3 or later (verified through 27.4)
- Xcode Command Line Tools (`xcode-select --install`)
- Rust (`https://rustup.rs`)

No Xcode, sudo, Full Disk Access, or SIP change is required. The locked build fetches the crate sources named in `Cargo.lock` from crates.io. It does not download a prebuilt NoLive.

### Signing

The installer signs with the hardened runtime and does not add entitlements.

- If `NOLIVE_CODESIGN_SHA1` is a 40-character SHA-1, that identity is used. `security find-identity -v -p codesigning` prints the SHA-1.
- Otherwise the first certificate whose name starts with `Apple Development` is used.
- If neither is available, the app is ad-hoc signed and the script prints a warning. Gatekeeper treats that signature as a different app after every rebuild.

---

## Update

```bash
nolive update
```

`nolive -update` and `nolive --update` do the same thing. Any extra argument is a usage error.

The checkout is `NOLIVE_SOURCE_DIR` when that variable is a non-empty absolute path, and `~/Developer/NoLive` otherwise. The command does not clone the repository and does not download a prebuilt binary. If that directory is missing, clone `https://github.com/ctrlcmdshft/NoLive` into `~/Developer/NoLive` (or set `NOLIVE_SOURCE_DIR`) and run `scripts/install.sh`.

The directory must be a git worktree on a clean `main` branch whose `origin` is exactly one of:

- `https://github.com/ctrlcmdshft/NoLive`
- `https://github.com/ctrlcmdshft/NoLive.git`
- `git@github.com:ctrlcmdshft/NoLive`
- `git@github.com:ctrlcmdshft/NoLive.git`

It fetches `origin`, checks the SSH signature on `origin/main`, and fast-forwards. If `main` has diverged, it stops instead of resetting. When the checkout is already at `origin/main`, it prints the short SHA and leaves the installed app alone. When the checkout moves forward, it runs `scripts/install.sh` and then applies any `--exclude` bundle IDs that were stored in `~/Library/LaunchAgents/com.ctrlcmdshft.NoLive.plist`.

---

## Uninstall

From the clone:

```bash
bash scripts/install-macos.sh uninstall
```

Uninstall restores Live Activity visibility and the Control Center menu bar entry first, then removes the LaunchAgent (`com.ctrlcmdshft.NoLive` and a previous `io.nolive.agent`), `/Applications/NoLive.app`, the `nolive` link, saved access bookmarks, and this app's log and cache files.

`nolive uninstall` does the restore and LaunchAgent removal. The shell script also deletes the app bundle.

---

## Permissions

`nolive grant` asks for two scopes and nothing else:

| Access | Path | What is written |
| --- | --- | --- |
| Live Activity opt-out | `~/Library/Preferences/com.apple.universalaccess.plist` | the hidden-clients list, through the system Live Activity API |
| Control Center menu bar | `~/Library/Group Containers/group.com.apple.controlcenter/Library/Preferences` | the `trackedApplications` allowlist entry |

The panels accept only those exact paths after symlink resolution. A saved bookmark is checked again every time it is loaded, and dropped if it points anywhere else. NoLive does not need Full Disk Access, Accessibility, or Protection Override permission.

Reinstalling moves bookmarks, logs, and cache off the old `io.nolive.app` / `io.nolive.agent` names and stops that LaunchAgent so both copies are not running. A bookmark created for the old bundle id may not transfer; run `nolive grant` again if status says access is not granted.

---

## Usage

```bash
nolive install                # Install and start the background LaunchAgent
nolive update                 # Fast-forward the trusted checkout, verify it, and reinstall
nolive grant                  # Grant App Data access (no Full Disk Access) and apply immediately
nolive status                 # Check API, Control Center allowlist, LaunchAgent, and detected apps
nolive stop                   # Stop the background LaunchAgent without uninstalling
nolive uninstall              # Restore Live Activity and Control Center, then remove the LaunchAgent
nolive hide [CLIENT_ID...]    # Hide Live Activity for all detected apps (or specific IDs)
nolive show [CLIENT_ID...]    # Restore Live Activity for all detected apps (or specific IDs)
```

`nolive -update` and `nolive --update` are aliases of `nolive update`.

<details>
<summary>Optional daemon flags</summary>

Pass extra flags to `nolive install` or `nolive daemon`:

- `--exclude <BUNDLE_ID>` — Hide an additional app's menu bar icon via Control Center's allowlist (repeatable)
- `--verbose` — Log daemon events to stderr

</details>

---

## Sync from upstream

```bash
git remote add upstream https://github.com/syscl/NoLive.git
git fetch upstream
git merge upstream/main
```

This fork changes the bundle id (`com.ctrlcmdshft.NoLive`), the installer, and CI. Keep those when resolving conflicts, then run `bash scripts/install-macos.sh` again. Keep [NOTICE](NOTICE) and the GPL-3.0-only license with every copy.

---

## How It Works (macOS 27.3 / 27.4 Internals)

On macOS 27.3+ (verified through 27.4), apps granted **System & App Protection Override** (formerly *Accessibility*) trigger a two-part persistent indicator. `nolive grant` requests scoped access to just `com.apple.universalaccess.plist` (to opt apps out of Live Activities) and Control Center's preferences with **no Full Disk Access** required, and immediately applies both:

### 1. Hiding the Live Activity (`libAccessibility.dylib` + `AXVisualSupportAgent`)

Inspecting `/System/Library/LaunchAgents/com.apple.accessibility.AXVisualSupportAgent.plist` and disassembling `/usr/lib/libAccessibility.dylib` (`_AXAPIUsageSetLiveActivityHiddenForClient` → `_AXAPIUsageUpdateLiveActivityHiddenClients`) showed that Apple's opt-out API reads/writes `APIUsageLiveActivityHiddenClients` in `com.apple.universalaccess` via `CFPreferences` and posts `com.apple.accessibility.api-usage.live-activity-hidden-clients.changed`.

`NoLive` watches `com.apple.coregraphics.eventTapAdded`, cross-process `NSUserDefaults` KVO on `DisplayInUseState` (paused while locked), and application launches, coalesces those bursts into a short settle window, and pauses background sweeps while the screen is locked. It verifies persistence in a fresh child process to catch silent `cfprefsd` rejections when run from an unprivileged terminal/IDE.

Because `AXVisualSupportAgent` can show the Live Activity before it publishes the client in `DisplayInUseState`, `NoLive` also queries `CGGetEventTapList` on `eventTapAdded`. That call reads registration metadata only: it does not install a tap and does not read input. Enabled, modifying, non-Apple tap owners are opted out by bundle ID. Those apps appear in `nolive status` and can be restored with `nolive show` or `nolive uninstall`.

### 2. Hiding the Permanent Fallback Menu Bar Icon (Control Center `trackedApplications`)

Even after opting out of Live Activities, `AXVisualSupportAgent` leaves a permanent fallback menu bar icon and holds `com.apple.private.menubar.disable-user-hiding` so System Settings hides its toggle.

- `MenuBarAgent` reads per-app menu bar visibility from `trackedApplications` inside `~/Library/Group Containers/group.com.apple.controlcenter/Library/Preferences/group.com.apple.controlcenter.plist` via `MenuBarClientCore.TrackedApplicationsPreferences`.
- Querying the macOS 27.3+ kernel (`sandbox_check_and_query_approval_category`) shows that path is governed by **`kTCCServiceSystemPolicyAppData`**—**not** Full Disk Access (`kTCCServiceSystemPolicyPrivateFolders`).
- Once granted via `nolive grant`, `NoLive` reads and updates `trackedApplications` **in-process via `CFPreferences`** (zero `/usr/bin/defaults` subprocesses), watches the preferences directory via `DISPATCH_SOURCE_TYPE_VNODE`, and performs a live `isAllowed: true → false` transition so `MenuBarAgent` unregisters `AXVisualSupportAgent`'s icon. The folder picker and any saved bookmark must resolve to that Preferences directory. If the icon is still visible, NoLive sends `SIGTERM` only to a MenuBarAgent executable under `/System/Library/CoreServices/<Name>.app/Contents/MacOS/MenuBarAgent`.

---

## License

GNU General Public License v3.0 only (`GPL-3.0-only`). See [LICENSE](LICENSE) and [NOTICE](NOTICE). Original project: [syscl/NoLive](https://github.com/syscl/NoLive).
