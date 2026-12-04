# Apple Silicon first, Standby RAM discipline, and GPL-clean ONNX sourcing

ULTRON v1.0 ships for **Apple Silicon (`aarch64-apple-darwin`)** first, because `ort >= 2.0.0-rc.11` dropped prebuilt `x86_64-apple-darwin` binaries. Intel Mac (`x86_64-apple-darwin`) support follows in a subsequent macOS release (building or dynamically linking ONNX Runtime for `x86_64`) before the Linux and Windows ports.

To preserve the `~30–50 MB` **Standby** RAM target on macOS, Rust keeps `WeSpeaker (CAM++)` (`27.94 MiB`) unloaded in **Standby** (lazy-loaded on **Wake Word** detection) and destroys the **HUD** `WKWebView` when returning to **Standby** (leaving only the menu-bar System Tray alive). `Silero VAD v5` and `OpenWakeWord` run on single-threaded `ort` CPU Execution Provider.

Because `OpenWakeWord`'s bundled pre-trained models carry `CC BY-NC-SA 4.0` notices that conflict with `GPL-3.0-only` (ADR-0005), ULTRON re-exports or re-implements the `melspectrogram` and `speech_embedding` feature stages from Apache-2.0 or pure-Rust sources and audits custom **Wake Word** training data to exclude NC-restricted datasets.
