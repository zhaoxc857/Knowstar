# Contributing to KnowStar / 贡献指南

## Repository layout / 仓库结构

```text
agents/                         9 specialized agent manifests (agent.yaml + zh-CN/en-US prompts)
apps/desktop/                   React 19 + TS frontend (14 routes)
apps/desktop/src-tauri/         Rust core (Tauri 2, SQLite v16 migrations)
packages/interactive-templates/ Sandboxed KP-scoped interactive micro-widget templates
scripts/                        Export binary fetcher (fetch-export-bins.py) & desktop icon pipeline (generate_icons.py)
sidecar/                        Python 3.12 worker for PDF parsing and bge-m3 embeddings over JSON-RPC
skills/builtin/                 14 built-in learning skills (YAML + Jinja2 prompt templates)
skills/research/                8 built-in empirical research skills (independent from learning skills)
skills/community/               12 curated opt-in community SKILL.md packs (see skills/community/THIRD_PARTY_NOTICES.md)
skills/_shared/                 Shared detail-tier and KnowStar Doc formatting partials
tests/e2e/                      Cross-stack contract tests, offline frontend E2E, Rust E2E, and Sidecar E2E suites
```

Total built-in/bundled skills: **34** (14 builtin learning + 8 research + 12 community).

## Setup / 环境

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev            # starts Vite + Tauri; sidecar runs via `uv run` in dev
```

## Checks / 检查

```bash
pnpm ipc:check
pnpm lint && pnpm typecheck && pnpm test
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
cd sidecar && uv run pytest && cd ..
uv run --with pytest pytest -c tests/e2e/pytest.ini tests/e2e/contracts -v
uv run --with pillow python scripts/generate_icons.py --verify
```

After changing a Rust command signature or an input type, run `pnpm ipc:sync`
and review the generated registry. Use `invokeCommand` from `@/lib/ipc` in
command wrappers. `pnpm ipc:check` checks registry freshness, the wrappers and
the compile-only cases in `src/lib/ipc.typecheck.ts`.

修改 Rust 命令或输入结构后，运行 `pnpm ipc:sync` 并检查生成结果。
前端命令统一通过 `@/lib/ipc` 的 `invokeCommand` 调用。
详见 [v0.7.0 开发说明](docs/v0.7.0-development.md)。

## Conventions / 约定

- Commits follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:` …).
- Every user-facing string goes through i18n; add keys to **both** `zh-CN` and `en-US` (CI checks parity).
- Rust returns error *codes*; the frontend translates them.
- New dependencies must be AGPL-3.0 compatible; third-party notices live in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md) and [skills/community/THIRD_PARTY_NOTICES.md](skills/community/THIRD_PARTY_NOTICES.md).

## License

By contributing you agree that your contributions are licensed under AGPL-3.0.
