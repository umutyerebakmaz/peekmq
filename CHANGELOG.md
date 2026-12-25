# Changelog

All notable changes to PeekMQ are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.3.0] - 2026-12-26

### Added

- **Switch servers:** the address in the title bar is now a menu with every
  saved connection and every server used since PeekMQ started. One click
  closes the current connection, giving held messages back, and opens the
  other one on the same page. A password entered once is not asked for again
  until PeekMQ closes.
- **Routing map:** a new page draws how messages travel in a virtual host:
  exchanges, bindings with their routing keys, queues, dead letter exchanges
  and alternate exchanges. Select one to light up everything on its way, or
  show only that path. A dead letter exchange that does not exist is marked,
  and queues and exchanges nothing leads to are listed below the map. Drag to
  move around, zoom to fit, double click to open.
- **Delayed messages:** quorum queues on RabbitMQ 4.3 and later can hold back
  messages until their time comes, neither ready nor unacknowledged. The queue
  table gets a Delayed column as soon as a queue has some, the detail panel
  shows how many there are and when the next one is due, and the purge
  confirmation says that they are removed too.
- **AMQP address:** when AMQP is not on port 5672 (5671 with https) of the
  Management host, as behind a tunnel or a proxy, the connect form takes its
  port, `host:port` or `amqps://host:port`. Streams, Watch live and dead
  letters use it, saved connections remember it, and a failed AMQP connection
  now says which address was tried.
- **Search in messages:** the messages a queue, a stream, Watch live or Dead
  letters shows can be searched: everywhere, or only in the body, headers or
  routing key. Each match is shown with the text around it, and what was found
  can be saved on its own. Nothing is read from the broker for it.
- **Queue table:** choose which columns to show. Beside an open detail panel
  the table makes room by itself, so the counts and rates stay on screen, and
  the name column takes the space that is left. Hover a name that is cut off
  to read it whole.
- **Detail panel:** drag its left edge to change its width on the Queues,
  Exchanges, Connections and Channels pages. Width and columns are
  remembered.

### Fixed

- Column widths and the sort arrow in the queue table no longer reset at
  every refresh.

## [0.2.0] - 2026-12-24

### Added

- **Saved connections:** keep a connection once it has worked and open it
  again with one click. Enter connects from any field. Passwords go to the
  system keychain (Windows Credential Manager, macOS Keychain, Secret Service
  on Linux), never to a file.
- **Copy and save messages:** select text in a body, copy the body or the
  whole message as JSON, save a body to a file, or save every message shown
  as one JSON file.
- **Dead letters:** a page that lists the queues collecting dead letters and
  shows why each message is there, which queue it came from, when and how
  often. Send selected messages back, or edit one and send it anywhere. The
  messages are held while you look at them (PeekMQ asks first), and one only
  leaves the queue after the broker has confirmed its copy.
- **Queue charts:** the detail panel of a queue draws ready and unacked
  messages, and publish, deliver and ack rates. Live (the default) shows the
  last minute and moves in real time; 5 and 10 minutes look further back. The
  history comes from the broker, so the charts are full as soon as a queue is
  selected. Hover to read the values at a moment. While live, the message
  counts of a classic queue are read every second.
- **Metric cards:** the charts on the Queues and Overview pages move in real
  time, are full right after connecting, use the whole width of the card and
  zoom in on what changes.
- **Settings are remembered:** language, theme and refresh interval survive a
  restart.

### Fixed

- **Frozen broker:** a broker that stops answering no longer looks healthy.
  The status bar says that there is no answer and how old the data on screen
  is, and requests and AMQP connections give up instead of waiting forever.

### Changed

- Dependency updates: embed-resource, image, sys-locale and thiserror.

## [0.1.1] - 2026-12-21

### Fixed

- **Watch live:** the newest message is seen at the top without scrolling.
  Once messages arrive the note shrinks to one line, and a new message
  scrolls the panel back to the top unless you have scrolled well down to
  read older ones.

## [0.1.0] - 2026-12-21

The first release: a native desktop client for RabbitMQ on Windows, macOS
and Linux, talking to a node through the Management HTTP API (and AMQP where
a feature needs it).

### Added

- **Overview:** a centred page with the cluster name and versions, live
  metric charts, global counts (connections, channels, exchanges, queues,
  consumers, queued messages) and every cluster-wide message rate the broker
  counts (publish, confirm, deliver, ack, redelivered, get, unroutable, disk
  reads and writes); node cards with memory, disk, file descriptor and Erlang
  process use; connection, channel and queue churn; listeners and ports;
  export and import of definitions (an import shows its plan and asks first).
- **Queues:** a live dashboard with publish and deliver rates per queue and
  cluster-wide, metric cards with a one-minute history, grouping by virtual
  host, search (Ctrl+F), sortable columns, green-tinted backlog columns and
  feature badges (durable, exclusive, auto-delete, arguments).
- **Queue detail:** overview, consumers, bindings and replicas tabs; create,
  purge and delete with a confirmation that says what will happen.
- **Messages without side effects:** peek at stream queues from the first
  message, the latest one or an offset; watch classic and quorum queues live
  through a temporary queue that copies their bindings. New messages open
  into the list and flash green. "Include direct messages" also shows
  messages sent straight to the queue through the default exchange: it asks
  first, turns on the virtual host's firehose tracer while watching and turns
  it off again afterwards, unless it was already on. "Get messages" is still
  there for classic and quorum queues, with a clear warning that it consumes
  and requeues. One message viewer with JSON, text and hex views.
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
  Settings and About sit in a card anchored at the top of the page.
- **Four interface languages:** English, German, Russian and Simplified
  Chinese, picked from the system locale and switchable in Settings.
- **App icon:** grey rows of messages with a black P on white, shown in the
  title bar and on the About page. Windows embeds it in `peekmq.exe`, macOS
  releases ship a `PeekMQ.app` bundle, and Linux releases include
  `peekmq.desktop` and `peekmq.png`; the window shows it on X11.
- Release archives for Windows (x86_64), macOS (Apple silicon and Intel) and
  Linux (x86_64), built by CI.

[Unreleased]: https://github.com/umutyerebakmaz/peekmq/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/umutyerebakmaz/peekmq/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/umutyerebakmaz/peekmq/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/umutyerebakmaz/peekmq/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/umutyerebakmaz/peekmq/releases/tag/v0.1.0
