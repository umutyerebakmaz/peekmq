<img src="crates/peekmq-app/resources/peekmq.svg" alt="" width="96" align="right">

# PeekMQ

An open-source, native desktop client for RabbitMQ — for Windows, macOS and Linux.

Built in Rust with [GPUI Kit](https://gpui-kit.com) (GPU-rendered UI, no Electron, no WebView).

> **Status:** latest release [v0.2.0](https://github.com/umutyerebakmaz/peekmq/releases/tag/v0.2.0).
> It covers what the Management UI does day to day (overview, queues,
> exchanges, connections, channels, admin) and shows messages without
> consuming them. See the [changelog](CHANGELOG.md).

![Queues page with the details panel of a classic queue](docs/screenshots/queues.png)

![Overview page with node health, churn, listening ports and definitions](docs/screenshots/overview.png)

## Download

Archives for Windows, macOS (Apple silicon and Intel) and Linux are attached
to each [release](https://github.com/umutyerebakmaz/peekmq/releases). The
binaries are not signed yet:

- **Windows:** SmartScreen may warn; choose "More info", then "Run anyway".
- **macOS:** move `PeekMQ.app` to Applications and remove the quarantine
  flag once: `xattr -dr com.apple.quarantine /Applications/PeekMQ.app`.
- **Linux:** needs Vulkan, `libxkbcommon` and a Wayland or X11 session. For
  a menu entry with the icon, put `peekmq` on your `PATH`, then copy
  `peekmq.desktop` to `~/.local/share/applications/` and `peekmq.png` to
  `~/.local/share/icons/hicolor/256x256/apps/`.

## Why

The Management UI that ships with RabbitMQ is a web page that cannot safely
browse messages (its "Get messages" consumes and requeues them), has no search
or selective replay, and shows one broker at a time. The good desktop clients
are closed source and paid. PeekMQ aims to be the free, open alternative.

## Roadmap

- [x] Connect to a node via the Management API, list queues (sortable)
- [x] Live refresh with publish / deliver rates, per queue and cluster-wide
- [x] Realtime charts of the selected queue (ready, unacked, rates), or its last 5 or 10 minutes
- [x] Metric cards with a one-minute history
- [x] Queues grouped by vhost, search (Ctrl+F), heat-tinted backlog columns
- [x] Light and dark themes, adjustable refresh interval
- [x] Interface in English, German, Russian and Simplified Chinese
- [x] Overview: nodes, churn, ports, definitions export and import
- [x] Peek at stream queues without consuming them (from the first message, the latest or an offset); JSON, text and hex views
- [x] Watch classic and quorum queues live without touching them (a temporary queue copies their bindings)
- [x] Publish messages, bindings, move between queues
- [x] Exchanges, connections and channels
- [x] Admin: users, virtual hosts, permissions, limits, policies, feature flags
- [x] Saved connections, passwords in the OS keychain
- [x] Dead-letter queues: why each message is there, send back, edit and send
- [x] Routing map: exchanges, bindings, queues and where dead letters go
- [x] Search in the messages on screen: body, headers, routing key
- [ ] Dead-letter queues: republish with throttling
- [x] Switch between servers from the title bar
- [ ] Multiple clusters side by side
- [ ] More brokers: Kafka, NATS, MQTT, Redis Streams

## Build and run

Requires a recent stable Rust toolchain.

```sh
cargo run -p peekmq
```

Run the tests:

```sh
cargo test --workspace
```

Before a release, walk through the [manual test checklist](docs/manual-test-checklist.md):
every screen and action, in all four interface languages.

### A local RabbitMQ to try it against

```sh
docker compose up -d
```

This starts RabbitMQ with the management plugin on
<http://localhost:15672> (user `guest`, password `guest`), the defaults PeekMQ
opens with.

## Layout

| Crate | Purpose |
| --- | --- |
| `crates/peekmq-core` | Broker access, no UI dependencies (testable on its own) |
| `crates/peekmq-app` | The GPUI Kit desktop app (`peekmq` binary) |

## License

Copyright 2026 Umut Yerebakmaz.

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE)
for attribution. Unless you explicitly state otherwise, any contribution you
submit for inclusion in PeekMQ is licensed under the same terms, without any
additional conditions.

RabbitMQ is a trademark of Broadcom Inc. PeekMQ is an independent project and
is not affiliated with or endorsed by Broadcom.
