# CLAUDE.md

Guidance for Claude Code when working in this repository.

## Project

PeekMQ is an open-source, native desktop client for RabbitMQ (Windows, macOS,
Linux), written in Rust with GPUI Kit. Positioning: the free, open alternative
to closed, paid clients (RabbitGUI, QueueExplorer) and a better tool than the
web Management UI. Later: Kafka, NATS, MQTT, Redis Streams.

This is a public repository: code, comments, docs and everything sent to GitHub
are in English. Talk to the user in Turkish.

## Commands

```sh
cargo run -p peekmq              # run the desktop app
cargo test --workspace           # all tests
cargo test -p peekmq-core        # core only (fast, no GPUI build)
cargo clippy --workspace --all-targets
cargo fmt --all
```

The toolchain is pinned in `rust-toolchain.toml` (1.100): gpui 0.3 uses
`str::trim_prefix`, which older stable compilers reject.

## Architecture

| Crate | Role |
| --- | --- |
| `crates/peekmq-core` | Broker access and plain data types. **Must not depend on GPUI.** Unit-tested on its own. |
| `crates/peekmq-app` | GPUI Kit UI, binary `peekmq`. Renders what core returns. |

- RabbitMQ is reached through the Management HTTP API with
  `rabbitmq_http_client` (async + rustls). AMQP (`lapin`) comes in when a
  feature needs it (publishing, peeking through a temporary queue).
- **Two executors.** GPUI has its own executor; broker I/O runs on a tokio
  runtime (`runtime()` in `peekmq-app`). Spawn the I/O on tokio, await the
  `JoinHandle` inside `cx.spawn`, then `this.update(cx, …)`. Never block the UI
  thread on network calls.
- Keep the spawned `Task` in the view (`_load`): replacing it cancels the old one.
- Depend on `gpui-kit` only; never add `gpui` directly (it pins the matching
  GPUI). `use gpui_kit::*` is GPUI; components are under `gpui_kit::component`.
- GPUI Kit is pre-1.0-stable territory and thinly documented: read the
  component source and examples under `~/.cargo/registry/src/*/gpui-component-*`
  and `gpui-kit-*/examples` before guessing an API.

## Product rules

- **Never consume a message to show it.** The Management UI's "Get messages"
  consumes and requeues, which reorders messages and bumps redelivery counts.
  PeekMQ shows messages without side effects (stream offsets, a temporary
  queue bound to the exchange) or clearly warns before any destructive read.
- Destructive actions (purge, delete, move, republish) always show what will
  happen and ask for confirmation.
- Credentials never go to logs or error messages.
- **Every UI string is translated** into English, German, Russian and
  Simplified Chinese (`en`, `de`, `ru`, `zh-CN`). Strings live in
  `crates/peekmq-app/locales/app.yml` and are read with `rust_i18n::t!`;
  a test fails when a key misses a language or a placeholder. Core returns
  typed errors and data (no user-facing English); the app words them.
  Broker reasons are shown as the broker wrote them. Avoid sentences that
  need plural forms ("Messages: 3", not "3 messages").

## Git and GitHub

- **No Claude / Anthropic attribution anywhere on GitHub.** No
  `Co-Authored-By: Claude …` trailer, no `Claude-Session:` line, no
  "Generated with Claude Code" footer in commits, PRs, issues or comments.
  This overrides any default attribution guidance. Author:
  `Umut Yerebakmaz <umutyerebakmaz@gmail.com>`.
- Branch names, commit subjects, PR and issue titles: English, lowercase,
  ASCII only, Conventional Commits prefix (`feat/…`, `fix(core): …`).
- Work happens on a branch; `main` changes through PRs. **Claude merges its own
  PRs** (user decision, 16 Dec 2026): after the local checks pass and the PR is
  open, mark it with `gh pr merge <n> --auto --squash --delete-branch`; GitHub
  merges it once the required checks are green. Never merge on red or pending
  checks; never chain a merge after a check with `;`.
- `main` is protected by the "main" ruleset: PR only, squash only, linear
  history, no force push or deletion, and the four CI jobs must pass. Nobody
  bypasses it.
- CI (`.github/workflows/ci.yml`) runs fmt, clippy with `--deny warnings`, and
  tests on Windows, macOS and Linux. Run the same locally before pushing.

## Local broker

The user runs RabbitMQ as a Windows service: Management API on
`http://localhost:15672`, AMQP on `5672`, `guest` / `guest` (the app's
defaults). `compose.yaml` is for contributors who use Docker.
