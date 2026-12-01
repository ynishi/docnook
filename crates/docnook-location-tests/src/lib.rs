//! The contract tests of the [`Location`] port, as functions that take a
//! location and check one guarantee of its contract each.
//!
//! The contract of the port is its doc: [`Location`] states the guarantees
//! (G0 to G3 for every method, and C, B, S, D and A for the methods) as what a
//! caller can observe, and [`Version`] states V1 to V3. Whether an adapter
//! keeps them is decided here, and only here: an adapter's own test calls the
//! function of each guarantee with a location it built, and a guarantee it
//! breaks is an error that names it. A place that cannot pass them all is not
//! given a `Location`.
//!
//! This crate is not published, so it adds nothing to the API or the versions
//! of the crates that are. An adapter in this workspace uses it as a
//! dev-dependency.
//!
//! # How an adapter uses it
//!
//! ```text
//! adapter crate, in a #[cfg(test)] module of src/:
//!   impl AsideRead for TheAdapter { fn aside(..) }    reads what a set-aside kept
//!   for each function below, in a test that returns Result<(), Broken>:
//!     let location = TheAdapter::new(..);             empty, and used by nothing else
//!     docnook_location_tests::<function>(&location).await?;
//! ```
//!
//! - The impl goes in `src/`, next to the type: a test under `tests/` is
//!   another crate, where neither the trait nor the type is local and the
//!   orphan rule refuses it. An adapter inside `docnook-core` cannot use this
//!   crate at all, since this crate depends on `docnook-core` and a test build
//!   of `docnook-core` is another copy of [`Location`].
//! - Every function needs a location that is empty and that nothing else
//!   writes to while it runs: it chooses ids and expects to be the only user
//!   of them. A real place gets a location of its own for each function, or
//!   one that is emptied between them.
//! - A function returns `Ok(())` when every guarantee it checks holds, and a
//!   [`Broken`] otherwise: [`Broken::Guarantee`] names the guarantee that did
//!   not hold and says what was seen, [`Broken::Call`] names a call that
//!   returned an error where the function expects it to succeed, and
//!   [`Broken::NotEmpty`] says the location was not empty when the function
//!   started. Nothing here panics; the test that calls a function returns or
//!   unwraps what it gives.
//!
//! # [`AsideRead`]
//!
//! [`Location::set_aside`] keeps what it takes off a name under another, and
//! the port has no method that reads it back: no use case needs one. The
//! guarantee that what was set aside is kept whole (S2) is still checked from
//! outside, through this crate's trait [`AsideRead`], which an adapter
//! implements for tests only. A use case that needs to read what was set aside
//! is the reason to move it into the port.
//!
//! # KNOWN LIMITATION: races are not exercised by memory
//!
//! The functions for C3, A2, S5 and S6 that run calls together
//! ([`c3_concurrent_creates_have_one_winner`],
//! [`a2_concurrent_appends_all_stay`], [`s5_one_of_concurrent_set_asides_moves`],
//! [`s6_concurrent_set_asides_all_leave_the_name_clear`]) cannot catch a race
//! in [`MemoryLocation`]: it takes its lock, works and lets go without ever
//! waiting inside it, so each call finishes before the next one starts and
//! there is no interleaving to find. For [`MemoryLocation`] they only check
//! that the results of calls made together agree with the contract. They are
//! worth something only for an adapter over a real place, whose own tests call
//! them, and that obligation is the adapter's.
//!
//! The same holds for a stop midway (G3): no function here stops a call
//! midway, so what each method may leave behind is checked by the adapter's
//! own tests, if at all.
//!
//! # The functions
//!
//! | guarantee | function |
//! |---|---|
//! | G0 | [`g0_read_after_write`], [`g0_read_after_write_through`] |
//! | C1 | [`c1_created_bytes_can_be_read`] |
//! | C2 | [`c2_earlier_bytes_are_kept`] |
//! | C3 | [`c3_created_only_when_nothing_was_there`], [`c3_concurrent_creates_have_one_winner`] |
//! | C4 | [`c4_the_content_is_not_looked_at`] |
//! | B1 | [`b1_bytes_and_version_are_of_one_object`] |
//! | B2 | [`b2_the_same_version_is_the_same_bytes`] |
//! | size | [`size_is_the_length_of_the_bytes`] |
//! | V1 | [`v1_other_content_has_another_version`], and B2 |
//! | V3 | [`v3_the_version_stays_until_written_again`] |
//! | S1 | [`s1_other_content_is_not_taken_off`], [`s1_the_same_content_is_taken_off_or_left`] |
//! | S2 | [`s2_what_is_taken_off_is_kept_whole`] |
//! | S3 | [`s3_moved_takes_the_bytes_off_the_name`] |
//! | S4 | [`s4_changed_and_gone_say_what_the_name_holds`] |
//! | S5 | [`s5_one_of_concurrent_set_asides_moves`] |
//! | S6 | [`s6_the_name_does_not_hold_the_bytes_after_a_set_aside`], [`s6_concurrent_set_asides_all_leave_the_name_clear`] |
//! | X (`aside`) | [`x1_aside_reads_what_was_put`], [`x2_reading_aside_changes_nothing`] |
//! | D1, D2 | [`d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside`], [`d2_deleting_nothing_succeeds`] |
//! | A1 | [`a1_an_appended_entry_is_read`] |
//! | A2 | [`a2_appending_keeps_what_is_stored`], [`a2_concurrent_appends_all_stay`] |
//!
//! V2 says what is inside a version is the location's business, so there is
//! nothing to observe, and G1 to G3 are carried by the functions that run
//! calls together.
#![warn(missing_docs)]

use std::error::Error;
use std::fmt;
use std::future::Future;

use bytes::Bytes;
use docnook_core::app::{Created, Location, LocationError, SetAsideOutcome, Stored, Version};
use docnook_core::domain::{
    Actor, Addition, ByteSize, Decoded, DocumentId, Entry, EntryKind, MediaType, Record, Timestamp,
};
use docnook_core::infra::MemoryLocation;
use thiserror::Error;

/// A [`Location`] that can also read what [`Location::set_aside`] kept.
///
/// It is implemented for tests only. The port has no such method, because no
/// use case reads what was set aside; this trait is how the contract tests see
/// that it was kept (S2) and where it is not (S3).
///
/// An adapter implements it in its own crate, next to the type, so that the
/// orphan rule is not in the way, and a test module of that crate calls the
/// functions of this one.
pub trait AsideRead: Location {
    /// The bytes that [`Location::set_aside`] kept under the name it makes
    /// from `id` and `version`, or `None` when nothing is kept under that
    /// name.
    ///
    /// - **X1.** `Some` with the content when something is kept under the
    ///   name, `None` when nothing is. Whether `id` still holds the bytes is a
    ///   different question and does not matter here.
    /// - **X2.** It only reads.
    fn aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> impl Future<Output = Result<Option<Bytes>, LocationError>> + Send;
}

impl AsideRead for MemoryLocation {
    async fn aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<Option<Bytes>, LocationError> {
        Ok(self
            .set_aside_copies(id)?
            .into_iter()
            .find(|(kept, _)| kept == version)
            .map(|(_, bytes)| bytes))
    }
}

/// A guarantee of the contract, by the name the doc of [`Location`], of
/// [`Version`] or of [`AsideRead`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Guarantee {
    /// G0 of [`Location`]: a result is seen.
    G0,
    /// C1 of [`Location::create_bytes`].
    C1,
    /// C2 of [`Location::create_bytes`].
    C2,
    /// C3 of [`Location::create_bytes`].
    C3,
    /// C4 of [`Location::create_bytes`].
    C4,
    /// B1 of [`Location::bytes`].
    B1,
    /// B2 of [`Location::bytes`].
    B2,
    /// What [`Location::size`] says it answers.
    Size,
    /// V1 of [`Version`].
    V1,
    /// V3 of [`Version`].
    V3,
    /// S1 of [`Location::set_aside`].
    S1,
    /// S2 of [`Location::set_aside`].
    S2,
    /// S3 of [`Location::set_aside`].
    S3,
    /// S4 of [`Location::set_aside`].
    S4,
    /// S5 of [`Location::set_aside`].
    S5,
    /// S6 of [`Location::set_aside`].
    S6,
    /// X1 of [`AsideRead::aside`].
    X1,
    /// X2 of [`AsideRead::aside`].
    X2,
    /// D1 of [`Location::delete_bytes`].
    D1,
    /// D2 of [`Location::delete_bytes`].
    D2,
    /// A1 of [`Location::append`].
    A1,
    /// A2 of [`Location::append`].
    A2,
}

impl fmt::Display for Guarantee {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size => f.write_str("size"),
            other => fmt::Debug::fmt(other, f),
        }
    }
}

/// Why a contract function did not pass.
#[derive(Debug, Error)]
pub enum Broken {
    /// The location did not keep a guarantee.
    #[error("{guarantee} does not hold: {what}")]
    Guarantee {
        /// The guarantee that did not hold.
        guarantee: Guarantee,
        /// What was expected, and what was seen when it says.
        what: String,
    },
    /// A call that the function expects to succeed returned an error.
    #[error("{call} returned an error")]
    Call {
        /// The method that was called.
        call: &'static str,
        /// The error it returned.
        #[source]
        source: LocationError,
    },
    /// The location was not empty when the function started; every function
    /// needs one that is (crate doc).
    #[error("the location is not empty: {what}")]
    NotEmpty {
        /// What was found.
        what: &'static str,
    },
    /// The function could not make a value it hands to the location. This is
    /// a fault of this crate, not of the location.
    #[error("the check could not make {what}")]
    Input {
        /// The value it could not make.
        what: &'static str,
        /// Why.
        #[source]
        source: Box<dyn Error + Send + Sync>,
    },
}

// ---- what the functions share ----

/// What a contract function returns: `Ok(())` when every guarantee it checks
/// holds.
pub type Checked = Result<(), Broken>;

fn broken(guarantee: Guarantee, what: impl Into<String>) -> Broken {
    Broken::Guarantee {
        guarantee,
        what: what.into(),
    }
}

/// `Ok` when `condition` holds; otherwise `guarantee` is broken, and `what`
/// says what was expected.
fn ensure(guarantee: Guarantee, condition: bool, what: impl Into<String>) -> Checked {
    if condition {
        Ok(())
    } else {
        Err(broken(guarantee, what))
    }
}

/// `Ok` when `found` is `expected`; otherwise `guarantee` is broken.
fn ensure_eq<T: PartialEq + fmt::Debug + ?Sized>(
    guarantee: Guarantee,
    found: &T,
    expected: &T,
    what: &str,
) -> Checked {
    if found == expected {
        Ok(())
    } else {
        Err(broken(
            guarantee,
            format!("{what}: expected {expected:?}, found {found:?}"),
        ))
    }
}

/// `Ok` when `one` and `other` differ; otherwise `guarantee` is broken.
fn ensure_ne<T: PartialEq + fmt::Debug + ?Sized>(
    guarantee: Guarantee,
    one: &T,
    other: &T,
    what: &str,
) -> Checked {
    if one == other {
        Err(broken(
            guarantee,
            format!("{what}: expected two values, found {one:?} for both"),
        ))
    } else {
        Ok(())
    }
}

fn empty(condition: bool, what: &'static str) -> Checked {
    if condition {
        Ok(())
    } else {
        Err(Broken::NotEmpty { what })
    }
}

fn failed(call: &'static str) -> impl FnOnce(LocationError) -> Broken {
    move |source| Broken::Call { call, source }
}

fn input<E: Error + Send + Sync + 'static>(what: &'static str) -> impl FnOnce(E) -> Broken {
    move |error| Broken::Input {
        what,
        source: Box::new(error),
    }
}

fn id(n: u8) -> DocumentId {
    DocumentId::from_bytes([n; 32])
}

fn text(content: &'static str) -> Bytes {
    Bytes::from_static(content.as_bytes())
}

fn entry(document: &DocumentId, millis: i64) -> Result<Entry, Broken> {
    let actor = Actor::new("contract").map_err(input("an actor"))?;
    let media_type = MediaType::new("text/plain").map_err(input("a media type"))?;
    Entry::new(
        document.clone(),
        Timestamp::from_unix_millis(millis),
        actor,
        EntryKind::Added(Addition::new(ByteSize::new(1), media_type, None)),
    )
    .map_err(input("an entry"))
}

async fn stored<L: Location>(location: &L, id: &DocumentId) -> Result<Option<Stored>, Broken> {
    location.bytes(id).await.map_err(failed("bytes"))
}

/// The bytes and the version of what is under `id`; that there is nothing
/// breaks `guarantee`.
async fn held<L: Location>(
    location: &L,
    id: &DocumentId,
    guarantee: Guarantee,
) -> Result<(Bytes, Version), Broken> {
    stored(location, id)
        .await?
        .map(Stored::into_parts)
        .ok_or_else(|| broken(guarantee, "bytes under the id, and there are none"))
}

async fn create<L: Location>(
    location: &L,
    id: &DocumentId,
    content: &Bytes,
) -> Result<Created, Broken> {
    location
        .create_bytes(id, content.clone())
        .await
        .map_err(failed("create_bytes"))
}

/// Creates `content` under `id`, which must be empty, and returns the version
/// it was read with.
async fn put<L: Location>(
    location: &L,
    id: &DocumentId,
    content: &Bytes,
) -> Result<Version, Broken> {
    let created = create(location, id, content).await?;
    ensure_eq(
        Guarantee::C3,
        &created,
        &Created::Created,
        "create_bytes under an id that holds nothing",
    )?;
    let (read, version) = held(location, id, Guarantee::C1).await?;
    ensure_eq(Guarantee::C1, &read, content, "the bytes that were created")?;
    Ok(version)
}

async fn set_aside<L: Location>(
    location: &L,
    id: &DocumentId,
    version: &Version,
) -> Result<SetAsideOutcome, Broken> {
    location
        .set_aside(id, version)
        .await
        .map_err(failed("set_aside"))
}

/// Sets aside with the version just read, which moves the bytes (V3).
async fn move_off<L: Location>(location: &L, id: &DocumentId, version: &Version) -> Checked {
    let outcome = set_aside(location, id, version).await?;
    ensure_eq(
        Guarantee::V3,
        &outcome,
        &SetAsideOutcome::Moved,
        "set_aside with the version the bytes were read with",
    )
}

async fn delete<L: Location>(location: &L, id: &DocumentId) -> Checked {
    location
        .delete_bytes(id)
        .await
        .map_err(failed("delete_bytes"))
}

async fn size<L: Location>(location: &L, id: &DocumentId) -> Result<Option<ByteSize>, Broken> {
    location.size(id).await.map_err(failed("size"))
}

async fn aside<L: AsideRead>(
    location: &L,
    id: &DocumentId,
    version: &Version,
) -> Result<Option<Bytes>, Broken> {
    location.aside(id, version).await.map_err(failed("aside"))
}

async fn lists<L: Location>(location: &L, id: &DocumentId) -> Result<bool, Broken> {
    Ok(location
        .documents()
        .await
        .map_err(failed("documents"))?
        .contains(id))
}

async fn items<L: Location>(location: &L, id: &DocumentId) -> Result<Vec<Decoded>, Broken> {
    location.entries(id).await.map_err(failed("entries"))
}

async fn append<L: Location>(location: &L, entry: &Entry) -> Checked {
    location.append(entry).await.map_err(failed("append"))
}

/// That `id` does not hold the bytes of `version` after a set-aside (S6).
async fn clear<L: Location>(
    location: &L,
    id: &DocumentId,
    version: &Version,
    outcome: SetAsideOutcome,
) -> Checked {
    match stored(location, id).await? {
        Some(now) if now.version() == version => Err(broken(
            Guarantee::S6,
            format!("the id holds the bytes of the version after {outcome:?}"),
        )),
        _ => Ok(()),
    }
}

// ---- G0 ----

/// **G0**, read after write, through one location: whatever a call that
/// returned `Ok` did is seen by the reads that follow it.
///
/// Checks `create_bytes`, `set_aside`, `delete_bytes` and `append` in turn
/// against `bytes`, `size`, `entries` and `documents`. It does not make a
/// second location that points at the same place; for that, an adapter calls
/// [`g0_read_after_write_through`]. A race cannot show here
/// (KNOWN LIMITATION in the crate doc).
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn g0_read_after_write<L: AsideRead>(location: &L) -> Checked {
    g0_read_after_write_through(location, location).await
}

/// **G0**, read after write, with one location that writes and another that
/// reads, which point at the same place: the reader sees a result as soon as
/// the writer's call has returned `Ok`.
///
/// `g0_read_after_write` calls this with one location for both. An adapter for
/// a real place also calls it with two that it built separately, as two
/// processes would. KNOWN LIMITATION: [`MemoryLocation`] has no second view,
/// so for it the two are the same value.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn g0_read_after_write_through<W: AsideRead, R: AsideRead>(
    writer: &W,
    reader: &R,
) -> Checked {
    use Guarantee::G0;
    let bytes_id = id(1);
    empty(
        stored(reader, &bytes_id).await?.is_none(),
        "bytes under the first id",
    )?;
    let created = create(writer, &bytes_id, &text("kept")).await?;
    ensure_eq(
        Guarantee::C3,
        &created,
        &Created::Created,
        "create_bytes under an id that holds nothing",
    )?;
    let (seen, version) = held(reader, &bytes_id, G0).await?;
    ensure_eq(G0, &seen, &text("kept"), "the created bytes")?;
    ensure_eq(
        G0,
        &size(reader, &bytes_id).await?,
        &Some(ByteSize::new(4)),
        "the size of the created bytes",
    )?;
    ensure(
        G0,
        lists(reader, &bytes_id).await?,
        "created bytes are listed",
    )?;

    move_off(writer, &bytes_id, &version).await?;
    ensure(
        G0,
        stored(reader, &bytes_id).await?.is_none(),
        "bytes that were taken off are not read",
    )?;
    ensure(
        G0,
        !lists(reader, &bytes_id).await?,
        "bytes that were taken off are not listed",
    )?;

    create(writer, &bytes_id, &text("again")).await?;
    ensure(
        G0,
        stored(reader, &bytes_id).await?.is_some(),
        "bytes created again are read",
    )?;
    delete(writer, &bytes_id).await?;
    ensure(
        G0,
        stored(reader, &bytes_id).await?.is_none(),
        "deleted bytes are not read",
    )?;
    ensure_eq(
        G0,
        &size(reader, &bytes_id).await?,
        &None,
        "the size of deleted bytes",
    )?;

    let document = id(2);
    let appended = entry(&document, 1)?;
    append(writer, &appended).await?;
    ensure(
        G0,
        items(reader, &document)
            .await?
            .contains(&Decoded::Entry(appended)),
        "an appended entry is read",
    )?;
    ensure(
        G0,
        lists(reader, &document).await?,
        "the document of an appended entry is listed",
    )
}

// ---- create_bytes ----

/// **C1**: when `create_bytes` returns `Ok`, `bytes` answers `Some` for the id,
/// with the bytes that were passed.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn c1_created_bytes_can_be_read<L: AsideRead>(location: &L) -> Checked {
    let i = id(1);
    empty(
        stored(location, &i).await?.is_none(),
        "bytes under the first id",
    )?;
    let created = create(location, &i, &text("content")).await?;
    ensure_eq(
        Guarantee::C3,
        &created,
        &Created::Created,
        "create_bytes under an id that holds nothing",
    )?;
    let (read, _) = held(location, &i, Guarantee::C1).await?;
    ensure_eq(
        Guarantee::C1,
        &read,
        &text("content"),
        "the bytes that were created",
    )
}

/// **C2**: bytes that were under the id before `create_bytes` are the bytes
/// under it afterwards, whatever was passed; they are not replaced or lost.
///
/// Sequential only: that no other content can be read *while* the call runs
/// cannot be seen from one task (KNOWN LIMITATION in the crate doc).
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn c2_earlier_bytes_are_kept<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::C2;
    let i = id(1);
    let version = put(location, &i, &text("first")).await?;
    for later in [text("second"), text("first"), Bytes::new()] {
        let created = create(location, &i, &later).await?;
        ensure_eq(
            Guarantee::C3,
            &created,
            &Created::AlreadyExists,
            "create_bytes under an id that holds bytes",
        )?;
        let (read, now) = held(location, &i, C2).await?;
        ensure_eq(C2, &read, &text("first"), "the earlier bytes")?;
        ensure_eq(C2, &now, &version, "the version of the earlier bytes")?;
    }
    ensure_eq(
        C2,
        &size(location, &i).await?,
        &Some(ByteSize::new(5)),
        "the size of the earlier bytes",
    )
}

/// **C3**, one call at a time: `create_bytes` returns `Created` when there
/// were no bytes under the id, `AlreadyExists` when there were, and `Created`
/// again once they are deleted.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn c3_created_only_when_nothing_was_there<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::C3;
    let i = id(1);
    let first = create(location, &i, &text("a")).await?;
    ensure_eq(
        C3,
        &first,
        &Created::Created,
        "create_bytes under an id that holds nothing",
    )?;
    for _ in 0..2 {
        let again = create(location, &i, &text("a")).await?;
        ensure_eq(
            C3,
            &again,
            &Created::AlreadyExists,
            "create_bytes of the same bytes again",
        )?;
    }
    delete(location, &i).await?;
    let after = create(location, &i, &text("b")).await?;
    ensure_eq(
        C3,
        &after,
        &Created::Created,
        "create_bytes after the bytes were deleted",
    )?;
    let (read, _) = held(location, &i, Guarantee::C1).await?;
    ensure_eq(
        Guarantee::C1,
        &read,
        &text("b"),
        "the bytes created after the delete",
    )
}

/// **C3**, calls made together: of several `create_bytes` of different bytes
/// under one id, exactly one returns `Created`, the others return
/// `AlreadyExists`, and what is stored is what the one that created passed.
///
/// KNOWN LIMITATION: [`MemoryLocation`] cannot interleave the calls, so for it
/// this checks only that the results agree (crate doc).
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn c3_concurrent_creates_have_one_winner<L: AsideRead>(location: &L) -> Checked {
    let i = id(1);
    let [one, two, three, four] = [text("one"), text("two"), text("three"), text("four")];
    let (a, b, c, d) = tokio::join!(
        location.create_bytes(&i, one.clone()),
        location.create_bytes(&i, two.clone()),
        location.create_bytes(&i, three.clone()),
        location.create_bytes(&i, four.clone()),
    );
    let mut answers = Vec::new();
    let mut winners = Vec::new();
    for (content, result) in [&one, &two, &three, &four].into_iter().zip([a, b, c, d]) {
        let answer = result.map_err(failed("create_bytes"))?;
        if answer == Created::Created {
            winners.push(content);
        }
        answers.push(answer);
    }
    let [winner] = winners.as_slice() else {
        return Err(broken(
            Guarantee::C3,
            format!(
                "one call answers Created, and {} did: {answers:?}",
                winners.len()
            ),
        ));
    };
    let (read, _) = held(location, &i, Guarantee::C1).await?;
    ensure_eq(
        Guarantee::C2,
        &read,
        *winner,
        "what is stored is what the call that created passed",
    )
}

/// **C4**: `create_bytes` does not look at the bytes. Bytes that are empty, that
/// are not text, and that do not hash to the id they are stored under, are
/// stored as they are.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn c4_the_content_is_not_looked_at<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::C4;
    let every_byte: Bytes = (0..=255u8).collect::<Vec<u8>>().into();
    let cases = [
        (id(1), Bytes::new()),
        (id(2), every_byte),
        (id(3), text("not the content that id(3) is the hash of")),
    ];
    for (i, content) in cases {
        let created = create(location, &i, &content).await?;
        ensure_eq(
            C4,
            &created,
            &Created::Created,
            "create_bytes of bytes of any kind",
        )?;
        let (read, _) = held(location, &i, C4).await?;
        ensure_eq(C4, &read, &content, "the bytes as they were given")?;
    }
    Ok(())
}

// ---- bytes, size ----

/// **B1**: the bytes and the version `bytes` returns are those of one stored
/// object: after each change of what is under the id, the bytes are the new
/// bytes and the version is not the one of the object before.
///
/// Sequential only: a read that races with a write is for the adapter's own
/// test (KNOWN LIMITATION in the crate doc).
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn b1_bytes_and_version_are_of_one_object<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::B1;
    let i = id(1);
    let first = put(location, &i, &text("first")).await?;
    let (bytes, version) = held(location, &i, B1).await?;
    ensure_eq(B1, &bytes, &text("first"), "the bytes of the object there")?;
    ensure_eq(B1, &version, &first, "the version of the object there")?;

    delete(location, &i).await?;
    let second = put(location, &i, &text("second")).await?;
    let (bytes, version) = held(location, &i, B1).await?;
    ensure_eq(
        B1,
        &bytes,
        &text("second"),
        "the bytes of the object now there",
    )?;
    ensure_eq(B1, &version, &second, "the version of the object now there")?;
    ensure_ne(
        B1,
        &version,
        &first,
        "the versions of the object now there and of the one before",
    )
}

/// **B2**: two calls of `bytes` that return the same version return the same
/// bytes, across bytes that are created, read twice, deleted and created
/// again.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn b2_the_same_version_is_the_same_bytes<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::B2;
    let i = id(1);
    let mut seen: Vec<(Version, Bytes)> = Vec::new();
    for content in [text("first"), text("second"), text("first"), text("third")] {
        put(location, &i, &content).await?;
        for _ in 0..2 {
            let (bytes, version) = held(location, &i, B2).await?;
            ensure_eq(B2, &bytes, &content, "the bytes that were created")?;
            seen.push((version, bytes));
        }
        delete(location, &i).await?;
    }
    for (version, bytes) in &seen {
        for (other_version, other_bytes) in &seen {
            if version == other_version {
                ensure_eq(B2, other_bytes, bytes, "two reads with one version")?;
            }
        }
    }
    Ok(())
}

/// **size**: `size` is the length of what `bytes` returns, and `None` when
/// there are none, before and after a delete.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn size_is_the_length_of_the_bytes<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::Size;
    let i = id(1);
    ensure_eq(Size, &size(location, &i).await?, &None, "no bytes")?;
    put(location, &i, &text("12345")).await?;
    ensure_eq(
        Size,
        &size(location, &i).await?,
        &Some(ByteSize::new(5)),
        "five bytes",
    )?;
    let empty_bytes = id(2);
    put(location, &empty_bytes, &Bytes::new()).await?;
    ensure_eq(
        Size,
        &size(location, &empty_bytes).await?,
        &Some(ByteSize::new(0)),
        "empty bytes",
    )?;
    delete(location, &i).await?;
    ensure_eq(
        Guarantee::D1,
        &size(location, &i).await?,
        &None,
        "the size of deleted bytes",
    )
}

// ---- version ----

/// **V1**, the part that can be told from outside: different content has a
/// different version, whether it is under another id or under the same id after
/// a delete.
///
/// That the same version means the same content is checked in
/// [`b2_the_same_version_is_the_same_bytes`]. That the same content may have
/// different versions is permitted, so nothing here checks it either way.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn v1_other_content_has_another_version<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::V1;
    let (a, b) = (id(1), id(2));
    let version_a = put(location, &a, &text("alpha")).await?;
    let version_b = put(location, &b, &text("beta")).await?;
    ensure_ne(
        V1,
        &version_a,
        &version_b,
        "different content under another id",
    )?;
    delete(location, &a).await?;
    let rewritten = put(location, &a, &text("gamma")).await?;
    ensure_ne(
        V1,
        &version_a,
        &rewritten,
        "different content under the same id",
    )?;
    ensure_ne(
        V1,
        &version_b,
        &rewritten,
        "different content under another id",
    )
}

/// **V3**: while the bytes under an id are not written again, `bytes` returns
/// the same version every time, whatever else is done to the place in between:
/// reads, other ids, entries, a set-aside of another id.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn v3_the_version_stays_until_written_again<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::V3;
    let i = id(1);
    let version = put(location, &i, &text("steady")).await?;
    ensure_eq(
        V3,
        &held(location, &i, V3).await?.1,
        &version,
        "the version read again",
    )?;

    let other_id = id(2);
    let other = put(location, &other_id, &text("other")).await?;
    append(location, &entry(&i, 1)?).await?;
    size(location, &i).await?;
    lists(location, &i).await?;
    move_off(location, &other_id, &other).await?;
    ensure_eq(
        V3,
        &held(location, &i, V3).await?.1,
        &version,
        "the version after other calls on other ids",
    )?;
    move_off(location, &i, &version).await
}

// ---- set_aside ----

/// **S1**, other content: bytes with another content than the one `version`
/// was read from are not taken off. The version is read, the bytes are deleted
/// and other bytes are created, and `set_aside` returns `Changed` and leaves
/// the new bytes where they are.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s1_other_content_is_not_taken_off<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::S1;
    let i = id(1);
    let read = put(location, &i, &text("read")).await?;
    delete(location, &i).await?;
    let current = put(location, &i, &text("written after")).await?;

    ensure_eq(
        S1,
        &set_aside(location, &i, &read).await?,
        &SetAsideOutcome::Changed,
        "set_aside when the id holds other content",
    )?;
    let (bytes, version) = held(location, &i, S1).await?;
    ensure_eq(
        S1,
        &bytes,
        &text("written after"),
        "the bytes written after the read",
    )?;
    ensure_eq(
        S1,
        &version,
        &current,
        "the version of the bytes written after the read",
    )?;
    ensure_eq(
        S1,
        &aside(location, &i, &read).await?,
        &None,
        "what is kept under the version that was read",
    )?;
    ensure_eq(
        S1,
        &aside(location, &i, &current).await?,
        &None,
        "what is kept under the version now there",
    )
}

/// **S1**, the same content written again: the bytes are deleted and the same
/// content is created, so there are other bytes with the content that was read.
/// The adapter may take them off or leave them. Taken off (`Moved`), they are
/// kept and `id` no longer answers them; left (`Changed`), they stay under `id`
/// and nothing is kept.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s1_the_same_content_is_taken_off_or_left<L: AsideRead>(location: &L) -> Checked {
    let i = id(1);
    let read = put(location, &i, &text("same")).await?;
    delete(location, &i).await?;
    put(location, &i, &text("same")).await?;

    match set_aside(location, &i, &read).await? {
        SetAsideOutcome::Moved => {
            ensure_eq(
                Guarantee::S2,
                &aside(location, &i, &read).await?,
                &Some(text("same")),
                "what was taken off, kept",
            )?;
            ensure(
                Guarantee::S3,
                stored(location, &i).await?.is_none(),
                "bytes that were taken off are not read",
            )
        }
        SetAsideOutcome::Changed => {
            let (bytes, _) = held(location, &i, Guarantee::S1).await?;
            ensure_eq(
                Guarantee::S1,
                &bytes,
                &text("same"),
                "the bytes left under the id",
            )?;
            ensure_eq(
                Guarantee::S1,
                &aside(location, &i, &read).await?,
                &None,
                "what is kept when nothing was taken off",
            )
        }
        SetAsideOutcome::Gone => Err(broken(
            Guarantee::S4,
            "set_aside answered Gone while the id holds bytes",
        )),
    }
}

/// **S2**: what is taken off is not deleted and not changed: it is kept whole
/// under the name made from the id and the version, and a later set-aside of
/// other bytes under the same id does not write over it.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s2_what_is_taken_off_is_kept_whole<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::S2;
    let i = id(1);
    let long: Bytes = (0..16).flat_map(|_| 0..=250u8).collect::<Vec<u8>>().into();
    let first = put(location, &i, &long).await?;
    move_off(location, &i, &first).await?;
    ensure_eq(
        S2,
        &aside(location, &i, &first).await?,
        &Some(long.clone()),
        "what was taken off, kept whole",
    )?;

    let second = put(location, &i, &text("the right bytes")).await?;
    ensure_ne(
        Guarantee::V1,
        &first,
        &second,
        "different content under the same id",
    )?;
    move_off(location, &i, &second).await?;
    ensure_eq(
        S2,
        &aside(location, &i, &first).await?,
        &Some(long),
        "the first bytes kept, after the next were set aside",
    )?;
    ensure_eq(
        S2,
        &aside(location, &i, &second).await?,
        &Some(text("the right bytes")),
        "the next bytes kept",
    )
}

/// **S3**: after `Moved`, `bytes` and `size` do not answer the bytes that were
/// taken off, and `documents` does not list the id for them. When other bytes
/// are created under the id after that, those are what is read.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s3_moved_takes_the_bytes_off_the_name<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::S3;
    let i = id(1);
    let version = put(location, &i, &text("corrupt")).await?;
    move_off(location, &i, &version).await?;
    ensure(
        S3,
        stored(location, &i).await?.is_none(),
        "bytes that were taken off are not read",
    )?;
    ensure_eq(
        S3,
        &size(location, &i).await?,
        &None,
        "the size of bytes that were taken off",
    )?;
    ensure(
        S3,
        !lists(location, &i).await?,
        "the id is not listed for bytes that were taken off",
    )?;

    let right = put(location, &i, &text("right")).await?;
    ensure_ne(
        Guarantee::V1,
        &right,
        &version,
        "different content under the same id",
    )?;
    let (bytes, _) = held(location, &i, Guarantee::C1).await?;
    ensure_eq(
        Guarantee::C1,
        &bytes,
        &text("right"),
        "the bytes created after the set-aside",
    )
}

/// **S4**: when a call took nothing off, the result says what the id holds as
/// the call returns. `Gone` when it holds nothing, and `Changed` when it holds
/// bytes of another version, whatever the content: also when the bytes of
/// `version` were taken off earlier by a call that returned `Moved`.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s4_changed_and_gone_say_what_the_name_holds<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::S4;
    let i = id(1);
    let version = put(location, &i, &text("read")).await?;

    delete(location, &i).await?;
    ensure_eq(
        S4,
        &set_aside(location, &i, &version).await?,
        &SetAsideOutcome::Gone,
        "set_aside when the id holds nothing",
    )?;

    let current = put(location, &i, &text("read")).await?;
    move_off(location, &i, &current).await?;
    ensure_eq(
        S4,
        &set_aside(location, &i, &current).await?,
        &SetAsideOutcome::Gone,
        "set_aside after an earlier call took the bytes off",
    )?;

    put(location, &i, &text("other")).await?;
    ensure_eq(
        S4,
        &set_aside(location, &i, &current).await?,
        &SetAsideOutcome::Changed,
        "set_aside when the id holds bytes of another version",
    )?;
    let (bytes, _) = held(location, &i, Guarantee::S1).await?;
    ensure_eq(
        Guarantee::S1,
        &bytes,
        &text("other"),
        "the bytes of another version, left under the id",
    )
}

/// **S5**: of several `set_aside` calls with the same id and version made
/// together, one returns `Moved`, and the others return `Gone` (the id holds
/// nothing, since nothing else was written). The bytes are kept once.
///
/// The contract says at most one returns `Moved`. That it is exactly one here
/// follows from S3: the bytes were on the id, and afterwards they are not, so a
/// call took them off.
///
/// KNOWN LIMITATION: [`MemoryLocation`] cannot interleave the calls, so for it
/// this checks only that the results agree (crate doc).
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s5_one_of_concurrent_set_asides_moves<L: AsideRead>(location: &L) -> Checked {
    let i = id(1);
    let version = put(location, &i, &text("contested")).await?;
    let (a, b, c, d) = tokio::join!(
        location.set_aside(&i, &version),
        location.set_aside(&i, &version),
        location.set_aside(&i, &version),
        location.set_aside(&i, &version),
    );
    let mut results = Vec::new();
    for result in [a, b, c, d] {
        results.push(result.map_err(failed("set_aside"))?);
    }
    let moved = results
        .iter()
        .filter(|result| **result == SetAsideOutcome::Moved)
        .count();
    ensure(
        Guarantee::S5,
        moved == 1,
        format!("one call answers Moved, and {moved} did: {results:?}"),
    )?;
    ensure(
        Guarantee::S4,
        results
            .iter()
            .all(|result| matches!(result, SetAsideOutcome::Moved | SetAsideOutcome::Gone)),
        format!("the others found nothing under the id and answer Gone: {results:?}"),
    )?;
    ensure_eq(
        Guarantee::S2,
        &aside(location, &i, &version).await?,
        &Some(text("contested")),
        "what was taken off, kept",
    )?;
    ensure(
        Guarantee::S3,
        stored(location, &i).await?.is_none(),
        "bytes that were taken off are not read",
    )
}

/// **S6**, one call at a time: whatever the result, `bytes` does not return the
/// version that was given once `set_aside` has returned `Ok`: not after
/// `Moved`, not after `Gone`, and not after `Changed`.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s6_the_name_does_not_hold_the_bytes_after_a_set_aside<L: AsideRead>(
    location: &L,
) -> Checked {
    let i = id(1);
    let version = put(location, &i, &text("read")).await?;
    let moved = set_aside(location, &i, &version).await?;
    ensure_eq(
        Guarantee::V3,
        &moved,
        &SetAsideOutcome::Moved,
        "set_aside with the version the bytes were read with",
    )?;
    clear(location, &i, &version, moved).await?;

    let gone = set_aside(location, &i, &version).await?;
    ensure_eq(
        Guarantee::S4,
        &gone,
        &SetAsideOutcome::Gone,
        "set_aside after the bytes were taken off",
    )?;
    clear(location, &i, &version, gone).await?;

    put(location, &i, &text("another")).await?;
    let changed = set_aside(location, &i, &version).await?;
    ensure_eq(
        Guarantee::S4,
        &changed,
        &SetAsideOutcome::Changed,
        "set_aside when the id holds bytes of another version",
    )?;
    clear(location, &i, &version, changed).await
}

/// **S6**, calls made together: when each `set_aside` returns, the id does not
/// hold the bytes of the version, whichever call took them off.
///
/// KNOWN LIMITATION: [`MemoryLocation`] cannot interleave the calls, so for it
/// this checks only that the results agree (crate doc).
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn s6_concurrent_set_asides_all_leave_the_name_clear<L: AsideRead>(
    location: &L,
) -> Checked {
    let i = id(1);
    let version = put(location, &i, &text("contested")).await?;
    let one = || async {
        let outcome = set_aside(location, &i, &version).await?;
        clear(location, &i, &version, outcome).await?;
        Ok::<_, Broken>(outcome)
    };
    let (a, b, c, d) = tokio::join!(one(), one(), one(), one());
    let outcomes = [a?, b?, c?, d?];
    ensure(
        Guarantee::S3,
        outcomes.contains(&SetAsideOutcome::Moved),
        format!("the bytes were on the id and are not, so a call took them off: {outcomes:?}"),
    )?;
    ensure(
        Guarantee::S3,
        stored(location, &i).await?.is_none(),
        "bytes that were taken off are not read",
    )
}

// ---- aside ----

/// **X1**: `aside` returns the bytes `set_aside` kept under the name of the id
/// and version, `None` before it and `None` for another version or another id.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn x1_aside_reads_what_was_put<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::X1;
    let i = id(1);
    let version = put(location, &i, &text("kept")).await?;
    ensure_eq(
        X1,
        &aside(location, &i, &version).await?,
        &None,
        "before a set-aside",
    )?;
    move_off(location, &i, &version).await?;
    ensure_eq(
        X1,
        &aside(location, &i, &version).await?,
        &Some(text("kept")),
        "what was put",
    )?;

    let other = put(location, &i, &text("other")).await?;
    ensure_eq(
        X1,
        &aside(location, &i, &other).await?,
        &None,
        "another version, nothing put",
    )?;
    ensure_eq(
        X1,
        &aside(location, &id(2), &version).await?,
        &None,
        "another id",
    )
}

/// **X2**: `aside` only reads. Calling it changes neither what is under the id
/// nor what is kept.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn x2_reading_aside_changes_nothing<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::X2;
    let i = id(1);
    let version = put(location, &i, &text("kept")).await?;
    move_off(location, &i, &version).await?;
    for _ in 0..3 {
        ensure_eq(
            X2,
            &aside(location, &i, &version).await?,
            &Some(text("kept")),
            "what is kept, read again",
        )?;
    }
    ensure(
        X2,
        stored(location, &i).await?.is_none(),
        "the bytes are still off the id",
    )?;
    ensure_eq(
        X2,
        &set_aside(location, &i, &version).await?,
        &SetAsideOutcome::Gone,
        "set_aside after reading what was kept",
    )?;
    let created = create(location, &i, &text("new")).await?;
    ensure_eq(
        X2,
        &created,
        &Created::Created,
        "create_bytes under the id the bytes were taken off",
    )
}

// ---- delete_bytes ----

/// **D1**: after `delete_bytes` returns `Ok`, `bytes` and `size` answer `None`
/// and `documents` does not list the id for its bytes. Bytes that
/// `set_aside` kept are not touched.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside<L: AsideRead>(
    location: &L,
) -> Checked {
    use Guarantee::D1;
    let i = id(1);
    let first = put(location, &i, &text("taken off")).await?;
    move_off(location, &i, &first).await?;
    put(location, &i, &text("deleted")).await?;
    ensure(
        Guarantee::G0,
        lists(location, &i).await?,
        "created bytes are listed",
    )?;

    delete(location, &i).await?;
    ensure(
        D1,
        stored(location, &i).await?.is_none(),
        "deleted bytes are not read",
    )?;
    ensure_eq(
        D1,
        &size(location, &i).await?,
        &None,
        "the size of deleted bytes",
    )?;
    ensure(
        D1,
        !lists(location, &i).await?,
        "the id is not listed for deleted bytes",
    )?;
    ensure_eq(
        D1,
        &aside(location, &i, &first).await?,
        &Some(text("taken off")),
        "what was set aside, after a delete",
    )
}

/// **D2**: `delete_bytes` succeeds when there are no bytes, again and again.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn d2_deleting_nothing_succeeds<L: AsideRead>(location: &L) -> Checked {
    let i = id(1);
    for _ in 0..2 {
        delete_nothing(location, &i).await?;
    }
    put(location, &i, &text("x")).await?;
    delete(location, &i).await?;
    delete_nothing(location, &i).await?;
    ensure(
        Guarantee::D1,
        stored(location, &i).await?.is_none(),
        "deleted bytes are not read",
    )
}

async fn delete_nothing<L: Location>(location: &L, id: &DocumentId) -> Checked {
    location.delete_bytes(id).await.map_err(|error| {
        broken(
            Guarantee::D2,
            format!("delete_bytes where there are no bytes returned an error: {error}"),
        )
    })
}

// ---- append ----

/// **A1**: after `append` returns `Ok`, the entry is one of the items
/// `entries` returns for its document, and the document is listed.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn a1_an_appended_entry_is_read<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::A1;
    let document = id(1);
    empty(
        items(location, &document).await?.is_empty(),
        "entries of the first id",
    )?;
    let appended = entry(&document, 1)?;
    append(location, &appended).await?;
    ensure(
        A1,
        items(location, &document)
            .await?
            .contains(&Decoded::Entry(appended)),
        "the appended entry is read",
    )?;
    ensure(
        A1,
        lists(location, &document).await?,
        "the document of an appended entry is listed",
    )
}

/// **A2**, one call at a time: `append` does not change or remove what is
/// stored, and a repeat of an entry may be stored once or twice, but the record
/// folded from the items is the same either way.
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn a2_appending_keeps_what_is_stored<L: AsideRead>(location: &L) -> Checked {
    use Guarantee::A2;
    let document = id(1);
    let (first, second, third) = (
        entry(&document, 1)?,
        entry(&document, 2)?,
        entry(&document, 3)?,
    );
    append(location, &first).await?;
    append(location, &second).await?;
    for appended in [&third, &first] {
        append(location, appended).await?;
        let read = items(location, &document).await?;
        for kept in [&first, &second] {
            ensure(
                A2,
                read.contains(&Decoded::Entry(kept.clone())),
                "an earlier entry is kept",
            )?;
        }
        ensure(
            Guarantee::A1,
            read.contains(&Decoded::Entry(appended.clone())),
            "the appended entry is read",
        )?;
    }
    let once = Record::fold(
        document.clone(),
        [&first, &second, &third].map(|kept| Decoded::Entry(kept.clone())),
    );
    let read = Record::fold(document.clone(), items(location, &document).await?);
    ensure_eq(
        A2,
        &read,
        &once,
        "the record folded from the entries, with one appended twice",
    )
}

/// **A2**, calls made together: entries appended at the same time all stay.
///
/// KNOWN LIMITATION: [`MemoryLocation`] cannot interleave the calls, so for it
/// this checks only that the results agree (crate doc).
///
/// # Errors
///
/// A [`Broken`] that names what did not hold (crate doc).
pub async fn a2_concurrent_appends_all_stay<L: AsideRead>(location: &L) -> Checked {
    let document = id(1);
    let (first, second, third, fourth) = (
        entry(&document, 1)?,
        entry(&document, 2)?,
        entry(&document, 3)?,
        entry(&document, 4)?,
    );
    let (a, b, c, d) = tokio::join!(
        location.append(&first),
        location.append(&second),
        location.append(&third),
        location.append(&fourth),
    );
    for result in [a, b, c, d] {
        result.map_err(failed("append"))?;
    }
    let read = items(location, &document).await?;
    for kept in [first, second, third, fourth] {
        ensure(
            Guarantee::A2,
            read.contains(&Decoded::Entry(kept)),
            "every entry appended at the same time stays",
        )?;
    }
    Ok(())
}
