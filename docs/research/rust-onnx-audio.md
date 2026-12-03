# Rust ONNX Audio Pipeline Research (macOS 15)

Research ticket: [#2](https://github.com/USE-IT-BY-AI/ULTRON/issues/2)
Target architecture: `docs/PLAN.md` (§2, §4.1–4.2, §5, §7.1, §9 Phase 2) and `docs/adr/0005-open-source-zero-telemetry.md` (`GPL-3.0-only`).

---

## Executive Summary

**Yes — Rust (`cpal` + `ort`) can execute `Silero VAD v5`, `OpenWakeWord`, and `WeSpeaker CAM++` natively on macOS 15 without delegating to Python**, with five critical engineering and licensing constraints uncovered from primary sources:

1. **Intel macOS (`x86_64-apple-darwin`) has no prebuilt `ort` binaries since `ort v2.0.0-rc.11`:** Upstream `pykeio/ort` dropped `x86_64-apple-darwin` in `v2.0.0-rc.11` (Jan 2026) and raised minimum macOS to `13.4`. Only `aarch64-apple-darwin` (Apple Silicon) receives prebuilt binaries in `ort 2.0.0-rc.15`. Intel Mac support requires building ONNX Runtime from source (`ORT_LIB_PATH` / `load-dynamic`), pinning `<=2.0.0-rc.10`, or scoping macOS v1 to Apple Silicon.
2. **Use `CPUExecutionProvider` (not CoreML EP) by default:** Silero VAD v5 (2.1 MiB, stateful LSTM every 32 ms), OpenWakeWord (`melspectrogram.onnx` 1.0 MiB + `embedding_model.onnx` 1.3 MiB every 80 ms), and WeSpeaker CAM++ (`[1, T, 80]` dynamic sequence length, run once per wake) suffer from CoreML graph-dispatch overhead or dynamic-shape fallback/recompilation. Single-threaded CPU EP (`intra_op = 1`, `inter_op = 1`) leverages Apple Silicon NEON/AMX/Accelerate cleanly with predictable latency.
3. **Never ask `cpal` CoreAudio for 16 kHz directly:** `cpal`'s macOS backend (`src/host/coreaudio/macos/format.rs`) rejects unsupported hardware rates and mutates the global device nominal sample rate (`kAudioDevicePropertyNominalSampleRate`). Capture at the device's `default_input_config()` (typically 44.1/48 kHz), downmix to mono in a lock-free ring buffer, and resample to 16 kHz in Rust via `rubato` (`5.1.0`, `MIT OR Apache-2.0`).
4. **Standby RAM target (`~30–50 MB` in `docs/PLAN.md`) is tight and requires lazy loading + WebView discipline:** `voxceleb_CAM++.onnx` alone is **27.94 MiB** on disk; keeping it resident in Standby blows past 50 MB. Furthermore, a kept-alive Tauri `WKWebView` adds ~30–70+ MB in its WebKit process. Keeping Standby within ~30–50 MB requires lazy-loading CAM++ on wake, running `ort` CPU EP with 1 thread and tuned/disabled arena growth, and keeping the HUD WebView closed/destroyed during Standby.
5. **OpenWakeWord feature-model license ambiguity (`GPL-3.0-only` blocker if unmitigated):** Pre-trained wake-word models (`alexa_v0.1.onnx`, `hey_jarvis_v0.1.onnx`, etc.) are **CC BY-NC-SA 4.0** (incompatible with `GPL-3.0-only`). While `openWakeWord` code is **Apache-2.0**, its `README.md` blankets _"All of the included pre-trained models"_ as CC BY-NC-SA 4.0, leaving `melspectrogram.onnx` and `embedding_model.onnx` legally ambiguous (open upstream issues `#313`, `#338`, `#346`, `#357`). ULTRON should cleanly re-export/re-implement those two stages from Apache-2.0 sources (PyTorch/torchaudio or pure-Rust STFT/mel + Google's Apache-2.0 `speech_embedding` TFHub module) and train `"ULTRON"` without NC-restricted datasets.

---

## 1. Model Specs, Tensor Shapes & Rust Preprocessing

### 1.1 Silero VAD v5 (`snakers4/silero-vad`)

- **Model artifact & size:**
  - [`src/silero_vad/data/silero_vad.onnx`](https://github.com/snakers4/silero-vad/blob/master/src/silero_vad/data/silero_vad.onnx): **2,204,103 bytes (~2.10 MiB)**, supports 8 kHz and 16 kHz.
  - [`src/silero_vad/data/silero_vad_16k_op15.onnx`](https://github.com/snakers4/silero-vad/blob/master/src/silero_vad/data/silero_vad_16k_op15.onnx): **1,250,932 bytes (~1.19 MiB)**, 16 kHz-only opset 15 variant.
- **Exact ONNX tensor contract** ([`utils_vad.py` `OnnxWrapper`](https://github.com/snakers4/silero-vad/blob/master/src/silero_vad/utils_vad.py) & [`examples/rust-example/src/silero.rs`](https://github.com/snakers4/silero-vad/blob/master/examples/rust-example/src/silero.rs)):
  - **Inputs:**
    - `input`: `float32`, shape **`[1, 576]`** at 16 kHz (`[1, 288]` at 8 kHz) — **64-sample rolling context** from the tail of the previous frame prepended to **512 new samples** (32 ms @ 16 kHz).
    - `state`: `float32`, shape **`[2, 1, 128]`** (consolidated LSTM state in v5, zero-initialized on reset).
    - `sr`: `int64`, shape **`[1]`** (`[16000]` or `[8000]`).
  - **Outputs:**
    - `output`: `float32`, shape **`[1, 1]`** (speech probability in `[0.0, 1.0]`).
    - `stateN`: `float32`, shape **`[2, 1, 128]`** (fed back into `state` on the next call).
- **Preprocessing in Rust:** None beyond normalized `f32` PCM (`[-1.0, 1.0]`, e.g., `sample / 32767.0` from `i16` or direct `f32` from resampler) and maintaining the 64-sample context slice. Omitting the 64-sample context causes severe probability degradation.

### 1.2 OpenWakeWord (`dscripka/openWakeWord`)

OpenWakeWord runs a **3-stage ONNX pipeline** at 16 kHz mono ([`openwakeword/utils.py`](https://github.com/dscripka/openWakeWord/blob/main/openwakeword/utils.py), [`openwakeword/model.py`](https://github.com/dscripka/openWakeWord/blob/main/openwakeword/model.py), [`openwakeword/train.py`](https://github.com/dscripka/openWakeWord/blob/main/openwakeword/train.py), [`v0.5.1` release assets](https://github.com/dscripka/openWakeWord/releases/tag/v0.5.1)):

1. **Stage 1 — `melspectrogram.onnx`** (**1,087,958 bytes / ~1.04 MiB**):
   - **Input `'input'`:** `float32`, shape **`[1, N]`**. In streaming (`AudioFeatures._streaming_melspectrogram`), each 80 ms step (**1280 samples**) prepends **480 samples (`160 * 3`)** of overlap from the raw audio buffer, passing **`[1, 1760]`** (`-n_samples - 160*3`).
   - **Critical scaling requirement:** `AudioFeatures._get_melspectrogram` strictly validates 16-bit PCM range before casting to `float32`: values must be **`[-32768.0, 32767.0]`** (i.e. `i16 as f32` or `f32 * 32767.0`), **NOT** normalized `[-1.0, 1.0]`.
   - **Critical post-transform:** `spec = spec / 10.0 + 2.0` (`melspec_transform`) must be applied to the output before buffering into the rolling **`76 × 32`** mel-spectrogram buffer (32 mel bins, 10 ms/frame -> 8 new frames per 80 ms chunk).
2. **Stage 2 — `embedding_model.onnx`** (**1,326,578 bytes / ~1.27 MiB**, re-implementation of Google `speech_embedding`):
   - **Input `'input_1'`:** `float32`, shape **`[1, 76, 32, 1]`** (76 mel frames = 760 ms window, slid by **8 frames = 80 ms** per inference step).
   - **Output:** `float32`, shape **`[1, 1, 1, 96]`** (squeezed to a `96`-dim embedding vector, appended to a rolling `feature_buffer` of **`16 × 96`**).
3. **Stage 3 — Custom Wake-Word Classifier (`"ULTRON"`)** (**~0.2–1.7 MiB** depending on `dnn`/`rnn` architecture; e.g., `hey_rhasspy_v0.1.onnx` is `204,081` bytes, `hey_jarvis_v0.1.onnx` is `1,271,370` bytes):
   - **Input:** `float32`, shape **`[1, 16, 96]`** (`train.py` default `input_shape=(16, 96)`, ~1.28–2.0 s embedding context).
   - **Output:** `float32`, shape **`[1, 1]`** (single-class wake probability; `model.py` zeros predictions for the first 5 frames during warmup).

- **Preprocessing in Rust:** No external FFT crate is needed if using an ONNX mel-spectrogram stage (`i16`-scaled `f32` ring buffer + `x / 10.0 + 2.0`), or Stage 1 can be re-implemented cleanly in pure Rust via `rustfft` matching Torch's mel spectrogram if avoiding OpenWakeWord's binary asset (see §4).

### 1.3 WeSpeaker CAM++ (`wenet-e2e/wespeaker`)

- **Model artifact & size:** [`Wespeaker/wespeaker-voxceleb-campplus`](https://huggingface.co/Wespeaker/wespeaker-voxceleb-campplus) (`voxceleb_CAM++.onnx`): **29,292,449 bytes (~27.94 MiB)**.
- **Exact ONNX tensor contract** ([`wespeaker/bin/infer_onnx.py`](https://github.com/wenet-e2e/wespeaker/blob/master/wespeaker/bin/infer_onnx.py), [`config.yaml`](https://huggingface.co/Wespeaker/wespeaker-voxceleb-campplus/raw/main/config.yaml)):
  - **Input `'feats'`:** `float32`, shape **`[1, T, 80]`** (dynamic frame count `T`, 80 mel filterbank bins).
  - **Output `'embs'`:** `float32`, shape **`[1, 512]`** (`embed_dim: 512`, `TSTP` pooling; note: 3D-Speaker's separate ModelScope checkpoint uses 192-dim, whereas WeSpeaker's VoxCeleb CAM++ ONNX outputs **512-dim**).
  - **Verification metric:** Cosine similarity between enrolled owner centroid and command embedding (L2-normalized).
- **Exact fbank preprocessing** (`wespeaker/bin/infer_onnx.py` & [`wespeaker/cli/speaker.py`](https://github.com/wenet-e2e/wespeaker/blob/master/wespeaker/cli/speaker.py)):
  - **Scaling:** `waveform * (1 << 15)` (`* 32768.0`, matching `torchaudio.load(..., normalize=False)` in `speaker.py` and `infer_onnx.py`).
  - **Kaldi Fbank parameters:** `sample_frequency = 16000`, `num_mel_bins = 80`, `frame_length = 25` ms (400 samples), `frame_shift = 10` ms (160 samples), `dither = 0.0`, **`window_type = 'hamming'`** (not Kaldi's default `povey`), `preemph_coeff = 0.97`, `remove_dc_offset = True`, `round_to_power_of_two = True` (512-pt FFT), `snip_edges = True`, `low_freq = 20.0`, `high_freq = 0.0`, `use_energy = False`, `use_log_fbank = True`, `use_power = True`.
  - **CMN (Cepstral Mean Normalization):** `feats = feats - mean(feats, axis=0)` (per-utterance mean subtraction across time `T` for each of the 80 bins; **no variance normalization**).
- **Rust DSP implementation:**
  - **Recommended: [`kaldi-fbank`](https://crates.io/crates/kaldi-fbank) (`0.3.0`, `Apache-2.0`, [`ryaningli/kaldi-fbank`](https://github.com/ryaningli/kaldi-fbank))** — Pure Rust built on `realfft` (`3.5.1`, `MIT`) and `rustfft` (`6.4.1`, `MIT OR Apache-2.0`), zero C/C++ build dependencies, explicitly supports `WindowType::Hamming`, `dither = 0.0`, `snip_edges = true`, and passes a 604-case numerical consistency suite against C++ `kaldi-native-fbank` (`1e-5` to `3e-4` FFT rounding diff).
  - _Alternative avoided:_ [`knf-rs`](https://crates.io/crates/knf-rs) (`0.3.2`, `MIT`) wraps C++ `kaldi-native-fbank` via `knf-rs-sys` (requires C++/CMake build) and hardcodes defaults in its top-level `compute_fbank` helper instead of exposing `hamming` window selection cleanly.

### Summary Table

| Stage          | Model / Artifact                         | File Size        | Input Tensor(s)                                                   | Output Tensor(s)                                  | Preprocessing & Scaling                                                                                   |
| :------------- | :--------------------------------------- | :--------------- | :---------------------------------------------------------------- | :------------------------------------------------ | :-------------------------------------------------------------------------------------------------------- |
| **VAD**        | `silero_vad.onnx` (`16k_op15`: 1.19 MiB) | **2.10 MiB**     | `input`: `f32[1, 576]`, `state`: `f32[2, 1, 128]`, `sr`: `i64[1]` | `output`: `f32[1, 1]`, `stateN`: `f32[2, 1, 128]` | Raw `[-1.0, 1.0]` PCM; prepend 64-sample rolling context to 512-sample chunk                              |
| **Wake (1)**   | `melspectrogram.onnx`                    | **1.04 MiB**     | `input`: `f32[1, 1760]` (480 overlap + 1280)                      | `f32[..., 32]`                                    | **`int16`-range `[-32768, 32767]` as `f32`**; apply `x / 10.0 + 2.0`                                      |
| **Wake (2)**   | `embedding_model.onnx`                   | **1.27 MiB**     | `input_1`: `f32[1, 76, 32, 1]`                                    | `f32[1, 1, 1, 96]`                                | Slide 76 frames by step 8 (80 ms)                                                                         |
| **Wake (3)**   | Custom `"ULTRON"` `.onnx`                | **~0.2–1.3 MiB** | `f32[1, 16, 96]`                                                  | `f32[1, 1]`                                       | Rolling 16-frame embedding buffer; zero first 5 frames                                                    |
| **Voiceprint** | `voxceleb_CAM++.onnx`                    | **27.94 MiB**    | `feats`: `f32[1, T, 80]`                                          | `embs`: `f32[1, 512]`                             | **`[-32768, 32767]` `f32`** -> 80-bin Kaldi fbank (`hamming`, `25/10ms`, `dither=0`) -> per-utterance CMN |

---

## 2. `ort` v2 + CoreML vs CPU EP, Binary Size & `cpal` on macOS 15

### 2.1 `ort` Crate & macOS 15 Architecture Support (`Apple Silicon` vs `Intel`)

- **Latest crate:** [`ort`](https://crates.io/crates/ort) `2.0.0-rc.15` (2026-10-19, `ms@1.31.0`, MSRV Rust `1.92`, license `MIT OR Apache-2.0`).
- **Apple Silicon (`aarch64-apple-darwin`):** Fully supported with prebuilt binaries (`ort-sys` `download-binaries` fetches `aarch64-apple-darwin+coreml.tar.lzma2`, **9,687,276 bytes / ~9.24 MiB compressed**). `ort-sys/build/main.rs` statically links `libonnxruntime.a` alongside `-lc++`, `-framework Foundation`, and `-framework CoreML`.
- **Intel macOS (`x86_64-apple-darwin`) Gap:** Starting in [`ort v2.0.0-rc.11`](https://github.com/pykeio/ort/releases/tag/v2.0.0-rc.11) (Jan 2026, ONNX Runtime v1.23.2), **prebuilt `x86_64-apple-darwin` binaries were dropped** and the minimum macOS target was raised to **13.4** (`dist.tsv` and `docs/core/platform.tsx` in `v2.0.0-rc.15` list `aarch64-apple-darwin` only). If ULTRON v1 must support Intel Macs, you must either:
  1. Build ONNX Runtime from source for `x86_64-apple-darwin` and link via `ORT_LIB_PATH` or `features = ["load-dynamic"]` (`libonnxruntime.dylib`),
  2. Pin an older `ort` (`<=2.0.0-rc.10`) if historical binaries remain available, or
  3. Scope ULTRON v1 macOS support to Apple Silicon (`aarch64-apple-darwin`) and document Intel as unsupported/community-built.

### 2.2 Execution Provider Choice: CPU EP vs CoreML EP

- **Recommendation:** Use **CPU Execution Provider** (`Session::builder()?` default without registering `ep::CoreML`) for all three audio pipeline stages.
- **Technical rationale:**
  - **Small-model dispatch penalty:** `Silero VAD v5` (2.1 MiB) and `OpenWakeWord` (`1.04` + `1.27` + `~1.0` MiB) execute in sub-millisecond time on Apple Silicon CPU (NEON/AMX/Accelerate). CoreML EP (`ort/src/ep/coreml.rs`) adds graph partitioning and CPU↔ANE/GPU tensor marshaling overhead every 32 ms / 80 ms frame, often running slower or matching CPU while adding memory overhead.
  - **Stateful LSTM & dynamic shapes:** Silero VAD passes recurrent `state` `[2, 1, 128]` every 32 ms; WeSpeaker CAM++ takes variable-length utterances `[1, T, 80]` where `T` changes on every command. ONNX Runtime's CoreML EP documentation notes that dynamic input shapes negatively impact performance (recommending `RequireStaticInputShapes` / `with_static_input_shapes(true)`), and unsupported ops silently fall back to CPU subgraphs anyway.
  - **Intel Mac parity:** Intel Macs lack an Apple Neural Engine; CPU EP (MLAS) runs uniformly across both architectures.

### 2.3 Binary Size Impact

- **Static `libonnxruntime.a` (default `download-binaries`):** Adds ~20–40 MB uncompressed to the Rust binary (from the 9.24 MiB LZMA2 archive), plus standard macOS system frameworks (`Foundation`, `CoreML`, `libc++`).
- **`load-dynamic` option (`features = ["load-dynamic"]`):** Keeps the main Rust executable small and loads `libonnxruntime.dylib` at runtime via `ort::init_from(path)`. Useful if sharing one `libonnxruntime.dylib` or isolating Intel/ARM builds, though `download-binaries` + static linking is simpler for Tauri single-binary Apple Silicon packaging.
- **Model files:** Keep the `.onnx` weights (~33–34 MiB total across all 5 files, of which CAM++ is 27.94 MiB) in the app's `Resources/` directory loaded via `commit_from_file`, **not** embedded via `include_bytes!`, so executable size and boot memory stay low.

### 2.4 `cpal` 16 kHz Mono Capture on macOS 15

Inspecting [`RustAudio/cpal` `src/host/coreaudio/macos/device.rs`](https://github.com/RustAudio/cpal/blob/master/src/host/coreaudio/macos/device.rs) and [`format.rs`](https://github.com/RustAudio/cpal/blob/master/src/host/coreaudio/macos/format.rs) (`cpal 0.18.2`):

- **Why requesting 16 kHz directly from `cpal` fails / breaks audio:**
  1. `build_input_stream_raw` calls `set_physical_format`, and on mismatch falls back to `set_sample_rate` (`kAudioDevicePropertyNominalSampleRate`). Most macOS microphones (Built-in Mic, USB interfaces, AirPods) only report `44100` / `48000` Hz in `kAudioDevicePropertyAvailableNominalSampleRates`, causing `UnsupportedConfig: Sample rate 16000 Hz is not supported`.
  2. When a device _does_ accept `16000` Hz, `set_sample_rate` mutates the **system-wide hardware nominal sample rate**, affecting other running audio apps (calls, DAWs, media) and triggering Bluetooth HFP/SCO profile switches.
  3. Input devices may expose 1, 2, or more channels (`default_input_config().channels()`).
- **Required capture architecture:**
  - Query `device.default_input_config()` (native sample rate e.g. `48000` Hz, native channels, `SampleFormat::F32`).
  - CoreAudio callback (real-time thread: **no locks, no heap allocations, no ONNX calls**) writes interleaved samples into a lock-free SPSC ring buffer (e.g., `ringbuf`).
  - Dedicated audio worker thread reads frames, downmixes to mono (channel average or channel 0), and resamples to `16000` Hz using **`rubato` (`5.1.0`, `MIT OR Apache-2.0`)**.
- **macOS 15 TCC & Orange Mic Dot (`docs/PLAN.md` §7.1):**
  - Requires `NSMicrophoneUsageDescription` in `Info.plist` (and `com.apple.security.device.audio-input` entitlement under Hardened Runtime).
  - Dropping the `cpal::Stream` when entering `Paused` state stops the CoreAudio `AudioUnit`, releasing the microphone and extinguishing the macOS orange mic indicator.

---

## 3. Standby CPU & RAM Feasibility (`~30–50 MB` Target)

`docs/PLAN.md` (§2) targets **~30–50 MB RAM** in Standby. Breakdown of expected resident memory (RSS) on macOS:

| Component                                                  | Standby Strategy                                           | Estimated Footprint                            |
| :--------------------------------------------------------- | :--------------------------------------------------------- | :--------------------------------------------- |
| **Rust Core + `cpal` + `rubato` + ring buffers**           | Minimal resident state                                     | ~10–15 MB                                      |
| **`libonnxruntime` + 1 shared `ort::Environment`**         | Single-threaded (`intra=1, inter=1, Sequential`)           | ~15–25 MB                                      |
| **Silero VAD v5** (`silero_vad_16k_op15.onnx`: 1.19 MiB)   | Always loaded in Standby                                   | ~3–5 MB (weights + small tensor state)         |
| **OpenWakeWord** (3 ONNX sessions: `~3.3 MiB` weights)     | Always loaded (or lazy-loaded/kept warm post-VAD)          | ~8–15 MB (weights + session arenas)            |
| **WeSpeaker CAM++** (`voxceleb_CAM++.onnx`: **27.94 MiB**) | **MUST be lazy-loaded on wake & unloaded after idle**      | **+40–65 MB if kept resident** (blows budget!) |
| **Tauri `WKWebView` (HUD / Settings window)**              | **Destroyed/closed in Standby** (`NSStatusItem` tray only) | **+30–70+ MB per open/hidden WebView**         |

### Assessment

- **Rust Core only (no kept-alive WebView, CAM++ lazy-loaded):** **~35–60 MB RSS** — borderline with the `30–50 MB` target, achievable if:
  1. `WeSpeaker CAM++` (27.94 MiB) is **not** loaded at Standby startup (loaded on wake-word trigger or Push-to-Talk, cached briefly across the follow-up window, then dropped on return to Standby — ~50–150 ms reload from APFS page cache when needed, OR keep CAM++ resident only if the Standby budget is revised to ~80–100 MB).
  2. All sessions share one `ort::Environment`, run single-threaded (`with_intra_threads(1)`, `with_inter_threads(1)`, `with_parallel_execution(false)`), and benchmark disabling ONNX Runtime's CPU memory arena (`enable_cpu_mem_arena = false` / `with_memory_pattern(false)` for dynamic CAM++) so temporary buffers return to `malloc`/OS instead of staying pinned in arenas.
  3. Use `silero_vad_16k_op15.onnx` (1.19 MiB vs 2.10 MiB).
- **If a Tauri `WKWebView` window stays alive (hidden) in Standby:** Combined RSS (`Rust Core + WKWebView WebContent`) will be **~70–130+ MB**, exceeding the 30–50 MB target regardless of ONNX optimizations. Close/destroy the HUD `WebviewWindow` in Standby and drive the System Tray via native macOS menu items (`tray-icon`) until wake.
- **Standby CPU:** With Silero VAD v5 gating OpenWakeWord, Standby runs: CoreAudio capture + `rubato` downsampling + 31.25 Hz Silero VAD (1-thread). During silence, OpenWakeWord and CAM++ do **0 inferences/sec**, keeping Standby CPU well under ~1–2% of a single efficiency core on Apple Silicon.

---

## 4. License Compatibility with `GPL-3.0-only`

Repo license: `GPL-3.0-only` ([`LICENSE`](../../LICENSE), [`package.json`](../../package.json), [`docs/adr/0005-open-source-zero-telemetry.md`](../adr/0005-open-source-zero-telemetry.md)).

| Component                                                        | Source / Crate                                                                                                                                                            | License                                         | Compatible with `GPL-3.0-only`? | Notes                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| :--------------------------------------------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | :---------------------------------------------- | :------------------------------ | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Silero VAD v5**                                                | [`snakers4/silero-vad`](https://github.com/snakers4/silero-vad/blob/master/LICENSE)                                                                                       | **MIT**                                         | **Yes**                         | Permissive; compatible with GPLv3. (Note: README badge alt-text had a stale string, actual `LICENSE` file and badge are MIT.)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| **OpenWakeWord (code)**                                          | [`dscripka/openWakeWord`](https://github.com/dscripka/openWakeWord/blob/main/LICENSE)                                                                                     | **Apache-2.0**                                  | **Yes**                         | FSF confirms Apache-2.0 is compatible with GPLv3 (incompatible only with GPLv2).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| **OpenWakeWord (pre-trained wake models)**                       | `alexa_v0.1.onnx`, `hey_jarvis_v0.1.onnx`, etc.                                                                                                                           | **CC BY-NC-SA 4.0**                             | **NO (Incompatible)**           | `NC` (non-commercial) and `SA` conflict with GPLv3. Must **not** be bundled; ULTRON trains a custom `"ULTRON"` model anyway.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| **OpenWakeWord (`melspectrogram.onnx`, `embedding_model.onnx`)** | `v0.5.1` release assets                                                                                                                                                   | **Ambiguous** (README blankets CC BY-NC-SA 4.0) | **Risk — Mitigate**             | `README.md` blankets _"All of the included pre-trained models"_ under CC BY-NC-SA 4.0, despite `melspectrogram` being fixed Torch DSP and `embedding_model` re-implementing Google's Apache-2.0 `speech_embedding`. Open issues [`#313`](https://github.com/dscripka/openWakeWord/issues/313), [`#338`](https://github.com/dscripka/openWakeWord/issues/338), [`#346`](https://github.com/dscripka/openWakeWord/issues/346), [`#357`](https://github.com/dscripka/openWakeWord/issues/357) remain unanswered. **Mitigation:** Re-export `melspectrogram.onnx` directly from PyTorch/torchaudio (or compute in pure Rust) and export `speech_embedding` directly from Google's Apache-2.0 [TFHub module](https://tfhub.dev/google/speech_embedding/1). |
| **WeSpeaker & CAM++ weights**                                    | [`wenet-e2e/wespeaker`](https://github.com/wenet-e2e/wespeaker) & [`Wespeaker/wespeaker-voxceleb-campplus`](https://huggingface.co/Wespeaker/wespeaker-voxceleb-campplus) | **Apache-2.0**                                  | **Yes**                         | HuggingFace `README.md` (`license: apache-2.0`) and WeSpeaker repo are both Apache-2.0.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| **`ort` crate**                                                  | [`pykeio/ort`](https://github.com/pykeio/ort) (`2.0.0-rc.15`)                                                                                                             | **MIT OR Apache-2.0**                           | **Yes**                         | Both options are GPLv3-compatible.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| **ONNX Runtime**                                                 | [`microsoft/onnxruntime`](https://github.com/microsoft/onnxruntime)                                                                                                       | **MIT**                                         | **Yes**                         | Permissive; compatible with GPLv3.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| **`cpal` crate**                                                 | [`RustAudio/cpal`](https://github.com/RustAudio/cpal) (`0.18.2`)                                                                                                          | **Apache-2.0**                                  | **Yes**                         | Note: crates.io metadata for `0.18.2` is `Apache-2.0` (GPLv3-compatible).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| **`rubato`, `kaldi-fbank`, `rustfft`, `realfft`**                | Crates.io                                                                                                                                                                 | **MIT / Apache-2.0**                            | **Yes**                         | `rubato` (`MIT OR Apache-2.0`), `kaldi-fbank` (`Apache-2.0`), `rustfft` (`MIT OR Apache-2.0`), `realfft` (`MIT`).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |

---

## 5. Risks & Open Questions for the Architecture Map

1. **Intel macOS (`x86_64-apple-darwin`) support decision:** `ort >= 2.0.0-rc.11` provides no Intel Mac binaries. Decide whether macOS v1 is Apple Silicon-only (`aarch64-apple-darwin`) or if Intel Macs warrant maintaining a custom ONNX Runtime build (`load-dynamic`).
2. **Standby RAM budget revision vs. lazy-loading CAM++ & destroying HUD WebView:** Clarify whether `~30–50 MB` applies strictly to the Rust core (requiring lazy-loading of 27.94 MiB `voxceleb_CAM++.onnx` + zero live `WKWebView`s in Standby) or should be revised upward (e.g., `~60–90 MB` if CAM++ or a pre-warmed HUD stays resident).
3. **Clean-room OpenWakeWord feature extractors & `"ULTRON"` training dataset hygiene:** To satisfy `GPL-3.0-only` (and preserve `ADR-0005`'s future commercial dual-licensing option), avoid bundling `openWakeWord`'s `v0.5.1` binary `.onnx` files verbatim and audit the custom `"ULTRON"` training corpus (avoid `CC BY-NC-SA` datasets such as ACAV100M if incompatible).
4. **Silero VAD → OpenWakeWord pre-roll buffer:** Because OpenWakeWord needs 76 mel frames (760 ms) + 16 embedding frames (1.28–2.0 s) to trigger cleanly, Rust must keep a continuous ~2-second raw 16 kHz PCM ring buffer in Standby even while Silero VAD gates inference; on VAD speech onset, feed the pre-roll + live chunks into OpenWakeWord so the start of `"ULTRON"` is never clipped.
