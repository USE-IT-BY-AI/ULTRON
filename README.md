# ULTRON

**ULTRON** (by **USE IT BY AI**) is a hands-free, voice-controlled macOS AI desktop assistant built with a **Tauri v2 (Rust) + React (TypeScript/Tailwind)** shell and a **Python FastAPI WebSocket Sidecar** featuring a 4-Tier Hybrid Router and Computer Use.

## Documentation

- [Product Specifications & Security Boundaries](docs/ULTRON.md)
- [System Architecture, 4-Tier Hybrid Router & Engineering Plan](docs/PLAN.md)
- [macOS Deterministic Capabilities Inventory](docs/SIRI_CAPABILITIES.md)
- [Glossary (canonical domain terms)](GLOSSARY.md)
- [Architecture Decision Records](docs/adr/)

## Repository Layout

- `src/` — React + TypeScript + Tailwind frontend (HUD overlay, onboarding, settings, confirmation prompts, deep-module `packages/`)
- `src-tauri/` — Tauri v2 Rust host (audio, OS tools, safety gate, keychain, sidecar lifecycle, IPC)
- `sidecar/` — Python FastAPI/Uvicorn AI orchestration sidecar (router, brain, computer use, speech, tools, memory)
- `assets/` — Local model weights (`assets/models/`) and macOS Shortcuts pack (`assets/shortcuts/`)
- `docs/` — Architecture and specification documents

## License

ULTRON is licensed under the [GNU General Public License v3.0](LICENSE). External contributions require signing a Contributor License Agreement (CLA) so that USE IT BY AI can offer commercial dual-licensing in the future (see [ADR-0005](docs/adr/0005-open-source-zero-telemetry.md)).
