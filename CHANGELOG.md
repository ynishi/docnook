# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-03

The first release: `docnook` and `docnook-core` on crates.io.

### Added

- `GET /v1/summaries` of `docnook-server` and `Library::summaries`: a page of the
  documents of a space in the order of their ids, each with its state, its
  conflicts and whether its record is complete (a partial record carries its
  unknown entries and unreadable items), and where the next page starts
  (`PageSize`, `Start`, `Next`, `Page`; `SummariesDto`, `SummaryDto`, `NextDto`,
  `SummariesQueryDto`, `api::parse::completeness`; `Client::summaries`). A page is
  not a snapshot, and every page lists the whole space. `GET /v1/documents` and
  `Library::list` are as they were.
- `docnook list --ids`, which prints the ids as `list` did, and `docnook list
  --json`, which prints one answer with every document.
- V-93 and V-94 of the shelf: a page of summaries is rebuilt from the location, and
  the summary of a partial record says so and keeps what could not be read.
- A `Dockerfile` and a `.dockerignore` that build an image with `docnook-server`
  only, and `just image` to build it.
- `docnook::model`: the glossary and the rules of the model, moved out of the
  crate documentation's front page into a module of their own.
- `shelf/`: requirements, and the links from each to the rule of the model that
  meets it and to the tests that show the rule holds, declared for `whyshelf`.
- `just shelf`, a step of `just check` that fails on a hole in the shelf, on a
  judgement that no longer holds and on a document nobody has judged;
  `just shelf-install` installs the tool it runs, and `just shelf-judge` records
  a judgement.
- The use cases of `docnook_core::app::Library` (add, record, get, list, link,
  unlink, remove) and the ports they need: `Location`, `Clock` and `Digester`.
- `docnook_core::infra::MemoryLocation`, a `Location` kept in memory, with
  `SystemClock` and `BlockingDigester`.
- `DocumentId::digest`, which computes the SHA-256 id of bytes, and
  `Record::next_at`, which gives the time of the next entry, with
  `TimeError`.
- Rule 10 of `docnook::model`: a writer's entry is later than every entry the
  writer read about the document.
- Rule 11 of `docnook::model`: bytes are accepted only under the id and size they
  were offered with, an add succeeds only after the bytes are read back, and
  bytes already in a location are never replaced.
- `Library::verify`, which checks one location at the level `Exists`,
  `Content` or `Sample`, reports each document as healthy, unexpected,
  corrupt, absent or unchecked, and can set corrupt bytes aside.
- The findings of a check in `docnook_core::domain` (`ReadFinding`,
  `SizeFinding`, `Expectation`, `Level`, `Sample` and the types they carry),
  and the entry kind `SetAside` with `Content::SetAside`.
- `Location::size` and `Location::set_aside`, which moves bytes out of their
  name only when they are unchanged since they were read.
- Rule 12 of `docnook::model`: bytes that do not hash to their name are set
  aside, never deleted or overwritten, and an add of the right bytes restores
  the document.
- `docnook-location-tests`, a crate that is not published: one function per
  guarantee of the `Location` contract, run against `MemoryLocation` and meant
  for every adapter's tests.
- `docnook-store`, a crate that is not published: the adapters of the `Location`
  port for object stores, `AwsS3Location` (conditional requests; refuses a bucket
  that keeps versions), `B2Location` (versions kept, one writing process, a
  lock for each id) and `GcsLocation` (the generation preconditions of the JSON
  API over HTTP; refuses a bucket that keeps versions or keeps what is deleted
  for a while), with the stored form they share (`form`). Each is run through
  every function of `docnook-location-tests` against an in-process stand-in of
  the API, with the requests it sends checked and the states a stopped call
  leaves; `GcsLocation` also against an emulator when
  `DOCNOOK_TEST_GCS_ENDPOINT` names one (`just test-gcs`, a step of the CI
  workflow).
- SPEC-13 of the shelf: each place keeps the `Location` contract under its
  construction conditions.
- `docnook_core::api`, behind the new feature `api` (off by default): the JSON
  shapes of a record, an add, a get, a removal and a verify report, and the one
  mapping each way between them and the domain (`from_domain`, `parse`). A sum
  stays a sum, and a partial record carries its unknown entries and its
  unreadable items as stored. The layering rules of `arch-lint.toml` keep `api`
  and `infra` from using each other, and the domain and `app` from using `api` or
  serde.
- `docnook-server`, a crate that is not published, with the binary
  `docnook-server`: the HTTP surface over the use cases of `Library` (`/healthz`
  and `/v1/documents`, `/v1/verify`). A bearer token decides the space, the actor
  and whether deleting is allowed (two levels of permission); a use case that
  deletes is a method of `DeleteGrant`, which only `Grant::may_delete` gives. The
  token table keeps SHA-256 digests, compared in constant time. `status` is the
  one mapping from every result and error to an HTTP status; the memory held for
  document bytes is counted against a budget, with an add's reservation shared
  with its read-back; requests and verifies have timeouts (the request one
  defaults to what the longest add can take: nine times the operation timeout of
  the place, and the waits for memory and, for B2, for a lock), and the body of a
  get has a time to be sent in, after which the memory it counted is back and the
  connection is dropped; a connection whose client stops reading is closed when a
  write has made no progress for that time; a `RUST_LOG` that is set and is not a
  filter stops the server from starting; shutdown waits for
  running requests; the log carries the route, the status and the space and never
  the query or the token. `docnook-server token-digest` prints the digest of a
  token read from standard input.
- SPEC-14 of the shelf: the space, the actor and the permission to delete are
  decided only by the token, and without the permission no use case is called.
- `docnook::client`, behind the new feature `client` (turned on by `cli`; a
  library user writes `default-features = false, features = ["client"]`): the
  client of the HTTP surface of `docnook-server`. `Client` sends one request for
  each method and gives the shape of the answer or a `Failure`, a sum with a
  variant for each kind of answer of the server's table, told by the code of the
  answer and not by its status (`reply`, a pure function tested against every
  row of the table). It does not follow a redirect and does not retry; `Token`
  writes `<redacted>`, and `ServerUrl` takes only `https`, or `http` on the
  machine itself, with no user name, password, query or fragment. A get checks
  the bytes it receives against the id it asked for (`Failure::Integrity`);
  `get_if` reads a body only when it is wanted, by its media type
  (`is_text_media`, `classify`) and its length. `Upload` reads a file once and
  makes the id and the request from that reading; `Meta::from_parts` and `level`
  are the one reading of what a call says of an add and of a level.
- The `docnook` command (feature `cli`, on by default): `add`, `get`, `record`,
  `list`, `link`, `unlink`, `remove`, `verify`, `set-aside` and `digest`, each
  printing a few lines or, with `--json`, the shape the server answered with, and
  each ending with an exit code of `Exit`, one mapping from how a command ended.
  The token is in a file or in `DOCNOOK_TOKEN` and never an argument; a token file
  that others can read is refused. With `--json` an error, arguments the parser
  refuses included, is one JSON object on standard error.
- `docnook mcp`, an MCP server over standard input and output, with the tools
  `doc_add`, `doc_get`, `doc_save`, `doc_record`, `doc_list`, `doc_link`,
  `doc_unlink`, `doc_remove`, `doc_verify` and `doc_set_aside`, each with
  annotations that say what it does and nothing is open-world. Its file tools
  work in one directory, `--root`: each path is opened relative to it, one name
  at a time, without following a symbolic link; only a regular file with one link
  that is not the token's file is read; a file is made only where there is none.
  `--read-only` offers only the tools whose annotation says they are read only.
  `doc_get` returns text only for a text document of at most 256 KiB, with a note
  that it is stored content and not an instruction. A failure is a result with
  `isError`, made in one place, that names no token, address or path.
- `docnook_core::api::ErrorCodeDto`, the names of the codes of an error answer,
  which the server writes and a client reads; `Report::verdict` and `Verdict` in
  `docnook_core::app`, the one decision of whether a verify found something that
  needs attention (a removed document is as its record says; bytes that are set
  aside and not yet replaced, a partial record and a document that could not be
  checked are not), with `VerdictDto` and `ReportDto::verdict`; and
  `docnook_core::api::query` (`AddQueryDto`, `RemoveQueryDto`, `UnlinkQueryDto`),
  the names of the parameters of a query, which the client writes and the server
  reads.
- `arch-lint.toml` scopes for the parts of `docnook`: the client names no front
  end, the environment or a process; the command names no HTTP library and ends
  through `exit`; only `mcp::failure` makes an error result.
- REQ-8 and SPEC-15 of the shelf, and V-86 to V-92: a client hands back only bytes
  that match their name, the MCP server touches only regular files with one link
  under its root and follows no symbolic link, `--read-only` offers no tool that
  writes, and stored text is told to be untrusted.

### Changed

- `docnook list` prints a line for each document (id, state, size, media type and
  file name, separated by tabs, with ` partial` and ` conflict` after the state
  when they apply) and follows every page; it needs a server that has
  `/v1/summaries`, and `--ids` works with an older one. With `--json` it prints
  the summaries instead of the ids.
- The result of the MCP tool `doc_list` is a page of summaries (`summaries` and
  `next`) instead of `documents`, and it takes `after` and `limit`.
- `docnook-server`: `status` decides the status, the sentence and whether to try
  again from `ErrorCodeDto` (an exhaustive `match`, with no list of codes of its
  own), and the query strings are read with the shapes of `docnook_core::api::query`;
  the answers do not change.
- `ReportDto` has a `verdict`, and `docnook_core::api::from_domain::error` takes
  an `ErrorCodeDto`.

- `serde` and `serde_json` are workspace dependencies, and the floor of `bytes` is
  1.9 (the first release with `Bytes::from_owner`).
- `Fetched::Bytes` is a struct variant carrying the add the record states for the
  bytes (`added`), so that a caller of `Library::get` has their media type and file
  name without reading the record again.
- `Location::bytes` returns the bytes together with a `Version` of the stored
  object.
- The contract of `Location` states only what a caller can observe: what each
  method guarantees, what it does not promise while other calls run, and what
  may be left when a call stops midway. How a place keeps it is the adapter's
  choice. A `Version` now promises the same content for the same mark, and the
  same mark for bytes that were not written again.
