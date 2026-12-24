#!/usr/bin/env bash
set -euo pipefail

# Explicit inside-out Developer ID (or ad-hoc '-') code signing, notarization, and stapling
# for ULTRON.app and its compressed Apple Silicon .dmg (no --deep on outer .app!).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

APP_PATH=""
DMG_PATH=""
APP_ENTITLEMENTS="${REPO_ROOT}/src-tauri/entitlements.plist"
SIDECAR_ENTITLEMENTS="${REPO_ROOT}/src-tauri/sidecar.entitlements"
IDENTITY="${APPLE_SIGNING_IDENTITY:--}"

usage() {
  cat <<'EOF'
Usage: scripts/sign-and-notarize-macos.sh [--app <ULTRON.app>] [--dmg <ULTRON.dmg>] [options]

Options:
  --app <path>                  Path to ULTRON.app to sign inside-out
  --dmg <path>                  Path to ULTRON.dmg to sign, notarize, and staple
  --identity <identity>         Developer ID identity (defaults to $APPLE_SIGNING_IDENTITY or '-' ad-hoc)
  --entitlements <plist>        Main app entitlements plist
  --sidecar-entitlements <plist> Bundled Python helper entitlements plist
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --app) APP_PATH="$2"; shift 2 ;;
    --dmg) DMG_PATH="$2"; shift 2 ;;
    --identity) IDENTITY="$2"; shift 2 ;;
    --entitlements) APP_ENTITLEMENTS="$2"; shift 2 ;;
    --sidecar-entitlements) SIDECAR_ENTITLEMENTS="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ -z "${APP_PATH}" && -z "${DMG_PATH}" ]]; then
  echo "Error: provide at least --app or --dmg." >&2
  usage >&2
  exit 2
fi

SIGN_FLAGS=(--force --sign "${IDENTITY}")
if [[ "${IDENTITY}" != "-" ]]; then
  SIGN_FLAGS+=(--options runtime --timestamp)
fi

sign_macho_file() {
  local target="$1"
  shift || true
  if [[ -L "${target}" ]]; then
    return 0
  fi
  if file -b "${target}" | grep -q "Mach-O"; then
    /usr/bin/codesign "${SIGN_FLAGS[@]}" "$@" "${target}"
  fi
}

notarize_and_staple() {
  local submit_artifact="$1"
  local staple_target="${2:-$1}"
  local auth_args=()

  if [[ -n "${APPLE_KEYCHAIN_PROFILE:-}" ]]; then
    auth_args=(--keychain-profile "${APPLE_KEYCHAIN_PROFILE}")
  elif [[ -n "${APPLE_API_KEY_PATH:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
    auth_args=(--key "${APPLE_API_KEY_PATH}" --key-id "${APPLE_API_KEY_ID}" --issuer "${APPLE_API_ISSUER}")
  elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]]; then
    auth_args=(--apple-id "${APPLE_ID}" --password "${APPLE_APP_PASSWORD}" --team-id "${APPLE_TEAM_ID}")
  else
    echo "WARN: Notary credentials not set; skipping notarytool/stapler for ${staple_target}."
    return 0
  fi

  echo "Submitting ${submit_artifact} to Apple notarytool..."
  xcrun notarytool submit "${submit_artifact}" "${auth_args[@]}" --wait
  echo "Stapling notarization ticket to ${staple_target}..."
  xcrun stapler staple "${staple_target}"
  xcrun stapler validate "${staple_target}"
}

if [[ -n "${APP_PATH}" ]]; then
  if [[ ! -d "${APP_PATH}" ]]; then
    echo "Error: app bundle not found at ${APP_PATH}" >&2
    exit 1
  fi
  CONTENTS="${APP_PATH}/Contents"

  echo "Clearing extended attributes on ${APP_PATH}..."
  /usr/bin/xattr -cr "${APP_PATH}"

  # 1. Sign all bundled shared libraries & Python C extensions (.dylib / .so), skipping symlinks.
  echo "Signing nested .dylib and .so binaries inside-out..."
  while IFS= read -r -d '' lib; do
    sign_macho_file "${lib}"
  done < <(find "${CONTENTS}" -type f \( -name '*.dylib' -o -name '*.so' \) -print0)

  # 2. Sign non-symlink Python helper executables with sidecar.entitlements.
  if [[ -f "${CONTENTS}/Frameworks/Python.framework/Versions/3.12/Python" && ! -L "${CONTENTS}/Frameworks/Python.framework/Versions/3.12/Python" ]]; then
    echo "Signing Python.framework executable..."
    sign_macho_file "${CONTENTS}/Frameworks/Python.framework/Versions/3.12/Python" --entitlements "${SIDECAR_ENTITLEMENTS}"
  fi

  # 3. Sign any embedded .framework bundles inside-out (Versions/* first, then outer .framework).
  #    Re-apply sidecar.entitlements to Python.framework so Versions/3.12/Python keeps
  #    com.apple.security.cs.allow-unsigned-executable-memory.
  if [[ -d "${CONTENTS}/Frameworks" ]]; then
    while IFS= read -r -d '' fw; do
      echo "Signing embedded framework ${fw}..."
      if [[ "$(basename "${fw}")" == "Python.framework" ]]; then
        if [[ -d "${fw}/Versions/3.12" ]]; then
          /usr/bin/codesign "${SIGN_FLAGS[@]}" --entitlements "${SIDECAR_ENTITLEMENTS}" "${fw}/Versions/3.12"
        fi
        /usr/bin/codesign "${SIGN_FLAGS[@]}" --entitlements "${SIDECAR_ENTITLEMENTS}" "${fw}"
      else
        while IFS= read -r -d '' fw_bin; do
          sign_macho_file "${fw_bin}"
        done < <(find "${fw}/Versions" -type f -perm -111 -print0 2>/dev/null || true)
        /usr/bin/codesign "${SIGN_FLAGS[@]}" "${fw}"
      fi
    done < <(find "${CONTENTS}/Frameworks" -maxdepth 1 -type d -name '*.framework' -print0)
  fi

  # 4. Sign helper executables in Contents/MacOS/ before signing the outer .app bundle.
  MAIN_EXE="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "${CONTENTS}/Info.plist" 2>/dev/null || true)"
  if [[ -d "${CONTENTS}/MacOS" ]]; then
    while IFS= read -r -d '' helper; do
      if [[ "$(basename "${helper}")" != "${MAIN_EXE}" ]]; then
        echo "Signing helper executable ${helper}..."
        sign_macho_file "${helper}" --entitlements "${SIDECAR_ENTITLEMENTS}"
      fi
    done < <(find "${CONTENTS}/MacOS" -maxdepth 1 -type f -perm -111 -print0)
  fi

  # 5. Sign outer .app LAST (without --deep!) using main Hardened Runtime entitlements.
  echo "Signing outer app bundle ${APP_PATH} (identity: ${IDENTITY})..."
  /usr/bin/codesign "${SIGN_FLAGS[@]}" --entitlements "${APP_ENTITLEMENTS}" "${APP_PATH}"

  echo "Verifying app code signature..."
  /usr/bin/codesign --verify --deep --strict --verbose=2 "${APP_PATH}"

  if [[ "${IDENTITY}" != "-" ]]; then
    TMP_NOTARY_DIR="$(mktemp -d "${TMPDIR:-/tmp}/ultron-notary-XXXXXX")"
    TMP_ZIP="${TMP_NOTARY_DIR}/ultron-notary.zip"
    trap 'rm -rf "${TMP_NOTARY_DIR:-}"' EXIT
    echo "Archiving ${APP_PATH} for notarization..."
    /usr/bin/ditto -c -k --keepParent "${APP_PATH}" "${TMP_ZIP}"
    notarize_and_staple "${TMP_ZIP}" "${APP_PATH}"
    rm -rf "${TMP_NOTARY_DIR}"
    trap - EXIT
    echo "Checking Gatekeeper assessment on ${APP_PATH}..."
    if /usr/bin/xcrun stapler validate "${APP_PATH}"; then
      /usr/sbin/spctl --assess --type execute -vvv "${APP_PATH}"
    else
      echo "WARN: stapler validate failed or ticket missing; skipping spctl --assess for ${APP_PATH}." >&2
      if [[ "${REQUIRE_NOTARIZED:-0}" == "1" ]]; then
        exit 1
      fi
    fi
  fi
fi

if [[ -n "${DMG_PATH}" ]]; then
  if [[ ! -f "${DMG_PATH}" ]]; then
    echo "Error: DMG not found at ${DMG_PATH}" >&2
    exit 1
  fi
  echo "Signing DMG ${DMG_PATH} (identity: ${IDENTITY})..."
  DMG_FLAGS=(--force --sign "${IDENTITY}")
  if [[ "${IDENTITY}" != "-" ]]; then
    DMG_FLAGS+=(--timestamp)
  fi
  /usr/bin/codesign "${DMG_FLAGS[@]}" "${DMG_PATH}"

  if [[ "${IDENTITY}" != "-" ]]; then
    notarize_and_staple "${DMG_PATH}"
    if /usr/bin/xcrun stapler validate "${DMG_PATH}"; then
      /usr/sbin/spctl --assess --type open --context context:primary-signature -vvv "${DMG_PATH}"
    else
      echo "WARN: stapler validate failed or ticket missing; skipping spctl --assess for ${DMG_PATH}." >&2
      if [[ "${REQUIRE_NOTARIZED:-0}" == "1" ]]; then
        exit 1
      fi
    fi
  else
    echo "WARN: Ad-hoc signing ('-') used; skipping notarytool/stapler/spctl for ${DMG_PATH}."
  fi
fi
