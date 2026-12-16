## Description

<!-- What does this change and why? -->

## Related issue

<!-- e.g. Fixes #123, Part of #10 -->

## Type of change

- [ ] Bug fix
- [ ] New feature
- [ ] Breaking change
- [ ] Documentation
- [ ] Refactoring (no behaviour change)
- [ ] Performance
- [ ] Tests
- [ ] Build, CI or tooling

## Testing

<!-- How did you test it? Which OS and RabbitMQ version? -->

- OS:
- RabbitMQ:

## Screenshots

<!-- For UI changes: before and after -->

## Checklist

- [ ] `cargo fmt --all` and `cargo clippy --workspace --all-targets -- --deny warnings` are clean
- [ ] `cargo test --workspace` passes
- [ ] New logic in `peekmq-core` has tests
- [ ] No message is consumed to display it, and destructive actions ask first
- [ ] No credentials in logs or error messages
- [ ] README or docs updated if behaviour changed
