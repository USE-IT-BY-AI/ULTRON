#!/usr/bin/env bash
set -euo pipefail

# Stages and prunes python-build-standalone 3.12 (aarch64-apple-darwin) + pure-Python
# sidecar code + starter EN/AR Piper voices + optional GPL-clean standby ONNX models.
# Follows ADR-0006, ADR-0007, and docs/research/python-piper-bundling.md.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

DEFAULT_PBS_VERSION="20261201"
DEFAULT_PBS_PYTHON="3.12.16"
DEFAULT_PBS_URL="https://github.com/astral-sh/python-build-standalone/releases/download/${DEFAULT_PBS_VERSION}/cpython-${DEFAULT_PBS_PYTHON}+${DEFAULT_PBS_VERSION}-aarch64-apple-darwin-install_only_stripped.tar.gz"
DEFAULT_PBS_SHA256="36a3944fac60849b70a557f7b3ae6bbe71ffd8776a903b836e9517067de83f65"

DEST=""
SIDECAR_DEST=""
VOICES_DEST=""
MODELS_DEST=""
VOICES_DIR=""
MODELS_DIR=""
PYTHON_ARCHIVE=""
FROM_VENV=""
DOWNLOAD_VOICES=0
DOWNLOAD_MODELS=0
AS_FRAMEWORK=0

usage() {
  cat <<'EOF'
Usage: scripts/prepare-bundled-python.sh --dest <python-dest> [options]

Options:
  --dest <dir>            Destination for pruned python runtime (e.g. Contents/Frameworks/Python.framework/Versions/3.12)
  --framework             Finalize Apple Python.framework layout (Versions/3.12/Python + Info.plist + root symlinks)
  --sidecar-dest <dir>    Destination for pure-Python sidecar/app modules (e.g. Contents/Resources/sidecar)
  --voices-dest <dir>     Destination for starter Piper voices (e.g. Contents/Resources/voices)
  --voices-dir <dir>      Copy starter EN/AR voices from this local directory
  --download-voices       Download missing starter EN/AR voices via download_piper_voices.py
  --models-dest <dir>     Destination for GPL-clean standby/voiceprint ONNX models (e.g. Contents/Resources/models)
  --models-dir <dir>      Source directory containing local GPL-clean ONNX models
  --download-models       Download missing standby ONNX models via download_standby_models.py
  --python-archive <file> Local python-build-standalone .tar.gz archive (optional PBS_SHA256 verification)
  --from-venv <dir>       Stage from an existing local Apple Silicon uv venv + its base PBS Python
EOF
}

require_opt_arg() {
  if [[ "$2" -lt 2 ]]; then
    echo "Error: option $1 requires a value." >&2
    usage >&2
    exit 2
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dest) require_opt_arg "$1" "$#"; DEST="$2"; shift 2 ;;
    --sidecar-dest) require_opt_arg "$1" "$#"; SIDECAR_DEST="$2"; shift 2 ;;
    --voices-dest) require_opt_arg "$1" "$#"; VOICES_DEST="$2"; shift 2 ;;
    --voices-dir) require_opt_arg "$1" "$#"; VOICES_DIR="$2"; shift 2 ;;
    --download-voices) DOWNLOAD_VOICES=1; shift ;;
    --models-dest) require_opt_arg "$1" "$#"; MODELS_DEST="$2"; shift 2 ;;
    --models-dir) require_opt_arg "$1" "$#"; MODELS_DIR="$2"; shift 2 ;;
    --download-models) DOWNLOAD_MODELS=1; shift ;;
    --python-archive) require_opt_arg "$1" "$#"; PYTHON_ARCHIVE="$2"; shift 2 ;;
    --from-venv) require_opt_arg "$1" "$#"; FROM_VENV="$2"; shift 2 ;;
    --framework) AS_FRAMEWORK=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ -z "${DEST}" ]]; then
  echo "Error: --dest is required." >&2
  usage >&2
  exit 2
fi

check_safe_rm_dir() {
  local flag="$1"
  local raw="$2"
  local norm="${raw%/}"
  local home_norm="${HOME%/}"
  if [[ -z "${norm}" || "${norm}" == "${home_norm}" || "${norm}" == "." || "${norm}" == ".." || "${norm}" == *".."* || "${#norm}" -lt 8 ]]; then
    echo "Error: refusing unsafe ${flag} path '${raw}'." >&2
    exit 2
  fi
}

check_safe_rm_dir "--dest" "${DEST}"
if [[ -n "${SIDECAR_DEST}" ]]; then
  check_safe_rm_dir "--sidecar-dest" "${SIDECAR_DEST}"
fi

if [[ "$(uname -m)" != "arm64" ]]; then
  echo "Error: ULTRON v1.0 packaging targets Apple Silicon (arm64 / aarch64-apple-darwin)." >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

rm -rf "${DEST}"
mkdir -p "$(dirname "${DEST}")"

if [[ -n "${FROM_VENV}" ]]; then
  VENV_PY="${FROM_VENV}/bin/python"
  if [[ ! -x "${VENV_PY}" ]]; then
    echo "Error: venv python not found at ${VENV_PY}" >&2
    exit 1
  fi
  BASE_PY_BIN="$(readlink -f "${VENV_PY}")"
  BASE_PY_HOME="$(cd "$(dirname "${BASE_PY_BIN}")/.." && pwd)"
  echo "Staging base Python runtime from ${BASE_PY_HOME}..."
  /usr/bin/ditto "${BASE_PY_HOME}" "${DEST}"

  VENV_SITE="$("${VENV_PY}" -c 'import site; print([p for p in site.getsitepackages() if p.endswith("site-packages")][0])')"
  DEST_SITE="${DEST}/lib/python3.12/site-packages"
  mkdir -p "${DEST_SITE}"
  echo "Copying site-packages from ${VENV_SITE}..."
  /usr/bin/ditto "${VENV_SITE}" "${DEST_SITE}"
else
  ARCHIVE_PATH="${PYTHON_ARCHIVE}"
  EXPECTED_SHA="${PBS_SHA256:-}"
  if [[ -z "${ARCHIVE_PATH}" ]]; then
    ARCHIVE_PATH="${TMP_DIR}/pbs.tar.gz"
    URL="${PBS_URL:-${DEFAULT_PBS_URL}}"
    if [[ -z "${EXPECTED_SHA}" ]]; then
      if [[ "${URL}" == "${DEFAULT_PBS_URL}" ]]; then
        EXPECTED_SHA="${DEFAULT_PBS_SHA256}"
      else
        echo "Error: PBS_SHA256 is required when overriding PBS_URL." >&2
        exit 1
      fi
    fi
    echo "Downloading python-build-standalone from ${URL}..."
    /usr/bin/curl -fsSL --retry 3 -o "${ARCHIVE_PATH}" "${URL}"
  fi
  if [[ -n "${EXPECTED_SHA}" ]]; then
    ACTUAL_SHA="$(/usr/bin/shasum -a 256 "${ARCHIVE_PATH}" | awk '{print $1}')"
    if [[ "${ACTUAL_SHA}" != "${EXPECTED_SHA}" ]]; then
      echo "Error: SHA-256 mismatch for ${ARCHIVE_PATH}: expected ${EXPECTED_SHA}, got ${ACTUAL_SHA}" >&2
      exit 1
    fi
  fi

  EXTRACT_DIR="${TMP_DIR}/pbs-extract"
  mkdir -p "${EXTRACT_DIR}"
  tar -xzf "${ARCHIVE_PATH}" -C "${EXTRACT_DIR}"
  /usr/bin/ditto "${EXTRACT_DIR}/python" "${DEST}"

  PBS_PY="${DEST}/bin/python3.12"
  if [[ ! -x "${PBS_PY}" ]]; then
    PBS_PY="${DEST}/bin/python3"
  fi
  echo "Installing pinned sidecar dependencies into bundled runtime (via uv pip)..."
  EXPORTED_REQS="${TMP_DIR}/requirements.txt"
  uv export --directory "${REPO_ROOT}/sidecar" --no-dev --no-emit-project --frozen --format requirements-txt > "${EXPORTED_REQS}"
  uv pip install --python "${PBS_PY}" --no-compile --no-deps --no-cache -r "${EXPORTED_REQS}"
fi

echo "Pruning bundled Python runtime per docs/research/python-piper-bundling.md..."
PY_LIB="${DEST}/lib/python3.12"
SITE_PKGS="${PY_LIB}/site-packages"

# Drop Tcl/Tk, pip, ensurepip, headers, idle/pydoc/lib2to3/tests, static config libs.
rm -rf \
  "${DEST}/include" \
  "${DEST}/share" \
  "${DEST}/lib/tcl"* \
  "${DEST}/lib/tk"* \
  "${DEST}/lib/itcl"* \
  "${DEST}/lib/tdbc"* \
  "${DEST}/lib/thread"* \
  "${DEST}/lib/pkgconfig" \
  "${PY_LIB}/tkinter" \
  "${PY_LIB}/turtledemo" \
  "${PY_LIB}/turtle.py" \
  "${PY_LIB}/idlelib" \
  "${PY_LIB}/ensurepip" \
  "${PY_LIB}/pydoc_data" \
  "${PY_LIB}/lib2to3" \
  "${PY_LIB}/test" \
  "${PY_LIB}/unittest" \
  "${PY_LIB}/config-3.12-darwin" \
  "${SITE_PKGS}/pip" \
  "${SITE_PKGS}/pip-"*.dist-info \
  "${SITE_PKGS}/pytest" \
  "${SITE_PKGS}/pytest-"*.dist-info \
  "${SITE_PKGS}/_pytest" \
  "${SITE_PKGS}/pluggy" \
  "${SITE_PKGS}/iniconfig" \
  "${SITE_PKGS}/ruff" \
  "${SITE_PKGS}/ruff-"*.dist-info \
  "${SITE_PKGS}/boto3" \
  "${SITE_PKGS}/boto3-"*.dist-info \
  "${SITE_PKGS}/botocore" \
  "${SITE_PKGS}/botocore-"*.dist-info \
  "${SITE_PKGS}/tokenizers" \
  "${SITE_PKGS}/tokenizers-"*.dist-info \
  "${SITE_PKGS}/huggingface_hub" \
  "${SITE_PKGS}/huggingface_hub-"*.dist-info \
  "${SITE_PKGS}/hf_xet" \
  "${SITE_PKGS}/hf_xet-"*.dist-info \
  "${SITE_PKGS}/s3transfer" \
  "${SITE_PKGS}/s3transfer-"*.dist-info \
  "${SITE_PKGS}/jmespath" \
  "${SITE_PKGS}/jmespath-"*.dist-info

# Remove unused non-EN/AR Piper language assets (~24.3 MB uncompressed savings).
for piper_dir in "${SITE_PKGS}/piper_tts" "${SITE_PKGS}/piper"; do
  if [[ -d "${piper_dir}" ]]; then
    rm -rf \
      "${piper_dir}/hebrew" \
      "${piper_dir}/lithuanian" \
      "${piper_dir}/train" \
      "${piper_dir}/img" \
      "${piper_dir}/templates" \
      "${piper_dir}/phonemize_hebrew.py" \
      "${piper_dir}/phonemize_lithuanian.py" \
      "${piper_dir}/phonemize_chinese.py" \
      "${piper_dir}/phonemize_japanese.py" \
      "${piper_dir}/phonemize_thai.py"
  fi
done

# Drop Tcl/Tk dylibs, _tkinter extension, unused test extensions, and non-runtime bin/ scripts.
rm -f "${DEST}/lib/libtcl"*.dylib "${DEST}/lib/libtk"*.dylib
rm -f "${PY_LIB}/lib-dynload/_tkinter"*.so
rm -f "${SITE_PKGS}/multidict/_testcapi"*.so
rm -f \
  "${DEST}/bin/"*-config \
  "${DEST}/bin/2to3"* \
  "${DEST}/bin/idle"* \
  "${DEST}/bin/pip"* \
  "${DEST}/bin/pydoc"* \
  "${DEST}/bin/wheel"* \
  "${DEST}/bin/activate"* \
  "${DEST}/bin/pytest"* \
  "${DEST}/bin/ruff"*

if [[ -f "${DEST}/lib/libpython3.12.dylib" ]]; then
  REF_COUNT=0
  while IFS= read -r -d '' macho; do
    if [[ "$(basename "${macho}")" == "libpython3.12.dylib" ]]; then
      continue
    fi
    if otool -L "${macho}" 2>/dev/null | grep -q "libpython3.12.dylib"; then
      REF_COUNT=$((REF_COUNT + 1))
      echo "Keeping libpython3.12.dylib (referenced by ${macho})"
      break
    fi
  done < <(find "${DEST}" -type f \( -name '*.so' -o -name '*.dylib' -o -path '*/bin/python3*' \) -print0)

  if [[ "${REF_COUNT}" -eq 0 ]]; then
    echo "Removing unreferenced libpython3.12.dylib (saves ~17.3 MiB)."
    rm -f "${DEST}/lib/libpython3.12.dylib"
  fi
fi

# Strip bytecode caches, C sources, stubs, and nested test directories.
find "${DEST}" -type d \( -name '__pycache__' -o -name 'tests' \) -prune -exec rm -rf {} +
find "${DEST}" -type f \( -name '*.pyc' -o -name '*.pyo' -o -name '*.pyi' -o -name '*.c' \) -delete

# Remove stray development editable pointers (.pth referencing local workspace) & metadata markers.
find "${SITE_PKGS}" -maxdepth 1 -type f -name '*ultron*.pth' -delete 2>/dev/null || true
rm -rf "${SITE_PKGS}/ultron_sidecar-"*.dist-info 2>/dev/null || true
rm -f "${DEST}/BUILD" "${DEST}/EXTERNALLY-MANAGED"

# Finalize Apple-compliant Python.framework layout when --framework is specified.
if [[ "${AS_FRAMEWORK}" -eq 1 ]]; then
  FW_ROOT="$(cd "$(dirname "${DEST}")/.." && pwd)"
  VERSION_NAME="$(basename "${DEST}")"
  if [[ -f "${DEST}/bin/python3.12" && ! -L "${DEST}/bin/python3.12" ]]; then
    mv "${DEST}/bin/python3.12" "${DEST}/Python"
  elif [[ -f "${DEST}/bin/python3" && ! -L "${DEST}/bin/python3" ]]; then
    mv "${DEST}/bin/python3" "${DEST}/Python"
  fi
  ln -sf "../Python" "${DEST}/bin/python3.12"
  ln -sf "../Python" "${DEST}/bin/python3"
  ln -sf "../Python" "${DEST}/bin/python"
  mkdir -p "${DEST}/Resources"
  cat > "${DEST}/Resources/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.ultron.assistant.python-runtime</string>
    <key>CFBundleExecutable</key>
    <string>Python</string>
    <key>CFBundleName</key>
    <string>Python</string>
    <key>CFBundlePackageType</key>
    <string>FMWK</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION_NAME}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION_NAME}</string>
</dict>
</plist>
EOF
  ln -sfn "${VERSION_NAME}" "${FW_ROOT}/Versions/Current"
  ln -sfn "Versions/Current/Resources" "${FW_ROOT}/Resources"
  ln -sfn "Versions/Current/Python" "${FW_ROOT}/Python"
fi

# Stage pure-Python sidecar application modules (zero Mach-O binaries inside Contents/Resources/).
if [[ -n "${SIDECAR_DEST}" ]]; then
  rm -rf "${SIDECAR_DEST}"
  mkdir -p "${SIDECAR_DEST}/app"
  echo "Staging pure-Python sidecar modules to ${SIDECAR_DEST}..."
  /usr/bin/rsync -a \
    --exclude '__pycache__' \
    --exclude '*.pyc' \
    --exclude '*.pyo' \
    --exclude '*.so' \
    --exclude '*.dylib' \
    --exclude '.DS_Store' \
    "${REPO_ROOT}/sidecar/app/" "${SIDECAR_DEST}/app/"
fi

# Stage starter EN & AR MSA Piper voices.
if [[ -n "${VOICES_DEST}" ]]; then
  mkdir -p "${VOICES_DEST}"
  for voice in en_US-lessac-medium ar_JO-kareem-medium; do
    SRC_ROOT="${VOICES_DIR:-${REPO_ROOT}/sidecar/voices}"
    if [[ -f "${SRC_ROOT}/${voice}.onnx" && -f "${SRC_ROOT}/${voice}.onnx.json" ]]; then
      cp -f "${SRC_ROOT}/${voice}.onnx" "${SRC_ROOT}/${voice}.onnx.json" "${VOICES_DEST}/"
    fi
  done
  if [[ "${DOWNLOAD_VOICES}" -eq 1 ]]; then
    python3 "${REPO_ROOT}/sidecar/scripts/download_piper_voices.py" --dest "${VOICES_DEST}"
  fi
fi

# Stage GPL-clean standby / voiceprint ONNX models if provided or requested.
if [[ -n "${MODELS_DEST}" ]]; then
  if [[ -n "${MODELS_DIR}" && -d "${MODELS_DIR}" ]]; then
    mkdir -p "${MODELS_DEST}"
    for model in silero_vad_16k_op15.onnx silero_vad.onnx speech_embedding.onnx ultron_wakeword.onnx voxceleb_CAM++.onnx voxceleb_campplus.onnx; do
      if [[ -f "${MODELS_DIR}/${model}" ]]; then
        cp -f "${MODELS_DIR}/${model}" "${MODELS_DEST}/"
      fi
    done
  fi
  if [[ "${DOWNLOAD_MODELS}" -eq 1 ]]; then
    mkdir -p "${MODELS_DEST}"
    python3 "${REPO_ROOT}/sidecar/scripts/download_standby_models.py" --dest "${MODELS_DEST}"
  fi
fi

echo "Bundled Python size: $(du -sh "${DEST}" | awk '{print $1}')"
