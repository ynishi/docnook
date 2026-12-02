//! What the server is told by its environment, read as values.
//!
//! [`Config::from_vars`] takes the variables as pairs and gives a [`Config`] or the
//! first [`ConfigError`]; it reads nothing from the process, so a test passes the
//! pairs it wants and the process's own environment is never touched. `main` passes
//! the variables of the process. The variables and their defaults are the table in the
//! crate doc.
//!
//! ```text
//! (name, value) pairs ──from_vars──> Config { store, tokens, bind, limits }
//!                                      │
//!             StoreConfig { Memory | S3 | Gcs | B2 }     places::connect
//!             Limits { timeouts, body limit, memory budget, ... }
//! ```
//!
//! The name of a variable is written once, in [`Var`], and the name of a store once, in
//! [`StoreKind`]; parsing and every message of an error use them.
//!
//! A value that is empty is read as not set. A secret (the key of a B2 application) is
//! a [`Secret`], whose debug text does not show it, and no error here prints a value:
//! an error names the variable.
//!
//! # Conditions
//!
//! - `DOCNOOK_B2_WRITERS=one` is the operator's statement that no process other
//!   than this one writes under the prefix of B2 (see
//!   [`OneWriter`]). Without it a B2 store is not
//!   built ([`ConfigError::B2WritersNotDeclared`]): the adapter cannot check it, and
//!   writing it is the act of saying so.
//! - `DOCNOOK_MEMORY_BUDGET_BYTES` is at least twice `DOCNOOK_BODY_LIMIT_BYTES`
//!   ([`ConfigError::BudgetBelowTwiceBodyLimit`]): an add holds its body and what it
//!   reads back, so a body that fits the limit has to fit the budget twice, or no add
//!   of that size could be taken. It is checked in the units of 1 KiB the budget
//!   counts in (the budget rounded down, the body limit rounded up), so a budget of
//!   2000 bytes is not enough for a body limit of 1000: it holds one unit, and such a
//!   body takes one unit twice.
//! - `DOCNOOK_REQUEST_TIMEOUT_SECS`, when it is not set, is the longest an add can
//!   take: 9 times the operation timeout of the place (`DOCNOOK_STORE_OPERATION_SECS`),
//!   since an add makes at most 9 calls to the place (see the crate doc) and each may
//!   take the whole of it, plus the wait for memory (`DOCNOOK_BUDGET_WAIT_SECS`), and
//!   for a B2 store the wait for a lock of a document (`DOCNOOK_B2_LOCK_WAIT_SECS`).
//!   The time to carry the body is not in it: an operator whose bodies take long to
//!   arrive sets the variable above it.
//!
//! # Errors
//!
//! Each [`ConfigError`] is one variable, or one condition between variables; the
//! message names it. A failure is a failure to start.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use docnook_store::Timeouts;
use docnook_store::b2::OneWriter;
use docnook_store::form::{Prefix, PrefixError};
use thiserror::Error;

/// The environment variables of the server: the one place each name is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Var {
    /// Which store: see [`StoreKind`].
    Store,
    /// The file of the token table.
    Tokens,
    /// The address to listen on.
    Bind,
    /// The bucket.
    Bucket,
    /// The folder every space is kept under.
    Prefix,
    /// The endpoint of the place, when it is not the provider's own.
    Endpoint,
    /// The region.
    Region,
    /// How long one request to the place may take.
    StoreAttemptSecs,
    /// How long one call to the place may take.
    StoreOperationSecs,
    /// The id of the application key of B2.
    B2KeyId,
    /// The application key of B2 (the secret half of the B2 credential).
    B2Application,
    /// The statement that one process writes under the prefix of B2.
    B2Writers,
    /// How long a call waits for the lock of a document of B2.
    B2LockWaitSecs,
    /// How long a request may take, a verify excepted.
    RequestTimeoutSecs,
    /// How long a verify may take.
    VerifyTimeoutSecs,
    /// How long the body of a get may take to be sent.
    SendTimeoutSecs,
    /// The most bytes an add may bring.
    BodyLimitBytes,
    /// The most bytes held for documents at once.
    MemoryBudgetBytes,
    /// How long a request waits for memory.
    BudgetWaitSecs,
    /// How long running requests are waited for at shutdown.
    ShutdownGraceSecs,
}

impl Var {
    /// The name of the variable.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Store => "DOCNOOK_STORE",
            Self::Tokens => "DOCNOOK_TOKENS",
            Self::Bind => "DOCNOOK_BIND",
            Self::Bucket => "DOCNOOK_BUCKET",
            Self::Prefix => "DOCNOOK_PREFIX",
            Self::Endpoint => "DOCNOOK_ENDPOINT",
            Self::Region => "DOCNOOK_REGION",
            Self::StoreAttemptSecs => "DOCNOOK_STORE_ATTEMPT_SECS",
            Self::StoreOperationSecs => "DOCNOOK_STORE_OPERATION_SECS",
            Self::B2KeyId => "DOCNOOK_B2_KEY_ID",
            Self::B2Application => "DOCNOOK_B2_APPLICATION_KEY",
            Self::B2Writers => "DOCNOOK_B2_WRITERS",
            Self::B2LockWaitSecs => "DOCNOOK_B2_LOCK_WAIT_SECS",
            Self::RequestTimeoutSecs => "DOCNOOK_REQUEST_TIMEOUT_SECS",
            Self::VerifyTimeoutSecs => "DOCNOOK_VERIFY_TIMEOUT_SECS",
            Self::SendTimeoutSecs => "DOCNOOK_SEND_TIMEOUT_SECS",
            Self::BodyLimitBytes => "DOCNOOK_BODY_LIMIT_BYTES",
            Self::MemoryBudgetBytes => "DOCNOOK_MEMORY_BUDGET_BYTES",
            Self::BudgetWaitSecs => "DOCNOOK_BUDGET_WAIT_SECS",
            Self::ShutdownGraceSecs => "DOCNOOK_SHUTDOWN_GRACE_SECS",
        }
    }
}

impl fmt::Display for Var {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The stores a server can be configured with: the one place each name is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreKind {
    /// In memory.
    Memory,
    /// A bucket that speaks the S3 API.
    S3,
    /// A bucket of Google Cloud Storage.
    Gcs,
    /// A bucket of Backblaze B2.
    B2,
}

/// A name that is not the name of a store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("not the name of a store")]
pub struct UnknownStore;

impl StoreKind {
    /// Every store, in the order an operator is told them.
    pub const ALL: [Self; 4] = [Self::Memory, Self::S3, Self::Gcs, Self::B2];

    /// The name of the store, as `DOCNOOK_STORE` says it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::S3 => "s3",
            Self::Gcs => "gcs",
            Self::B2 => "b2",
        }
    }

    /// The names of every store, for a sentence that tells which are allowed.
    #[must_use]
    pub fn choices() -> String {
        Self::ALL
            .iter()
            .map(|kind| kind.name())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl FromStr for StoreKind {
    type Err = UnknownStore;

    fn from_str(text: &str) -> Result<Self, UnknownStore> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == text)
            .ok_or(UnknownStore)
    }
}

/// What `DOCNOOK_B2_WRITERS` has to say for a B2 store to be built.
pub const ONE_WRITER: &str = "one";

/// How many calls to the place an add makes in the longest path.
const ADD_CALLS: u64 = 9;

/// A value that is not to be shown: its debug text is `<secret>`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// The value.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<secret>")
    }
}

/// The folder every space is kept under, in a bucket: empty, or folders that end
/// with `/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root(String);

impl Root {
    /// Checks `text` as the root, adding the closing `/` when it is not empty and
    /// has none.
    ///
    /// # Errors
    ///
    /// [`PrefixError`] when it is not a prefix of a place (see [`Prefix`]).
    pub fn new(text: &str) -> Result<Self, PrefixError> {
        let normal = if text.is_empty() || text.ends_with('/') {
            text.to_owned()
        } else {
            format!("{text}/")
        };
        Prefix::new(&normal)?;
        Ok(Self(normal))
    }

    /// The root as it begins every prefix: empty, or ending with `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What every bucket of a place has: where it is and how long a call may wait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    bucket: String,
    root: Root,
    endpoint: Option<String>,
    timeouts: Timeouts,
}

impl Remote {
    /// The bucket.
    #[must_use]
    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// The folder every space is kept under.
    #[must_use]
    pub fn root(&self) -> &str {
        self.root.as_str()
    }

    /// The endpoint of the place, when it is not the provider's own.
    #[must_use]
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    /// How long a call to the place may wait.
    #[must_use]
    pub fn timeouts(&self) -> Timeouts {
        self.timeouts
    }
}

/// Where the spaces are kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreConfig {
    /// In memory, for tests and for trying the server out. Nothing outlives the
    /// process.
    Memory,
    /// A bucket that speaks the S3 API. Credentials are the SDK's own.
    S3 {
        /// The bucket.
        remote: Remote,
        /// The region.
        region: String,
    },
    /// A bucket of Google Cloud Storage. Credentials are the application default
    /// ones.
    Gcs {
        /// The bucket.
        remote: Remote,
    },
    /// A bucket of Backblaze B2.
    B2 {
        /// The bucket.
        remote: Remote,
        /// The region.
        region: String,
        /// The id of the application key.
        key_id: Secret,
        /// The application key.
        application_key: Secret,
        /// How long a call waits for the lock of a document.
        lock_wait: Duration,
        /// The operator's statement that this is the only process that writes.
        writers: OneWriter,
    },
}

/// How much the server holds and how long it waits, in one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// How long a request may take, `verify` excepted.
    pub request_timeout: Duration,
    /// How long a verify may take.
    pub verify_timeout: Duration,
    /// How long the body of a get may take to be sent.
    pub send_timeout: Duration,
    /// How long running requests are waited for at shutdown.
    pub shutdown_grace: Duration,
    /// The most bytes an add may bring.
    pub body_limit: u64,
    /// The most bytes the server holds for documents at once.
    pub memory_budget: u64,
    /// How long a request waits for memory before it is told to come back.
    pub budget_wait: Duration,
}

/// What the server is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Where the spaces are kept.
    pub store: StoreConfig,
    /// The file of the token table.
    pub tokens: PathBuf,
    /// The address the server listens on.
    pub bind: SocketAddr,
    /// What the server holds and how long it waits.
    pub limits: Limits,
}

/// One variable that is wrong, or one condition between variables that does not
/// hold. The message names the variable and never its value.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ConfigError {
    /// `DOCNOOK_STORE` is not set.
    #[error("{} is not set: one of {}", Var::Store, StoreKind::choices())]
    StoreMissing,
    /// `DOCNOOK_STORE` is not one of the stores.
    #[error("{} is not one of {}", Var::Store, StoreKind::choices())]
    StoreUnknown,
    /// `DOCNOOK_BUCKET` is not set, and the store needs it.
    #[error("{} is not set", Var::Bucket)]
    BucketMissing,
    /// `DOCNOOK_PREFIX` is not a prefix of a place.
    #[error("{} is not a prefix: {}", Var::Prefix, .0)]
    PrefixInvalid(PrefixError),
    /// `DOCNOOK_REGION` is not set, and the store needs it.
    #[error("{} is not set", Var::Region)]
    RegionMissing,
    /// `DOCNOOK_B2_KEY_ID` is not set.
    #[error("{} is not set", Var::B2KeyId)]
    B2KeyIdMissing,
    /// `DOCNOOK_B2_APPLICATION_KEY` is not set.
    #[error("{} is not set", Var::B2Application)]
    B2ApplicationKeyMissing,
    /// `DOCNOOK_B2_WRITERS` is not `one`.
    #[error(
        "{} is not `{}`: B2 is run with one writing process, and the operator says so",
        Var::B2Writers,
        ONE_WRITER
    )]
    B2WritersNotDeclared,
    /// `DOCNOOK_TOKENS` is not set.
    #[error("{} is not set: the file of the token table", Var::Tokens)]
    TokensMissing,
    /// `DOCNOOK_BIND` is not an address and a port.
    #[error("{} is not an address and a port, such as {}", Var::Bind, DEFAULT_BIND)]
    BindInvalid,
    /// `DOCNOOK_STORE_ATTEMPT_SECS` is not a whole number of seconds above 0.
    #[error("{} is not a whole number of seconds above 0", Var::StoreAttemptSecs)]
    AttemptSecsInvalid,
    /// `DOCNOOK_STORE_OPERATION_SECS` is not a whole number of seconds above 0.
    #[error("{} is not a whole number of seconds above 0", Var::StoreOperationSecs)]
    OperationSecsInvalid,
    /// `DOCNOOK_B2_LOCK_WAIT_SECS` is not a whole number of seconds above 0.
    #[error("{} is not a whole number of seconds above 0", Var::B2LockWaitSecs)]
    LockWaitSecsInvalid,
    /// `DOCNOOK_REQUEST_TIMEOUT_SECS` is not a whole number of seconds above 0.
    #[error("{} is not a whole number of seconds above 0", Var::RequestTimeoutSecs)]
    RequestTimeoutSecsInvalid,
    /// `DOCNOOK_VERIFY_TIMEOUT_SECS` is not a whole number of seconds above 0.
    #[error("{} is not a whole number of seconds above 0", Var::VerifyTimeoutSecs)]
    VerifyTimeoutSecsInvalid,
    /// `DOCNOOK_SEND_TIMEOUT_SECS` is not a whole number of seconds above 0.
    #[error("{} is not a whole number of seconds above 0", Var::SendTimeoutSecs)]
    SendTimeoutSecsInvalid,
    /// `DOCNOOK_SHUTDOWN_GRACE_SECS` is not a whole number of seconds.
    #[error("{} is not a whole number of seconds", Var::ShutdownGraceSecs)]
    ShutdownGraceSecsInvalid,
    /// `DOCNOOK_BUDGET_WAIT_SECS` is not a whole number of seconds.
    #[error("{} is not a whole number of seconds", Var::BudgetWaitSecs)]
    BudgetWaitSecsInvalid,
    /// `DOCNOOK_BODY_LIMIT_BYTES` is not a whole number of bytes above 0.
    #[error("{} is not a whole number of bytes above 0", Var::BodyLimitBytes)]
    BodyLimitInvalid,
    /// `DOCNOOK_MEMORY_BUDGET_BYTES` is not a whole number of bytes above 0.
    #[error("{} is not a whole number of bytes above 0", Var::MemoryBudgetBytes)]
    MemoryBudgetInvalid,
    /// The memory budget is below twice the body limit.
    #[error(
        "{} ({budget}) is below twice {} ({body_limit})",
        Var::MemoryBudgetBytes,
        Var::BodyLimitBytes
    )]
    BudgetBelowTwiceBodyLimit {
        /// The memory budget.
        budget: u64,
        /// The body limit.
        body_limit: u64,
    },
}

/// The address the server listens on when `DOCNOOK_BIND` does not say.
const DEFAULT_BIND: &str = "127.0.0.1:8080";

/// The variables, looked up by name; an empty value is not set.
struct Vars(std::collections::HashMap<String, String>);

impl Vars {
    fn get(&self, var: Var) -> Option<&str> {
        self.0
            .get(var.name())
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    /// A whole number, or `default` when the variable is not set; `None` when it is
    /// set and is not one, or is 0 where 0 is not allowed.
    fn number(&self, var: Var, default: u64, zero_allowed: bool) -> Option<u64> {
        match self.get(var) {
            None => Some(default),
            Some(text) => text
                .parse::<u64>()
                .ok()
                .filter(|&number| zero_allowed || number > 0),
        }
    }

    fn seconds(&self, var: Var, default: u64, zero_allowed: bool) -> Option<Duration> {
        self.number(var, default, zero_allowed)
            .map(Duration::from_secs)
    }
}

impl Config {
    /// Reads the configuration from `vars`, pairs of a name and a value.
    ///
    /// # Errors
    ///
    /// A [`ConfigError`]: the first one found. Which of them comes first when
    /// several variables are wrong is not promised.
    pub fn from_vars<I, K, V>(vars: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let vars = Vars(
            vars.into_iter()
                .map(|(name, value)| (name.as_ref().to_owned(), value.as_ref().to_owned()))
                .collect(),
        );

        let timeouts = Timeouts::new(
            vars.seconds(Var::StoreAttemptSecs, 30, false)
                .ok_or(ConfigError::AttemptSecsInvalid)?,
            vars.seconds(Var::StoreOperationSecs, 120, false)
                .ok_or(ConfigError::OperationSecsInvalid)?,
        );
        let store = store(&vars, timeouts)?;

        let tokens = vars
            .get(Var::Tokens)
            .map(PathBuf::from)
            .ok_or(ConfigError::TokensMissing)?;
        let bind = vars
            .get(Var::Bind)
            .unwrap_or(DEFAULT_BIND)
            .parse::<SocketAddr>()
            .map_err(|_| ConfigError::BindInvalid)?;

        let body_limit = vars
            .number(Var::BodyLimitBytes, 256 * 1024 * 1024, false)
            .ok_or(ConfigError::BodyLimitInvalid)?;
        let memory_budget = vars
            .number(Var::MemoryBudgetBytes, 1024 * 1024 * 1024, false)
            .ok_or(ConfigError::MemoryBudgetInvalid)?;
        // The budget counts in whole units of 1 KiB, itself rounded down and a size
        // rounded up (see `budget`), so the condition is checked in those units: a
        // budget that met it only in bytes would refuse an add at the body limit.
        const UNIT: u64 = 1024;
        if body_limit
            .div_ceil(UNIT)
            .checked_mul(2)
            .is_none_or(|twice| memory_budget / UNIT < twice)
        {
            return Err(ConfigError::BudgetBelowTwiceBodyLimit {
                budget: memory_budget,
                body_limit,
            });
        }
        let budget_wait = vars
            .seconds(Var::BudgetWaitSecs, 10, true)
            .ok_or(ConfigError::BudgetWaitSecsInvalid)?;
        // The longest an add can take: 9 calls to the place, each of which may take the
        // whole of the operation timeout (see the crate doc), the wait for memory, and
        // for B2 the wait for the lock of a document. A request is given that when it
        // is not told otherwise.
        let lock_wait = match &store {
            StoreConfig::B2 { lock_wait, .. } => *lock_wait,
            StoreConfig::Memory | StoreConfig::S3 { .. } | StoreConfig::Gcs { .. } => {
                Duration::ZERO
            }
        };
        let add_worst_case = timeouts
            .operation()
            .as_secs()
            .saturating_mul(ADD_CALLS)
            .saturating_add(budget_wait.as_secs())
            .saturating_add(lock_wait.as_secs());
        let limits = Limits {
            request_timeout: vars
                .seconds(Var::RequestTimeoutSecs, add_worst_case, false)
                .ok_or(ConfigError::RequestTimeoutSecsInvalid)?,
            verify_timeout: vars
                .seconds(Var::VerifyTimeoutSecs, 3600, false)
                .ok_or(ConfigError::VerifyTimeoutSecsInvalid)?,
            send_timeout: vars
                .seconds(Var::SendTimeoutSecs, 600, false)
                .ok_or(ConfigError::SendTimeoutSecsInvalid)?,
            shutdown_grace: vars
                .seconds(Var::ShutdownGraceSecs, 20, true)
                .ok_or(ConfigError::ShutdownGraceSecsInvalid)?,
            body_limit,
            memory_budget,
            budget_wait,
        };
        Ok(Self {
            store,
            tokens,
            bind,
            limits,
        })
    }
}

fn remote(vars: &Vars, timeouts: Timeouts) -> Result<Remote, ConfigError> {
    let bucket = vars
        .get(Var::Bucket)
        .ok_or(ConfigError::BucketMissing)?
        .to_owned();
    let root =
        Root::new(vars.get(Var::Prefix).unwrap_or_default()).map_err(ConfigError::PrefixInvalid)?;
    Ok(Remote {
        bucket,
        root,
        endpoint: vars.get(Var::Endpoint).map(str::to_owned),
        timeouts,
    })
}

fn region(vars: &Vars) -> Result<String, ConfigError> {
    vars.get(Var::Region)
        .map(str::to_owned)
        .ok_or(ConfigError::RegionMissing)
}

fn store(vars: &Vars, timeouts: Timeouts) -> Result<StoreConfig, ConfigError> {
    let kind = vars
        .get(Var::Store)
        .ok_or(ConfigError::StoreMissing)?
        .parse::<StoreKind>()
        .map_err(|_| ConfigError::StoreUnknown)?;
    match kind {
        StoreKind::Memory => Ok(StoreConfig::Memory),
        StoreKind::S3 => Ok(StoreConfig::S3 {
            remote: remote(vars, timeouts)?,
            region: region(vars)?,
        }),
        StoreKind::Gcs => Ok(StoreConfig::Gcs {
            remote: remote(vars, timeouts)?,
        }),
        StoreKind::B2 => {
            let remote = remote(vars, timeouts)?;
            let region = region(vars)?;
            let key_id = vars.get(Var::B2KeyId).ok_or(ConfigError::B2KeyIdMissing)?;
            let application_key = vars
                .get(Var::B2Application)
                .ok_or(ConfigError::B2ApplicationKeyMissing)?;
            let writers = match vars.get(Var::B2Writers) {
                Some(ONE_WRITER) => OneWriter,
                _ => return Err(ConfigError::B2WritersNotDeclared),
            };
            let lock_wait = vars
                .seconds(Var::B2LockWaitSecs, 120, false)
                .ok_or(ConfigError::LockWaitSecsInvalid)?;
            Ok(StoreConfig::B2 {
                remote,
                region,
                key_id: Secret(key_id.to_owned()),
                application_key: Secret(application_key.to_owned()),
                lock_wait,
                writers,
            })
        }
    }
}
