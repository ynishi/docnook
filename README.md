# docnook

A thin hosted store for source documents (PDFs, scans, captures) addressed by SHA-256, for coding agents over MCP

Notes get rewritten; the sources they are written from do not. docnook keeps
the sources: each document is stored unchanged under the hash of its bytes, a
write is proved by reading it back, and what is stored can be checked on
demand against what should be there. Notes live elsewhere and point at a
document as `doc:sha256:<hex>`.

**Status: design.** The model is written down in the crate documentation
(`cargo doc --open`, front page `docnook`); the implementation follows it.
Nothing is released.

## Crates

| crate | role |
|---|---|
| `docnook` | Umbrella: the name users depend on and the `docnook` command (`cargo install docnook`). Re-exports the core; the command and what only it needs are behind the default `cli` feature, so a library user writes `default-features = false`. |
| `docnook-core` | Core (SDK): `domain` (pure rules and types), `app` (use cases and their ports), `infra` (adapters with real I/O). |

The service that is hosted for others is a crate of its own, `docnook-server`,
with its own binary.

The layer rules are in `arch-lint.toml` and run with `cargo test`.

## Development

`just check` is the definition of green. [CONTRIBUTING.md](CONTRIBUTING.md)
has the conventions, [PUBLIC_DEVELOPMENT.md](PUBLIC_DEVELOPMENT.md) the
disclosure policy, and [AGENTS.md](AGENTS.md) the pointers for coding agents.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
