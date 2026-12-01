# Contributing to KnowStar / 贡献指南

## Repository layout / 仓库结构

```text
apps/desktop/          React + TS frontend
apps/desktop/src-tauri Rust core (Tauri 2)
sidecar/               Python worker (parsing, OCR, embeddings) — JSON-RPC over stdio
skills/builtin/        Built-in skills (YAML + prompt templates)
```

## Setup / 环境

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev            # starts Vite + Tauri; sidecar runs via `uv run` in dev
```

## Checks / 检查

```bash
pnpm lint && pnpm typecheck && pnpm test
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
cd sidecar && uv run pytest
```

## Conventions / 约定

- Commits follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:` …).
- Every user-facing string goes through i18n; add keys to **both** `zh-CN` and `en-US` (CI checks parity).
- Rust returns error *codes*; the frontend translates them.
- New dependencies must be AGPL-3.0 compatible.

## License

By contributing you agree that your contributions are licensed under AGPL-3.0.
