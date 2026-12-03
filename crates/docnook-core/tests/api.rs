//! What the shapes of `docnook_core::api` say about the results of real use cases, run
//! over the in-memory location. The round trips of the values themselves are the unit
//! tests of the module.
#![cfg(feature = "api")]

use bytes::Bytes;
use docnook_core::api::{
    AttemptDto, CompletenessDto, LineDto, NextDto, ReportDto, VerdictDto, from_domain, parse,
};
use docnook_core::app::{
    Added, BytesWrite, Library, Location, PageSize, SetAside, Start, Upload, Verdict, Wrote,
};
use docnook_core::domain::{Actor, ByteSize, DocumentId, Level, MediaType, Origin};
use docnook_core::infra::{BlockingDigester, MemoryLocation, SystemClock};

type Memory = Library<MemoryLocation, SystemClock, BlockingDigester>;

fn actor() -> Actor {
    Actor::new("someone").expect("valid actor")
}

async fn add_once(library: &Memory, bytes: &Bytes) -> Added {
    library
        .add(
            Upload::new(
                DocumentId::digest(bytes),
                ByteSize::new(u64::try_from(bytes.len()).expect("small")),
                bytes.clone(),
            ),
            MediaType::new("text/plain").expect("media type"),
            None,
            Origin::ByHand,
            actor(),
        )
        .await
        .expect("added")
}

#[tokio::test]
async fn an_add_says_what_it_wrote() {
    let library = Library::new(MemoryLocation::new(), SystemClock, BlockingDigester);
    let bytes = Bytes::from_static(b"a document");
    let first = add_once(&library, &bytes).await;
    let again = add_once(&library, &bytes).await;
    assert_eq!(
        (first.bytes(), first.wrote()),
        (BytesWrite::Written, Wrote::AdditionAndOrigin)
    );
    assert_eq!(
        (again.bytes(), again.wrote()),
        (BytesWrite::AlreadyIntact, Wrote::OriginOnly)
    );
    for (added, bytes_name, wrote_name) in [
        (&first, "written", "addition_and_origin"),
        (&again, "already_intact", "origin_only"),
    ] {
        let dto = from_domain::added(added);
        let text = serde_json::to_string(&dto).expect("serialises");
        assert_eq!(
            serde_json::from_str::<docnook_core::api::AddedDto>(&text).expect("back"),
            dto
        );
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["bytes"], bytes_name);
        assert_eq!(value["wrote"], wrote_name);
        assert_eq!(
            dto.record.completeness,
            CompletenessDto::Complete,
            "{value}"
        );
    }
    // The second add recorded another origin, and the shape shows both.
    assert_eq!(from_domain::added(&again).record.origins.len(), 2);
}

#[tokio::test]
async fn pages_of_summaries_name_each_document_and_say_what_comes_next() {
    let library = Library::new(MemoryLocation::new(), SystemClock, BlockingDigester);
    for bytes in [&b"one"[..], b"two", b"three"] {
        add_once(&library, &Bytes::copy_from_slice(bytes)).await;
    }
    let mut ids: Vec<String> = [&b"one"[..], b"two", b"three"]
        .iter()
        .map(|bytes| DocumentId::digest(bytes).to_string())
        .collect();
    ids.sort();

    let first = library
        .summaries(&Start::First, PageSize::new(2).expect("in range"))
        .await
        .expect("page");
    let dto = from_domain::summaries(&first);
    let listed: Vec<&str> = dto.summaries.iter().map(|s| s.document.as_str()).collect();
    assert_eq!(listed, [ids[0].as_str(), ids[1].as_str()]);
    assert_eq!(
        dto.next,
        NextDto::After {
            document: ids[1].clone()
        }
    );
    let value = serde_json::to_value(&dto).expect("serialises");
    assert_eq!(value["next"]["kind"], "after");
    assert_eq!(value["next"]["document"], ids[1].as_str());
    assert_eq!(value["summaries"][0]["content"]["kind"], "stored");
    assert_eq!(value["summaries"][0]["completeness"], "complete");

    let last = library
        .summaries(
            &Start::After(parse::document_id(&ids[1]).expect("an id")),
            PageSize::new(2).expect("in range"),
        )
        .await
        .expect("page");
    let dto = from_domain::summaries(&last);
    assert_eq!(dto.summaries.len(), 1);
    assert_eq!(dto.next, NextDto::End);
    assert_eq!(
        serde_json::to_value(&dto).expect("serialises")["next"],
        serde_json::json!({"kind": "end"})
    );
}

#[tokio::test]
async fn a_report_survives_json_with_a_line_of_each_kind_it_made() {
    let location = MemoryLocation::new();
    // Bytes under a name they do not hash to.
    let corrupt = DocumentId::from_bytes([5; 32]);
    location
        .create_bytes(&corrupt, Bytes::from_static(b"not that"))
        .await
        .expect("created");
    let library = Library::new(location, SystemClock, BlockingDigester);
    add_once(&library, &Bytes::from_static(b"a document")).await;

    let report = library
        .verify(Level::Content, SetAside::Yes(actor()))
        .await
        .expect("verified");
    let dto = from_domain::report(&report);
    let text = serde_json::to_string(&dto).expect("serialises");
    let back: ReportDto = serde_json::from_str(&text).expect("back");
    assert_eq!(back, dto);
    assert_eq!(
        usize::try_from(back.counts.total).expect("small"),
        back.lines.len()
    );
    assert_eq!(back.counts.healthy, 1);
    assert_eq!(back.counts.set_aside_tried, 1);
    assert!(back.lines.iter().any(|line| matches!(
        line,
        LineDto::SetAsideTried {
            attempt: AttemptDto::Moved,
            ..
        }
    )));
    assert_eq!(parse::level(&back.level).expect("parses"), Level::Content);
    // The verdict is part of the shape: the healthy document and the set-aside that
    // finished leave nothing to attend to, and a client reads that back as the value.
    assert_eq!(report.verdict(), Verdict::Clean);
    assert_eq!(back.verdict, VerdictDto::Clean);
    assert_eq!(parse::verdict(back.verdict), report.verdict());
}
