# Changelog

All notable changes to PeekMQ are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- **App icon:** grey rows of messages with a black P on white. Windows embeds it in
  `peekmq.exe`, macOS releases ship a `PeekMQ.app` bundle, and Linux releases
  include `peekmq.desktop` and `peekmq.png`; the window shows it on X11.
- **Title bar and About** show the app icon: next to the PeekMQ name, and in
  place of the letter logo on the About page.

- **Watch live: direct messages.** "Include direct messages" also shows
  messages sent straight to a queue through the default exchange (as the
  queue's Publish button and most clients' `sendToQueue` do). It asks first,
  turns on the firehose tracer for the virtual host while watching and turns
  it off again afterwards, unless it was already on.
- **Overview: totals and message rates.** The Overview page now shows the
  cluster name and versions, the live metric charts, global counts
  (connections, channels, exchanges, queues, consumers, queued messages) and
  every cluster-wide message rate the broker counts (publish, confirm,
  deliver, ack, redelivered, get, unroutable, disk reads and writes), like
  the Management UI's Overview.

### Changed

- **Overview layout:** the page is a centred column; node cards span the
  width with their resource bars side by side, and the churn, ports and
  definitions cards share a row at equal height.

- **Watch live:** a new message opens downwards into the list (ease in and
  out) and is tinted for a moment, instead of appearing all at once.
- **Settings and About** sit in a bordered card with its own background,
  centred horizontally and anchored at the top of the page.
- **Queues table:** high Messages, Ready and Unacked values are tinted green
  instead of yellow.
- **Watch live:** a newly arrived message flashes green instead of cyan.

## [0.1.0] - 2026-12-18

The first release: a native desktop client for RabbitMQ on Windows, macOS
and Linux, talking to a node through the Management HTTP API (and AMQP where
a feature needs it).

### Added

- **Overview:** nodes with memory, disk and file descriptor use; connection,
  channel and queue churn; listeners and ports; export and import of
  definitions (an import shows its plan and asks first).
- **Queues:** a live dashboard with publish and deliver rates per queue and
  cluster-wide, metric cards with a one-minute history, grouping by virtual
  host, search (Ctrl+F), sortable columns, heat-tinted backlog columns and
  feature badges (durable, exclusive, auto-delete, arguments).
- **Queue detail:** overview, consumers, bindings and replicas tabs; create,
  purge and delete with a confirmation that says what will happen.
- **Messages without side effects:** peek at stream queues from the first
  message, the latest one or an offset; watch classic and quorum queues live
  through a temporary queue that copies their bindings. "Get messages" is
  still there for classic and quorum queues, with a clear warning that it
  consumes and requeues. One message viewer with JSON, text and hex views.
- **Publish, bind and move:** publish to a queue or an exchange, add and
  remove bindings, move messages to another queue with the shovel plugin.
- **Exchanges:** list, detail with bindings in both directions, create,
  delete and publish.
- **Connections and channels:** lists with details, and closing a connection
  with a reason.
- **Admin:** users and tags, virtual hosts, permissions and topic
  permissions, user and virtual host limits, policies and operator policies,
  feature flags, deprecated features and the cluster name.
- **Status bar** with the cluster name and the RabbitMQ and Erlang versions.
- **Settings:** light and dark themes, refresh interval, interface language.
- **Four interface languages:** English, German, Russian and Simplified
  Chinese, picked from the system locale and switchable in Settings.
- Release archives for Windows (x86_64), macOS (Apple silicon and Intel) and
  Linux (x86_64), built by CI.

[0.1.0]: https://github.com/umutyerebakmaz/peekmq/releases/tag/v0.1.0
