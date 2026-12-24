#!/usr/bin/env bash
set -euo pipefail

# Validates ULTRON.app layout, Info.plist, Hardened Runtime entitlements, absence of Mach-O
# binaries inside Contents/Resources/, bundled Python/sidecar/shortcuts/voices, codesign,
# and optional compressed .dmg size + Gatekeeper/notarization checks.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

APP_PATH=""
DMG_PATH=""
APP_ENTITLEMENTS="${REPO_ROOT}/src-tauri/entitlements.plist"
SIDECAR_ENTITLEMENTS="${REPO_ROOT}/src-tauri/sidecar.entitlements"
REQUIRE_VOICES=0
REQUIRE_MODELS=0
REQUIRE_NOTARIZED=0
MAX_DMG_MIB=300
MIN_DMG_MIB=0

usage() {
  cat <<'EOF'
Usage: scripts/verify-macos-bundle.sh --app <ULTRON.app> [options]

Options:
  --app <path>                   Path to ULTRON.app bundle (required)
  --dmg <path>                   Optional path to ULTRON.dmg
  --entitlements <plist>         Main app entitlements plist to verify
  --sidecar-entitlements <plist> Bundled Python helper entitlements plist to verify
  --require-voices               Fail if starter EN/AR Piper voice models are not bundled
  --require-models               Fail if standby ONNX models (silero_vad_16k_op15.onnx, voxceleb_CAM++.onnx) are missing
  --require-notarized            Fail unless stapler validate and spctl --assess succeed
  --max-dmg-mib <int>            Maximum allowed compressed DMG size in MiB (default: 300)
  --min-dmg-mib <int>            Optional minimum expected DMG size in MiB (default: 0)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --app) APP_PATH="$2"; shift 2 ;;
    --dmg) DMG_PATH="$2"; shift 2 ;;
    --entitlements) APP_ENTITLEMENTS="$2"; shift 2 ;;
    --sidecar-entitlements) SIDECAR_ENTITLEMENTS="$2"; shift 2 ;;
    --require-voices) REQUIRE_VOICES=1; shift ;;
    --require-models) REQUIRE_MODELS=1; shift ;;
    --require-notarized) REQUIRE_NOTARIZED=1; shift ;;
    --max-dmg-mib) MAX_DMG_MIB="$2"; shift 2 ;;
    --min-dmg-mib) MIN_DMG_MIB="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ -z "${APP_PATH}" || ! -d "${APP_PATH}" ]]; then
  echo "Error: valid --app <ULTRON.app> is required." >&2
  exit 1
fi

CONTENTS="${APP_PATH}/Contents"
INFO_PLIST="${CONTENTS}/Info.plist"
FAILURES=0

fail() {
  echo "FAIL: $1" >&2
  FAILURES=$((FAILURES + 1))
}

pass() {
  echo "PASS: $1"
}

warn() {
  echo "WARN: $1"
}

plist_get() {
  /usr/libexec/PlistBuddy -c "Print :$1" "$2" 2>/dev/null || true
}

# 1. Info.plist validation.
if [[ ! -f "${INFO_PLIST}" ]]; then
  fail "Missing ${INFO_PLIST}"
else
  BUNDLE_ID="$(plist_get CFBundleIdentifier "${INFO_PLIST}")"
  [[ "${BUNDLE_ID}" == "com.ultron.assistant" ]] \
    && pass "CFBundleIdentifier == com.ultron.assistant" \
    || fail "Unexpected CFBundleIdentifier '${BUNDLE_ID}'"

  MIN_OS="$(plist_get LSMinimumSystemVersion "${INFO_PLIST}")"
  if [[ -n "${MIN_OS}" ]] && [[ "${MIN_OS%%.*}" -ge 15 ]]; then
    pass "LSMinimumSystemVersion == ${MIN_OS}"
  else
    fail "LSMinimumSystemVersion must be >= 15.0 (got '${MIN_OS}')"
  fi

  for key in \
    NSMicrophoneUsageDescription \
    NSAppleEventsUsageDescription \
    NSCalendarsFullAccessUsageDescription \
    NSRemindersFullAccessUsageDescription \
    NSContactsUsageDescription \
    NSScreenCaptureUsageDescription; do
    VAL="$(plist_get "${key}" "${INFO_PLIST}")"
    [[ -n "${VAL}" ]] \
      && pass "Info.plist has ${key}" \
      || fail "Info.plist missing ${key}"
  done

  for deprecated in NSCalendarsUsageDescription NSRemindersUsageDescription; do
    if /usr/libexec/PlistBuddy -c "Print :${deprecated}" "${INFO_PLIST}" >/dev/null 2>&1; then
      fail "Info.plist contains deprecated key ${deprecated}"
    fi
  done
fi

# 2. Entitlements plist validation (honor custom --entitlements / --sidecar-entitlements).
for plist in "${APP_ENTITLEMENTS}" "${SIDECAR_ENTITLEMENTS}"; do
  if [[ ! -f "${plist}" ]]; then
    fail "Missing entitlements file ${plist}"
    continue
  fi
  ALLOW_MEM="$(plist_get com.apple.security.cs.allow-unsigned-executable-memory "${plist}")"
  [[ "${ALLOW_MEM}" == "true" ]] \
    && pass "$(basename "${plist}") enables allow-unsigned-executable-memory" \
    || fail "$(basename "${plist}") missing allow-unsigned-executable-memory=true"

  GET_TASK="$(plist_get com.apple.security.get-task-allow "${plist}")"
  [[ "${GET_TASK}" != "true" ]] \
    && pass "$(basename "${plist}") omits get-task-allow" \
    || fail "$(basename "${plist}") must not enable get-task-allow in release"

  DISABLE_LV="$(plist_get com.apple.security.cs.disable-library-validation "${plist}")"
  [[ "${DISABLE_LV}" != "true" ]] \
    && pass "$(basename "${plist}") omits disable-library-validation" \
    || fail "$(basename "${plist}") should not enable disable-library-validation in v1"
done

# 3. Verify ZERO Mach-O binaries inside Contents/Resources/.
if [[ -d "${CONTENTS}/Resources" ]]; then
  STRAY_MACHO=""
  while IFS= read -r -d '' f; do
    if file -b "${f}" | grep -q "Mach-O"; then
      STRAY_MACHO+="${f}"$'\n'
    fi
  done < <(find "${CONTENTS}/Resources" -type f -print0)
  if [[ -n "${STRAY_MACHO}" ]]; then
    fail "Mach-O binary found inside Contents/Resources/ (must live in Helpers/ or Frameworks/):\n${STRAY_MACHO}"
  else
    pass "Zero Mach-O binaries inside Contents/Resources/"
  fi
else
  fail "Missing Contents/Resources/"
fi

# 4. Verify bundled Python runtime outside Contents/Resources/.
PY_BIN=""
for candidate in \
  "${CONTENTS}/Frameworks/Python.framework/Versions/3.12/Python" \
  "${CONTENTS}/Frameworks/Python.framework/Versions/3.12/bin/python3.12" \
  "${CONTENTS}/Helpers/python/bin/python3.12" \
  "${CONTENTS}/Helpers/python/bin/python3"; do
  if [[ -f "${candidate}" && ! -L "${candidate}" ]]; then
    PY_BIN="${candidate}"
    break
  fi
done
if [[ -n "${PY_BIN}" ]]; then
  ARCH_OUT="$(file -b "${PY_BIN}")"
  if echo "${ARCH_OUT}" | grep -q "arm64"; then
    pass "Bundled arm64 Python runtime found at ${PY_BIN#"${APP_PATH}/"}"
  else
    fail "Bundled Python runtime is not arm64: ${ARCH_OUT}"
  fi
else
  fail "Missing bundled Python runtime under Contents/Helpers/python/ or Contents/Frameworks/Python.framework/"
fi

# 5. Verify pure-Python sidecar entry point.
SIDECAR_MAIN=""
for candidate in \
  "${CONTENTS}/Resources/sidecar/app/main.py" \
  "${CONTENTS}/Resources/_up_/sidecar/app/main.py" \
  "${CONTENTS}/Helpers/sidecar/app/main.py"; do
  if [[ -f "${candidate}" ]]; then
    SIDECAR_MAIN="${candidate}"
    break
  fi
done
[[ -n "${SIDECAR_MAIN}" ]] \
  && pass "Bundled sidecar entry point found at ${SIDECAR_MAIN#"${APP_PATH}/"}" \
  || fail "Missing bundled sidecar app/main.py"

# 6. Verify ULTRON Shortcuts Pack (manifest.json + 15 .shortcut files).
SHORTCUTS_DIR=""
for candidate in \
  "${CONTENTS}/Resources/shortcuts" \
  "${CONTENTS}/Resources/_up_/assets/shortcuts" \
  "${CONTENTS}/Resources/assets/shortcuts"; do
  if [[ -f "${candidate}/manifest.json" ]]; then
    SHORTCUTS_DIR="${candidate}"
    break
  fi
done
if [[ -n "${SHORTCUTS_DIR}" ]]; then
  COUNT="$(find "${SHORTCUTS_DIR}" -maxdepth 1 -name '*.shortcut' | wc -l | tr -d ' ')"
  if [[ "${COUNT}" -eq 15 ]]; then
    pass "Bundled ULTRON Shortcuts Pack contains manifest.json and 15 .shortcut files"
  else
    fail "Expected 15 bundled .shortcut files in ${SHORTCUTS_DIR}, found ${COUNT}"
  fi
else
  fail "Missing bundled Shortcuts Pack manifest.json"
fi

# 7. Verify starter Piper EN + AR MSA voices.
VOICES_DIR="${CONTENTS}/Resources/voices"
MISSING_VOICES=0
for voice in en_US-lessac-medium ar_JO-kareem-medium; do
  if [[ ! -f "${VOICES_DIR}/${voice}.onnx" || ! -f "${VOICES_DIR}/${voice}.onnx.json" ]]; then
    MISSING_VOICES=1
  fi
done
if [[ "${MISSING_VOICES}" -eq 0 ]]; then
  pass "Starter Piper voices (en_US-lessac-medium, ar_JO-kareem-medium) bundled"
elif [[ "${REQUIRE_VOICES}" -eq 1 ]]; then
  fail "Missing starter Piper voices in ${VOICES_DIR}"
else
  warn "Starter Piper voices not staged in ${VOICES_DIR} (pass --require-voices for release)"
fi

# 7b. Verify standby ONNX models (silero_vad_16k_op15.onnx, voxceleb_CAM++.onnx).
MODELS_DIR="${CONTENTS}/Resources/models"
MISSING_MODELS=0
for model in silero_vad_16k_op15.onnx voxceleb_CAM++.onnx; do
  if [[ ! -f "${MODELS_DIR}/${model}" ]]; then
    MISSING_MODELS=1
  fi
done
if [[ "${MISSING_MODELS}" -eq 0 ]]; then
  pass "Standby ONNX models (silero_vad_16k_op15.onnx, voxceleb_CAM++.onnx) bundled"
elif [[ "${REQUIRE_MODELS}" -eq 1 ]]; then
  fail "Missing standby ONNX models in ${MODELS_DIR}"
else
  warn "Standby ONNX models not staged in ${MODELS_DIR} (pass --require-models for release)"
fi

# 8. Verify code signature and signed entitlements.
if /usr/bin/codesign --verify --deep --strict --verbose=1 "${APP_PATH}" >/dev/null 2>&1; then
  pass "codesign --verify --deep --strict passed for ${APP_PATH}"
else
  fail "codesign --verify --deep --strict failed for ${APP_PATH}"
fi

check_signed_entitlements() {
  local target="$1"
  local label="$2"
  local ents
  ents="$(/usr/bin/codesign -d --entitlements - --xml "${target}" 2>/dev/null || true)"
  local check_out
  if check_out="$(python3 - "${ents}" <<'PYEOF'
import plistlib, sys
raw = sys.argv[1].encode("utf-8")
try:
    data = plistlib.loads(raw) if raw.strip() else {}
except Exception as exc:
    print(f"parse_error:{exc}")
    sys.exit(2)
allow_mem = data.get("com.apple.security.cs.allow-unsigned-executable-memory") is True
get_task = data.get("com.apple.security.get-task-allow") is True
disable_lv = data.get("com.apple.security.cs.disable-library-validation") is True
print(f"{int(allow_mem)} {int(get_task)} {int(disable_lv)}")
PYEOF
)"; then
    read -r allow_mem get_task disable_lv <<< "${check_out}"
    [[ "${allow_mem}" == "1" ]] \
      && pass "Signed ${label} entitlements include allow-unsigned-executable-memory=true" \
      || fail "Signed ${label} entitlements missing allow-unsigned-executable-memory=true"
    [[ "${get_task}" == "0" ]] \
      && pass "Signed ${label} entitlements exclude get-task-allow=true" \
      || fail "Signed ${label} entitlements must not set get-task-allow=true"
    [[ "${disable_lv}" == "0" ]] \
      && pass "Signed ${label} entitlements exclude disable-library-validation=true" \
      || fail "Signed ${label} entitlements must not set disable-library-validation=true"
  else
    fail "Failed to parse signed ${label} entitlements XML: ${check_out}"
  fi
}

check_signed_entitlements "${APP_PATH}" "app"
if [[ -n "${PY_BIN}" ]]; then
  check_signed_entitlements "${PY_BIN}" "Python.framework"
fi

if [[ "${REQUIRE_NOTARIZED}" -eq 1 ]]; then
  /usr/sbin/spctl --assess --type execute -vvv "${APP_PATH}" \
    && pass "spctl Gatekeeper execution assessment passed" \
    || fail "spctl Gatekeeper execution assessment failed"
fi

# 9. Optional DMG checks.
if [[ -n "${DMG_PATH}" ]]; then
  if [[ ! -f "${DMG_PATH}" ]]; then
    fail "Missing DMG at ${DMG_PATH}"
  else
    DMG_BYTES="$(stat -f%z "${DMG_PATH}")"
    DMG_MIB=$(( (DMG_BYTES + 1048575) / 1048576 ))
    echo "INFO: Compressed DMG size: ${DMG_MIB} MiB (${DMG_BYTES} bytes; target ~240–285 MiB)"
    if [[ "${DMG_MIB}" -le "${MAX_DMG_MIB}" && "${DMG_MIB}" -ge "${MIN_DMG_MIB}" ]]; then
      pass "DMG size ${DMG_MIB} MiB within [${MIN_DMG_MIB}, ${MAX_DMG_MIB}] MiB"
    else
      fail "DMG size ${DMG_MIB} MiB outside [${MIN_DMG_MIB}, ${MAX_DMG_MIB}] MiB"
    fi

    if /usr/bin/codesign --verify --verbose=1 "${DMG_PATH}" >/dev/null 2>&1; then
      pass "codesign --verify passed for ${DMG_PATH}"
    else
      fail "codesign --verify failed for ${DMG_PATH}"
    fi

    if [[ "${REQUIRE_NOTARIZED}" -eq 1 ]]; then
      /usr/bin/xcrun stapler validate "${DMG_PATH}" \
        && pass "stapler validate passed for ${DMG_PATH}" \
        || fail "stapler validate failed for ${DMG_PATH}"
      /usr/sbin/spctl --assess --type open --context context:primary-signature -vvv "${DMG_PATH}" \
        && pass "spctl Gatekeeper DMG assessment passed" \
        || fail "spctl Gatekeeper DMG assessment failed"
    fi
  fi
fi

if [[ "${FAILURES}" -gt 0 ]]; then
  echo "Bundle verification failed with ${FAILURES} error(s)." >&2
  exit 1
fi
echo "Bundle verification succeeded."
