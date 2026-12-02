use recallos_core::{BatchInput, IngestedRecord, Search, Store, WritePolicy};
use serde_json::{json, Value};

fn record(id: &str, domain: &str, title: &str, text: &str) -> IngestedRecord {
    serde_json::from_value(json!({
        "connector": "fixture", "external_id": id, "domain_id": domain,
        "kind": "note", "title": title, "raw_text": text, "content_hash": id,
        "raw_uri": format!("https://example.invalid/{id}")
    }))
    .unwrap()
}

fn batch(operations: Value) -> BatchInput {
    serde_json::from_value(json!({ "operations": operations })).unwrap()
}

#[test]
fn text_search_fuses_exact_and_local_ranks_within_scope() {
    let mut store = Store::in_memory().unwrap();
    let writer = store
        .issue_local_client("fixture".into(), None, WritePolicy::AutoWithUndo, true)
        .unwrap()
        .client;
    let school = vec!["school".to_owned()];
    let records = [
        record(
            "broad",
            "school",
            "Notes",
            "car tire garage oil insurance registration",
        ),
        record("focused", "school", "Log", "car tire"),
        record("hidden", "personal", "Secret", "car tire"),
    ];
    let added = store.ingest(&writer, &records).unwrap();
    let broad = &added.results[0].node_id;
    let focused = &added.results[1].node_id;
    let search = Search {
        query: "automobile".into(),
        ..Search::default()
    };
    let related = store.search(&school, &search).unwrap();
    assert_eq!(
        related
            .iter()
            .map(|result| &result.node.id)
            .collect::<Vec<_>>(),
        [focused, broad]
    );
    assert_eq!(related[0].sources[0].raw_text, "car tire");
    assert_eq!(
        related[0].sources[0].raw_uri.as_deref(),
        Some("https://example.invalid/focused")
    );

    let add_exact = store
        .ingest(
            &writer,
            &[
                record(
                    "distractor",
                    "school",
                    "Report",
                    "automobile automobile automobile",
                ),
                record("exact", "school", "Automobile", "unrelated details"),
            ],
        )
        .unwrap();
    let mut top = search;
    top.limit = Some(1);
    assert_eq!(
        store.search(&school, &top).unwrap()[0].node.id,
        add_exact.results[1].node_id
    );
    top.kinds = vec!["person".into()];
    assert!(store.search(&school, &top).unwrap().is_empty());
}

#[test]
fn older_synonym_only_match_competes_with_hundreds_of_newer_matches() {
    let mut store = Store::in_memory().unwrap();
    let writer = store
        .issue_local_client("fixture".into(), None, WritePolicy::AutoWithUndo, true)
        .unwrap()
        .client;
    let original = store
        .ingest(&writer, &[record("original", "school", "Log", "car")])
        .unwrap();
    let newer: Vec<_> = (0..600)
        .map(|index| {
            record(
                &format!("new-{index}"),
                "school",
                &format!("Notes {index}"),
                "car tire garage insurance registration",
            )
        })
        .collect();
    for records in newer.chunks(300) {
        store.ingest(&writer, records).unwrap();
    }
    let results = store
        .search(
            &writer.allowed_domains,
            &Search {
                query: "automobile".into(),
                limit: Some(1),
                ..Search::default()
            },
        )
        .unwrap();
    assert_eq!(results[0].node.id, original.results[0].node_id);
}

#[test]
fn local_index_tracks_connector_updates_moves_and_undo() {
    let mut store = Store::in_memory().unwrap();
    let writer = store
        .issue_local_client("fixture".into(), None, WritePolicy::AutoWithUndo, true)
        .unwrap()
        .client;
    let mut source = record("evidence", "school", "Log", "car");
    let added = store
        .ingest(&writer, std::slice::from_ref(&source))
        .unwrap();
    let id = &added.results[0].node_id;
    let query = |store: &Store, text: &str| {
        store
            .search(
                &writer.allowed_domains,
                &Search {
                    query: text.into(),
                    ..Search::default()
                },
            )
            .unwrap()
    };
    assert_eq!(&query(&store, "automobile")[0].node.id, id);
    source.raw_text = "bicycle".into();
    source.content_hash = "new evidence".into();
    let update = store.ingest(&writer, &[source]).unwrap();
    assert!(query(&store, "automobile").is_empty());
    assert_eq!(&query(&store, "bike")[0].node.id, id);
    store
        .revert(&writer, update.batch_id.as_deref().unwrap())
        .unwrap();
    assert!(query(&store, "bike").is_empty());
    assert_eq!(&query(&store, "automobile")[0].node.id, id);

    let moved = store
        .apply(
            &writer,
            &batch(json!([
                { "op": "move_node_domain", "id": id, "domain_id": "personal" }
            ])),
        )
        .unwrap();
    assert!(query(&store, "automobile").is_empty());
    store.revert(&writer, &moved.batch_id).unwrap();
    assert_eq!(&query(&store, "automobile")[0].node.id, id);

    store
        .apply(
            &writer,
            &batch(json!([
                { "op": "archive_node", "id": id }
            ])),
        )
        .unwrap();
    assert!(query(&store, "automobile").is_empty());
}

#[test]
fn caller_vectors_use_only_caller_supplied_embeddings() {
    let mut store = Store::in_memory().unwrap();
    let writer = store
        .issue_local_client("fixture".into(), None, WritePolicy::AutoWithUndo, true)
        .unwrap()
        .client;
    let local = record("local", "school", "Log", "car");
    let mut custom = record("custom", "school", "Transport", "bike");
    custom.embedding = Some(vec![1.0; 128]);
    let added = store.ingest(&writer, &[local, custom]).unwrap();
    let search = |text: &str, embedding| {
        store
            .search(
                &writer.allowed_domains,
                &Search {
                    query: text.into(),
                    embedding,
                    ..Search::default()
                },
            )
            .unwrap()
    };
    assert_eq!(
        search("automobile", None)[0].node.id,
        added.results[0].node_id
    );
    assert_eq!(search("bicycle", None)[0].node.id, added.results[1].node_id);
    let matching = search("automobile", Some(vec![1.0; 128]));
    assert_eq!(matching.len(), 1);
    assert_eq!(matching[0].node.id, added.results[1].node_id);
    assert!(search("", Some(vec![1.0; 127])).is_empty());
}

#[test]
fn exact_search_still_covers_source_text_past_the_local_vector_limit() {
    let mut store = Store::in_memory().unwrap();
    let writer = store
        .issue_local_client("fixture".into(), None, WritePolicy::AutoWithUndo, true)
        .unwrap()
        .client;
    let text = format!("{} bicycle", "notes ".repeat(800));
    let added = store
        .ingest(&writer, &[record("long", "school", "Transport log", &text)])
        .unwrap();
    let search = |query: &str| {
        store
            .search(
                &writer.allowed_domains,
                &Search {
                    query: query.into(),
                    ..Search::default()
                },
            )
            .unwrap()
    };
    assert!(search("bike").is_empty());
    assert_eq!(search("bicycle")[0].node.id, added.results[0].node_id);
}
