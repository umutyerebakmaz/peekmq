# Contributing to PeekMQ

Thank you for considering a contribution. PeekMQ aims to be a fast, native and
open alternative for everyone who works with RabbitMQ, and every bug report,
idea and pull request helps.

## Code of Conduct

This project follows its [Code of Conduct](CODE_OF_CONDUCT.md). By taking part
you agree to uphold it.

## Ways to contribute

- **Report a bug**: open an issue with the bug report template. Include the
  PeekMQ version or commit, your OS and the RabbitMQ version.
- **Suggest a feature**: open an issue with the feature request template. The
  roadmap lives in [#10](https://github.com/umutyerebakmaz/peekmq/issues/10).
- **Send a pull request**: for anything larger than a small fix, open an issue
  first so we can agree on the approach.

## Development setup

### Prerequisites

- Rust: the toolchain in `rust-toolchain.toml` installs itself through rustup.
- Linux only: the system libraries GPUI needs, see
  `.github/scripts/install-linux-deps.sh`.
- A RabbitMQ with the management plugin. The quickest way:

  ```sh
  docker compose up -d   # http://localhost:15672, guest / guest
  ```

### Build, run and test

```sh
cargo run -p peekmq                         # the desktop app
cargo test --workspace                      # unit tests
cargo test -p peekmq-core -- --ignored      # tests against a local broker
cargo fmt --all
cargo clippy --workspace --all-targets -- --deny warnings
```

CI runs fmt, clippy with warnings denied, and the tests on Windows, macOS and
Linux. Run the same locally before opening a pull request.

## Project layout

| Crate | Role |
| --- | --- |
| `crates/peekmq-core` | Broker access and plain data types. No UI dependencies; most logic and tests live here. |
| `crates/peekmq-app` | The GPUI Kit desktop app. Renders what core returns. |

## Guidelines

- **Never consume a message to show it.** Reading messages must not reorder
  them or change redelivery counts without a clear warning.
- **Destructive actions** (purge, delete, move, close) show what will happen
  and ask for confirmation.
- **Credentials** never go into logs or error messages.
- Keep business logic in `peekmq-core` with tests; keep the app thin.
- Code, comments and documentation are in English.

## Commit messages

[Conventional Commits](https://www.conventionalcommits.org/), lowercase, ASCII
only:

```
feat(app): add a consumers tab to the queue panel
fix(core): encode the default vhost in queue urls
docs: describe the local broker setup
```

Types: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`,
`ci`, `chore`, `revert`.

## Pull request process

1. Branch from `main` (`feat/…`, `fix/…`, `docs/…`).
2. Keep the change focused; add or update tests.
3. Make sure fmt, clippy and tests pass.
4. Open the pull request with the template filled in.
5. Pull requests are squash-merged once CI is green and the change is reviewed.

## License

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](../LICENSE).
