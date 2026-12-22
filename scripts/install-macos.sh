#!/bin/bash
# Build NoLive from this checkout, sign it, and install a per-user LaunchAgent.
# This script does not download release binaries.
# Compatible with macOS /bin/bash 3.2.
set -euo pipefail

ROOT_DIR="$(cd "$(/usr/bin/dirname "$0")/.." && pwd)"
HOST_ARCH="$(/usr/bin/uname -m)"
HOST_OS="$(/usr/bin/uname -s)"
BUNDLE_ID="com.ctrlcmdshft.NoLive"
LEGACY_BUNDLE_ID="io.nolive.app"
AGENT_LABEL="${BUNDLE_ID}"
SRC_BIN=""

if [ -z "${HOME:-}" ] || [ "$HOME" = "/" ] || [ "${HOME#/}" = "$HOME" ]; then
  echo "error: HOME must be set to an absolute path other than /" >&2
  exit 1
fi

if [ -w "/Applications" ] || [ ! -e "/Applications" ]; then
  APP_BUNDLE="/Applications/NoLive.app"
else
  APP_BUNDLE="${HOME}/Applications/NoLive.app"
fi
APP_BIN="${APP_BUNDLE}/Contents/MacOS/nolive"

STAGE_TMPDIR=""
cleanup_tmpdirs() {
  if [ -n "$STAGE_TMPDIR" ]; then
    /bin/rm -rf "$STAGE_TMPDIR"
  fi
}
trap cleanup_tmpdirs EXIT

is_sha1() {
  local value="$1"
  if [ "${#value}" -ne 40 ]; then
    return 1
  fi
  case "$value" in
    *[!0-9A-Fa-f]*) return 1 ;;
  esac
  return 0
}

# Reads `security find-identity` lines on stdin. Prints the SHA-1 and the
# certificate name of the first identity whose name starts with "Apple Development".
pick_apple_development() {
  /usr/bin/awk '
    function is_sha1(s,    i, c) {
      if (length(s) != 40) return 0
      for (i = 1; i <= 40; i++) {
        c = substr(s, i, 1)
        if (index("0123456789abcdefABCDEF", c) == 0) return 0
      }
      return 1
    }
    {
      if (!is_sha1($2)) next
      q1 = index($0, "\"")
      if (q1 == 0) next
      rest = substr($0, q1 + 1)
      q2 = index(rest, "\"")
      if (q2 == 0) next
      name = substr(rest, 1, q2 - 1)
      prefix = "Apple Development"
      if (substr(name, 1, length(prefix)) != prefix) next
      after = substr(name, length(prefix) + 1, 1)
      if (after != "" && after != ":") next
      print $2
      print name
      exit
    }
  '
}

remove_exact() {
  local target="$1"
  case "$target" in
    /Applications/NoLive.app|\
    "${HOME}/Applications/NoLive.app"|\
    "${HOME}/Library/Caches/io.nolive.app"|\
    "${HOME}/Library/Caches/${BUNDLE_ID}"|\
    "${HOME}/Library/Logs/NoLive.log"|\
    "${HOME}/Library/Logs/io.nolive.agent.log"|\
    "${HOME}/Library/Logs/io.nolive.app.log"|\
    "${HOME}/Library/Preferences/io.nolive.app.plist"|\
    "${HOME}/Library/Preferences/${BUNDLE_ID}.plist"|\
    "${HOME}/Library/LaunchAgents/io.nolive.agent.plist"|\
    "${HOME}/Library/LaunchAgents/io.nolive.app.plist"|\
    "${HOME}/Library/LaunchAgents/${AGENT_LABEL}.plist")
      ;;
    *)
      echo "error: refusing to remove unexpected path: ${target}" >&2
      return 1
      ;;
  esac
  if [ ! -e "$target" ] && [ ! -L "$target" ]; then
    return 0
  fi
  if [ -L "$target" ]; then
    /bin/rm -f "$target"
    return 0
  fi
  if [ -d "$target" ]; then
    /bin/rm -rf "$target"
    return 0
  fi
  /bin/rm -f "$target"
}

resolve_cargo() {
  local cargo_bin="" tc
  if [ -n "${CARGO:-}" ]; then
    cargo_bin="$CARGO"
  elif command -v cargo >/dev/null 2>&1; then
    cargo_bin="$(command -v cargo)"
  elif [ -x "${HOME}/.cargo/bin/cargo" ]; then
    cargo_bin="${HOME}/.cargo/bin/cargo"
  else
    shopt -s nullglob
    for tc in "${HOME}"/.rustup/toolchains/*/bin/cargo; do
      if [ -x "$tc" ]; then
        cargo_bin="$tc"
        break
      fi
    done
    shopt -u nullglob
  fi
  case "$cargo_bin" in
    /*) ;;
    *)
      echo "error: cargo not found; install Rust from https://rustup.rs or set CARGO to an absolute path" >&2
      exit 1
      ;;
  esac
  if [ ! -x "$cargo_bin" ]; then
    echo "error: cargo is not executable: ${cargo_bin}" >&2
    exit 1
  fi
  printf '%s\n' "$cargo_bin"
}

check_macos_version() {
  if [ "${NOLIVE_SKIP_OS_CHECK:-0}" = "1" ]; then
    return 0
  fi
  local ver
  ver="$(/usr/bin/sw_vers -productVersion 2>/dev/null || echo "0.0")"
  if ! /usr/bin/awk -v v="$ver" 'BEGIN {
    split(v, a, ".");
    maj = a[1] + 0; min = a[2] + 0;
    exit (maj > 27 || (maj == 27 && min >= 3)) ? 0 : 1;
  }'; then
    echo "error: NoLive requires macOS 27.3 or later (detected macOS ${ver})" >&2
    exit 1
  fi
}

require_darwin_arm64() {
  if [ "$HOST_OS" != "Darwin" ]; then
    echo "error: NoLive is macOS 27.3+ only (detected '${HOST_OS}')" >&2
    exit 1
  fi
  if [ "$HOST_ARCH" != "arm64" ]; then
    echo "error: NoLive requires Apple Silicon (arm64); detected '${HOST_ARCH}'" >&2
    exit 1
  fi
}

build_from_source() {
  local cargo_bin toolchain_dir build_path arch
  cargo_bin="$(resolve_cargo)"
  toolchain_dir="$(/usr/bin/dirname "$cargo_bin")"
  build_path="${toolchain_dir}:/usr/bin:/bin:/usr/sbin:/sbin"
  if [ ! -f "${ROOT_DIR}/Cargo.lock" ]; then
    echo "error: Cargo.lock is missing; the build requires a lockfile" >&2
    exit 1
  fi
  echo "==> Building NoLive from source (${HOST_ARCH})..."
  env "PATH=${build_path}" "RUSTC=${toolchain_dir}/rustc" \
    "$cargo_bin" build --manifest-path "${ROOT_DIR}/Cargo.toml" --release --locked
  SRC_BIN="${ROOT_DIR}/target/release/nolive"
  if [ ! -x "$SRC_BIN" ]; then
    echo "error: built binary not found at ${SRC_BIN}" >&2
    exit 1
  fi
  arch="$(/usr/bin/lipo -archs "$SRC_BIN" 2>/dev/null || true)"
  if [ "$arch" != "arm64" ]; then
    echo "error: expected an arm64 binary, found '${arch:-unknown}'" >&2
    exit 1
  fi
}

read_bundle_id() {
  /usr/bin/plutil -extract CFBundleIdentifier raw -o - "$1" 2>/dev/null || true
}

sign_app() {
  local app_path="$1"
  local sign_sha="" sign_name="" mode="" inner details ents picked
  inner="${app_path}/Contents/MacOS/nolive"

  if [ -n "${NOLIVE_CODESIGN_SHA1:-}" ]; then
    if ! is_sha1 "$NOLIVE_CODESIGN_SHA1"; then
      echo "error: NOLIVE_CODESIGN_SHA1 must be exactly 40 hexadecimal characters" >&2
      exit 1
    fi
    sign_sha="$NOLIVE_CODESIGN_SHA1"
    mode="sha1"
  else
    picked="$(/usr/bin/security find-identity -v -p codesigning 2>/dev/null | pick_apple_development || true)"
    sign_sha="$(printf '%s\n' "$picked" | /usr/bin/awk 'NR==1 { print; exit }')"
    sign_name="$(printf '%s\n' "$picked" | /usr/bin/awk 'NR==2 { print; exit }')"
    if is_sha1 "$sign_sha"; then
      mode="dev"
    else
      mode="adhoc"
    fi
  fi

  if [ "$mode" = "adhoc" ]; then
    echo "warning: no Apple Development signing identity found." >&2
    echo "warning: NoLive.app will be ad-hoc signed with the hardened runtime." >&2
    echo "warning: Gatekeeper treats an ad-hoc signature as a new app after every rebuild." >&2
    echo "warning: install an Apple Development certificate, or set NOLIVE_CODESIGN_SHA1 to a SHA-1 from: security find-identity -v -p codesigning" >&2
    /usr/bin/codesign --force --options runtime --sign - "$inner"
    /usr/bin/codesign --force --options runtime --sign - "$app_path"
  else
    if [ -n "$sign_name" ]; then
      echo "==> Signing with ${sign_name} (${sign_sha})"
    else
      echo "==> Signing with identity ${sign_sha}"
    fi
    /usr/bin/codesign --force --options runtime --sign "$sign_sha" "$inner"
    /usr/bin/codesign --force --options runtime --sign "$sign_sha" "$app_path"
  fi

  /usr/bin/codesign --verify --strict --verbose=2 "$app_path"
  details="$(/usr/bin/codesign -dv "$app_path" 2>&1 || true)"
  if ! printf '%s\n' "$details" | /usr/bin/awk '/flags=/ && /runtime/ { found = 1 } END { exit found ? 0 : 1 }'; then
    echo "error: signature is missing the hardened runtime" >&2
    exit 1
  fi
  ents="$(/usr/bin/codesign -d --entitlements :- "$app_path" 2>&1 || true)"
  if printf '%s\n' "$ents" | /usr/bin/grep -q '<key>'; then
    echo "error: signature contains entitlements; this build must not add any" >&2
    exit 1
  fi
}

CLI_LINK_PATH=""
CLI_IN_PATH=0

path_contains() {
  case ":${PATH:-}:" in
    *":${1}:"*) return 0 ;;
    *) return 1 ;;
  esac
}

link_cli() {
  local target_dir="" candidate dest
  # Prefer a writable candidate that is already on PATH so `nolive` works immediately.
  for candidate in /opt/homebrew/bin /usr/local/bin "${HOME}/.local/bin"; do
    if [ -d "$candidate" ] && [ -w "$candidate" ] && path_contains "$candidate"; then
      target_dir="$candidate"
      break
    fi
  done
  if [ -z "$target_dir" ]; then
    for candidate in /opt/homebrew/bin /usr/local/bin "${HOME}/.local/bin"; do
      if [ -d "$candidate" ] && [ -w "$candidate" ]; then
        target_dir="$candidate"
        break
      fi
    done
  fi
  if [ -z "$target_dir" ]; then
    target_dir="${HOME}/.local/bin"
    /bin/mkdir -p "$target_dir"
  fi
  dest="${target_dir}/nolive"
  if [ -e "$dest" ] && [ ! -L "$dest" ]; then
    echo "error: ${dest} exists and is not a symlink; not replacing it" >&2
    exit 1
  fi
  /bin/ln -sfn "$APP_BIN" "$dest"
  CLI_LINK_PATH="$dest"
  if path_contains "$target_dir"; then
    CLI_IN_PATH=1
  else
    CLI_IN_PATH=0
  fi
  echo "==> Linked CLI: ${dest} -> ${APP_BIN}"
}

retire_launch_agent() {
  local label="$1"
  local uid plist
  uid="$(/usr/bin/id -u)"
  /bin/launchctl bootout "gui/${uid}/${label}" >/dev/null 2>&1 || true
  /bin/launchctl disable "gui/${uid}/${label}" >/dev/null 2>&1 || true
  plist="${HOME}/Library/LaunchAgents/${label}.plist"
  remove_exact "$plist"
}

retire_known_agents() {
  retire_launch_agent "$AGENT_LABEL"
  retire_launch_agent "io.nolive.agent"
  retire_launch_agent "io.nolive.app"
}

run_installed_uninstall() {
  local bundle="$1"
  local bin resolved bid
  bin="${bundle}/Contents/MacOS/nolive"
  if [ ! -x "$bin" ]; then
    return 0
  fi
  resolved="$(/usr/bin/python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$bin" 2>/dev/null || true)"
  case "$resolved" in
    */NoLive.app/Contents/MacOS/nolive) ;;
    *)
      echo "warning: ${bin} does not resolve inside NoLive.app; not executing it" >&2
      return 0
      ;;
  esac
  bid="$(read_bundle_id "${bundle}/Contents/Info.plist")"
  case "$bid" in
    "$BUNDLE_ID"|"$LEGACY_BUNDLE_ID") ;;
    *)
      echo "warning: ${bundle} bundle id is '${bid:-unknown}'; not executing it" >&2
      return 0
      ;;
  esac
  if [ "$bid" = "$LEGACY_BUNDLE_ID" ]; then
    "$bin" show || true
  fi
  "$bin" uninstall || true
}

do_install() {
  local plist_id
  require_darwin_arm64
  check_macos_version
  build_from_source
  plist_id="$(read_bundle_id "${ROOT_DIR}/Info.plist")"
  if [ "$plist_id" != "$BUNDLE_ID" ]; then
    echo "error: Info.plist bundle id is '${plist_id}', expected ${BUNDLE_ID}" >&2
    exit 1
  fi

  STAGE_TMPDIR="$(/usr/bin/mktemp -d /tmp/nolive-stage.XXXXXX)"
  /bin/chmod 0700 "$STAGE_TMPDIR"
  local staged="${STAGE_TMPDIR}/NoLive.app"
  /bin/mkdir -p "${staged}/Contents/MacOS" "${staged}/Contents/Resources"
  /bin/cp "${ROOT_DIR}/Info.plist" "${staged}/Contents/Info.plist"
  /bin/cp "$SRC_BIN" "${staged}/Contents/MacOS/nolive"
  /bin/chmod 0755 "${staged}/Contents/MacOS/nolive"
  if [ -f "${ROOT_DIR}/assets/AppIcon.icns" ]; then
    /bin/cp "${ROOT_DIR}/assets/AppIcon.icns" "${staged}/Contents/Resources/AppIcon.icns"
  fi
  sign_app "$staged"

  echo "==> Installing ${APP_BUNDLE}"
  echo "==> Stopping any existing NoLive LaunchAgent..."
  retire_known_agents
  /bin/mkdir -p "$(/usr/bin/dirname "$APP_BUNDLE")"
  remove_exact "$APP_BUNDLE"
  /usr/bin/ditto "$staged" "$APP_BUNDLE"
  /usr/bin/codesign --verify --strict "$APP_BUNDLE"
  link_cli

  echo "==> Installing LaunchAgent..."
  if [ "$#" -gt 0 ]; then
    "$APP_BIN" install "$@"
  else
    "$APP_BIN" install
  fi
  echo ""
  "$APP_BIN" status
  echo ""
  if [ "$CLI_IN_PATH" = "1" ]; then
    echo "Done. Run \`nolive grant\` and approve only the requested preferences item (no Full Disk Access)."
  else
    local display_bin="${CLI_LINK_PATH:-$APP_BIN}"
    case "$display_bin" in
      "${HOME}/"*) display_bin="~/${display_bin#${HOME}/}" ;;
    esac
    echo "Done. Run \`${display_bin} grant\` now (or open a new Terminal and run \`nolive grant\` if that directory is on PATH) and approve only the requested preferences item (no Full Disk Access)."
  fi
}

do_uninstall() {
  local bundle link target
  for bundle in /Applications/NoLive.app "${HOME}/Applications/NoLive.app"; do
    run_installed_uninstall "$bundle"
  done
  retire_known_agents
  remove_exact "/Applications/NoLive.app"
  remove_exact "${HOME}/Applications/NoLive.app"

  for link in /opt/homebrew/bin/nolive /usr/local/bin/nolive "${HOME}/.local/bin/nolive"; do
    if [ -L "$link" ]; then
      target="$(/usr/bin/readlink "$link" || true)"
      case "$target" in
        */NoLive.app/Contents/MacOS/nolive)
          /bin/rm -f "$link"
          echo "Removed ${link}"
          ;;
      esac
    fi
  done

  remove_exact "${HOME}/Library/Caches/io.nolive.app"
  remove_exact "${HOME}/Library/Caches/${BUNDLE_ID}"
  remove_exact "${HOME}/Library/Logs/NoLive.log"
  remove_exact "${HOME}/Library/Logs/io.nolive.agent.log"
  remove_exact "${HOME}/Library/Logs/io.nolive.app.log"
  remove_exact "${HOME}/Library/Preferences/io.nolive.app.plist"
  remove_exact "${HOME}/Library/Preferences/${BUNDLE_ID}.plist"
  echo "NoLive uninstalled."
}

do_status() {
  local bundle
  for bundle in /Applications/NoLive.app "${HOME}/Applications/NoLive.app"; do
    if [ -x "${bundle}/Contents/MacOS/nolive" ]; then
      "${bundle}/Contents/MacOS/nolive" status
      return 0
    fi
  done
  echo "NoLive is not installed."
}

if [ "${NOLIVE_INSTALL_LIB:-0}" = "1" ]; then
  case "${BASH_SOURCE[0]}" in
    "$0") exit 0 ;;
    *) return 0 ;;
  esac
fi

cmd="${1:-install}"
case "$cmd" in
  install)
    if [ "$#" -gt 0 ]; then
      shift
    fi
    if [ "$#" -gt 0 ]; then
      do_install "$@"
    else
      do_install
    fi
    ;;
  uninstall)
    do_uninstall
    ;;
  status)
    do_status
    ;;
  *)
    echo "Usage: $0 [install [DAEMON_OPTS...] | status | uninstall]" >&2
    echo "Build from this checkout, sign the app, and install a per-user LaunchAgent." >&2
    echo "This script does not download release binaries." >&2
    exit 2
    ;;
esac
