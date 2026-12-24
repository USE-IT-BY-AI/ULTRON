#!/usr/bin/env bash
set -euo pipefail

# End-to-end Apple Silicon (aarch64-apple-darwin) .app & compressed .dmg packager.
# Builds Tauri unsigned (--bundles app --no-sign), stages pruned Python outside Contents/Resources/,
# runs explicit inside-out signing + optional notarization/stapling, and verifies the bundle.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

FROM_VENV=""
PYTHON_ARCHIVE=""
VOICES_DIR=""
MODELS_DIR=""
DOWNLOAD_VOICES=0
DOWNLOAD_MODELS=0
SKIP_TAURI_BUILD=0
APP_PATH=""
OUTPUT_DMG=""
REQUIRE_VOICES=0
REQUIRE_MODELS=0
REQUIRE_NOTARIZED=0
MAX_DMG_MIB=300
IDENTITY="${APPLE_SIGNING_IDENTITY:--}"

usage() {
  cat <<'EOF'
Usage: scripts/package-macos-arm64.sh [options]

Options:
  --from-venv <dir>       Stage pruned Python from an existing Apple Silicon venv
  --python-archive <file> Local python-build-standalone .tar.gz archive
  --voices-dir <dir>      Copy starter EN/AR Piper voices from local dir
  --download-voices       Download missing starter EN/AR Piper voices
  --models-dir <dir>      Optional directory of GPL-clean ONNX standby/voiceprint models
  --download-models       Download missing standby ONNX models (silero_vad_16k_op15.onnx, voxceleb_CAM++.onnx)
  --skip-tauri-build      Reuse an existing built ULTRON.app (requires --app-path or default target dir)
  --app-path <path>       Override path to ULTRON.app
  --output-dmg <path>     Output path for compressed .dmg
  --identity <identity>   Developer ID identity (defaults to $APPLE_SIGNING_IDENTITY or '-' ad-hoc)
  --require-voices        Fail verification if starter Piper voices are missing
  --require-models        Fail verification if standby ONNX models are missing
  --require-notarized     Fail verification unless notarized & stapled (and TAURI_UPDATER_PUBKEY is set)
  --max-dmg-mib <int>     Max compressed DMG size in MiB (default: 300)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --from-venv) FROM_VENV="$2"; shift 2 ;;
    --python-archive) PYTHON_ARCHIVE="$2"; shift 2 ;;
    --voices-dir) VOICES_DIR="$2"; shift 2 ;;
    --download-voices) DOWNLOAD_VOICES=1; shift ;;
    --models-dir) MODELS_DIR="$2"; shift 2 ;;
    --download-models) DOWNLOAD_MODELS=1; shift ;;
    --skip-tauri-build) SKIP_TAURI_BUILD=1; shift ;;
    --app-path) APP_PATH="$2"; shift 2 ;;
    --output-dmg) OUTPUT_DMG="$2"; shift 2 ;;
    --identity) IDENTITY="$2"; shift 2 ;;
    --require-voices) REQUIRE_VOICES=1; shift ;;
    --require-models) REQUIRE_MODELS=1; shift ;;
    --require-notarized) REQUIRE_NOTARIZED=1; shift ;;
    --max-dmg-mib) MAX_DMG_MIB="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ "$(uname -m)" != "arm64" ]]; then
  echo "Error: Apple Silicon (arm64) host required for aarch64-apple-darwin packaging." >&2
  exit 1
fi

if [[ "${REQUIRE_NOTARIZED}" -eq 1 && -z "${TAURI_UPDATER_PUBKEY:-}" ]]; then
  echo "Error: TAURI_UPDATER_PUBKEY is required when --require-notarized is enabled." >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

if [[ "${SKIP_TAURI_BUILD}" -eq 0 ]]; then
  # Defer updater archive creation until AFTER Python staging and inside-out signing so the
  # signed updater tarball contains the complete, notarized ULTRON.app bundle.
  BUILD_ARGS=(--target aarch64-apple-darwin --bundles app --no-sign)
  OVERRIDE_CFG="${TMP_DIR}/tauri-build-override.json"
  python3 -c '
import json, os, sys
cfg = {"bundle": {"createUpdaterArtifacts": False}}
pk = os.environ.get("TAURI_UPDATER_PUBKEY", "").strip()
if pk:
    cfg["plugins"] = {"updater": {"pubkey": pk}}
with open(sys.argv[1], "w") as fh:
    json.dump(cfg, fh)
' "${OVERRIDE_CFG}"
  BUILD_ARGS+=(--config "${OVERRIDE_CFG}")
  echo "Building unsigned ULTRON.app (aarch64-apple-darwin)..."
  (cd "${REPO_ROOT}" && npx tauri build "${BUILD_ARGS[@]}")
fi

if [[ -z "${APP_PATH}" ]]; then
  APP_PATH="${REPO_ROOT}/src-tauri/target/aarch64-apple-darwin/release/bundle/macos/ULTRON.app"
fi
if [[ ! -d "${APP_PATH}" ]]; then
  echo "Error: ULTRON.app not found at ${APP_PATH}" >&2
  exit 1
fi

APP_VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "${APP_PATH}/Contents/Info.plist" 2>/dev/null || echo "0.1.0")"
if [[ -z "${OUTPUT_DMG}" ]]; then
  OUTPUT_DMG="${REPO_ROOT}/src-tauri/target/aarch64-apple-darwin/release/bundle/dmg/ULTRON_${APP_VERSION}_aarch64.dmg"
fi

# 1. Stage pruned Python.framework outside Contents/Resources/, pure-Python sidecar, voices & models.
STAGE_ARGS=(
  --dest "${APP_PATH}/Contents/Frameworks/Python.framework/Versions/3.12"
  --framework
  --sidecar-dest "${APP_PATH}/Contents/Resources/sidecar"
  --voices-dest "${APP_PATH}/Contents/Resources/voices"
  --models-dest "${APP_PATH}/Contents/Resources/models"
)
if [[ -n "${FROM_VENV}" ]]; then
  STAGE_ARGS+=(--from-venv "${FROM_VENV}")
fi
if [[ -n "${PYTHON_ARCHIVE}" ]]; then
  STAGE_ARGS+=(--python-archive "${PYTHON_ARCHIVE}")
fi
if [[ -n "${VOICES_DIR}" ]]; then
  STAGE_ARGS+=(--voices-dir "${VOICES_DIR}")
fi
if [[ "${DOWNLOAD_VOICES}" -eq 1 ]]; then
  STAGE_ARGS+=(--download-voices)
fi
if [[ -n "${MODELS_DIR}" ]]; then
  STAGE_ARGS+=(--models-dir "${MODELS_DIR}")
fi
if [[ "${DOWNLOAD_MODELS}" -eq 1 ]]; then
  STAGE_ARGS+=(--download-models)
fi
"${SCRIPT_DIR}/prepare-bundled-python.sh" "${STAGE_ARGS[@]}"

# 2. Normalize bundled Shortcuts Pack into Contents/Resources/shortcuts if Tauri placed it under _up_/.
RES_DIR="${APP_PATH}/Contents/Resources"
if [[ ! -f "${RES_DIR}/shortcuts/manifest.json" ]]; then
  rm -rf "${RES_DIR}/shortcuts"
  mkdir -p "${RES_DIR}/shortcuts"
  cp -f "${REPO_ROOT}/assets/shortcuts/manifest.json" "${RES_DIR}/shortcuts/"
  cp -f "${REPO_ROOT}/assets/shortcuts/"*.shortcut "${RES_DIR}/shortcuts/"
fi

# 3. Sign ULTRON.app inside-out with Hardened Runtime entitlements.
"${SCRIPT_DIR}/sign-and-notarize-macos.sh" \
  --app "${APP_PATH}" \
  --identity "${IDENTITY}"

# 4. Build compressed Apple Silicon UDZO .dmg with /Applications symlink.
DMG_STAGE="${TMP_DIR}/dmg-stage"
mkdir -p "${DMG_STAGE}" "$(dirname "${OUTPUT_DMG}")"
/usr/bin/ditto "${APP_PATH}" "${DMG_STAGE}/ULTRON.app"
ln -s /Applications "${DMG_STAGE}/Applications"

echo "Creating compressed DMG at ${OUTPUT_DMG}..."
/usr/bin/hdiutil create \
  -volname "ULTRON" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "${OUTPUT_DMG}"

# 5. Sign (and notarize/staple when Developer ID credentials are set) the .dmg.
"${SCRIPT_DIR}/sign-and-notarize-macos.sh" \
  --dmg "${OUTPUT_DMG}" \
  --identity "${IDENTITY}"

# 6. Build signed Tauri Updater tarball + latest.json from the FINAL signed/notarized ULTRON.app.
if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
  OUT_DIR="$(dirname "${OUTPUT_DMG}")"
  UPDATER_NAME="ULTRON_${APP_VERSION}_aarch64.app.tar.gz"
  UPDATER_TARBALL="${OUT_DIR}/${UPDATER_NAME}"
  echo "Creating signed updater tarball at ${UPDATER_TARBALL} (version ${APP_VERSION})..."
  COPYFILE_DISABLE=1 /usr/bin/tar -czf "${UPDATER_TARBALL}" -C "$(dirname "${APP_PATH}")" "$(basename "${APP_PATH}")"
  (cd "${REPO_ROOT}" && npx tauri signer sign --app-version "${APP_VERSION}" "${UPDATER_TARBALL}")
  RELEASE_BASE_URL="${ULTRON_RELEASE_BASE_URL:-https://github.com/USE-IT-BY-AI/ULTRON/releases/download/v${APP_VERSION}}"
  python3 - "${OUT_DIR}/latest.json" "${APP_VERSION}" "${RELEASE_BASE_URL}/${UPDATER_NAME}" "${UPDATER_TARBALL}.sig" <<'PYEOF'
import datetime, json, sys
out_path, version, url, sig_path = sys.argv[1:5]
sig = open(sig_path, "r", encoding="utf-8").read().strip()
manifest = {
    "version": version,
    "notes": f"ULTRON v{version}",
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {
        "darwin-aarch64": {
            "signature": sig,
            "url": url,
        }
    },
}
with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(manifest, fh, indent=2)
PYEOF
fi

# 7. Verify final .app and .dmg layout, signatures, and size budget.
VERIFY_ARGS=(--app "${APP_PATH}" --dmg "${OUTPUT_DMG}" --max-dmg-mib "${MAX_DMG_MIB}")
if [[ "${REQUIRE_VOICES}" -eq 1 ]]; then
  VERIFY_ARGS+=(--require-voices)
fi
if [[ "${REQUIRE_MODELS}" -eq 1 ]]; then
  VERIFY_ARGS+=(--require-models)
fi
if [[ "${REQUIRE_NOTARIZED}" -eq 1 ]]; then
  VERIFY_ARGS+=(--require-notarized)
fi
"${SCRIPT_DIR}/verify-macos-bundle.sh" "${VERIFY_ARGS[@]}"

echo "Packaged Apple Silicon DMG: ${OUTPUT_DMG}"
