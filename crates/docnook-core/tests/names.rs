//! The names a server writes and a client reads, defined once in `docnook_core::api`: the
//! codes of an error answer and the verdict of a report.
#![cfg(feature = "api")]

use docnook_core::api::{ErrorCodeDto, VerdictDto, from_domain, parse};
use docnook_core::app::Verdict;

/// The place of a code in `ErrorCodeDto::ALL`. Every code is listed, so a code that is added
/// stops this from compiling, and `all_lists_every_code_once` then says where it is missing.
fn place(code: ErrorCodeDto) -> usize {
    match code {
        ErrorCodeDto::Invalid => 0,
        ErrorCodeDto::Unauthorized => 1,
        ErrorCodeDto::Forbidden => 2,
        ErrorCodeDto::TooLarge => 3,
        ErrorCodeDto::SizeMismatch => 4,
        ErrorCodeDto::DigestMismatch => 5,
        ErrorCodeDto::DerivedFromItself => 6,
        ErrorCodeDto::Corrupt => 7,
        ErrorCodeDto::NotStored => 8,
        ErrorCodeDto::ReadBackMismatch => 9,
        ErrorCodeDto::StoreDenied => 10,
        ErrorCodeDto::Unavailable => 11,
        ErrorCodeDto::Busy => 12,
        ErrorCodeDto::Timeout => 13,
        ErrorCodeDto::Internal => 14,
        ErrorCodeDto::NotFound => 15,
        ErrorCodeDto::MethodNotAllowed => 16,
    }
}

#[test]
fn all_lists_every_code_once() {
    for (index, code) in ErrorCodeDto::ALL.into_iter().enumerate() {
        assert_eq!(place(code), index, "{code:?}");
    }
    // The last place is the last code, so nothing is missing at the end either.
    assert_eq!(
        ErrorCodeDto::ALL.len(),
        place(ErrorCodeDto::MethodNotAllowed) + 1
    );
}

#[test]
fn the_names_of_the_error_codes_are_the_names_serde_writes() {
    let mut seen = std::collections::BTreeSet::new();
    for code in ErrorCodeDto::ALL {
        let text = serde_json::to_string(&code).expect("serialises");
        assert_eq!(text, format!("\"{}\"", code.as_str()), "{code:?}");
        assert_eq!(
            serde_json::from_str::<ErrorCodeDto>(&text).expect("back"),
            code
        );
        assert_eq!(code.as_str().parse::<ErrorCodeDto>(), Ok(code));
        assert_eq!(code.to_string(), code.as_str());
        assert!(seen.insert(code.as_str()), "{code:?} repeats a name");
    }
    assert!("guessed".parse::<ErrorCodeDto>().is_err());
    assert!("".parse::<ErrorCodeDto>().is_err());
    // `from_domain::error` writes the name and nothing else of the code.
    let dto = from_domain::error(ErrorCodeDto::TooLarge, "too big");
    assert_eq!(
        (dto.code.as_str(), dto.message.as_str()),
        ("too_large", "too big")
    );
}

#[test]
fn the_verdict_is_a_name_and_comes_back_as_the_value() {
    for (value, shape, name) in [
        (Verdict::Clean, VerdictDto::Clean, "clean"),
        (
            Verdict::NeedsAttention,
            VerdictDto::NeedsAttention,
            "needs_attention",
        ),
    ] {
        assert_eq!(from_domain::verdict(value), shape);
        assert_eq!(parse::verdict(shape), value);
        assert_eq!(
            serde_json::to_string(&shape).expect("serialises"),
            format!("\"{name}\"")
        );
    }
}
