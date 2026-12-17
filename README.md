# KOY IDE — community edition (v2.9.0)

An agent-native IDE: chat with your project, hand tasks to AI agents that work in isolated Git worktrees, and review
every change before it lands. This is the source of KOY IDE's community edition, published by Afliz from each KOY IDE
release.

- **Every feature is unlocked**: the Orchestrator and its agents, sub-agents, pipelines and loops, any number of
  project folders, access tokens for the CLI and the SDK, robotics.
- **Your models**: your own provider keys (OpenAI, Anthropic, Gemini and others, or any OpenAI-compatible endpoint),
  Claude Code, or local models through Ollama. No account and no Afliz service is needed.
- **Not included**: KOY ID sign-in, KOY Pro plans and Afliz AI Router. They're part of the official KOY IDE — download
  it at [afliz.com](https://afliz.com).

```
crates/koy-gateway     the engine (Rust): REST + SSE API on /api/v1 — agent runner, tasks, tool sandbox, models and
                       routing, Git, MCP, chat, memory, security audit — and the headless `koy-gateway` program
apps/desktop/src-tauri the desktop shell (Tauri v2); the engine runs in-process
apps/frontend          the React UI
packages/shared        zod schemas + TS types shared by the UI, the CLI and the SDK
packages/cli, sdk      `afliz` (the command line) and @koy/sdk (typed client)
tests/api, e2e         API tests against the koy-gateway binary, and Playwright tests of the UI
docs/                  the user guide, the CLI, the SDK, agents and integrations; docs/openapi.json is the API
```

## Build and run

Prerequisites: Node.js 22+, a stable Rust toolchain (`rustup`), and on Linux Tauri's system dependencies (WebKitGTK —
see tauri.app → Prerequisites).

```bash
npm install
npm run dev        # the desktop app (Vite hot reload + the Tauri shell with the engine in-process)
npm run dev:web    # no window: the engine on :4317 and the UI in your browser on :5173
npm run sandbox    # the same on the sandbox — a stub model and demo data, never your real data or keys
npm run build      # the UI bundle, every Rust crate and the afliz CLI
npm test           # unit tests, then the API tests against target/debug/koy-gateway
```

A release build of the desktop app: `npx tauri build -- --no-default-features` in `apps/desktop` (no sandbox in it).
Community builds don't update themselves.

## Contributing

Issues and pull requests are welcome here. The code is developed in Afliz's own repository and published with each
release, so an accepted change is brought into KOY IDE there and shows up here with the next release.

## License

The [Business Source License 1.1](LICENSE): you may use KOY IDE for any purpose, including your own commercial work,
except to offer a competing service (see the Additional Use Grant). Each version becomes GPL-2.0-or-later on its
Change Date. "KOY", "KOY IDE" and "Afliz" are trademarks of Anh Luu Services Co. Ltd. and aren't licensed with the code.
Third-party notices: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
