//! The service that hosts docnook for others: the HTTP surface over the use cases of
//! `docnook-core`, with one space, one actor and one permission to delete for each
//! token.
//!
//! The use cases are the ones of [`docnook_core::app::Library`], unchanged; what
//! this crate adds is who may call them, and what they may take from the machine.
//! It is not published: it is built and deployed, and it keeps the HTTP stack out of
//! the crates a library user depends on.
//!
//! ```text
//!   client ──HTTP──> http ──> tokens::Grant ──> places::SpaceLibrary ──> a place
//!                     │            │                  Library<Budgeted<AnyLocation>>
//!                     │            └ the token decides the space, the actor, the permission
//!                     ├─ status    one table: what a result is, in HTTP
//!                     ├─ budget    memory held for bytes, counted
//!                     └─ docnook_core::api   the JSON shapes (shared with a client)
//! ```
//!
//! # Map
//!
//! - [`config`]: the environment read as values: [`Config::from_vars`](config::Config::from_vars).
//! - [`places`]: [`AnyLocation`](places::AnyLocation) (the place a configuration names),
//!   [`Budgeted`](places::Budgeted) (reads counted against the memory budget),
//!   [`SpaceLibrary`](places::SpaceLibrary) (the use cases over one space) and
//!   [`connect`](places::connect).
//! - [`tokens`]: [`Tokens::grant`](tokens::Tokens::grant) turns a bearer token into a
//!   [`Grant`](tokens::Grant); [`Grant::may_delete`](tokens::Grant::may_delete) turns
//!   a grant into the one thing that can delete, a [`DeleteGrant`](tokens::DeleteGrant).
//! - [`budget`]: the memory the server may hold for bytes, and the reservation of an add.
//! - [`http`]: the router, what each handler reads, and the query strings.
//! - [`status`]: the one match that says which HTTP status every result and every
//!   error has ([`status::respond`]).
//! - [`send`]: the body of a get, which has a time to be sent in.
//!
//! Who decides what, each with one owner and nothing rebuilt elsewhere:
//!
//! | decision | owner | its value |
//! |---|---|---|
//! | which space, which actor, whether it may delete | [`Tokens::grant`](tokens::Tokens::grant) | `Result<Grant, Refused>` |
//! | whether this request may delete | [`Grant::may_delete`](tokens::Grant::may_delete) | `Result<DeleteGrant, Forbidden>` |
//! | what the environment says | [`Config::from_vars`](config::Config::from_vars) | `Result<Config, ConfigError>` |
//! | which place a space is kept in | [`places::connect`] | `Result<SpaceLibrary, ConnectError>` |
//! | 201 or 200 for an add | [`Added::bytes`](docnook_core::app::Added::bytes) | `BytesWrite` |
//! | the HTTP status of a result or an error | [`status::respond`] | a [`Reply`](status::Reply) |
//! | the JSON of a value, and a value of the JSON | `docnook_core::api` (`from_domain`, `parse`) | the shapes |
//! | what a query string means | [`http::query`] | a value, or a 400 |
//! | whether memory may be held | [`Budget::take`](budget::Budget::take) and the task's [`Reservation`](budget::Reservation) | `Result<Permit, BudgetRefused>` |
//! | what is written, and what it says | the use cases of `Library` | their own result types |
//!
//! # Running it
//!
//! `docnook-server` reads its configuration from the environment, listens on
//! `DOCNOOK_BIND` and runs until it is sent `SIGTERM` or Ctrl-C. `docnook-server
//! token-digest` reads a token from standard input and prints the digest for the token
//! table. Any other argument is refused.
//!
//! | exit code | meaning |
//! |---|---|
//! | 0 | stopped on a signal, or `token-digest` printed a digest |
//! | 1 | it could not start: the configuration, the token table or a place is wrong (the message says which, and prints no secret), or it failed while it ran |
//! | 2 | the arguments are wrong |
//!
//! ## Container image
//!
//! The `Dockerfile` of the repository builds an image with `docnook-server` only, and
//! the server runs in it as a non-root user. The image sets `DOCNOOK_BIND=0.0.0.0:8080`
//! and nothing else, so the store, the path of the token table and the limits come from
//! the environment of the container.
//!
//! - The token table is a file mounted into the container, and `DOCNOOK_TOKENS` names
//!   it. No token and no secret is in the image. The file must be readable by the
//!   non-root user of the image (uid 10001): a file the platform writes as root with
//!   mode 0600 stops the server at start, with the message that the token table cannot
//!   be read.
//! - With B2, run exactly one instance, and replace it by stopping it before the next
//!   one starts (see "B2 has one writer" under Configuration).
//! - Give the platform a stop timeout longer than `DOCNOOK_SHUTDOWN_GRACE_SECS`, so
//!   that running requests are waited for before the process is killed.
//! - The default memory budget is 1 GiB. On a small machine, lower
//!   `DOCNOOK_MEMORY_BUDGET_BYTES` and `DOCNOOK_BODY_LIMIT_BYTES` together; the budget
//!   stays at least twice the body limit.
//!
//! # Configuration
//!
//! Every variable is read once, at start. An empty value is the same as not set.
//! The values of the secrets are never written to a log or to an error.
//!
//! | variable | meaning | default |
//! |---|---|---|
//! | `DOCNOOK_STORE` | `memory`, `s3`, `gcs` or `b2` | required |
//! | `DOCNOOK_TOKENS` | the path of the token table (see below) | required |
//! | `DOCNOOK_BIND` | the address and port to listen on | `127.0.0.1:8080` |
//! | `DOCNOOK_BUCKET` | the bucket (`s3`, `gcs`, `b2`) | required for those |
//! | `DOCNOOK_PREFIX` | the folder the spaces are kept under; a space is at `<prefix>/<space>/` | empty |
//! | `DOCNOOK_ENDPOINT` | the endpoint of the place, when it is not the provider's own | the provider's |
//! | `DOCNOOK_REGION` | the region (`s3`, `b2`) | required for those |
//! | `DOCNOOK_STORE_ATTEMPT_SECS` | how long one request to the place may take | 30 |
//! | `DOCNOOK_STORE_OPERATION_SECS` | how long one call to the place may take | 120 |
//! | `DOCNOOK_B2_KEY_ID`, `DOCNOOK_B2_APPLICATION_KEY` | the application key of B2 | required for `b2` |
//! | `DOCNOOK_B2_WRITERS` | `one`: the operator's statement that no other process writes under the prefix | required for `b2` |
//! | `DOCNOOK_B2_LOCK_WAIT_SECS` | how long a call waits for the lock of a document | 120 |
//! | `DOCNOOK_REQUEST_TIMEOUT_SECS` | how long a request may take, `verify` excepted | 9 x `DOCNOOK_STORE_OPERATION_SECS` + `DOCNOOK_BUDGET_WAIT_SECS` (+ `DOCNOOK_B2_LOCK_WAIT_SECS` for `b2`): 1090 for the defaults |
//! | `DOCNOOK_VERIFY_TIMEOUT_SECS` | how long a verify may take | 3600 |
//! | `DOCNOOK_SEND_TIMEOUT_SECS` | how long the body of a get may take to be sent | 600 |
//! | `DOCNOOK_BODY_LIMIT_BYTES` | the most bytes an add may bring | 268435456 (256 MiB) |
//! | `DOCNOOK_MEMORY_BUDGET_BYTES` | the most bytes held for documents at once | 1073741824 (1 GiB) |
//! | `DOCNOOK_BUDGET_WAIT_SECS` | how long a request waits for memory to come free | 10 |
//! | `DOCNOOK_SHUTDOWN_GRACE_SECS` | how long running requests are waited for at shutdown | 20 |
//! | `RUST_LOG` | the log filter, as `tracing_subscriber::EnvFilter` reads it; one that is set and is not a filter stops the server from starting | `info` when it is not set |
//!
//! The credentials of the places are not variables of this server. The S3 adapter
//! reads the ones of the AWS SDK (its environment variables, profiles and roles), the
//! GCS adapter the application default credentials; B2 takes the key from the two
//! variables above. A client holds a URL and a token and nothing else.
//!
//! Two conditions are checked and refused when the server starts
//! ([`ConfigError`](config::ConfigError)):
//!
//! - **B2 has one writer.** A bucket of B2 has no conditional write, and its adapter
//!   orders the writes with locks of this process, which is enough only if no other
//!   process writes under the same prefix. `DOCNOOK_B2_WRITERS=one` is the operator
//!   saying so; without it a B2 store is not built. With B2 there is one replica, and
//!   a deploy stops the running one before it starts the next.
//! - **The memory budget is at least twice the body limit.** An add holds its body
//!   and what it reads back, so a document that fits the body limit has to fit twice
//!   in the budget, or no add of that size could ever be taken.
//!
//! # The token table
//!
//! A token is 32 random bytes in base64url without padding, shown once to the one it
//! is issued to. The table keeps only its SHA-256, so a copy of the table is not a set
//! of credentials. To issue one:
//!
//! ```text
//! token="$(head -c 32 /dev/urandom | base64 | tr '+/' '-_' | tr -d '=')"   # give this to the holder
//! printf '%s' "$token" | docnook-server token-digest                        # put this in the table
//! ```
//!
//! The table is a TOML file, with one `[[token]]` for each token:
//!
//! ```toml
//! [[token]]
//! digest = "sha256:<64 lowercase hex digits>"
//! space  = "team-a"     # a-z, 0-9 and `-`, 1 to 63 characters; the folder of the space
//! actor  = "alice"      # written into the entries the token causes; A-Z a-z 0-9 . _ -
//! delete = "denied"     # "allowed" or "denied"
//! ```
//!
//! Which space a call reaches, which actor its entries are written under, and whether
//! it may delete are decided by the token and by nothing a call sends. A space
//! exists when a token names it. The table is read at start and a change to it takes
//! a restart. A table that cannot be read, a digest that is not a digest, two
//! entries with one digest, a space or an actor that is not valid, and a `delete`
//! that is not `allowed` or `denied` stop the server from starting; the message
//! says which entry (`token #2`) and never prints a digest.
//!
//! There are two levels of permission and no more: a token reads and writes (add,
//! link, unlink), and a token with `delete = "allowed"` also removes and sets aside.
//! A token that only reads is not made.
//!
//! # The HTTP surface
//!
//! Every path under `/v1/` takes `Authorization: Bearer <token>`. Without it, with
//! another scheme, or with a token that is not in the table, the answer is 401 with
//! `WWW-Authenticate: Bearer`, and only the log says which of the three it was. A
//! token that may not delete is answered 403 where deleting is asked, and no use case
//! is called. `{id}` is `sha256:` and 64 lowercase hex digits.
//!
//! | method and path | use case | needs | success |
//! |---|---|---|---|
//! | `GET /healthz` | none: the process is up | nothing | 200 `ok` |
//! | `POST /v1/documents/{id}` (body: the bytes; query: `size`, `media_type`, `file_name`, `origin`, see [`http::query`]) | `add` | a token | 201 with `Location` when the bytes were written, 200 when they were there; `AddedDto` |
//! | `GET /v1/documents/{id}` | `get` | a token | 200 the bytes |
//! | `GET /v1/documents/{id}/record` | `record` | a token | 200 `RecordDto` |
//! | `GET /v1/documents` | `list` | a token | 200 `{"documents": [id, ...]}` |
//! | `GET /v1/summaries` (query: `after`, `limit`, see [`http::query`]) | `summaries` | a token | 200 `SummariesDto`: a page of up to `limit` documents, each with its state, conflicts and completeness, and `next` (`end`, or `after` with the id to start the next page after) |
//! | `POST /v1/documents/{id}/links` (body: `{"uri": "..."}`) | `link` | a token | 200 `RecordDto` |
//! | `DELETE /v1/documents/{id}/links?uri=...` | `unlink` | a token | 200 `RecordDto` |
//! | `DELETE /v1/documents/{id}?reason=...` | `remove` | a token that may delete | 200 `RemovedDto` |
//! | `POST /v1/verify` (body: `{"level": ..., "set_aside": false}`) | `verify` | a token; one that may delete when `set_aside` is true | 200 `ReportDto` |
//!
//! The shapes are those of `docnook_core::api`. A get answers with the bytes as the
//! body, with the media type of the add the record states for them as `Content-Type`,
//! `X-Content-Type-Options: nosniff`, `ETag: "<id>"` and `Cache-Control: private,
//! immutable`. A page of summaries is not a snapshot, and its work is not bounded by its
//! size: every page lists the whole space once and then reads the records of up to
//! `limit` documents one after another, so its time grows with the size of the space
//! and with the entries of the documents it shows, under the timeout of a request. A
//! path that is not in this table, such as `/v1/summaries` of a server older than this
//! one, is answered 404. The status and the `code` of every answer that is not a success are the
//! table in [`status`]. A get of a document that is not stored is 404 (never added, or
//! set aside) or 410 (removed), and in both the body is a `FetchedDto` of kind
//! `not_stored`, whose `content.kind` is `removed` for the 410: there is no separate
//! `removed` code, and it is the status that tells the two apart. The notes on an add
//! and an unlink are in [`http`].
//!
//! # Operations
//!
//! - **Health.** `/healthz` says the process is up and nothing about the place or
//!   about the documents (see "Whether the service is running and whether the
//!   documents are intact are different questions" in the crate doc of `docnook`);
//!   only a verify that ran answers the second.
//! - **Time.** A request is ended after `DOCNOOK_REQUEST_TIMEOUT_SECS` and a verify
//!   after `DOCNOOK_VERIFY_TIMEOUT_SECS`, with 503 `timeout` and `Retry-After`: it is
//!   the place that is slow, not the request that is wrong. An add calls the place
//!   nine times in the longest path (entries twice, bytes twice, each of the two bytes
//!   calls asking the length first, one create, two appends), so
//!   **the longest an add can take is about 9 x `DOCNOOK_STORE_OPERATION_SECS`**, plus
//!   the wait for memory (`DOCNOOK_BUDGET_WAIT_SECS`) and, for B2, the wait for the lock
//!   of the create (`DOCNOOK_B2_LOCK_WAIT_SECS`), plus the time to carry the bytes. That
//!   sum without the last term is the default of `DOCNOOK_REQUEST_TIMEOUT_SECS` when it
//!   is not set, so raising the operation timeout for large documents raises the
//!   request timeout with it; a request timeout that is set is not changed by the
//!   other variables, and an operator who sets it keeps it at least that sum, and adds
//!   the time the bytes take to arrive. A
//!   verify that is ended by its timeout has already set aside what it set aside, and
//!   written the entries for it; only its report is lost.
//! - **Memory.** An add holds its body and what it reads back, so it takes twice its
//!   `size` from the memory budget before it reads the body, waits at most
//!   `DOCNOOK_BUDGET_WAIT_SECS` for it (503 `busy`), and gives half of it to the use
//!   case as a reservation. Every read of bytes from the place (get, verify, remove, and
//!   the read-back of an add) asks the length first and takes that much from the
//!   reservation or the budget before it reads; the memory goes back when the last
//!   clone of the bytes is dropped, for a get when its body has been handed to the
//!   connection or the send timeout is over (next item). The body is read no further
//!   than its `size`. The limits to set together: **twice the body limit times the
//!   number of adds at once is at most the memory budget**, and gets and verifies take
//!   from the same budget. See [`budget`].
//! - **Sending.** A client that reads a get slowly, or not at all, would keep the
//!   memory of the document counted for as long as it likes. The body of a get is
//!   therefore sent in copies of 64 KiB, and the bytes that are counted are let go
//!   when the last copy is handed to the connection, or `DOCNOOK_SEND_TIMEOUT_SECS`
//!   after the answer began, whichever is first. After that time the body ends with an
//!   error and the connection is dropped when it next asks for a piece, so a client
//!   that is that slow sees a body that stops short of its `Content-Length`. The limit
//!   is for the whole body: set it for the slowest client and the largest document
//!   that are to be served. The same variable is the time a connection may be
//!   written to without the client reading anything: a write that makes no progress
//!   for that long fails and the connection is closed, which is what ends the
//!   connection of a client that has stopped reading altogether (a connection that is
//!   waiting for its next request is not timed). See [`send`].
//! - **Shutdown.** On `SIGTERM` or Ctrl-C the server stops taking connections, waits
//!   for the running requests for `DOCNOOK_SHUTDOWN_GRACE_SECS`, and exits. A request
//!   that is dropped is a stop midway in the sense of the contract of the place (G3
//!   of [`Location`](docnook_core::app::Location)); the next add or remove of that
//!   document finishes it.
//! - **A stop between an add's bytes and its entries.** If the read-back of an add
//!   is refused for memory, or the request is dropped between the write of the bytes
//!   and the write of the entries, the bytes are stored and no entry says so. The next
//!   add of the same bytes finishes it. The reservation is there so that the
//!   read-back of an add does not have to wait for memory.
//! - **Logs.** `tracing`, one line a request: the method, the matched route (not the
//!   path), the status, the time and the space. The query, the `Authorization` header,
//!   the body and the token never reach a log; the error of a place (its kind and its
//!   source) is written when it happens and is not sent to the client.
//!
//! # Security
//!
//! - The token is compared by digest, with a constant-time comparison against every
//!   entry of the table. There is no other credential, and no user.
//! - The document bytes are untrusted input. They are hashed and stored; a response
//!   carries them with `nosniff` and the media type the record states, and never
//!   interprets them.
//! - TLS is ended outside the server: it speaks plain HTTP on `DOCNOOK_BIND`, so a
//!   token crosses the network only behind something that encrypts.
//! - A place's credentials live in this server's environment and nowhere in a
//!   response.
//!
//! # Known limitations
//!
//! - Add, get, remove and verify hold the bytes of a document whole in memory
//!   (`Upload` and `Stored` are `Bytes`). An add holds twice its size. The memory
//!   budget bounds what is held, not what is possible: a document larger than the
//!   budget cannot be read.
//! - The entries read for a record are not counted against the memory budget, as in every
//!   use case. A page of summaries keeps up to `limit` records (at most [`PageSize::MAX`](docnook_core::app::PageSize::MAX)) whole while
//!   it makes the answer, so the memory it uses is not decided by that number alone: it
//!   grows with the entries of the documents on the page, and documents with many entries
//!   side by side make a large page.
//! - Bytes that are longer than the memory budget (a limit lowered after they were
//!   stored, or corrupt bytes that grew) are not read: a get, a remove or a verify of
//!   them answers 500 `internal`, and the log says `TooLarge`. No add can bring such
//!   bytes, since the budget is at least twice the body limit.
//! - A client that reads a get slowly holds copies of 64 KiB pieces in the connection
//!   (as many as the write buffer of the connection takes, about 400 KiB), which are
//!   not counted; what is counted and held for the whole document is let go when the
//!   last piece is handed over or the send timeout is over, whichever is first, so a
//!   slow client holds the memory of a document for no longer than the send timeout.
//!   The connection of a client that reads, but slowly, is dropped when it next asks
//!   for a piece after that; one that stops reading is closed when a write makes no
//!   progress for the send timeout. Each body sent is copied once.
//! - The token table is read at start. Changing it takes a restart.
//! - A verify that is ended by its timeout returns no report, although its set-asides
//!   are done and written.
//! - An add that is retried writes another origin each time (rule 1 of
//!   `docnook::model`).
//! - `/healthz` does not ask the place. TLS, readiness and a real place under test are
//!   for the deployment.
#![warn(missing_docs)]

pub mod budget;
pub mod config;
pub mod http;
pub mod places;
pub mod send;
pub mod status;
pub mod tokens;
