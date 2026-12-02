# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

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

### Changed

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
