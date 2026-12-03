//! The client against a server of `docnook-server` in this process, and against servers that
//! answer what the test says: the answers of the table, the shape of what is read, and that
//! nothing is followed or believed that should not be.
#![cfg(feature = "client")]

mod support;

use std::time::Duration;

use docnook::api::{
    BytesWriteDto, CompletenessDto, ContentDto, ErrorCodeDto, FetchedDto, NextDto, VerdictDto,
    parse,
};
use docnook::app::{PageSize, Start};
use docnook::client::{
    Body, Client, ConflictKind, Failure, Limit, Meta, Retrieved, ServerUrl, Token, Upload,
    classify, is_text_media, named_document,
};
use docnook::domain::{DocumentId, Level, MediaType, Reason, Uri};
use support::{ALICE, BOB, Canned, READER, TestServer, answer, bytes_answer};

fn media(text: &str) -> MediaType {
    MediaType::new(text).expect("a media type")
}

async fn text_upload(text: &str) -> Upload {
    Upload::from_bytes(text.as_bytes().to_vec(), Meta::default())
        .await
        .expect("an upload")
}

#[tokio::test]
async fn a_document_goes_in_and_comes_back_as_it_was() {
    let server = TestServer::start().await;
    let client = server.client(ALICE);
    let upload = text_upload("hello, reference material").await;
    let id = upload.id().clone();

    let added = client.add(upload).await.expect("added");
    assert_eq!(added.bytes, BytesWriteDto::Written);
    assert_eq!(added.record.document, id.to_string());

    let document = client.get(&id).await.expect("got");
    assert_eq!(document.bytes, b"hello, reference material");
    // The default of a text that does not say is `text/plain`, with no parameter.
    assert_eq!(document.media_type.as_str(), "text/plain");

    // The same bytes again: nothing is written, and another origin is.
    let again = client
        .add(text_upload("hello, reference material").await)
        .await
        .expect("added again");
    assert_eq!(again.bytes, BytesWriteDto::AlreadyIntact);
    assert_eq!(again.record.origins.len(), 2);

    let listed = client.list().await.expect("listed");
    assert_eq!(listed.documents, [id.to_string()]);
    let record = client.record(&id).await.expect("a record");
    assert!(matches!(record.content, ContentDto::Stored(_)));
}

#[tokio::test]
async fn a_file_is_added_with_its_name_and_the_media_type_it_is_given() {
    let server = TestServer::start().await;
    let client = server.client(ALICE);
    let directory = tempfile::tempdir().expect("a directory");
    let path = directory.path().join("notes.md");
    tokio::fs::write(&path, "# notes\n").await.expect("written");

    // Not given: a file is `application/octet-stream`, and its name is the last element.
    let upload = Upload::from_path(&path, Meta::default())
        .await
        .expect("an upload");
    assert_eq!(upload.media_type().as_str(), "application/octet-stream");
    assert_eq!(
        upload.file_name().map(|name| name.as_str()),
        Some("notes.md")
    );
    let id = upload.id().clone();
    let added = client.add(upload).await.expect("added");
    let stated = match &added.record.content {
        ContentDto::Stored(added) => &added.value,
        other => panic!("not stored: {other:?}"),
    };
    assert_eq!(stated.media_type, "application/octet-stream");
    assert_eq!(stated.file_name.as_deref(), Some("notes.md"));
    assert_eq!(stated.size, 8);

    // Given: it is what was said.
    let meta = Meta {
        media_type: Some(media("text/markdown")),
        ..Meta::default()
    };
    let other = directory.path().join("other.md");
    tokio::fs::write(&other, "# other\n")
        .await
        .expect("written");
    let upload = Upload::from_path(&other, meta).await.expect("an upload");
    assert_eq!(upload.media_type().as_str(), "text/markdown");
    client.add(upload).await.expect("added");
    assert_eq!(client.get(&id).await.expect("got").bytes, b"# notes\n");

    // A file that is not there is an error of the upload, and nothing is sent.
    assert!(
        Upload::from_path(&directory.path().join("missing"), Meta::default())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn links_removal_and_verify() {
    let server = TestServer::start().await;
    let client = server.client(ALICE);
    let upload = text_upload("linked").await;
    let id = upload.id().clone();
    client.add(upload).await.expect("added");

    let uri = Uri::new("https://example.org/source").expect("a link");
    let record = client.link(&id, &uri).await.expect("linked");
    assert_eq!(record.links, ["https://example.org/source"]);
    let record = client.unlink(&id, &uri).await.expect("unlinked");
    assert!(record.links.is_empty());

    // A verify of a healthy space is clean, and says so in its shape.
    let report = client.verify(&Level::Content).await.expect("verified");
    assert_eq!(report.verdict, VerdictDto::Clean);
    assert_eq!(report.counts.healthy, 1);
    let report = client.set_aside(&Level::Exists).await.expect("verified");
    assert_eq!(parse::verdict(report.verdict), docnook::app::Verdict::Clean);

    let removed = client
        .remove(&id, &Reason::new("not needed").expect("a reason"))
        .await
        .expect("removed");
    assert!(matches!(removed, docnook::api::RemovedDto::Removed { .. }));
    // A removed document is listed, and is as its record says: nothing needs attention.
    let report = client.verify(&Level::Content).await.expect("verified");
    assert_eq!(report.verdict, VerdictDto::Clean);
}

#[tokio::test]
async fn the_failures_of_the_servers_table() {
    let server = TestServer::start_limited(16).await;
    let alice = server.client(ALICE);
    let reader = server.client(READER);
    let stranger = server.client("not-a-token-of-this-server-0000000");
    let absent = DocumentId::digest(b"never added");

    // 401: the token is not known.
    assert!(matches!(stranger.list().await, Err(Failure::Unauthorized)));
    // 403: the token may not delete, for a remove and for a set-aside.
    let reason = Reason::new("because").expect("a reason");
    assert!(matches!(
        reader.remove(&absent, &reason).await,
        Err(Failure::Forbidden)
    ));
    assert!(matches!(
        reader.set_aside(&Level::Exists).await,
        Err(Failure::Forbidden)
    ));
    // 404, with what the record says in the body.
    match alice.get(&absent).await {
        Err(Failure::NotStored(found)) => match *found {
            FetchedDto::NotStored { content } => assert_eq!(content, ContentDto::Absent),
            other => panic!("not `not stored`: {other:?}"),
        },
        other => panic!("not `not stored`: {other:?}"),
    }
    // 409: a link on a document that is not stored.
    let uri = Uri::new("https://example.org/x").expect("a link");
    assert!(matches!(
        alice.link(&absent, &uri).await,
        Err(Failure::Conflict {
            kind: ConflictKind::NotStored,
            ..
        })
    ));
    // 413: the document is larger than this server takes.
    let large = text_upload(&"x".repeat(17)).await;
    assert!(matches!(alice.add(large).await, Err(Failure::TooLarge)));
    // 410: removed.
    let small = text_upload("small").await;
    let id = small.id().clone();
    alice.add(small).await.expect("added");
    alice.remove(&id, &reason).await.expect("removed");
    match alice.get(&id).await {
        Err(Failure::Removed(found)) => match *found {
            FetchedDto::NotStored {
                content: ContentDto::Removed(removal),
            } => assert_eq!(removal.removal.value, "because"),
            other => panic!("not `removed`: {other:?}"),
        },
        other => panic!("not `removed`: {other:?}"),
    }
}

#[tokio::test]
async fn a_path_the_server_does_not_have_is_a_route_failure() {
    let server = TestServer::start().await;
    let wrong = Client::new(
        ServerUrl::parse(&format!("{}/not-docnook", server.url())).expect("an address"),
        Token::new(ALICE).expect("a token"),
    )
    .expect("a client");
    assert!(matches!(
        wrong.list().await,
        Err(Failure::NoRoute {
            code: ErrorCodeDto::NotFound
        })
    ));
}

#[tokio::test]
async fn a_space_is_not_another() {
    let server = TestServer::start().await;
    let alice = server.client(ALICE);
    let bob = server.client(BOB);
    let upload = text_upload("alpha only").await;
    let id = upload.id().clone();
    alice.add(upload).await.expect("added");
    assert!(bob.list().await.expect("listed").documents.is_empty());
    assert!(matches!(bob.get(&id).await, Err(Failure::NotStored(_))));
}

#[tokio::test]
async fn no_connection_is_a_connect_failure_and_nothing_shows_the_token() {
    // A port that nobody listens on: it was bound, and let go.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("an address");
    drop(listener);
    let client = Client::new(
        ServerUrl::parse(&format!("http://{address}")).expect("an address"),
        Token::new("throwaway-token-for-the-leak-test").expect("a token"),
    )
    .expect("a client");
    let failure = client.list().await.expect_err("nobody listens");
    assert!(matches!(failure, Failure::Connect(_)), "{failure:?}");
    let mut chain = format!("{failure} {failure:?} {client:?}");
    let mut source = std::error::Error::source(&failure);
    while let Some(next) = source {
        chain.push_str(&format!(" {next} {next:?}"));
        source = next.source();
    }
    assert!(
        !chain.contains("throwaway-token-for-the-leak-test"),
        "{chain}"
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    // The place the redirect points to has nobody asking: if the client went there with
    // its token, this server would have been asked.
    let mut target = Canned::with(vec![answer("200 OK", &[("Content-Length", "2")], b"{}")]).await;
    let redirect = answer(
        "302 Found",
        &[
            (
                "Location",
                &format!("http://{}/v1/documents", target.address()),
            ),
            ("Content-Length", "0"),
        ],
        b"",
    );
    let mut first = Canned::with(vec![redirect]).await;
    let failure = first.client().list().await.expect_err("a redirect");
    assert!(matches!(failure, Failure::Redirected), "{failure:?}");
    assert!(
        first.next_head().await.is_some(),
        "the first server was asked"
    );
    assert!(target.next_head().await.is_none(), "the target was asked");
}

#[tokio::test]
async fn the_bytes_received_must_hash_to_the_id_asked_for() {
    let body = b"not what was asked for";
    let asked = DocumentId::digest(b"what was asked for");
    let canned = Canned::with(vec![bytes_answer("text/plain", Some(body.len()), body)]).await;
    match canned.client().get(&asked).await {
        Err(Failure::Integrity { expected, actual }) => {
            assert_eq!(expected, asked);
            assert_eq!(actual, DocumentId::digest(body));
        }
        other => panic!("not an integrity failure: {other:?}"),
    }
}

/// The media types and whether each is one of text: the table `is_text_media`, `classify`
/// and `get_if` all have to agree with.
const MEDIA_TABLE: &[(&str, bool)] = &[
    ("text/plain", true),
    ("text/markdown", true),
    ("text/html", true),
    ("text/x-unknown-thing", true),
    ("TEXT/PLAIN", true),
    ("application/json", true),
    ("application/xml", true),
    ("application/vnd.api+json", true),
    ("application/atom+xml", true),
    ("image/svg+xml", true),
    ("application/octet-stream", false),
    ("application/pdf", false),
    ("application/zip", false),
    ("application/jsonl", false),
    ("image/png", false),
    ("audio/mpeg", false),
    ("video/mp4", false),
    ("application/x-json", false),
    ("multipart/mixed", false),
];

#[tokio::test]
async fn one_table_says_which_documents_are_text() {
    let body = "héllo, text".as_bytes();
    let id = DocumentId::digest(body);
    for (name, is_text) in MEDIA_TABLE {
        let media_type = media(name);
        // The predicate.
        assert_eq!(is_text_media(&media_type), *is_text, "{name}");
        // What is made of the bytes.
        let expected = if *is_text {
            Body::Text("héllo, text")
        } else {
            Body::Binary(body)
        };
        assert_eq!(classify(&media_type, body), expected, "{name}");
        assert_eq!(
            classify(&media_type, &[0xff, 0xfe]),
            Body::Binary(&[0xff, 0xfe]),
            "{name}"
        );
        // What a get that wants text only reads: it never reads what the predicate refuses.
        // The answer of a type that is not text is a head with the length and no body, so a
        // client that read the body anyway would wait for it, and the test is over first.
        let limit = Limit {
            max_bytes: 1024,
            text_only: true,
        };
        if !*is_text {
            let canned = Canned::with(vec![answer(
                "200 OK",
                &[
                    ("Content-Type", name),
                    ("Content-Length", &body.len().to_string()),
                ],
                b"",
            )])
            .await;
            let outcome =
                tokio::time::timeout(Duration::from_secs(10), canned.client().get_if(&id, limit))
                    .await
                    .expect("the body was not read for");
            match outcome {
                Ok(Retrieved::Withheld { media_type, size }) => {
                    assert_eq!(media_type.as_str(), name.to_lowercase());
                    assert_eq!(size, Some(u64::try_from(body.len()).expect("small")));
                }
                other => panic!("{name}: not withheld: {other:?}"),
            }
        }
        // And with its body, a text type is returned and any other is withheld.
        let canned = Canned::with(vec![bytes_answer(name, Some(body.len()), body)]).await;
        match canned.client().get_if(&id, limit).await.expect("answered") {
            Retrieved::Bytes(document) => {
                assert!(*is_text, "{name}");
                assert_eq!(document.bytes, body);
            }
            Retrieved::Withheld { .. } => assert!(!*is_text, "{name}"),
        }
    }
}

#[tokio::test]
async fn how_long_a_body_is_decides_whether_it_is_read() {
    let body = b"0123456789abcdefghij";
    let id = DocumentId::digest(body);
    let wanted = Limit {
        max_bytes: 20,
        text_only: true,
    };
    let tight = Limit {
        max_bytes: 10,
        text_only: true,
    };
    let any = |max_bytes| Limit {
        max_bytes,
        text_only: false,
    };
    let chunked = |body: &[u8]| {
        let mut encoded = format!("{:x}\r\n", body.len()).into_bytes();
        encoded.extend_from_slice(body);
        encoded.extend_from_slice(b"\r\n0\r\n\r\n");
        answer(
            "200 OK",
            &[
                ("Content-Type", "text/plain"),
                ("Transfer-Encoding", "chunked"),
            ],
            &encoded,
        )
    };

    // With a length that fits: read, and checked against the id.
    let canned = Canned::with(vec![bytes_answer("text/plain", Some(body.len()), body)]).await;
    assert!(matches!(
        canned.client().get_if(&id, wanted).await,
        Ok(Retrieved::Bytes(document)) if document.bytes == body
    ));

    // With a length that does not fit: the body is not started. The answer is a head only,
    // so a client that read on would wait for it.
    let canned = Canned::with(vec![answer(
        "200 OK",
        &[("Content-Type", "text/plain"), ("Content-Length", "20")],
        b"",
    )])
    .await;
    let outcome = tokio::time::timeout(Duration::from_secs(10), canned.client().get_if(&id, tight))
        .await
        .expect("not read for");
    assert!(
        matches!(outcome, Ok(Retrieved::Withheld { size: Some(20), .. })),
        "{outcome:?}"
    );

    // With no length (chunked): read up to the limit, and what fits is returned,
    let canned = Canned::with(vec![chunked(body)]).await;
    assert!(matches!(
        canned.client().get_if(&id, wanted).await,
        Ok(Retrieved::Bytes(document)) if document.bytes == body
    ));
    // and what does not is withheld, with no size to say.
    let canned = Canned::with(vec![chunked(body)]).await;
    assert!(matches!(
        canned.client().get_if(&id, tight).await,
        Ok(Retrieved::Withheld { size: None, .. })
    ));
    // A limit applies to a type that is not text as well, when text is not all that is wanted.
    let canned = Canned::with(vec![bytes_answer(
        "application/pdf",
        Some(body.len()),
        body,
    )])
    .await;
    assert!(matches!(
        canned.client().get_if(&id, any(20)).await,
        Ok(Retrieved::Bytes(_))
    ));
    let canned = Canned::with(vec![bytes_answer(
        "application/pdf",
        Some(body.len()),
        body,
    )])
    .await;
    assert!(matches!(
        canned.client().get_if(&id, any(19)).await,
        Ok(Retrieved::Withheld { size: Some(20), .. })
    ));
}

#[tokio::test]
async fn a_get_that_is_not_wanted_still_tells_why_the_document_is_not_there() {
    // `get_if` sends the request whatever the limit is, so that a document that is not
    // stored is told as `get` tells it.
    let server = TestServer::start().await;
    let client = server.client(ALICE);
    let absent = DocumentId::digest(b"never added");
    let limit = Limit {
        max_bytes: 10,
        text_only: true,
    };
    assert!(matches!(
        client.get_if(&absent, limit).await,
        Err(Failure::NotStored(_))
    ));
    // And through the real server, a binary document is withheld and a text one is returned.
    let pdf = Upload::from_bytes(
        b"%PDF-1.7 not really".to_vec(),
        Meta {
            media_type: Some(media("application/pdf")),
            ..Meta::default()
        },
    )
    .await
    .expect("an upload");
    let pdf_id = pdf.id().clone();
    client.add(pdf).await.expect("added");
    assert!(matches!(
        client.get_if(&pdf_id, limit).await,
        Ok(Retrieved::Withheld { size: Some(19), .. })
    ));
    let text = text_upload("tiny").await;
    let text_id = text.id().clone();
    client.add(text).await.expect("added");
    assert!(matches!(
        client.get_if(&text_id, limit).await,
        Ok(Retrieved::Bytes(document)) if document.bytes == b"tiny"
    ));
}

#[tokio::test]
async fn the_pages_of_summaries_follow_each_other_to_the_end() {
    let server = TestServer::start().await;
    let client = server.client(ALICE);
    let mut ids: Vec<String> = Vec::new();
    for text in ["one", "two", "three", "four", "five"] {
        let upload = text_upload(text).await;
        ids.push(upload.id().to_string());
        client.add(upload).await.expect("added");
    }
    ids.sort();

    let mut start = Start::First;
    let mut seen: Vec<String> = Vec::new();
    let mut pages = 0;
    loop {
        let page = client
            .summaries(&start, PageSize::new(2).expect("in range"))
            .await
            .expect("a page");
        pages += 1;
        assert!(page.summaries.len() <= 2);
        for summary in &page.summaries {
            assert!(matches!(summary.content, ContentDto::Stored(_)));
            assert_eq!(summary.completeness, CompletenessDto::Complete);
        }
        seen.extend(page.summaries.into_iter().map(|summary| summary.document));
        match page.next {
            NextDto::End => break,
            NextDto::After { document } => {
                start = Start::After(named_document(&document).expect("an id"));
            }
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(seen, ids);

    // Another space has none of them, and one page that ends.
    let other = server
        .client(BOB)
        .summaries(&Start::First, PageSize::DEFAULT)
        .await
        .expect("a page");
    assert!(other.summaries.is_empty());
    assert_eq!(other.next, NextDto::End);
}

#[tokio::test]
async fn a_page_is_asked_for_by_after_and_limit() {
    let page = serde_json::to_vec(&serde_json::json!({
        "summaries": [],
        "next": { "kind": "end" }
    }))
    .expect("serialises");
    let ok = |body: &[u8]| {
        answer(
            "200 OK",
            &[
                ("Content-Type", "application/json"),
                ("Content-Length", &body.len().to_string()),
            ],
            body,
        )
    };
    let mut first = Canned::with(vec![ok(&page)]).await;
    first
        .client()
        .summaries(&Start::First, PageSize::MAX)
        .await
        .expect("a page");
    let head = first.next_head().await.expect("asked");
    assert!(head.starts_with("GET /v1/summaries?limit=200 "), "{head}");

    let after = DocumentId::digest(b"after this one");
    let mut second = Canned::with(vec![ok(&page)]).await;
    second
        .client()
        .summaries(
            &Start::After(after.clone()),
            PageSize::new(7).expect("in range"),
        )
        .await
        .expect("a page");
    let head = second.next_head().await.expect("asked");
    assert!(
        head.starts_with(&format!(
            "GET /v1/summaries?after={}&limit=7 ",
            after.to_string().replace(':', "%3A")
        )),
        "{head}"
    );
}

#[tokio::test]
async fn a_next_that_is_not_an_id_is_an_answer_that_cannot_be_read() {
    assert!(matches!(
        named_document("sha256:short"),
        Err(Failure::Decode(_))
    ));
    assert!(matches!(named_document(""), Err(Failure::Decode(_))));
    let id = DocumentId::digest(b"a document");
    assert_eq!(named_document(&id.to_string()).expect("an id"), id);
}

#[tokio::test]
async fn a_server_without_the_summaries_says_so_in_words_a_person_can_follow() {
    let error = serde_json::to_vec(&serde_json::json!({
        "code": "not_found",
        "message": "no such path"
    }))
    .expect("serialises");
    let json_404 = answer(
        "404 Not Found",
        &[
            ("Content-Type", "application/json"),
            ("Content-Length", &error.len().to_string()),
        ],
        &error,
    );
    let failure = Canned::with(vec![json_404])
        .await
        .client()
        .summaries(&Start::First, PageSize::DEFAULT)
        .await
        .expect_err("no such route");
    assert!(
        matches!(
            failure,
            Failure::NoRoute {
                code: ErrorCodeDto::NotFound
            }
        ),
        "{failure:?}"
    );
    assert!(
        failure.to_string().contains("no such path")
            && failure.to_string().contains("version of the server"),
        "{failure}"
    );

    // A 404 that is not the server's, such as a proxy's page, is told by its status.
    let page = answer(
        "404 Not Found",
        &[("Content-Type", "text/html"), ("Content-Length", "9")],
        b"not found",
    );
    let failure = Canned::with(vec![page])
        .await
        .client()
        .summaries(&Start::First, PageSize::DEFAULT)
        .await
        .expect_err("no such route");
    assert!(
        matches!(failure, Failure::Unknown { status: 404, .. }),
        "{failure:?}"
    );
    assert!(failure.to_string().contains("404"), "{failure}");
}
