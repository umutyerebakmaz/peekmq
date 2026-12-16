# PeekMQ

An open-source, native desktop client for RabbitMQ — for Windows, macOS and Linux.

Built in Rust with [GPUI Kit](https://gpui-kit.com) (GPU-rendered UI, no Electron, no WebView).

> **Status:** early prototype. It connects to a RabbitMQ node through the
> Management HTTP API and lists its queues. Everything else is on the roadmap.

## Why

The Management UI that ships with RabbitMQ is a web page that cannot safely
browse messages (its "Get messages" consumes and requeues them), has no search
or selective replay, and shows one broker at a time. The good desktop clients
are closed source and paid. PeekMQ aims to be the free, open alternative.

## Roadmap

- [x] Connect to a node via the Management API, list queues (sortable)
- [x] Live refresh with publish / deliver rates, per queue and cluster-wide
- [x] Metric cards with a one-minute history
- [x] Queues grouped by vhost, search (Ctrl+F), heat-tinted backlog columns
- [x] Light and dark themes, adjustable refresh interval
- [ ] Saved connections, passwords in the OS keychain
- [ ] Exchanges, bindings and a routing graph
- [x] Peek at stream queues without consuming them (from the first message, the latest or an offset); JSON, text and hex views
- [x] Watch classic and quorum queues live without touching them (a temporary queue copies their bindings)
- [ ] Dead-letter queues: inspect, filter, republish with throttling
- [ ] Publish messages, move and replay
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
