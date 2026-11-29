# docnook — pointers for coding agents

- What the project is and promises, and the crate layout: [README.md](README.md)
- Disclosure policy — read before anything ships:
  [PUBLIC_DEVELOPMENT.md](PUBLIC_DEVELOPMENT.md)
- Issue, branch, commit and PR conventions:
  [CONTRIBUTING.md](CONTRIBUTING.md)
- Security reports: [SECURITY.md](SECURITY.md)
- Documentation lives in RustDoc only (`cargo doc`), with no `docs/`
  directory: concepts, design, flow diagrams, configuration and file formats,
  command usage and known limits are in the crate and module docs, and the
  glossary and the rules of the model are in `docnook::model`. Code
  documentation outranks stale issue text.
  [CONTRIBUTING.md](CONTRIBUTING.md#documentation) says what goes where.
- `shelf/` holds requirements and the links between requirement, rule and
  test, declared in `.whyshelf/books.toml`. An agent does not write a
  judgement on its own; one is written by a person, through
  `just shelf-judge`. [CONTRIBUTING.md](CONTRIBUTING.md#judgements) says how.
- Never work on `main`; one branch per issue, cut from `origin/main` after a
  fetch. `just worktree-new <type> <slug>` from the main checkout does that and
  runs `just branch-check`.
- `just check` is green. [CONTRIBUTING.md](CONTRIBUTING.md#verification) says
  what it covers.
- Review a change locally before it goes up — by a person or an AI agent — and
  say in the PR body who or what reviewed it.
  [CONTRIBUTING.md](CONTRIBUTING.md#working-with-coding-agents--the-recommended-pattern)
  lists the questions a review answers.
