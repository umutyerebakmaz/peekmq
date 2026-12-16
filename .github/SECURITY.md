# Security Policy

## Supported versions

PeekMQ is in early development. Security fixes land on `main` and in the next
release; older releases are not patched.

| Version         | Supported          |
| --------------- | ------------------ |
| latest release  | :white_check_mark: |
| older releases  | :x:                |

## Reporting a vulnerability

Please report security issues privately through GitHub's
[private vulnerability reporting](https://github.com/umutyerebakmaz/peekmq/security/advisories/new).

Please do not:

- open a public issue for a vulnerability
- disclose it publicly before a fix is available
- test it against brokers or data you do not own

A useful report includes:

- what kind of issue it is (for example credentials leaking into logs, TLS
  verification being skipped, a crafted broker response crashing the app)
- the PeekMQ version or commit, and your operating system
- the RabbitMQ version, if a broker is involved
- steps to reproduce, and a proof of concept if you have one
- the impact you expect

## What to expect

- An acknowledgement within 72 hours.
- An assessment and a plan within 7 days.
- Credit in the release notes, unless you prefer otherwise.

## Scope

PeekMQ stores and sends broker credentials, so these matter most:

- credentials appearing in logs, error messages or crash reports
- credentials sent to any host other than the broker the user configured
- TLS certificate checks being skipped or weakened
- a malicious broker response causing code execution or a crash

RabbitMQ itself is out of scope; report broker issues to the
[RabbitMQ project](https://github.com/rabbitmq/rabbitmq-server/security).
