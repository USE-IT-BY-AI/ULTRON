# Bundling `python-build-standalone` and Piper TTS (`GPL-3.0`) in a Signed & Notarized Tauri v2 macOS App

**Ticket:** [#3](https://github.com/USE-IT-BY-AI/ULTRON/issues/3)  
**Target platform:** macOS 15 (Apple Silicon `aarch64-apple-darwin`, Python 3.12+)  
**Date:** 2026-12-03

---

## Executive Summary & Architectural Verdict

1. **Do NOT put the Python runtime in `bundle.resources` (`Contents/Resources/`) or rely on `bundle.externalBin` alone.** `bundle.externalBin` only accepts single-file binaries (`Contents/MacOS/`), while `bundle.resources` (`Contents/Resources/`) is un-signed by Tauri and reserved by Apple solely for non-code assets. Placing `python3.12`, `.dylib`, or `.so` binaries inside `Contents/Resources/` violates Apple bundle layout rules and fails Gatekeeper / `notarytool` unless overridden—and Tauri's `tauri-bundler` does not sign nested Mach-O files inside `bundle.resources` or `bundle.macOS.files`.
2. **Recommended Gatekeeper-clean bundle layout & signing pipeline:**
   - Stage pure data assets (`.onnx` voice models if bundled, `.onnx.json`, pure-Python app scripts) in `Contents/Resources/`.
   - Place the pruned `python-build-standalone` + `site-packages` tree in an Apple-sanctioned nested code location (`Contents/Frameworks/Python.framework/Versions/3.12/` with strict `.framework` symlink layout, or `Contents/Helpers/python/`) via `bundle.macOS.files` (or custom build script), with a thin signed launcher or symlinked entry invoked from Rust—**never** placing loose non-symlink entries in a `.framework` root.
   - Because `tauri-bundler` runs `codesign` and `notarytool` immediately inside `tauri build`, either **(a) build `.app` with `--bundles app --no-sign`**, run an explicit inside-out signing script (`xattr -cr` -> all `.so`/`.dylib` -> `python3.12` with entitlements -> `.framework` -> `Contents/MacOS/*` -> `.app`), verify with `codesign --verify --deep --strict` and `spctl --assess`, wrap in `.dmg`, then `notarytool submit` + `stapler staple`; **or (b)** pre-sign every `.so`/`.dylib`/`python3.12` in the staged folder inside `beforeBundleCommand` before `tauri build` copies them with `fs_utils::copy_dir` (which preserves symlinks). Option (a) is deterministic and strongly preferred for CI.
3. **`python-build-standalone` entitlements:** `python3.12` ships **ad-hoc/linker-signed** (`flags=0x20002`, `TeamIdentifier=not set`) and links only Apple system frameworks/dylibs (it does **not** link `libpython3.12.dylib`). Enable Hardened Runtime (`--options runtime --timestamp`) with `com.apple.security.cs.allow-unsigned-executable-memory` for `ctypes`/`libffi` and `onnxruntime`. Keep `com.apple.security.cs.disable-library-validation` **off** in v1 by re-signing every bundled `.so`/`.dylib` with ULTRON's Team ID; note that v2's runtime `uv` environment (`~/Library/Application Support/ULTRON/envs/`) must use its own `uv`-managed Python (not the signed `.app` binary) unless `disable-library-validation` is added.
4. **Major size budget discrepancy vs. `docs/PLAN.md`:** `docs/PLAN.md` §3.2 assumes `~60–80 MB` for the bundled sidecar. Primary measurements show the planned stack (`python-build-standalone` 3.12 + `litellm==1.112.1` + `piper-tts==1.8.0` + `onnxruntime==1.32.0` + `numpy==2.5.5` + 2 ONNX voices) is **~564 MiB uncompressed `.app`** (**~270–290 MiB compressed `.dmg`**)—largely because `litellm==1.112.1` alone is **149 MiB uncompressed** (plus `botocore` 21 MiB, `tokenizers` 9.5 MiB, `openai` 9.4 MiB), `onnxruntime` + `numpy` is **112.5 MiB uncompressed**, and 2 Piper voices are **120.5 MiB**. Dropping `litellm` (in favor of direct `httpx`/provider SDKs) and downloading voice models on first launch reduces the Python sidecar footprint to **~170–195 MiB uncompressed** (**~65–80 MiB compressed**).
5. **`OHF-Voice/piper1-gpl` (`piper-tts==1.8.0`):** Ships an `abi3` macOS `arm64` wheel (`cp39-abi3-macosx_11_0_arm64`) that statically links `libespeak-ng.a` and `libucd.a` into a single `piper/espeakbridge.so`, embeds an MIT-licensed Arabic diacritizer (`tashkeel/model.onnx`, 4.79 MB) that automatically vowelizes unvowelled Arabic text, and provides two Jordanian/MSA male voices (`ar_JO-kareem`, `ar_JO-clartts`, ~60.3 MiB each; no female Arabic voice exists upstream). Its `GPL-3.0-or-later` license is already accommodated by [ADR-0005](../adr/0005-open-source-zero-telemetry.md).

---

## 1. Tauri v2 `bundle.externalBin` vs. `bundle.resources` vs. Apple Bundle Rules

Inspection of Tauri v2's bundler source ([`crates/tauri-bundler/src/bundle/macos/app.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/macos/app.rs), [`settings.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/settings.rs), and [`crates/tauri-macos-sign/src/keychain.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-macos-sign/src/keychain.rs)) and [Tauri v2 docs](https://v2.tauri.app/develop/sidecar/) establishes exact differences in how files are copied and signed:

| Tauri Config | Destination inside `.app/Contents/` | Supports Directory Trees? | Signed by `tauri-bundler`? | Apple Bundle Compliance for Mach-O Code |
| :--- | :--- | :--- | :--- | :--- |
| `bundle.externalBin` | `Contents/MacOS/<name>` (target triple stripped) | No (single executable files via `copy_binaries`) | Yes (`SignTarget { is_an_executable: true }` with `hardenedRuntime` & `entitlements`) | Valid for standalone executables; not designed for multi-hundred-file Python `lib/` trees |
| `bundle.resources` | `Contents/Resources/...` | Yes (`copy_resources`) | **No** (does not push to `sign_paths`) | **Invalid** for Mach-O executables/dylibs; Apple restricts `Resources/` to non-code data and scripts |
| `bundle.macOS.files` | Arbitrary `Contents/<target>` | Yes (`fs_utils::copy_dir`, preserves symlinks) | **No** (`copy_custom_files_to_bundle` returns `()`) | Valid *only* if placed in an Apple-sanctioned code folder (e.g., `Frameworks/`, `Helpers/`) and signed manually |
| `bundle.macOS.frameworks` | `Contents/Frameworks/` | `.framework` or `.dylib` only | Partial (`add_nested_code_sign_path` scans only `NESTED_CODE_FOLDER` at `max_depth(1)`) | **Fails** for Python `site-packages/**/*.so` unless signed separately; `.framework` roots reject non-symlink loose files (`-67008`) |

### Key Primary-Source Findings
- **Apple Bundle Placement Rules** ([*Placing Content in a Bundle*](https://developer.apple.com/documentation/bundleresources/placing-content-in-a-bundle)):
  - `Contents/MacOS/` holds the main Mach-O executable and helper executables (not loose script/data trees).
  - `Contents/Frameworks/` holds `.framework` bundles and `.dylib` libraries. A `.framework` root may **only** contain `Versions/` and symlinks (`Current`, `Resources`, etc.); stray files or real non-`Versions` directories trigger `unsealed contents present in the root directory of an embedded framework` (`-67008`).
  - `Contents/Resources/` is strictly for non-code assets (`.onnx` weights, `.json` configs, `.py` source files, icons). Placing Mach-O binaries (`python3.12`, `.so`, `.dylib`) inside `Contents/Resources/` triggers Gatekeeper/notarization errors (*"code object is not signed at all"*, *"bundle format unrecognized, invalid, or unsuitable"*).
- **Tauri's Built-In Signing & Notarization Timing** (`app.rs` + `keychain.rs` + `tauri-macos-sign/src/lib.rs`):
  - `tauri-bundler` strips extended attributes (`xattr -crs`), signs `sign_paths` using `codesign --force -s <identity> [--options runtime] [--entitlements <path>]` (without `--deep`), and **immediately** zips with `ditto -c -k --keepParent --sequesterRsrc` and submits to `xcrun notarytool submit` when signing/notary env vars are set ([Tauri macOS Code Signing docs](https://v2.tauri.app/distribute/sign/macos/)).
  - Because `tauri-bundler` signs and notarizes in the same `bundle_project()` step, any un-signed `.so`/`.dylib` copied via `bundle.resources` or `bundle.macOS.files` causes immediate notarization failure unless pre-signed before `tauri build` copies them, or unless `.app` is built unsigned (`tauri build --bundles app --no-sign`) and signed/notarized in a dedicated post-build script.

### Recommended Bundle Layout for ULTRON
1. **Option 1 (Cleanest Apple-compliant split):**
   - Put pure data & scripts in `Contents/Resources/` via `bundle.resources`: ULTRON Python app modules (`ultron_sidecar/*.py`), `espeak-ng-data/`, voice `.onnx` + `.onnx.json` files (if bundled).
   - Build a compliant `Contents/Frameworks/Python.framework/Versions/3.12/` (with `Versions/Current -> 3.12` and top-level symlinks `Python`, `Resources` only) OR place the pruned Python runtime + `site-packages` in `Contents/Helpers/python/` via `bundle.macOS.files` (note: symlink preservation via `fs_utils::copy_dir` was verified in [`fs_utils.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/utils/fs_utils.rs)).
   - Invoke `Contents/Helpers/python/bin/python3.12` (or a small Rust/Mach-O `externalBin` wrapper in `Contents/MacOS/ultron-sidecar` that execs it with `PYTHONHOME`/`PYTHONPATH` pointing to the bundled tree and `Contents/Resources/`).
2. **CI Build & Signing Pipeline (Deterministic, Recommended):**
   - Run `tauri build --bundles app --no-sign` to assemble `ULTRON.app`.
   - Run `xattr -cr ULTRON.app`.
   - Sign **inside-out** with `--force --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY"` (no `--deep` on `.app`, per [Apple *Customizing the Notarization Workflow*](https://developer.apple.com/documentation/security/customizing_the_notarization_workflow)):
     1. Every `*.dylib` and `*.so` inside `ULTRON.app/Contents` (avoiding symlinks).
     2. Non-symlink Mach-O executables inside the Python tree (e.g., `python3.12`) with `--entitlements sidecar.entitlements`.
     3. Any `.framework` bundle (`Versions/3.12` then `.framework`).
     4. Helper executables in `Contents/MacOS/` (excluding the main binary until step 5, or signing helpers first).
     5. Outer `ULTRON.app` last with `--entitlements app.entitlements`.
   - Validate locally before uploading: `codesign --verify --deep --strict --verbose=2 ULTRON.app` and `spctl --assess --type execute -vvv ULTRON.app`.
   - Package `.dmg` (`hdiutil` / `create-dmg`), sign `.dmg`, run `xcrun notarytool submit ... --wait`, and run `xcrun stapler staple` on both `.app` (if distributed zipped) and `.dmg`.

---

## 2. `python-build-standalone` Signing, Entitlements & Notarization Gotchas

### Empirical Binary Inspection (`20261201` Release)
Inspected `cpython-3.12.16+20261201-aarch64-apple-darwin-install_only_stripped.tar.gz` from [`astral-sh/python-build-standalone`](https://github.com/astral-sh/python-build-standalone/releases/tag/20261201) using `otool -L`, `otool -l`, and `codesign -dv`:
- **Architecture & SDK:** Mach-O thin `arm64`, `minos 11.0`, `sdk 15.0`, `LC_RPATH @executable_path/../lib`.
- **Dynamic library linkage (`otool -L python/bin/python3.12`):** Links **only** system libraries (`/System/Library/Frameworks/CoreFoundation.framework`, `SystemConfiguration.framework`, `/usr/lib/libSystem.B.dylib`, `libz.1.dylib`, `libedit.3.dylib`, `libncurses.5.4.dylib`, `libpanel.5.4.dylib`). **It does not dynamically link `libpython3.12.dylib`**, because CPython's core symbols and stdlib extensions are statically linked into `python3.12` ([PBS Technical Notes](https://github.com/astral-sh/python-build-standalone/blob/main/docs/technotes.md)). Therefore, `libpython3.12.dylib` (17.34 MiB) can be pruned if `otool -L` confirms none of the installed wheels explicitly link `@rpath/libpython3.12.dylib`.
- **Signature state (`codesign -dv`):** `flags=0x20002(adhoc,linker-signed)`, `TeamIdentifier=not set`. Every Mach-O binary and extension must be re-signed with Developer ID + Hardened Runtime before notarization.
- **Headerpad:** Older PBS builds failed `codesign` on some extensions due to insufficient Mach-O header padding ([PBS #749](https://github.com/astral-sh/python-build-standalone/issues/749)); fixed upstream in [PR #780](https://github.com/astral-sh/python-build-standalone/pull/780) (merged 2025-09-02, adding 64 bytes of headerpad on macOS).
- **Symlinks:** `install_only_stripped` contains 10 symlinks (including `bin/python -> python3.12`, `bin/python3 -> python3.12`). Never pass symlinks directly to `codesign` or flatten them with `cp -r` (`ditto` and Tauri's `fs_utils::copy_dir` preserve symlinks).

### Hardened Runtime Entitlements
Per Apple's [*Resolving Common Notarization Issues*](https://developer.apple.com/documentation/security/resolving_common_notarization_issues) and Hardened Runtime docs:
- **Required on Python sidecar (`sidecar.entitlements`):**
  - `com.apple.security.cs.allow-unsigned-executable-memory` (`<true/>`): Required by Python's `ctypes`/`libffi` dynamic closure trampolines and `onnxruntime` runtime code/memory buffers when Hardened Runtime enforces W^X without `MAP_JIT`.
- **Do NOT include unless needed:**
  - `com.apple.security.cs.disable-library-validation`: **Not required in v1** because all bundled `.so` and `.dylib` files (`espeakbridge.so`, `libonnxruntime.1.32.0.dylib`, `onnxruntime_pybind11_state.so`, `libscipy_openblas64_.dylib`, `_pydantic_core.cpython-312-darwin.so`, `litellm/rust_bridge/_native.abi3.so`, etc.) will be re-signed with ULTRON's own `Developer ID Application` certificate (same Team ID). Including `disable-library-validation` triggers extra Gatekeeper scrutiny.
  - **v2 implication (`docs/PLAN.md` §3.2):** If ULTRON v2 downloads wheels (`mlx-whisper`, `torch`) at runtime via `uv` into `~/Library/Application Support/ULTRON/envs/`, the bundled signed `python3.12` (which has library validation enabled) **cannot** `dlopen` third-party/ad-hoc `.so` files from that folder (`different Team IDs` error). In v2, either spawn an isolated `uv`-managed Python in `Application Support`, or scope `disable-library-validation` strictly to the Python sidecar binary (not the main Tauri host).
  - **Forbidden:** Never include `com.apple.security.get-task-allow` in release builds (causes automatic notarization rejection).

---

## 3. Realistic Size Budget (`aarch64-apple-darwin`, macOS 15)

All wheel and archive sizes below were measured directly from the latest PyPI JSON API / wheel ZIP archives, GitHub Releases (`20261201`), and HuggingFace (`rhasspy/piper-voices`) on 2026-12-03:

### Component Breakdown

| Component | Artifact / Version | Compressed | Uncompressed | Mach-O Binaries to Sign |
| :--- | :--- | ---: | ---: | :--- |
| **Python runtime (full stripped)** | `cpython-3.12.16+20261201` `install_only_stripped.tar.gz` | 24.10 MiB | 62.97 MiB | `python3.12`, `libpython3.12.dylib`, 4 Tcl/Tk dylibs, 3 `lib-dynload/*.so` |
| *Python runtime (pruned)* | *Drop `libpython3.12.dylib` (17.34 MiB), Tcl/Tk (~7.24 MiB), `pip` (5.93 MiB), `ensurepip` (1.87 MiB), `include/` (1.23 MiB), `idlelib`/`pydoc_data`/`lib2to3` (1.88 MiB)* | *~10–12 MiB* | *~27.5 MiB* | `python3.12`, 2 `lib-dynload/*.so` (`_crypt`, `_dbm`) |
| **FastAPI / Uvicorn / SQLite / HTTP** | `fastapi==0.165.1`, `starlette==1.10.0`, `uvicorn==0.55.0`, `uvloop==0.23.0`, `pydantic==2.14.4`, `pydantic-core==2.50.5`, `aiosqlite==0.22.1`, `httpx==0.29.0`, `httpcore`, `anyio`, `h11`, `click`, `certifi`, `idna`, etc. | ~4.6 MiB | ~13.0 MiB | `_pydantic_core.cpython-312-darwin.so` (4.29 MiB), `uvloop` `.so` (4.12 MiB) |
| **`litellm` (full)** | `litellm==1.112.1` (`cp310-abi3-macosx_11_0_arm64`) | 49.26 MiB | **149.05 MiB** | `litellm/rust_bridge/_native.abi3.so` (56.39 MiB) |
| **`litellm` transitive deps** | `boto3`+`botocore==1.44.18` (16.82 / 21.2 MiB), `tokenizers==0.23.3` (2.96 / 9.53 MiB), `openai==3.63.0` (2.37 / 9.42 MiB), `tiktoken==0.14.0` (0.99 / 2.83 MiB), `huggingface-hub==2.5.0` (0.82 / ~3 MiB), `aiohttp==3.14.5` (0.52 / 1.97 MiB), `fastuuid`, `jinja2`, `jsonschema`, `pyyaml`, `pydantic-settings` | ~25.5 MiB | ~51.0 MiB | `tokenizers`, `tiktoken`, `aiohttp` (4), `fastuuid`, `pyyaml`, `rpds-py` |
| *Alternative: `litellm-core` + deps* | *`litellm-core==1.112.1` (drops `boto3`, `tokenizers`, `huggingface-hub`)* | *~46.8 MiB* | *~145.5 MiB* | Same minus `tokenizers` |
| **Piper TTS (`OHF-Voice/piper1-gpl`)** | `piper-tts==1.8.0` (`cp39-abi3-macosx_11_0_arm64`) | 32.54 MiB | 44.02 MiB | `piper/espeakbridge.so` (0.48 MiB) |
| **`onnxruntime`** | `onnxruntime==1.32.0` (`cp312-cp312-macosx_14_0_arm64`) | 21.48 MiB | **79.35 MiB** | `libonnxruntime.1.32.0.dylib` (33.64 MiB), `onnxruntime_pybind11_state.so` (41.68 MiB) |
| **`numpy`** | `numpy==2.5.5` (`cp312-cp312-macosx_11_0_arm64`) | 10.25 MiB | 33.11 MiB | 20 Mach-O binaries (incl. `libscipy_openblas64_.dylib` 13.26 MiB) |
| **Arabic voice (MSA)** | `ar_JO-kareem-medium.onnx` + `.onnx.json` | ~52–56 MiB (in DMG) | 60.27 MiB | None (data) |
| **English voice (US)** | `en_US-lessac-medium.onnx` + `.onnx.json` | ~52–56 MiB (in DMG) | 60.27 MiB | None (data) |

### Scenario Totals (Python Sidecar + Voices Only, Excluding Rust Host Binary)

| Scenario | Est. Compressed `.dmg` Delta | Uncompressed `.app` Delta | vs. `docs/PLAN.md` (`~60–80 MB`) |
| :--- | ---: | ---: | :--- |
| **A. Unpruned `docs/PLAN.md` stack + 2 voices** (`PBS` + `litellm` + `piper-tts` + `ort` + `numpy` + AR/EN voices) | **~265–285 MiB** | **~553 MiB** | **~7× uncompressed / ~3.5× compressed over budget** |
| **B. Pruned PBS + `litellm-core` + Piper + 2 voices** | **~220–240 MiB** | **~458 MiB** | Still ~3× over `.dmg` budget |
| **C. Lean (Pruned PBS + FastAPI/`httpx`/`openai` w/o `litellm` + Piper + 2 voices)** | **~170–185 MiB** | **~321 MiB** | Eliminates 190+ MiB from `litellm` |
| **D. Lean + First-Launch Voice Download** (bundle 0 or 1 voice; download AR/EN to `Application Support`) | **~65–80 MiB** (0 voices) / **~120–135 MiB** (1 voice) | **~200 MiB** (0 voices) | Meets the original `~60–80 MB` installer target |

> **Additional optimization note:** `piper-tts==1.8.0` includes `piper/hebrew/nakdimon.onnx` (21.31 MB) and `piper/lithuanian/lt_kirciai.tsv` (3.02 MB) inside the wheel; pruning unused non-AR/EN language data saves another ~24.3 MB uncompressed. Also note that ULTRON's Rust Core already bundles `ort` (ONNX Runtime); Python `onnxruntime` duplicates ~79.35 MiB of native ORT binaries unless TTS ONNX inference is eventually unified.

---

## 4. `OHF-Voice/piper1-gpl` on macOS 15 (Python 3.12+) & Arabic/English Voices

### Packaging & macOS 15 Compatibility
- **Upstream repository & license:** `rhasspy/piper` moved to [`OHF-Voice/piper1-gpl`](https://github.com/OHF-Voice/piper1-gpl), published on PyPI as `piper-tts` (latest `1.8.0`), licensed under **`GPL-3.0-or-later`** ([`setup.py`](https://github.com/OHF-Voice/piper1-gpl/blob/main/setup.py)). This directly aligns with ULTRON's GPL-3.0 decision in [ADR-0005](../adr/0005-open-source-zero-telemetry.md).
- **Prebuilt Apple Silicon wheels:** PyPI publishes `piper_tts-1.8.0-cp39-abi3-macosx_11_0_arm64.whl` (supports Python 3.9–3.13+, `macosx_11_0_arm64`, fully compatible with macOS 15).
- **Zero external `espeak-ng` dylibs:** Per [`CMakeLists.txt`](https://github.com/OHF-Voice/piper1-gpl/blob/main/CMakeLists.txt), `piper1-gpl` compiles `espeak-ng` statically (`-DBUILD_SHARED_LIBS:BOOL=OFF`) and links `libespeak-ng.a` + `libucd.a` directly into a single `Python::SABIModule` (`piper/espeakbridge.so`, 0.48 MiB) alongside bundled `espeak-ng-data/`.
- **Runtime dependency note:** `piper-tts` depends on `onnxruntime>=1,<2` (`onnxruntime-1.32.0-cp312-cp312-macosx_14_0_arm64.whl` targets macOS 14.0+, works on macOS 15) and `numpy` (required both by `onnxruntime` and by `src/piper/tashkeel/__init__.py`).

### Arabic & English Voice Availability and Quality
Verified against [`rhasspy/piper-voices`](https://huggingface.co/rhasspy/piper-voices/tree/main/ar) on HuggingFace:
- **Arabic (`ar/`):** Only **one** locale directory exists (`ar/ar_JO`), with **two male voices** and **no female voice**:
  1. **`ar_JO-kareem`** (`low` @ 16 kHz and `medium` @ 22.05 kHz; both `63,201,294 B` / `60.27 MiB` `.onnx` + `~5 KB` `.onnx.json`) — MSA/Jordanian male voice trained on `AliMokhammad/arabicttstrain`, finetuned from `en_US-lessac-medium` ([MODEL_CARD](https://huggingface.co/rhasspy/piper-voices/raw/main/ar/ar_JO/kareem/medium/MODEL_CARD)).
  2. **`ar_JO-clartts`** (`medium` @ 22.05 kHz; `63,221,984 B` / `60.29 MiB` `.onnx` + `6 KB` `.onnx.json`) — Classical Arabic audiobook male speaker with full case endings, CC-BY-4.0, finetuned from `nl_BE-rdh-medium`, requires Piper 1.5+ ([MODEL_CARD](https://huggingface.co/rhasspy/piper-voices/raw/main/ar/ar_JO/clartts/medium/MODEL_CARD)).
- **Built-in Arabic Diacritization (Tashkeel):** Inspecting [`src/piper/voice.py`](https://github.com/OHF-Voice/piper1-gpl/blob/main/src/piper/voice.py) and [`src/piper/tashkeel/__init__.py`](https://github.com/OHF-Voice/piper1-gpl/blob/main/src/piper/tashkeel/__init__.py) confirms `piper1-gpl` 1.8.0 bundles an MIT-licensed Python port of [`mush42/libtashkeel`](https://github.com/mush42/libtashkeel) (`tashkeel/model.onnx`, 4.79 MB). When `espeak_voice == "ar"` and `use_tashkeel=True` (default, `taskeen_threshold=0.8`), `PiperVoice.phonemize()` automatically restores Arabic diacritics before `espeak-ng` phonemization, resolving unvowelled-Arabic pronunciation ambiguity without an external diacritizer package.
- **English (`en_US`):**
  - `en_US-lessac-medium.onnx` (`60.27 MiB`, 22.05 kHz) / `en_US-lessac-high.onnx` (`108.62 MiB`).
  - `en_US-amy-medium.onnx` (`60.29 MiB`) / `en_US-amy-low.onnx` (`60.18 MiB`) / `en_US-ryan-low.onnx` (`60.18 MiB`). Note that `low` and `medium` VITS models are virtually identical in disk size (~60.2–60.3 MiB).

---

## Primary Sources Cited

- Tauri v2 Bundler & Signer: [`tauri-bundler/src/bundle/macos/app.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/macos/app.rs), [`settings.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/settings.rs), [`utils/fs_utils.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/utils/fs_utils.rs), [`tauri-macos-sign/src/keychain.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-macos-sign/src/keychain.rs), [`tauri-macos-sign/src/lib.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-macos-sign/src/lib.rs)
- Tauri v2 Documentation: [Embedding External Binaries](https://v2.tauri.app/develop/sidecar/), [Embedding Additional Files](https://v2.tauri.app/develop/resources/), [macOS Code Signing](https://v2.tauri.app/distribute/sign/macos/), [macOS Application Bundle](https://v2.tauri.app/distribute/macos-application-bundle/)
- Apple Developer Documentation: [Placing Content in a Bundle](https://developer.apple.com/documentation/bundleresources/placing-content-in-a-bundle), [Customizing the Notarization Workflow](https://developer.apple.com/documentation/security/customizing_the_notarization_workflow), [Resolving Common Notarization Issues](https://developer.apple.com/documentation/security/resolving_common_notarization_issues), [Hardened Runtime Entitlements](https://developer.apple.com/documentation/bundleresources/entitlements)
- `astral-sh/python-build-standalone`: [Release `20261201`](https://github.com/astral-sh/python-build-standalone/releases/tag/20261201), [`docs/distributions.md`](https://github.com/astral-sh/python-build-standalone/blob/main/docs/distributions.md), [`docs/technotes.md`](https://github.com/astral-sh/python-build-standalone/blob/main/docs/technotes.md), [Issue #749](https://github.com/astral-sh/python-build-standalone/issues/749) & [PR #780](https://github.com/astral-sh/python-build-standalone/pull/780)
- `OHF-Voice/piper1-gpl`: [`setup.py`](https://github.com/OHF-Voice/piper1-gpl/blob/main/setup.py), [`CMakeLists.txt`](https://github.com/OHF-Voice/piper1-gpl/blob/main/CMakeLists.txt), [`src/piper/voice.py`](https://github.com/OHF-Voice/piper1-gpl/blob/main/src/piper/voice.py), [`src/piper/tashkeel/__init__.py`](https://github.com/OHF-Voice/piper1-gpl/blob/main/src/piper/tashkeel/__init__.py)
- PyPI & HuggingFace Metadata: [`piper-tts`](https://pypi.org/pypi/piper-tts/json), [`onnxruntime`](https://pypi.org/pypi/onnxruntime/json), [`numpy`](https://pypi.org/pypi/numpy/json), [`litellm`](https://pypi.org/pypi/litellm/json), [`litellm-core`](https://pypi.org/pypi/litellm-core/json), [`fastapi`](https://pypi.org/pypi/fastapi/json), [`uvicorn`](https://pypi.org/pypi/uvicorn/json), [`rhasspy/piper-voices`](https://huggingface.co/rhasspy/piper-voices/tree/main/ar)
