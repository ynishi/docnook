//! `Config::from_vars`: the combinations of the variables, and the conditions between
//! them. The process's own environment is never read or written.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use docnook_server::config::{Config, ConfigError, StoreConfig};
use docnook_store::b2::OneWriter;
use docnook_store::form::PrefixError;

fn read(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
    Config::from_vars(pairs.iter().copied())
}

const MEMORY: [(&str, &str); 2] = [
    ("DOCNOOK_STORE", "memory"),
    ("DOCNOOK_TOKENS", "/tokens.toml"),
];

fn with(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    let mut pairs = MEMORY.to_vec();
    pairs.extend_from_slice(extra);
    pairs
}

#[test]
fn memory_needs_only_the_table_and_has_the_defaults() {
    let config = read(&MEMORY).expect("valid");
    assert_eq!(config.store, StoreConfig::Memory);
    assert_eq!(config.tokens, PathBuf::from("/tokens.toml"));
    assert_eq!(
        config.bind,
        "127.0.0.1:8080".parse::<SocketAddr>().expect("an address")
    );
    let limits = config.limits;
    // Nine calls to a place that takes the whole of its default operation time (120 s),
    // and the default wait for memory (10 s).
    assert_eq!(limits.request_timeout, Duration::from_secs(9 * 120 + 10));
    assert_eq!(limits.verify_timeout, Duration::from_secs(3600));
    assert_eq!(limits.send_timeout, Duration::from_secs(600));
    assert_eq!(limits.shutdown_grace, Duration::from_secs(20));
    assert_eq!(limits.body_limit, 256 * 1024 * 1024);
    assert_eq!(limits.memory_budget, 1024 * 1024 * 1024);
    assert_eq!(limits.budget_wait, Duration::from_secs(10));
}

#[test]
fn the_request_timeout_follows_the_operation_timeout_unless_it_is_set() {
    let derived = |extra: &[(&'static str, &'static str)]| {
        read(&with(extra)).expect("valid").limits.request_timeout
    };
    // 9 x the operation timeout, and the wait for memory.
    assert_eq!(derived(&[]), Duration::from_secs(1080 + 10));
    assert_eq!(
        derived(&[("DOCNOOK_STORE_OPERATION_SECS", "10")]),
        Duration::from_secs(90 + 10)
    );
    assert_eq!(
        derived(&[("DOCNOOK_STORE_OPERATION_SECS", "600")]),
        Duration::from_secs(5400 + 10)
    );
    assert_eq!(
        derived(&[
            ("DOCNOOK_STORE_OPERATION_SECS", "10"),
            ("DOCNOOK_BUDGET_WAIT_SECS", "0")
        ]),
        Duration::from_secs(90)
    );
    assert_eq!(
        derived(&[
            ("DOCNOOK_STORE_OPERATION_SECS", "10"),
            ("DOCNOOK_BUDGET_WAIT_SECS", "25")
        ]),
        Duration::from_secs(90 + 25)
    );
    // Set, it is what it was set to, whatever the operation timeout is.
    assert_eq!(
        derived(&[
            ("DOCNOOK_STORE_OPERATION_SECS", "10"),
            ("DOCNOOK_REQUEST_TIMEOUT_SECS", "7")
        ]),
        Duration::from_secs(7)
    );
    // An empty value is not set, so the derived one stands.
    assert_eq!(
        derived(&[
            ("DOCNOOK_STORE_OPERATION_SECS", "10"),
            ("DOCNOOK_REQUEST_TIMEOUT_SECS", "")
        ]),
        Duration::from_secs(90 + 10)
    );
}

#[test]
fn the_request_timeout_of_a_b2_store_also_has_the_wait_for_a_lock() {
    let timeout = |extra: &[(&'static str, &'static str)]| {
        let mut pairs = b2();
        pairs.extend_from_slice(extra);
        read(&pairs).expect("valid").limits.request_timeout
    };
    // 9 x 120 s, the wait for memory (10 s) and the wait for a lock (120 s).
    assert_eq!(timeout(&[]), Duration::from_secs(1080 + 10 + 120));
    assert_eq!(
        timeout(&[
            ("DOCNOOK_STORE_OPERATION_SECS", "10"),
            ("DOCNOOK_B2_LOCK_WAIT_SECS", "30"),
            ("DOCNOOK_BUDGET_WAIT_SECS", "5"),
        ]),
        Duration::from_secs(90 + 5 + 30)
    );
}

#[test]
fn the_names_of_the_variables_and_of_the_stores_are_defined_once_and_the_messages_use_them() {
    use docnook_server::config::{ONE_WRITER, StoreKind, Var};
    assert_eq!(Var::Store.name(), "DOCNOOK_STORE");
    assert_eq!(StoreKind::choices(), "memory, s3, gcs, b2");
    for kind in StoreKind::ALL {
        assert_eq!(kind.name().parse::<StoreKind>(), Ok(kind));
    }
    let unknown = ConfigError::StoreUnknown.to_string();
    assert!(unknown.contains(Var::Store.name()), "{unknown}");
    assert!(unknown.contains(&StoreKind::choices()), "{unknown}");
    let writers = ConfigError::B2WritersNotDeclared.to_string();
    assert!(writers.contains(Var::B2Writers.name()), "{writers}");
    assert!(writers.contains(ONE_WRITER), "{writers}");
}

#[test]
fn the_send_timeout_is_set_in_whole_seconds_above_zero() {
    let sent = |value: &'static str| {
        read(&with(&[("DOCNOOK_SEND_TIMEOUT_SECS", value)]))
            .map(|config| config.limits.send_timeout)
    };
    assert_eq!(sent("45"), Ok(Duration::from_secs(45)));
    for bad in ["0", "ten", "-1", "1.5"] {
        assert_eq!(sent(bad), Err(ConfigError::SendTimeoutSecsInvalid), "{bad}");
    }
}

#[test]
fn a_store_and_a_table_are_needed_and_the_store_is_one_of_four() {
    assert_eq!(read(&[]).err(), Some(ConfigError::StoreMissing));
    assert_eq!(
        read(&[("DOCNOOK_STORE", "memory")]).err(),
        Some(ConfigError::TokensMissing)
    );
    assert_eq!(
        read(&[("DOCNOOK_STORE", ""), ("DOCNOOK_TOKENS", "/t")]).err(),
        Some(ConfigError::StoreMissing),
        "an empty value is not set"
    );
    assert_eq!(
        read(&[("DOCNOOK_STORE", "ftp"), ("DOCNOOK_TOKENS", "/t")]).err(),
        Some(ConfigError::StoreUnknown)
    );
}

#[test]
fn s3_needs_a_bucket_and_a_region_and_normalises_the_prefix() {
    let pairs = [
        ("DOCNOOK_STORE", "s3"),
        ("DOCNOOK_TOKENS", "/t"),
        ("DOCNOOK_BUCKET", "a-bucket"),
        ("DOCNOOK_REGION", "a-region"),
        ("DOCNOOK_PREFIX", "docs/spaces"),
        ("DOCNOOK_ENDPOINT", "http://localhost:9000"),
        ("DOCNOOK_STORE_ATTEMPT_SECS", "5"),
        ("DOCNOOK_STORE_OPERATION_SECS", "15"),
    ];
    let config = read(&pairs).expect("valid");
    let StoreConfig::S3 { remote, region } = config.store else {
        panic!("an S3 store");
    };
    assert_eq!(region, "a-region");
    assert_eq!(remote.bucket(), "a-bucket");
    assert_eq!(remote.root(), "docs/spaces/");
    assert_eq!(remote.endpoint(), Some("http://localhost:9000"));
    assert_eq!(remote.timeouts().attempt(), Duration::from_secs(5));
    assert_eq!(remote.timeouts().operation(), Duration::from_secs(15));

    let without = |name: &str| -> Vec<(&str, &str)> {
        pairs
            .iter()
            .copied()
            .filter(|(key, _)| *key != name)
            .collect()
    };
    assert_eq!(
        read(&without("DOCNOOK_BUCKET")).err(),
        Some(ConfigError::BucketMissing)
    );
    assert_eq!(
        read(&without("DOCNOOK_REGION")).err(),
        Some(ConfigError::RegionMissing)
    );
    let bare = read(&without("DOCNOOK_PREFIX")).expect("valid");
    let StoreConfig::S3 { remote, .. } = bare.store else {
        panic!("an S3 store");
    };
    assert_eq!(remote.root(), "");
}

#[test]
fn a_prefix_that_is_not_a_prefix_is_refused() {
    let pairs = [
        ("DOCNOOK_STORE", "gcs"),
        ("DOCNOOK_TOKENS", "/t"),
        ("DOCNOOK_BUCKET", "b"),
    ];
    for bad in ["/leading", "a//b", "a/../b", "has space"] {
        let mut with_prefix = pairs.to_vec();
        with_prefix.push(("DOCNOOK_PREFIX", bad));
        assert!(
            matches!(read(&with_prefix), Err(ConfigError::PrefixInvalid(_))),
            "{bad}"
        );
    }
    let mut forbidden = pairs.to_vec();
    forbidden.push(("DOCNOOK_PREFIX", "a b"));
    assert_eq!(
        read(&forbidden).err(),
        Some(ConfigError::PrefixInvalid(PrefixError::Forbidden { at: 1 }))
    );
}

#[test]
fn gcs_needs_a_bucket_and_no_region() {
    let config = read(&[
        ("DOCNOOK_STORE", "gcs"),
        ("DOCNOOK_TOKENS", "/t"),
        ("DOCNOOK_BUCKET", "b"),
    ])
    .expect("valid");
    assert!(matches!(config.store, StoreConfig::Gcs { .. }));
}

fn b2() -> Vec<(&'static str, &'static str)> {
    vec![
        ("DOCNOOK_STORE", "b2"),
        ("DOCNOOK_TOKENS", "/t"),
        ("DOCNOOK_BUCKET", "b"),
        ("DOCNOOK_REGION", "r"),
        ("DOCNOOK_B2_KEY_ID", "the-key-id"),
        ("DOCNOOK_B2_APPLICATION_KEY", "the-application-key"),
        ("DOCNOOK_B2_WRITERS", "one"),
    ]
}

#[test]
fn b2_has_one_writer_only_when_the_operator_says_so() {
    let config = read(&b2()).expect("valid");
    let StoreConfig::B2 {
        region,
        lock_wait,
        writers,
        ..
    } = &config.store
    else {
        panic!("a B2 store");
    };
    assert_eq!(region, "r");
    assert_eq!(*lock_wait, Duration::from_secs(120));
    assert_eq!(*writers, OneWriter);

    let mut absent = b2();
    absent.retain(|(key, _)| *key != "DOCNOOK_B2_WRITERS");
    assert_eq!(read(&absent).err(), Some(ConfigError::B2WritersNotDeclared));
    for other in ["two", "1", "true", "ONE", ""] {
        let mut pairs = b2();
        pairs.retain(|(key, _)| *key != "DOCNOOK_B2_WRITERS");
        pairs.push(("DOCNOOK_B2_WRITERS", other));
        assert_eq!(
            read(&pairs).err(),
            Some(ConfigError::B2WritersNotDeclared),
            "{other:?}"
        );
    }
}

#[test]
fn b2_needs_its_key_and_the_secret_is_not_in_the_debug_text() {
    let mut pairs = b2();
    pairs.retain(|(key, _)| *key != "DOCNOOK_B2_KEY_ID");
    assert_eq!(read(&pairs).err(), Some(ConfigError::B2KeyIdMissing));
    let mut pairs = b2();
    pairs.retain(|(key, _)| *key != "DOCNOOK_B2_APPLICATION_KEY");
    assert_eq!(
        read(&pairs).err(),
        Some(ConfigError::B2ApplicationKeyMissing)
    );

    let config = read(&b2()).expect("valid");
    let text = format!("{config:?}");
    assert!(!text.contains("the-application-key"), "{text}");
    assert!(!text.contains("the-key-id"), "{text}");
    assert!(text.contains("<secret>"), "{text}");
}

#[test]
fn a_number_of_seconds_or_bytes_that_is_not_one_is_refused_by_name() {
    let cases: [(&str, ConfigError); 8] = [
        (
            "DOCNOOK_STORE_ATTEMPT_SECS",
            ConfigError::AttemptSecsInvalid,
        ),
        (
            "DOCNOOK_STORE_OPERATION_SECS",
            ConfigError::OperationSecsInvalid,
        ),
        (
            "DOCNOOK_REQUEST_TIMEOUT_SECS",
            ConfigError::RequestTimeoutSecsInvalid,
        ),
        (
            "DOCNOOK_VERIFY_TIMEOUT_SECS",
            ConfigError::VerifyTimeoutSecsInvalid,
        ),
        (
            "DOCNOOK_SHUTDOWN_GRACE_SECS",
            ConfigError::ShutdownGraceSecsInvalid,
        ),
        (
            "DOCNOOK_BUDGET_WAIT_SECS",
            ConfigError::BudgetWaitSecsInvalid,
        ),
        ("DOCNOOK_BODY_LIMIT_BYTES", ConfigError::BodyLimitInvalid),
        (
            "DOCNOOK_MEMORY_BUDGET_BYTES",
            ConfigError::MemoryBudgetInvalid,
        ),
    ];
    for (name, expected) in cases {
        for bad in ["ten", "-1", "1.5", "99999999999999999999999"] {
            assert_eq!(
                read(&with(&[(name, bad)])).err(),
                Some(expected.clone()),
                "{name}={bad}"
            );
        }
    }
    // A timeout of nothing is not one; a grace of nothing is, and so is a wait of nothing.
    assert_eq!(
        read(&with(&[("DOCNOOK_REQUEST_TIMEOUT_SECS", "0")])).err(),
        Some(ConfigError::RequestTimeoutSecsInvalid)
    );
    let config = read(&with(&[
        ("DOCNOOK_SHUTDOWN_GRACE_SECS", "0"),
        ("DOCNOOK_BUDGET_WAIT_SECS", "0"),
    ]))
    .expect("valid");
    assert_eq!(config.limits.shutdown_grace, Duration::ZERO);
    assert_eq!(config.limits.budget_wait, Duration::ZERO);
}

#[test]
fn the_bind_is_an_address_and_a_port() {
    assert_eq!(
        read(&with(&[("DOCNOOK_BIND", "0.0.0.0:9000")]))
            .expect("valid")
            .bind,
        "0.0.0.0:9000".parse::<SocketAddr>().expect("an address")
    );
    for bad in ["localhost", "9000", "0.0.0.0", "[::1]"] {
        assert_eq!(
            read(&with(&[("DOCNOOK_BIND", bad)])).err(),
            Some(ConfigError::BindInvalid),
            "{bad}"
        );
    }
}

#[test]
fn the_memory_budget_is_at_least_twice_the_body_limit() {
    let limits = |budget: &'static str, body: &'static str| {
        read(&with(&[
            ("DOCNOOK_MEMORY_BUDGET_BYTES", budget),
            ("DOCNOOK_BODY_LIMIT_BYTES", body),
        ]))
    };
    assert!(limits("2048", "1024").is_ok(), "exactly twice");
    assert_eq!(
        limits("2047", "1024").err(),
        Some(ConfigError::BudgetBelowTwiceBodyLimit {
            budget: 2047,
            body_limit: 1024
        })
    );
    // The budget counts whole units of 1 KiB: 2000 bytes is one unit, and a body of
    // 1000 bytes takes one unit for itself and one for what is read back.
    assert!(matches!(
        limits("2000", "1000"),
        Err(ConfigError::BudgetBelowTwiceBodyLimit { .. })
    ));
    assert!(limits("2048", "1000").is_ok(), "two units for two units");
    // Twice a body limit that does not fit a number is more than any budget.
    assert!(matches!(
        limits("18446744073709551615", "18446744073709551615"),
        Err(ConfigError::BudgetBelowTwiceBodyLimit { .. })
    ));
    // The defaults meet it, and so does raising only the budget.
    assert!(read(&MEMORY).is_ok());
    assert!(limits("1000000", "1000").is_ok());
    // Lowering only the budget below the default body limit does not.
    assert!(matches!(
        read(&with(&[("DOCNOOK_MEMORY_BUDGET_BYTES", "1000")])),
        Err(ConfigError::BudgetBelowTwiceBodyLimit { .. })
    ));
}

#[test]
fn an_error_names_the_variable_and_never_the_value() {
    let error =
        read(&with(&[("DOCNOOK_BIND", "a-value-that-is-private")])).expect_err("not an address");
    let text = error.to_string();
    assert!(text.contains("DOCNOOK_BIND"), "{text}");
    assert!(!text.contains("a-value-that-is-private"), "{text}");
}
