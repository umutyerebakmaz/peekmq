# Manual test checklist

A step-by-step pass over every screen and action in PeekMQ, with the result
to expect. Automated tests cover `peekmq-core` (unit tests, plus live tests
against a real broker) and CI builds on Windows, macOS and Linux; this list
covers what only a person in front of the window can check: layout,
wording, confirmations and the four interface languages.

Tick each box as you go. When something differs from the expected result,
note the step number, the language and what you saw, and open an issue.

## 0. Preparation

### 0.1 A broker

Either the RabbitMQ Windows service, or Docker:

```sh
docker run -d --name peekmq-rabbit -p 5672:5672 -p 15672:15672 -p 5552:5552 rabbitmq:4-management
docker exec peekmq-rabbit rabbitmq-plugins enable rabbitmq_shovel rabbitmq_shovel_management rabbitmq_stream rabbitmq_stream_management
```

With the Windows service, run the same `rabbitmq-plugins enable …` line in
the "RabbitMQ Command Prompt (sbin dir)" as administrator.

- [ ] 0.1.1 <http://localhost:15672> opens the Management UI with `guest` / `guest`.

Leave the shovel plugins **disabled** at first if you want to test step 4.9.3
(move without shovel), then enable them.

### 0.2 Test data

Create these in the Management UI (or with `rabbitmqadmin`), vhost `/`
unless stated:

| What | Name | Notes |
| --- | --- | --- |
| Classic queue | `test.classic` | durable |
| Quorum queue | `test.quorum` | |
| Stream | `test.stream` | |
| Topic exchange | `test.topic` | bind `test.classic` with `order.*` |
| Fanout exchange | `test.fanout` | bind `test.quorum` |
| Second vhost | `staging` | with one queue `staging.q` |

Publish a few messages so the counters are not zero: about 10 to
`test.classic` (one of them JSON, one plain text, one binary such as a
few random bytes in Base64), and 20 to `test.stream`.

For live connections, channels, consumers and rates, run PerfTest in a
second terminal and leave it running:

```sh
docker run -it --rm pivotalrabbitmq/perf-test:latest \
  --uri amqp://guest:guest@host.docker.internal:5672 \
  -x 1 -y 2 -u perf.q -r 5 -qa x-queue-type=quorum
```

(On Linux add `--network host` and use `localhost` instead of
`host.docker.internal`.)

### 0.3 The app

```sh
cargo run -p peekmq
```

- [ ] 0.3.1 The window opens on the connect form, in the system language
      (English when the system language is none of the four).

## 1. Connect

- [ ] 1.1 The form shows the address `http://localhost:15672` and `guest` / `guest`.
- [ ] 1.2 Clear the address and press Connect: "The address is empty."
- [ ] 1.3 Enter `ftp://localhost`: "The address must start with http:// or https://."
- [ ] 1.4 Enter `localhost:15672` (no scheme) or `http://localhost:15672/api`: both connect.
- [ ] 1.5 Wrong password: "Connection failed: …" with the broker's reason; the password is **not** shown in the message.
- [ ] 1.6 Wrong port (e.g. 15999): a connection error, the window stays usable.
- [ ] 1.7 Correct values: the button shows "Connecting", then the app opens on Queues.
- [ ] 1.8 The status bar shows Connected, the cluster name, the RabbitMQ and Erlang versions, and the counts of queues, connections, channels and consumers.
- [ ] 1.9 AMQP address `http://x`: a message says what is allowed and nothing connects.
- [ ] 1.10 AMQP address `5999` (nothing listens there): the app connects; Peek on a stream says there is no AMQP connection to `amqp://localhost:5999`. Forward a port to 5672 (such as `socat TCP-LISTEN:5673,fork TCP:localhost:5672`) and set `5673`: Peek, Watch live and Dead letters work. A saved connection keeps the address.

### 1.11 Switch servers

Setup: a second broker (`docker run -d --name peekmq-rabbit-2 -p 15673:15672 -p 5673:5672 rabbitmq:4-management`), and one saved connection for each, with AMQP address `5673` for the second.

- [ ] 1.11.1 The menu at the right of the title bar lists both, named ones first, and ticks the connected one.
- [ ] 1.11.2 Choose the other one: it connects on the same page, and nothing of the first broker is left on screen. A password that is not in the keychain is asked for once, not again when switching back.
- [ ] 1.11.3 With messages held on Dead letters, switch: they are ready again on the first broker.
- [ ] 1.11.4 Stop the second broker and switch to it: the connect form shows the error; the menu leads back to the first.
- [ ] 1.11.5 New connection… shows an empty form; Disconnect leaves the filled one. On Settings both lead to the form.
- [ ] 1.11.6 A server connected without saving is in the menu until PeekMQ closes. Removing a saved connection takes it out.
- [ ] 1.11.7 On Windows and macOS: the menu opens with one click, and dragging the title bar beside it still moves the window.

## 2. Sidebar and status bar

- [ ] 2.1 The sidebar lists Overview, Queues, Exchanges, Connections, Channels, Admin, Settings, About, in that order; clicking each opens it.
- [ ] 2.2 The status bar shows "Refresh every 5 s" (or the chosen interval) and the counts change while PerfTest runs.
- [ ] 2.3 Stop the broker (`docker stop peekmq-rabbit` or stop the service): within one refresh the status bar shows "Connection problem: …"; the app does not freeze or crash. Start the broker again: the error goes away on its own.

## 3. Overview

- [ ] 3.1 Nodes: one card per node with memory (used / limit), disk (free, limit), file descriptors, sockets, Erlang processes, uptime, cores and run queue. No alarm badge on a healthy node.
- [ ] 3.2 (Optional) Set a tiny memory watermark (`rabbitmqctl set_vm_memory_high_watermark 0.0001`): the node shows "Memory alarm". Set it back to `0.6`.
- [ ] 3.3 Churn: opened/closed connections and channels, declared/created/deleted queues, as per-second rates and totals. Restart PerfTest: the connection numbers move.
- [ ] 3.4 Listening ports (5672, 15672, 25672, 5552 …) and web contexts are listed; IPv6 addresses appear in brackets (`[::]:5672`).
- [ ] 3.5 Definitions: the hint and the warning that the export holds password hashes are shown.
- [ ] 3.6 Export…: a save dialog opens; after saving, "Definitions saved to <path>". The file is JSON with users, vhosts, queues, exchanges, bindings.
- [ ] 3.7 Import… with a text file that is not JSON: "The file is not valid JSON."
- [ ] 3.8 Import… with a JSON file that is not a definitions export (e.g. `{"a": 1}`): "The file is not a RabbitMQ definitions export."
- [ ] 3.9 Edit the exported file: add a queue `imported.q`, then Import…: a confirmation shows each kind as "new N, overwritten M" and says nothing is deleted. Cancel: nothing changes. Import again and confirm: "Definitions imported", `imported.q` appears under Queues.
- [ ] 3.10 Import a file that contains users or permissions: the confirmation also warns that you may lock yourself out.

## 4. Queues

### 4.1 List

- [ ] 4.1.1 Queues are grouped by vhost (`/` and `staging`), each group header shows "vhost, queues: N"; a group collapses and expands.
- [ ] 4.1.2 Columns: Queue, Type, Features, State, Messages, Ready, Unacked, In/s, Out/s, Consumers. Every column sorts ascending/descending.
- [ ] 4.1.3 Backlog columns are heat-tinted: a queue with many messages is more strongly coloured.
- [ ] 4.1.4 Feature badges: Durable, Auto-delete, Exclusive, Policy: name (after step 9.3).
- [ ] 4.1.5 Metric cards (Publish, Deliver, Ready, Unacked, Consumers) show values, a peak and the last minute as a chart that slides without stopping, here and on the Overview page. All but Consumers are full right after connecting. With refresh Paused they stand still.
- [ ] 4.1.6 Ctrl+F (Cmd+F on macOS) focuses the search. `test` filters to the test queues; `staging` matches by vhost; the status bar shows "Queues N of M". A search with no match shows "No queue matches the search."
- [ ] 4.1.7 A broker with no queues (fresh container) shows "This broker has no queues."
- [ ] 4.1.8 Columns: turning one off removes it at once and Show all brings every column back. The choice survives a restart. The queue name cannot be turned off.
- [ ] 4.1.9 With a queue selected, Messages, Ready, Unacked, In/s and Out/s stay visible in a 1240 px wide window; the Columns menu marks what has no room. Dragging the panel's left edge changes its width, also after a restart.
- [ ] 4.1.10 Drag a column's edge and wait for two refreshes: the width stays. A name that is cut off shows whole on hover.
- [ ] 4.1.11 (RabbitMQ 4.3 or later) Create a quorum queue with `x-delayed-retry-type` = `all` and `x-delayed-retry-min` = 600000, publish 12 messages and Get 7: within a few seconds a Delayed column appears with 7 and Ready says 5. The detail panel shows Delayed 7, Messages 12 and when the next one is due. Purge says that the delayed messages are removed too.

### 4.2 New queue

- [ ] 4.2.1 New queue opens a form with vhost, name, type (classic/quorum/stream with hints), durable, auto-delete, message TTL, max length, dead letter exchange and key.
- [ ] 4.2.2 Empty name: "Enter a queue name." A name starting with `amq.`: reserved error. A name over 255 bytes: length error.
- [ ] 4.2.3 Quorum + not durable: "quorum queues are always durable." Quorum + auto-delete: cannot be auto-delete.
- [ ] 4.2.4 Stream + TTL or max length: the retention error. Stream + dead letter exchange: "Streams do not support dead lettering."
- [ ] 4.2.5 Dead letter key without exchange: the matching error.
- [ ] 4.2.6 A name that already exists: "A queue named … already exists in /."
- [ ] 4.2.7 Valid input (`test.new`, classic, TTL 60000): "Queue "test.new" created." and it shows up in the list; its detail lists Message TTL under Arguments.

### 4.3 Queue detail: Overview tab

- [ ] 4.3.1 Clicking a row opens the detail panel; Esc or the close button closes it.
- [ ] 4.3.2 Overview shows state, type, node (classic) or leader and members (quorum/stream), message bytes, memory, idle since, policy, features, ready/unacked and the rates.
- [ ] 4.3.3 Arguments are listed with readable titles and units (e.g. "Message TTL 60000 ms"); with a policy applied, "Effective policy" lists its options.
- [ ] 4.3.4 Delete the selected queue from the Management UI: the panel says "This queue no longer exists."
- [ ] 4.3.5 Overview draws two charts (ready / unacked, publish / deliver / ack), full right after selecting a queue. Live slides without stopping; 5 min and 10 min move on with every refresh. Hovering shows the values and how long ago they were. The chosen range survives a restart; with refresh Paused, Live stands still.

### 4.4 Consumers tab

- [ ] 4.4.1 For `perf.q` the tab title shows the count; each consumer shows its tag, channel, manual/auto ack, prefetch, and exclusive/waiting where they apply.
- [ ] 4.4.2 For a queue with no consumers: "No consumers. Messages wait in the queue until one subscribes."

### 4.5 Bindings tab

- [ ] 4.5.1 `test.classic` shows the default exchange binding and `test.topic` with key `order.*`; an empty key shows "(empty)".
- [ ] 4.5.2 Add binding: choose `test.topic`, key `invoice.#`: "Bound to "test.topic"." and the binding appears.
- [ ] 4.5.3 Add binding with no exchange chosen: "Choose an exchange." With the default exchange: the error that it takes no other bindings. Arguments `[1]`: "Arguments must be a JSON object."
- [ ] 4.5.4 Remove the `invoice.#` binding: a confirmation names the exchange, the key and the queue; Cancel keeps it, Remove binding removes it.

### 4.6 Messages tab: publish

- [ ] 4.6.1 Publish message opens a form with exchange (empty = default), routing key, payload (Text/Base64), content type, persistent, headers.
- [ ] 4.6.2 Publish `{"id": 1}` to the default exchange with routing key `test.classic`, content type `application/json`, header `trace: abc`: "Message published." and Ready goes up by one at the next refresh.
- [ ] 4.6.3 Base64 payload `not base64!`: "The payload is not valid Base64."
- [ ] 4.6.4 Headers line without a colon: "Header line 1 is not in the form name: value."
- [ ] 4.6.5 Publish to `test.topic` with a key no binding matches (`nothing.here`): the unrouted warning ("… no queue matched it, so it was dropped.").

### 4.7 Messages tab: get (classic and quorum)

- [ ] 4.7.1 The tab shows the warning "Getting messages changes the queue" before anything is read, and "Nothing read yet."
- [ ] 4.7.2 Count 0 or 101: "Choose between 1 and 100 messages."
- [ ] 4.7.3 Count 5, Get messages: a confirmation says up to 5 messages are taken off and requeued and marked redelivered. Cancel reads nothing.
- [ ] 4.7.4 Confirm: up to 5 messages are shown. Each shows exchange, routing key, properties, headers; redelivered messages carry the "redelivered" badge.
- [ ] 4.7.5 The viewer labels each body JSON, text, binary or empty; JSON is pretty-printed, binary is shown as hex, an empty body shows "(empty body)".
- [ ] 4.7.6 A large message (over 256 KiB) shows only its beginning with the "message is large" note.
- [ ] 4.7.7 Get on an empty queue: "The queue has no ready messages."
- [ ] 4.7.8 The queue's message count is unchanged after the get.
- [ ] 4.7.9 Select part of a JSON body with the mouse and press Ctrl+C (Cmd+C): the selection is on the clipboard. Copy body gives the body as received, Copy all gives the message as JSON.
- [ ] 4.7.10 Save body… and Save all as JSON… open the system's save dialog, write the file and say where it went; cancelling does nothing.
- [ ] 4.7.11 With messages on screen, type part of a body, a header value and a routing key in "Search these messages": only matching messages stay, each with a "Found in" line that marks the match. Body, Headers and Routing key limit the search. Capitals do not matter.
- [ ] 4.7.12 A text that is nowhere says so; clearing the field brings every message back. While Watch live runs, new messages that do not match stay hidden and the "of" count grows.
- [ ] 4.7.13 With a search active, "Save found as JSON…" writes only the messages found. On Dead letters, Select all picks only those, and a picked message that the search hides is no longer picked.

### 4.7a Dead letters page

Setup: `test.dlq` (quorum) and `test.src` (quorum, dead letter exchange empty, dead letter routing key `test.dlq`, message TTL 1000). Publish three messages to `test.src` and wait a second.

- [ ] 4.7a.1 The page lists `test.dlq` with 3 messages and "Collects from: test.src". Queues that collect nothing are not listed.
- [ ] 4.7a.2 Open messages asks first and says the messages are held. Cancel takes nothing.
- [ ] 4.7a.3 Open: each message shows "expired", "from test.src", how often, how long ago, exchange and routing key. The status bar shows "Held messages: 3", and the queue shows 3 unacked.
- [ ] 4.7a.4 Release messages: the queue shows 3 ready again. The same happens after choosing another queue, disconnecting, or closing PeekMQ while messages are held.
- [ ] 4.7a.5 Edit and send with routing key `nowhere`: "No queue matches …", and the message stays.
- [ ] 4.7a.6 Edit and send to `test.classic` with a changed body: it arrives there with its own headers and without `x-death`, and `test.dlq` has one message fewer.
- [ ] 4.7a.7 Select one, Send back: a confirmation lists the target queue and the count. The message goes to `test.src` (and, because of the TTL, is back in `test.dlq` a second later).
- [ ] 4.7a.8 A dead letter queue that is a stream only shows a note pointing to the Queues page.

### 4.7b Routing page

Setup as in 4.7a, and `test.topic` bound to `test.classic` with key `order.*`.

- [ ] 4.7b.1 The page draws `test.topic` to `test.classic` with the key `order.*`, and `test.src` to `test.dlq` with a dashed line. The whole width fits the window if it can still be read.
- [ ] 4.7b.2 Click a queue: what leads to it and what it leads to stays bright, the rest is dimmed; the panel lists both directions with keys. A click on empty space, or the cross, ends it.
- [ ] 4.7b.3 Only this path leaves only those nodes; pressing it again brings the map back.
- [ ] 4.7b.4 Drag the map, scroll, and zoom with - and +. Dragging does not select anything.
- [ ] 4.7b.5 Double click, or Open queue / Open exchange, opens it on its own page. Show on map in a Bindings tab leads back.
- [ ] 4.7b.6 A queue whose dead letter exchange does not exist leads to a red node "does not exist". Queues without bindings are under "Without bindings".
- [ ] 4.7b.7 Another virtual host shows its own map. Search leaves the matches and what is on their way.

### 4.8 Messages tab: stream peek and live watch

- [ ] 4.8.1 On `test.stream` the tab shows the "Reading a stream changes nothing" note and the choices From first, Latest, From offset; there is no get warning.
- [ ] 4.8.2 From first + Peek: messages from offset 0, each labelled "Offset N".
- [ ] 4.8.3 Latest: the newest messages. From offset `5`: starts at offset 5. Offset `-1` or `abc`: "The offset must be a whole number, 0 or greater."
- [ ] 4.8.4 Offset beyond the end: "No messages at this position."
- [ ] 4.8.5 Peek several times: the stream's message count and consumers do not change.
- [ ] 4.8.6 On `test.classic` (bound to `test.topic`), Watch live: the note "Watching live; bindings copied: 1" and "Waiting for new messages…". Publish to `test.topic` with key `order.new` (from the Management UI or the Exchanges page): the message appears within a second. The queue's own count also goes up and nothing is taken from it.
- [ ] 4.8.7 While watching without "Include direct messages", publish straight to `test.classic` via the default exchange (Publish message on the queue): it does **not** appear (expected, the note explains it).
- [ ] 4.8.8 Stop watching: the messages seen stay on screen; the temporary `amq.gen-…` queue disappears from the Management UI.
- [ ] 4.8.9 Watch live on a queue bound only to the default exchange (`test.new`): the error that there is nothing to copy, which mentions "Include direct messages".
- [ ] 4.8.10 Tick "Include direct messages" and Watch live on `test.new`: a dialog asks to turn on tracing for virtual host "/" and says what that costs. Cancel: nothing starts and tracing stays off (Admin > virtual host).
- [ ] 4.8.11 Confirm: the note says direct messages are included; Admin shows tracing on for "/". Publish message on `test.new` (default exchange): it appears within a second, and the queue's count goes up.
- [ ] 4.8.12 Stop watching: tracing is off again, and the virtual host keeps its description, tags and default queue type. If tracing was already on before watching, it stays on.

### 4.9 Move

- [ ] 4.9.1 Move opens a form with destination queue (in the same vhost) and a "What happens" explanation that names source, destination and the current message count.
- [ ] 4.9.2 Empty destination: "Enter a destination queue." Same queue: "The destination is the same queue." A missing queue: "There is no queue named …".
- [ ] 4.9.3 With the shovel plugins disabled: "Shovel plugins are not enabled" with the plugin names.
- [ ] 4.9.4 With the plugins enabled, move `test.classic` to `test.new`: "Moving messages to "test.new"."; after a refresh the source is empty and the destination holds the messages. The shovel is gone from the Management UI (Admin, Shovel Status).
- [ ] 4.9.5 Start a second move from the same queue while one runs (needs many messages, e.g. 100 000 from PerfTest): "Messages are already being moved out of …".

### 4.10 Purge and delete

- [ ] 4.10.1 Purge on a queue with messages: the confirmation shows the number of ready messages and that unacked ones stay with their consumers. Cancel: nothing changes. Purge messages: "Purged …", Ready drops to 0.
- [ ] 4.10.2 Delete: the confirmation shows the message count and, if any, the consumers that will be cancelled. Delete queue: "Deleted …", the row and the panel go away.

### 4.11 Replicas tab

- [ ] 4.11.1 Classic queues have no Replicas tab; quorum queues and streams have "Replicas N".
- [ ] 4.11.2 Quorum (`test.quorum`): members with leader, Online/Offline, Raft state, membership, term, commit index, last applied and lag behind the leader.
- [ ] 4.11.3 Stream (`test.stream`): members, segments, readers, oldest message (or "Empty").
- [ ] 4.11.4 With `rabbitmq_stream_management` enabled and no stream-protocol client: "No consumer reads this stream over the stream protocol." With the plugin disabled: the hint to enable it.
- [ ] 4.11.5 (Cluster only) Stop one of three nodes: the degraded warning; stop two: the no-quorum warning.

## 5. Exchanges

- [ ] 5.1 The list shows name, type, vhost, features (Durable, Auto-delete, Internal with its explanation), rates; search and sorting work as on Queues.
- [ ] 5.2 The detail of `test.topic` shows Published in / Routed out, "Bindings out N" (to queues and to exchanges) and "Bindings in N".
- [ ] 5.3 The default exchange's detail explains that every queue is bound to it by name and that these bindings cannot be changed.
- [ ] 5.4 Publish from an exchange: the same form as 4.6, titled "Publish to test.topic"; key `order.x` reaches `test.classic`.
- [ ] 5.5 New exchange: empty name and `amq.` names give errors; each type shows its hint; with Internal and an alternate exchange set, create `test.ae`: "Exchange "test.ae" created". A duplicate name: "An exchange named … already exists".
- [ ] 5.6 Delete `test.ae`: the confirmation shows the number of bindings; confirm: "Exchange "test.ae" deleted".
- [ ] 5.7 The default exchange and `amq.*` exchanges have no Delete button.

## 6. Connections

- [ ] 6.1 With PerfTest running, the list shows its connection with user, client, protocol, channels, from/to client rates. With no clients: "No client connections".
- [ ] 6.2 The detail shows client address, authentication, heartbeat (seconds or Off), max frame size, max channels, TLS (no for local), client capabilities and client properties, and its channels as "Channel N" with a summary line.
- [ ] 6.3 Close: the confirmation explains that the client is disconnected, unacked messages return to their queues and many clients reconnect.
- [ ] 6.4 Reason with a non-ASCII character (`bakım`): the ASCII error. A reason over 200 characters: the "too long" error.
- [ ] 6.5 Reason `maintenance`, Close connection: "Connection … closed". PerfTest prints the close reason and reconnects or exits. An open detail panel then shows "This connection is closed."

## 7. Channels

- [ ] 7.1 The list shows channel, connection, user, mode (confirm/transactional), prefetch, unacked, unconfirmed, rates. With no clients: "No channels".
- [ ] 7.2 The detail shows the consumers with their queues, prefetch ("Unlimited" when 0), publisher confirms and transactional flags. A closed channel shows "This channel is closed."

## 8. Admin: users and virtual hosts

- [ ] 8.1 Admin shows Users, Virtual hosts, Policies, Cluster; Reload re-reads them.
- [ ] 8.2 `guest` is marked "PeekMQ is signed in as this user".
- [ ] 8.3 New user: empty name or password gives an error; a tag with a comma: "Tags cannot contain commas." Create `test-user` with tag `monitoring`: "User test-user created."
- [ ] 8.4 Edit `test-user`: change only the tags and leave the password empty; save. Log in to the Management UI as `test-user` with the old password: it still works.
- [ ] 8.5 Permissions: give `test-user` access to `/` with `.*` for configure/write/read; the regex help and the per-field hints are shown. Edit, then remove: the remove confirmation says open connections are not closed.
- [ ] 8.6 Topic permissions: add one on `amq.topic` with write `^order\.`; remove it.
- [ ] 8.7 Limits: max connections `abc`: "Limits are whole numbers."; `2`: "Limits saved."; empty: no limit again.
- [ ] 8.8 Open `guest`: the warning that changing your own password or admin tag needs a new connect.
- [ ] 8.9 Delete `test-user`: the confirmation says connections are closed and it cannot be undone; confirm: "User test-user deleted."
- [ ] 8.10 New virtual host `test-vhost` with description, tags `test, eu`, default queue type quorum, tracing on: "Virtual host test-vhost created." Edit and save.
- [ ] 8.11 The vhost shows its nodes; vhost limits (max connections, queues) save like 8.7. "Give access to test-vhost" works from the vhost side.
- [ ] 8.12 Delete `test-vhost`: the confirmation lists the message count and that everything inside is deleted; confirm: "Virtual host test-vhost deleted."
- [ ] 8.13 A vhost with deletion protection (`rabbitmqctl enable_vhost_deletion_protection staging`, RabbitMQ 4.1+): marked "Protected from deletion", no delete.

## 9. Admin: policies and cluster

- [ ] 9.1 Policies empty state: "No policies. Policies set queue and exchange options by name pattern."
- [ ] 9.2 New policy: empty pattern, a definition that is not a JSON object or `{}`, and priority `x` each give their error.
- [ ] 9.3 Policy `test-ttl`, pattern `^test\.`, applies to queues, priority 1, definition `{"message-ttl": 60000}`: "Policy test-ttl saved." The queues show "Policy: test-ttl" and Effective policy lists it.
- [ ] 9.4 Operator policy that applies to exchanges: "Operator policies apply to queues only."
- [ ] 9.5 Delete the policy: confirmation, then "Policy test-ttl deleted."; the badge disappears from the queues.
- [ ] 9.6 Cluster name: rename to `peekmq-test`: "Cluster renamed to peekmq-test." and the status bar shows it.
- [ ] 9.7 Feature flags: each flag shows Enabled/Disabled. Enable on a disabled one asks first and warns that it cannot be undone (and, for experimental flags, that they are not for production). Do this only on a throwaway broker.
- [ ] 9.8 Deprecated features: each shows Permitted/Denied and "In use" where something relies on it (e.g. a transient non-exclusive queue).

## 10. Settings

- [ ] 10.1 The page is centred, like About.
- [ ] 10.2 Language: English, Deutsch, Русский, 中文. Switching changes the whole window at once, including the open page, the status bar and GPUI Kit's own controls.
- [ ] 10.3 Appearance: Light and Dark switch the whole window.
- [ ] 10.4 Refresh interval: 2 s, 5 s, 10 s, 30 s and Paused; the status bar follows ("Refresh paused" stops the counters).
- [ ] 10.5 Disconnect returns to the connect form.
- [ ] 10.6 Close and reopen the app: language, theme and refresh interval are as you left them.
- [ ] 10.7 Connect with "Save this connection" ticked, reopen the app: one click on the saved connection connects. The password is in the system keychain (Windows Credential Manager, macOS Keychain) and not in `peekmq/settings.json`.
- [ ] 10.8 Removing a saved connection asks first and also removes its keychain entry.

## 11. About

- [ ] 11.1 Version, license (shown in the app, not as an external link), copyright, "Built with Rust and GPUI Kit", the tagline and the RabbitMQ trademark note.
- [ ] 11.2 Source code and Report an issue open the GitHub repository and its new-issue page in the browser.

## 12. Languages

Repeat a short pass in **each** of English, German, Russian and Simplified
Chinese (Settings, Language). Suggested pass: 1.5, 2.1, 3.1, 4.1, 4.2.2,
4.3, 4.7.3, 4.8.1, 4.10.1, 5.5, 6.3, 8.3, 9.3, 10, 11.

- [ ] 12.1 English
- [ ] 12.2 Deutsch
- [ ] 12.3 Русский
- [ ] 12.4 中文 (Simplified Chinese)

In every language check:

- [ ] 12.5 No English left over (except broker names, RabbitMQ's own error text, and technical terms the translation keeps on purpose, such as "Queues" and "Exchanges" in German).
- [ ] 12.6 No text is cut off or overflows: buttons, tab titles, table headers, dialogs, the sidebar (German and Russian run longest).
- [ ] 12.7 Chinese characters render (no boxes), on Windows, macOS and Linux.
- [ ] 12.8 Numbers appear in placeholders (e.g. "Queues 4 of 7"), never a raw `%{count}`.
- [ ] 12.9 The language chosen at start follows the system language (start once with the system set to each language, or on Linux with `LANG=de_DE.UTF-8`, `ru_RU.UTF-8`, `zh_CN.UTF-8`).

## 13. Side-effect checks

These protect the product rule "never consume a message to show it".

- [ ] 13.1 After 4.8 (peek, watch live) the message counts of the queues and the stream are what they were before.
- [ ] 13.2 After 4.8.8 no `amq.gen-…` queue is left over.
- [ ] 13.3 Every destructive action (purge, delete queue/exchange/user/vhost/policy, remove binding or permission, move, close connection, import, enable feature flag, get messages) asked for confirmation first and said what would happen.
- [ ] 13.4 No password appears in any message or error on screen.

## Clean up

```sh
docker rm -f peekmq-rabbit peekmq-rabbit-2
```
