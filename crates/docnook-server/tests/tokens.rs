//! The token table and what a token stands for: a match, a miss, the shapes of a
//! header that are not a token, the faults of a table, and a space with no place.
//! That a grant cannot delete without asking is the `compile_fail` doctests of
//! `docnook_server::tokens`.

use std::sync::Arc;
use std::time::Duration;

use docnook_core::infra::MemoryLocation;
use docnook_server::budget::Budget;
use docnook_server::places::{AnyLocation, Space, SpaceLibrary};
use docnook_server::tokens::{
    DeletePermission, Forbidden, Refused, TokenTable, Tokens, TokensError, digest_of,
};

const ONE: &str = "one-token-0000000000000000000000000000000000";
const TWO: &str = "two-token-0000000000000000000000000000000000";

fn libraries(spaces: &[&str]) -> Vec<SpaceLibrary> {
    let budget = Arc::new(Budget::new(1024 * 1024, Duration::from_millis(10)));
    spaces
        .iter()
        .map(|name| {
            SpaceLibrary::over(
                Space::new(name).expect("a space"),
                AnyLocation::Memory(MemoryLocation::new()),
                Arc::clone(&budget),
            )
        })
        .collect()
}

fn row(token: &str, space: &str, actor: &str, delete: &str) -> String {
    format!(
        "[[token]]\ndigest = \"{}\"\nspace = \"{space}\"\nactor = \"{actor}\"\ndelete = \"{delete}\"\n",
        digest_of(token.as_bytes())
    )
}

fn tokens() -> Tokens {
    let text = format!(
        "{}\n{}",
        row(ONE, "alpha", "alice", "allowed"),
        row(TWO, "beta", "bob", "denied")
    );
    let table = TokenTable::parse(&text).expect("a valid table");
    Tokens::build(table, libraries(&["alpha", "beta"])).expect("places for every space")
}

fn header(token: &str) -> Vec<u8> {
    format!("Bearer {token}").into_bytes()
}

#[test]
fn the_digest_of_a_token_is_its_sha256_in_the_form_the_table_keeps() {
    assert_eq!(
        digest_of(b"abc"),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn a_token_that_is_in_the_table_is_its_space_its_actor_and_its_permission() {
    let tokens = tokens();
    let one = tokens.grant(Some(&header(ONE))).expect("known");
    assert_eq!(one.space().as_str(), "alpha");
    assert_eq!(one.delete_permission(), DeletePermission::Allowed);
    assert!(one.may_delete().is_ok());

    let two = tokens.grant(Some(&header(TWO))).expect("known");
    assert_eq!(two.space().as_str(), "beta");
    assert_eq!(two.delete_permission(), DeletePermission::Denied);
    assert_eq!(two.may_delete().err(), Some(Forbidden));
}

#[test]
fn the_scheme_is_not_case_sensitive_and_spaces_before_the_token_are_allowed() {
    let tokens = tokens();
    for header in [
        format!("bearer {ONE}"),
        format!("BEARER {ONE}"),
        format!("Bearer   {ONE}"),
    ] {
        assert!(tokens.grant(Some(header.as_bytes())).is_ok(), "{header}");
    }
}

#[test]
fn a_header_that_is_not_a_known_token_is_refused_in_one_of_three_ways() {
    let tokens = tokens();
    assert_eq!(tokens.grant(None).err(), Some(Refused::Missing));
    for malformed in [
        &b""[..],
        b"Bearer",
        b"Bearer ",
        b"Basic dXNlcjpwYXNz",
        b"Bearer two words",
        b"Bearer with\ttab",
        b"Bearer \xff\xfe",
        b"Token abc",
        &[b'B'; 600],
    ] {
        assert_eq!(
            tokens.grant(Some(malformed)).err(),
            Some(Refused::Malformed),
            "{malformed:?}"
        );
    }
    let too_long = format!("Bearer {}", "a".repeat(513));
    assert_eq!(
        tokens.grant(Some(too_long.as_bytes())).err(),
        Some(Refused::Malformed)
    );
    for unknown in [
        "not-a-token-of-the-table",
        &ONE[..ONE.len() - 1],
        &format!("{ONE}x"),
        &ONE.to_uppercase(),
    ] {
        assert_eq!(
            tokens.grant(Some(&header(unknown))).err(),
            Some(Refused::Unknown),
            "{unknown}"
        );
    }
}

#[test]
fn a_table_with_no_token_knows_no_one() {
    let table = TokenTable::parse("").expect("an empty table");
    assert!(table.spaces().is_empty());
    let tokens = Tokens::build(table, Vec::new()).expect("nothing to place");
    assert_eq!(
        tokens.grant(Some(&header(ONE))).err(),
        Some(Refused::Unknown)
    );
}

#[test]
fn the_spaces_of_a_table_are_each_named_once() {
    let text = format!(
        "{}\n{}\n{}",
        row(ONE, "alpha", "alice", "allowed"),
        row(TWO, "alpha", "bob", "denied"),
        row(
            "three-token-00000000000000000000000000000000",
            "beta",
            "carol",
            "denied"
        )
    );
    let table = TokenTable::parse(&text).expect("a valid table");
    let spaces: Vec<String> = table
        .spaces()
        .iter()
        .map(|space| space.as_str().to_owned())
        .collect();
    assert_eq!(spaces, ["alpha", "beta"]);
}

#[test]
fn the_same_digest_twice_is_refused_and_the_message_says_which_entries_and_not_the_digest() {
    let text = format!(
        "{}\n{}",
        row(ONE, "alpha", "alice", "allowed"),
        row(ONE, "beta", "bob", "denied")
    );
    let error = TokenTable::parse(&text).expect_err("two entries with one digest");
    assert_eq!(
        error,
        TokensError::DuplicateDigest {
            first: 1,
            second: 2
        }
    );
    assert!(!error.to_string().contains(&digest_of(ONE.as_bytes())));
}

#[test]
fn a_digest_that_is_not_a_digest_is_refused_without_printing_it() {
    for digest in [
        "sha256:abc",
        "md5:d41d8cd98f00b204e9800998ecf8427e",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "sha256:zz7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "",
    ] {
        let text = format!(
            "[[token]]\ndigest = \"{digest}\"\nspace = \"a\"\nactor = \"a\"\ndelete = \"denied\"\n"
        );
        let error = TokenTable::parse(&text).expect_err("not a digest");
        assert_eq!(error, TokensError::Digest { index: 1 }, "{digest}");
        assert!(digest.is_empty() || !error.to_string().contains(digest));
    }
}

#[test]
fn a_space_an_actor_or_a_delete_that_is_not_valid_is_refused_with_the_entry_named() {
    let digest = digest_of(ONE.as_bytes());
    let entry = |space: &str, actor: &str, delete: &str| {
        format!(
            "{}\n[[token]]\ndigest = \"{digest}\"\nspace = \"{space}\"\nactor = \"{actor}\"\ndelete = \"{delete}\"\n",
            row(TWO, "alpha", "alice", "denied")
        )
    };
    assert!(matches!(
        TokenTable::parse(&entry("Team", "a", "denied")),
        Err(TokensError::Space { index: 2, .. })
    ));
    assert!(matches!(
        TokenTable::parse(&entry("", "a", "denied")),
        Err(TokensError::Space { index: 2, .. })
    ));
    assert!(matches!(
        TokenTable::parse(&entry("a", "not valid", "denied")),
        Err(TokensError::Actor { index: 2, .. })
    ));
    assert_eq!(
        TokenTable::parse(&entry("a", "a", "yes")).err(),
        Some(TokensError::Delete { index: 2 })
    );
    assert_eq!(
        TokenTable::parse(&entry("a", "a", "Allowed")).err(),
        Some(TokensError::Delete { index: 2 })
    );
}

#[test]
fn a_table_that_is_not_the_shape_is_refused_with_a_line_and_no_text() {
    let digest = digest_of(ONE.as_bytes());
    for text in [
        "this is not toml".to_owned(),
        format!("[[token]]\ndigest = \"{digest}\"\nspace = \"a\"\nactor = \"a\"\n"),
        format!(
            "[[token]]\ndigest = \"{digest}\"\nspace = \"a\"\nactor = \"a\"\ndelete = \"denied\"\nextra = 1\n"
        ),
        "[[token]]\ndigest = 5\nspace = \"a\"\nactor = \"a\"\ndelete = \"denied\"\n".to_owned(),
        "[other]\nx = 1\n".to_owned(),
    ] {
        let error = TokenTable::parse(&text).expect_err("not the shape");
        assert!(
            matches!(error, TokensError::Shape { .. }),
            "{text}: {error}"
        );
        assert!(!error.to_string().contains(&digest), "{error}");
    }
    let TokensError::Shape { line, .. } =
        TokenTable::parse("[[token]]\ndigest = \"x\"\nspace = \"a\"\nactor = \"a\"\n\n\nbad bad\n")
            .expect_err("not toml")
    else {
        panic!("a shape error");
    };
    assert_eq!(line, 7);
}

#[test]
fn a_space_that_has_no_place_is_a_failure_to_start() {
    let text = format!(
        "{}\n{}",
        row(ONE, "alpha", "alice", "allowed"),
        row(TWO, "gamma", "bob", "denied")
    );
    let table = TokenTable::parse(&text).expect("a valid table");
    let error = Tokens::build(table, libraries(&["alpha"])).expect_err("no place for gamma");
    assert_eq!(
        error,
        TokensError::NoPlace {
            index: 2,
            space: "gamma".to_owned()
        }
    );
}
