# Contributing to ULTRON

Thank you for contributing to **ULTRON** (working codename; published by **USE IT BY AI**).

## Before You Contribute: CLA

ULTRON is licensed under [GPL-3.0](LICENSE) with an optional future commercial dual-license path ([ADR-0005](docs/adr/0005-open-source-zero-telemetry.md)). All external contributors must sign the [Contributor License Agreement (CLA)](CLA.md) before pull requests can be merged.

## Standards & Architecture

Read these documents before changing code:

- [AGENTS.md](AGENTS.md) — Repository conventions and agent instructions
- [GLOSSARY.md](GLOSSARY.md) — Canonical domain vocabulary (**Owner**, **Tool**, **Command**, **Step Limit**, **Shortcuts Pack**, **Confirmation Gate**, **Session Memory**, **Audit Log**, **HUD**, etc.)
- [src/packages/README.md](src/packages/README.md) — Frontend deep-module layout and boundary rules (`npm run lint:boundaries`)
- [docs/PLAN.md](docs/PLAN.md) & [docs/adr/](docs/adr/) — Architecture specs and Architecture Decision Records

## Development Workflow (TDD)

1. Branch from `origin/main` using a descriptive branch name.
2. Follow **red → green** TDD at public seams (Rust OS adapters / `ConfirmationGateEngine` / `NativeOsToolExecutor`, Python `/ws` router & registry seams, Frontend package entry points).
3. Keep zero telemetry by default, never write API keys to disk/logs, and preserve Rust + Python risk-classification parity (`src-tauri/src/safety/confirmation.rs` ↔ `sidecar/app/tools/registry.py`).
4. Never commit `CC BY-NC-SA` or license-incompatible model weights.

## Verification Checklist

Run these checks before opening a pull request:

```bash
cd src-tauri && cargo test -- --test-threads=4 && cargo clippy --all-targets -- -D warnings
cd sidecar && uv run pytest
npm test && npx tsc --noEmit && npm run build
bash -n scripts/*.sh
```

## Pull Requests

- Keep changes focused on a single issue or coherent scope.
- Include a concise summary, before/after test evidence, and merge-danger notes (one-way vs two-way door, blast radius).
- Sign the [CLA](CLA.md) in the PR comment if you have not already signed it.
