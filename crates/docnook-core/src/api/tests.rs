//! The round trip of the shapes: a value of the domain to its shape, to JSON, to its
//! shape and back to the value, with what must not be lost kept: the difference
//! between the cases of a sum, and the unknown and unreadable parts of a partial
//! record.

use bytes::Bytes;

use super::*;
use crate::app::{Fetched, Removed};
use crate::domain::{
    Actor, Addition, ByteSize, Completeness, Decoded, DocumentId, Entry, EntryKind, FetchedUrl,
    FileName, IdError, Level, MediaType, Origin, Reason, Record, Sample, Timestamp, Tool,
    UnknownKind, Unreadable, UnreadableWhy, Uri,
};

fn id(n: u8) -> DocumentId {
    DocumentId::from_bytes([n; 32])
}

fn actor(name: &str) -> Actor {
    Actor::new(name).expect("valid actor")
}

fn uri(text: &str) -> Uri {
    Uri::new(text).expect("valid uri")
}

fn addition(size: u64) -> Addition {
    Addition::new(
        ByteSize::new(size),
        MediaType::new("text/plain").expect("valid media type"),
        Some(FileName::new("a.txt").expect("valid file name")),
    )
}

fn entry(document: u8, ms: i64, who: &str, kind: EntryKind) -> Entry {
    Entry::new(
        id(document),
        Timestamp::from_unix_millis(ms),
        actor(who),
        kind,
    )
    .expect("a well formed entry")
}

fn every_origin() -> Vec<Origin> {
    vec![
        Origin::ByHand,
        Origin::Fetched {
            url: FetchedUrl::new("https://example.org/a?b=c").expect("valid url"),
            retrieved_at: Timestamp::from_unix_millis(1_700_000_000_000),
        },
        Origin::Derived {
            from: id(9),
            tool: Tool::new("extract", "1.2").expect("valid tool"),
        },
    ]
}

/// One entry of every kind, about document 1, and a few that are not entries.
fn every_kind_of_entry() -> Vec<Entry> {
    let mut entries = vec![
        entry(1, 1, "a", EntryKind::Added(addition(5))),
        entry(
            1,
            5,
            "a",
            EntryKind::LinkAdded(uri("https://example.org/x")),
        ),
        entry(
            1,
            6,
            "a",
            EntryKind::LinkRemoved(uri("https://example.org/x")),
        ),
        entry(
            1,
            7,
            "a",
            EntryKind::Removed(Reason::new("gone\nfor good").expect("valid reason")),
        ),
        entry(1, 8, "a", EntryKind::SetAside { actual: id(7) }),
        entry(
            1,
            9,
            "a",
            EntryKind::Unknown {
                kind: UnknownKind::new("future").expect("valid kind"),
                payload: vec![0, 255, 1, 128],
            },
        ),
    ];
    for (n, origin) in every_origin().into_iter().enumerate() {
        let at = 2 + i64::try_from(n).expect("small");
        entries.push(entry(1, at, "a", EntryKind::Origin(origin)));
    }
    entries
}

fn partial_record() -> Record {
    let mut items: Vec<Decoded> = every_kind_of_entry()
        .into_iter()
        .map(Decoded::Entry)
        .collect();
    // Another add that states another size, and an entry about another document.
    items.push(Decoded::Entry(entry(
        1,
        10,
        "b",
        EntryKind::Added(addition(6)),
    )));
    items.push(Decoded::Entry(entry(
        2,
        1,
        "a",
        EntryKind::Added(addition(1)),
    )));
    items.push(Decoded::Unreadable(Unreadable::new(
        vec![0, 1, 2, 255],
        UnreadableWhy::Undecodable,
    )));
    items.push(Decoded::Unreadable(Unreadable::new(
        b"{\"form\":1}".to_vec(),
        UnreadableWhy::Id(IdError::WrongLength { found: 3 }),
    )));
    Record::fold(id(1), items)
}

fn through_json<T>(value: &T) -> (String, T)
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let text = serde_json::to_string(value).expect("serialises");
    let back = serde_json::from_str(&text).expect("deserialises");
    (text, back)
}

#[test]
fn a_partial_record_keeps_what_it_could_not_read_through_json() {
    let record = partial_record();
    assert_eq!(record.completeness(), Completeness::Partial);

    let dto = from_domain::record(&record);
    let (_, back) = through_json(&dto);
    assert_eq!(back, dto);
    assert_eq!(back.completeness, CompletenessDto::Partial);

    // The entries of an unknown kind come back as the entries they were.
    assert_eq!(back.unknown.len(), record.unknown().len());
    assert!(!back.unknown.is_empty());
    for (shape, original) in back.unknown.iter().zip(record.unknown()) {
        let rebuilt = parse::unknown(record.document(), shape).expect("parses");
        assert_eq!(&rebuilt, original);
    }

    // The unreadable items come back as the bytes they were stored as, and say
    // which family of reason they had.
    assert_eq!(back.unreadable.len(), record.unreadable().len());
    assert!(!back.unreadable.is_empty());
    for (shape, original) in back.unreadable.iter().zip(record.unreadable()) {
        assert_eq!(
            parse::unreadable_raw(shape).expect("base64"),
            original.raw()
        );
        assert_eq!(shape.why, from_domain::why(original.why()));
    }
    let whys: Vec<WhyDto> = back.unreadable.iter().map(|item| item.why).collect();
    assert!(whys.contains(&WhyDto::Undecodable));
    assert!(whys.contains(&WhyDto::Id));
}

#[test]
fn the_parts_of_a_record_rebuild_the_values_they_came_from() {
    let record = partial_record();
    let (_, back) = through_json(&from_domain::record(&record));

    for (shape, original) in back.additions.iter().zip(record.additions()) {
        assert_eq!(
            &parse::addition(&shape.value).expect("parses"),
            original.value()
        );
        assert_eq!(shape.at, original.at().unix_millis());
        assert_eq!(shape.actor, original.actor().as_str());
    }
    assert_eq!(back.origins.len(), 3);
    for (shape, original) in back.origins.iter().zip(record.origins()) {
        assert_eq!(
            &parse::origin(&shape.value).expect("parses"),
            original.value()
        );
    }
    let links: Vec<String> = record
        .links()
        .iter()
        .map(|uri| uri.as_str().to_owned())
        .collect();
    assert_eq!(back.links, links);
    assert_eq!(back.document, id(1).to_string());
    assert_eq!(back.last_at, record.last_at().map(Timestamp::unix_millis));
    // The foreign entry and the size that disagrees are conflicts, kept whole.
    assert_eq!(back.conflicts.len(), record.conflicts().len());
    assert_eq!(back.conflicts.len(), 2);
    for (shape, original) in back.conflicts.iter().zip(record.conflicts()) {
        match (shape, original) {
            (ConflictDto::Foreign { entry }, crate::domain::Conflict::Foreign(found))
            | (
                ConflictDto::SizeDisagrees { entry, .. },
                crate::domain::Conflict::SizeDisagrees { entry: found, .. },
            ) => assert_eq!(&parse::entry(entry).expect("parses"), found),
            other => panic!("the cases of a conflict were mixed up: {other:?}"),
        }
    }
}

#[test]
fn every_kind_of_entry_survives_json() {
    for original in every_kind_of_entry() {
        let dto = from_domain::entry(&original);
        let (text, back) = through_json(&dto);
        assert_eq!(back, dto, "{text}");
        assert_eq!(parse::entry(&back).expect("parses"), original, "{text}");
    }
}

#[test]
fn the_names_of_the_kinds_of_origin_are_the_tags_of_the_json() {
    let shapes: Vec<OriginDto> = every_origin().iter().map(from_domain::origin).collect();
    assert_eq!(shapes.len(), OriginKindDto::ALL.len());
    for shape in shapes {
        let (text, _) = through_json(&shape);
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        let kind = shape.kind();
        assert_eq!(value["kind"], kind.as_str());
        assert_eq!(kind.as_str().parse::<OriginKindDto>(), Ok(kind));
    }
    assert_eq!("guessed".parse::<OriginKindDto>(), Err(UnknownOriginKind));
    assert_eq!(OriginKindDto::choices(), "by_hand, fetched, derived");
}

#[test]
fn the_cases_of_a_sum_stay_apart_in_the_json() {
    let kinds: Vec<String> = every_kind_of_entry()
        .iter()
        .map(|found| {
            let (text, _) = through_json(&from_domain::entry(found));
            let value: serde_json::Value = serde_json::from_str(&text).expect("json");
            value["kind"].as_str().expect("a kind").to_owned()
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "added",
            "link_added",
            "link_removed",
            "removed",
            "set_aside",
            "unknown",
            "origin",
            "origin",
            "origin"
        ]
    );

    // Content: the same entries read as each of the states.
    let stored = Record::fold(
        id(1),
        [Decoded::Entry(entry(
            1,
            1,
            "a",
            EntryKind::Added(addition(5)),
        ))],
    );
    let removed = Record::fold(
        id(1),
        [
            Decoded::Entry(entry(1, 1, "a", EntryKind::Added(addition(5)))),
            Decoded::Entry(entry(
                1,
                2,
                "a",
                EntryKind::Removed(Reason::new("r").expect("reason")),
            )),
        ],
    );
    let set_aside = Record::fold(
        id(1),
        [
            Decoded::Entry(entry(1, 1, "a", EntryKind::Added(addition(5)))),
            Decoded::Entry(entry(1, 2, "a", EntryKind::SetAside { actual: id(3) })),
        ],
    );
    let absent = Record::fold(id(1), []);
    let tags: Vec<String> = [&absent, &stored, &removed, &set_aside]
        .iter()
        .map(|record| {
            let (text, back) = through_json(&from_domain::record(record));
            let value: serde_json::Value = serde_json::from_str(&text).expect("json");
            assert_eq!(back.completeness, CompletenessDto::Complete);
            value["content"]["kind"]
                .as_str()
                .expect("a kind")
                .to_owned()
        })
        .collect();
    assert_eq!(tags, ["absent", "stored", "removed", "set_aside"]);
}

#[test]
fn what_a_get_found_is_told_apart_in_the_json() {
    let recorded = Record::fold(
        id(1),
        [Decoded::Entry(entry(
            1,
            1,
            "a",
            EntryKind::Added(addition(5)),
        ))],
    );
    let crate::domain::Content::Stored(stored) = recorded.content().clone() else {
        panic!("the record says stored");
    };
    let shapes = [
        from_domain::fetched(&Fetched::Bytes {
            bytes: Bytes::from_static(b"abc"),
            added: stored.clone(),
        }),
        from_domain::fetched(&Fetched::NotStored(recorded.content().clone())),
        from_domain::fetched(&Fetched::Missing(stored.clone())),
        from_domain::fetched(&Fetched::Corrupt(stored)),
    ];
    let tags: Vec<String> = shapes
        .iter()
        .map(|shape| {
            let (text, back) = through_json(shape);
            assert_eq!(&back, shape);
            let value: serde_json::Value = serde_json::from_str(&text).expect("json");
            value["kind"].as_str().expect("a kind").to_owned()
        })
        .collect();
    assert_eq!(tags, ["bytes", "not_stored", "missing", "corrupt"]);
    let FetchedDto::Bytes { size, added } = &shapes[0] else {
        panic!("bytes");
    };
    assert_eq!(*size, 3);
    assert_eq!(added.value.media_type, "text/plain");

    let removals = [
        from_domain::removed(&Removed::Removed(recorded.clone())),
        from_domain::removed(&Removed::Completed(recorded.clone())),
        from_domain::removed(&Removed::NothingToRemove(recorded)),
    ];
    let tags: Vec<String> = removals
        .iter()
        .map(|shape| {
            let (text, back) = through_json(shape);
            assert_eq!(&back, shape);
            let value: serde_json::Value = serde_json::from_str(&text).expect("json");
            value["kind"].as_str().expect("a kind").to_owned()
        })
        .collect();
    assert_eq!(tags, ["removed", "completed", "nothing_to_remove"]);
}

#[test]
fn a_level_survives_json_and_a_bad_sample_is_refused() {
    for level in [
        Level::Exists,
        Level::Content,
        Level::Sample(Sample::new(1, 4).expect("one part of four")),
    ] {
        let dto = from_domain::level(&level);
        let (_, back) = through_json(&dto);
        assert_eq!(parse::level(&back).expect("parses"), level);
    }
    assert!(matches!(
        parse::level(&LevelDto::Sample { part: 4, of: 4 }),
        Err(ParseError::Sample(_))
    ));
    assert!(matches!(
        parse::level(&LevelDto::Sample { part: 0, of: 0 }),
        Err(ParseError::Sample(_))
    ));
}

#[test]
fn a_verify_request_says_no_set_aside_when_it_does_not_say() {
    let request: VerifyRequestDto =
        serde_json::from_str(r#"{"level":{"kind":"exists"}}"#).expect("parses");
    assert_eq!(
        parse::verify_request(&request).expect("parses"),
        (Level::Exists, false)
    );
    let request: VerifyRequestDto =
        serde_json::from_str(r#"{"level":{"kind":"sample","part":0,"of":2},"set_aside":true}"#)
            .expect("parses");
    let (level, set_aside) = parse::verify_request(&request).expect("parses");
    assert_eq!(level, Level::Sample(Sample::new(0, 2).expect("sample")));
    assert!(set_aside);
    assert!(serde_json::from_str::<VerifyRequestDto>(r#"{"level":{"kind":"deep"}}"#).is_err());
}

#[test]
fn a_shape_that_breaks_a_rule_is_refused_by_the_rule() {
    assert!(matches!(
        parse::document_id("sha256:abc"),
        Err(ParseError::Id(IdError::WrongLength { found: 3 }))
    ));
    assert!(matches!(parse::uri("no scheme"), Err(ParseError::Value(_))));
    assert!(matches!(
        parse::addition(&AdditionDto {
            size: 1,
            media_type: "text".to_owned(),
            file_name: None
        }),
        Err(ParseError::Value(_))
    ));
    let derived_from_itself = EntryDto {
        document: id(1).to_string(),
        at: 1,
        actor: "a".to_owned(),
        kind: EntryKindDto::Origin {
            origin: OriginDto::Derived {
                from: id(1).to_string(),
                tool: "t".to_owned(),
                version: "1".to_owned(),
            },
        },
    };
    assert!(matches!(
        parse::entry(&derived_from_itself),
        Err(ParseError::Entry(_))
    ));
    assert!(matches!(
        parse::unreadable_raw(&UnreadableDto {
            raw: "not base64!".to_owned(),
            why: WhyDto::Undecodable
        }),
        Err(ParseError::Base64 { what: "raw" })
    ));
}

fn complete_record() -> Record {
    Record::fold(
        id(1),
        [Decoded::Entry(entry(
            1,
            1,
            "a",
            EntryKind::Added(addition(5)),
        ))],
    )
}

#[test]
fn parse_completeness_is_the_inverse_of_the_mapping_of_the_domain() {
    for record in [complete_record(), partial_record()] {
        let shape = from_domain::summary(&record).completeness;
        assert_eq!(parse::completeness(shape), record.completeness());
        assert_eq!(shape, from_domain::record(&record).completeness);
    }
    assert_eq!(
        parse::completeness(CompletenessDto::Complete),
        Completeness::Complete
    );
    assert_eq!(
        parse::completeness(CompletenessDto::Partial),
        Completeness::Partial
    );
}

#[test]
fn a_summary_has_the_fields_of_the_record_it_is_made_from() {
    let record = partial_record();
    let full = from_domain::record(&record);
    let summary = from_domain::summary(&record);
    assert_eq!(summary.document, full.document);
    assert_eq!(summary.content, full.content);
    assert_eq!(summary.conflicts, full.conflicts);
    assert!(!summary.conflicts.is_empty());
    assert_eq!(summary.completeness, CompletenessDto::Partial);
    assert_eq!(summary.last_at, full.last_at);
    assert_eq!(summary.unknown, full.unknown);
    assert!(!summary.unknown.is_empty());
    assert_eq!(summary.unreadable, full.unreadable);
    assert!(!summary.unreadable.is_empty());

    let complete = from_domain::summary(&complete_record());
    assert_eq!(complete.completeness, CompletenessDto::Complete);
    assert!(complete.unknown.is_empty() && complete.unreadable.is_empty());
    assert!(matches!(complete.content, ContentDto::Stored(_)));
}

#[test]
fn the_json_of_a_page_names_its_fields_and_tags_what_comes_next() {
    let summary = from_domain::summary(&complete_record());
    let value = serde_json::to_value(&summary).expect("serialises");
    let mut names: Vec<&str> = value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "completeness",
            "conflicts",
            "content",
            "document",
            "last_at",
            "unknown",
            "unreadable"
        ]
    );
    assert_eq!(value["completeness"], "complete");
    assert_eq!(value["content"]["kind"], "stored");

    let end = serde_json::to_value(NextDto::End).expect("serialises");
    assert_eq!(end, serde_json::json!({"kind": "end"}));
    let after = serde_json::to_value(NextDto::After {
        document: id(3).to_string(),
    })
    .expect("serialises");
    assert_eq!(
        after,
        serde_json::json!({"kind": "after", "document": id(3).to_string()})
    );

    let page = SummariesDto {
        summaries: vec![summary],
        next: NextDto::After {
            document: id(3).to_string(),
        },
    };
    let (text, back) = through_json(&page);
    assert_eq!(back, page);
    assert!(text.starts_with("{\"summaries\":["));
}
