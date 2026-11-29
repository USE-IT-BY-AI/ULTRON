# ULTRON

**ULTRON** (by **USE IT BY AI**) is a hands-free, voice-controlled macOS AI desktop assistant built with a **Tauri v2 (Rust) + React (TypeScript/Tailwind)** shell and a **Python FastAPI WebSocket Sidecar** featuring a 4-Tier Hybrid Router and Computer Use.

## Documentation

- [Product Specifications & Security Boundaries](docs/ULTRON.md)
- [System Architecture, 4-Tier Hybrid Router & Engineering Plan](docs/PLAN.md)
- [macOS Deterministic Capabilities Inventory](docs/SIRI_CAPABILITIES.md)

## Repository Layout

- `src/` — React + TypeScript + Tailwind frontend (HUD overlay, settings, confirmation prompts, hooks, store)
- `src-tauri/` — Tauri v2 Rust host (audio, OS tools, safety gate, keychain, sidecar lifecycle, IPC)
- `sidecar/` — Python FastAPI/Uvicorn AI orchestration sidecar (router, brain, computer use, speech, tools, memory)
- `assets/` — Local model weights (`assets/models/`) and macOS Shortcuts pack (`assets/shortcuts/`)
- `docs/` — Architecture and specification documents
