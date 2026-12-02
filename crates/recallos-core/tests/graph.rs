use recallos_core::{
    BackgroundCheckpoint, Batch, BatchInput, BatchStatus, Client, Error, IngestStatus,
    IngestedRecord, Search, Store, WritePolicy,
};
use serde_json::{json, Value};

fn client(db: &mut Store, domains: &[&str], policy: WritePolicy, admin: bool) -> Client {
    db.issue_local_client(
        "fixture".to_owned(),
        Some(domains.iter().map(|domain| (*domain).to_owned()).collect()),
        policy,
        admin,
    )
    .unwrap()
    .client
}

fn input(operations: Value) -> BatchInput {
    serde_json::from_value(json!({"operations":operations})).unwrap()
}

fn records(records: Value) -> Vec<IngestedRecord> {
    serde_json::from_value(records).unwrap()
}

fn title_of(db: &Store, client: &Client, id: &str) -> String {
    db.neighborhood(&client.allowed_domains, id, 0)
        .unwrap()
        .node
        .title
}

fn created_id(batch: &Batch) -> String {
    batch.changes[0].id.clone()
}

#[test]
fn fts_vectors_and_traversal_scope_queries_in_sql() {
    let mut db = Store::in_memory().unwrap();
    let owner = client(
        &mut db,
        &["school", "personal"],
        WritePolicy::AutoWithUndo,
        true,
    );
    let school = client(&mut db, &["school"], WritePolicy::AutoWithUndo, false);
    let added = db
        .ingest(
            &owner,
            &records(json!([
                {"connector":"fixture","external_id":"lesson","domain_id":"school",
                 "kind":"note","title":"Lesson","raw_text":"interferometry material",
                 "content_hash":"a","embedding":[0.1,0.8],
                 "links":[{"target":{"external_id":"journal"},"relation":"RELATED_TO"}]},
                {"connector":"fixture","external_id":"journal","domain_id":"personal",
                 "kind":"note","title":"Journal","raw_text":"interferometry hiddenword",
                 "content_hash":"b","embedding":[1.0,0.0]}
            ])),
        )
        .unwrap();
    let lesson = &added.results[0].node_id;
    let journal = &added.results[1].node_id;
    assert_eq!(
        db.graph(&owner.allowed_domains, None, &[], 10)
            .unwrap()
            .edges
            .len(),
        1
    );
    let graph = db.graph(&school.allowed_domains, None, &[], 10).unwrap();
    assert_eq!(graph.nodes.len(), 1);
    assert!(graph.edges.is_empty());
    let node = db.neighborhood(&school.allowed_domains, lesson, 3).unwrap();
    assert_eq!(node.nodes.len(), 1);
    assert!(node.edges.is_empty());
    assert_eq!(node.sources[0].raw_text, "interferometry material");
    assert!(matches!(
        db.neighborhood(&school.allowed_domains, journal, 1),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        db.graph(
            &school.allowed_domains,
            Some(&owner.allowed_domains),
            &[],
            10
        ),
        Err(Error::Forbidden(_))
    ));

    let search = |query: &str, embedding| {
        db.search(
            &school.allowed_domains,
            &Search {
                query: query.to_owned(),
                embedding,
                ..Search::default()
            },
        )
        .unwrap()
    };
    assert!(search("hiddenword", None).is_empty());
    assert_eq!(search("interferometry", None)[0].node.id, *lesson);
    assert_eq!(search("", Some(vec![1.0, 0.0]))[0].node.id, *lesson);
    assert_eq!(
        search("interferometry", Some(vec![1.0, 0.0]))[0].node.id,
        *lesson
    );
    assert!(search("", Some(vec![1.0, 0.0, 0.0])).is_empty());
}

#[test]
fn preview_checks_state_and_revert_restores_the_original_rows() {
    let mut db = Store::in_memory().unwrap();
    let owner = client(&mut db, &["school"], WritePolicy::AutoWithUndo, true);
    let create =
        input(json!([{"op":"create_node","domain_id":"school","kind":"note","title":"First"}]));
    let preview = db.preview(&owner, &create).unwrap();
    let node = created_id(&preview);
    assert!(matches!(
        db.neighborhood(&owner.allowed_domains, &node, 0),
        Err(Error::NotFound(_))
    ));
    let created = db
        .apply(
            &owner,
            &BatchInput {
                preview_token: preview.preview_token,
                ..create
            },
        )
        .unwrap();
    assert_eq!(created.changes, preview.changes);

    let update = input(json!([
        {"op":"update_node","id":node,"title":"Second","properties":{"rank":1}},
        {"op":"update_node","id":node,"title":"Third","confidence":0.7333333333333334}
    ]));
    let first = db
        .neighborhood(&owner.allowed_domains, &node, 0)
        .unwrap()
        .node;
    let updated = db.apply(&owner, &update).unwrap();
    assert_eq!(title_of(&db, &owner, &node), "Third");
    assert!(matches!(
        db.revert(&owner, &created.batch_id),
        Err(Error::Conflict(_))
    ));
    db.revert(&owner, &updated.batch_id).unwrap();
    assert_eq!(
        db.neighborhood(&owner.allowed_domains, &node, 0)
            .unwrap()
            .node,
        first
    );
    assert!(matches!(
        db.revert(&owner, &updated.batch_id),
        Err(Error::Conflict(_))
    ));

    let token = db.preview(&owner, &update).unwrap().preview_token;
    db.apply(
        &owner,
        &input(json!([{"op":"update_node","id":node,"title":"Changed"}])),
    )
    .unwrap();
    assert!(matches!(
        db.apply(
            &owner,
            &BatchInput {
                preview_token: token,
                ..update
            }
        ),
        Err(Error::Conflict(_))
    ));
    assert_eq!(title_of(&db, &owner, &node), "Changed");
}

#[test]
fn manual_node_locks_survive_sync_and_moved_provenance_stays_in_its_scope() {
    let mut db = Store::in_memory().unwrap();
    let owner = client(
        &mut db,
        &["school", "personal"],
        WritePolicy::AutoWithUndo,
        true,
    );
    let school = client(&mut db, &["school"], WritePolicy::AutoWithUndo, false);
    let personal = client(&mut db, &["personal"], WritePolicy::None, false);
    let fixture = |hash: &str, title: &str, raw: &str| {
        records(json!([
            {"connector":"fixture","external_id":"note","domain_id":"school",
             "kind":"note","title":title,"raw_text":raw,"content_hash":hash,"properties":{"answer":0}}
        ]))
    };
    let original = db
        .ingest(
            &owner,
            &fixture("one", "Original", "first private evidence"),
        )
        .unwrap();
    let node_id = &original.results[0].node_id;
    let original_source = &original.results[0].source_id;
    assert_eq!(
        db.ingest(&owner, &fixture("one", "Should deduplicate", "ignored"))
            .unwrap()
            .results[0]
            .status,
        IngestStatus::Unchanged
    );
    db.apply(
        &owner,
        &input(json!([
            {"op":"update_node","id":node_id,"title":"My title","properties":{"answer":42}}
        ])),
    )
    .unwrap();
    let update = db
        .ingest(
            &school,
            &fixture("two", "Should not overwrite", "second private evidence"),
        )
        .unwrap();
    assert_eq!(update.results[0].source_id, *original_source);
    let locked = db
        .neighborhood(&school.allowed_domains, node_id, 0)
        .unwrap();
    assert!(locked.node.user_locked);
    assert_eq!(locked.node.properties["answer"], 42);
    assert_eq!(locked.node.title, "My title");
    assert_eq!(locked.sources[0].raw_text, "second private evidence");
    db.revert(&school, &update.batch_id.unwrap()).unwrap();
    assert_eq!(
        db.neighborhood(&school.allowed_domains, node_id, 0)
            .unwrap()
            .sources[0]
            .raw_text,
        "first private evidence"
    );

    let moved = db
        .apply(
            &owner,
            &input(json!([
                {"op":"move_node_domain","id":node_id,"domain_id":"personal"}
            ])),
        )
        .unwrap();
    let personal_node = db
        .neighborhood(&personal.allowed_domains, node_id, 0)
        .unwrap();
    assert!(personal_node.sources.is_empty());
    let search = Search {
        query: "evidence".to_owned(),
        ..Search::default()
    };
    assert!(db
        .search(&personal.allowed_domains, &search)
        .unwrap()
        .is_empty());
    assert!(matches!(
        db.neighborhood(&school.allowed_domains, node_id, 0),
        Err(Error::NotFound(_))
    ));
    db.revert(&owner, &moved.batch_id).unwrap();
    assert_eq!(
        db.neighborhood(&school.allowed_domains, node_id, 0)
            .unwrap()
            .sources
            .len(),
        1
    );
}

#[test]
fn merge_moves_provenance_and_links_and_undo_restores_both() {
    let mut db = Store::in_memory().unwrap();
    let owner = client(&mut db, &["school"], WritePolicy::AutoWithUndo, true);
    let added = db.ingest(&owner,&records(json!([
        {"connector":"fixture","external_id":"a","domain_id":"school","kind":"note","title":"A",
         "content_hash":"a","links":[{"target":{"external_id":"c"},"relation":"RELATED_TO"}]},
        {"connector":"fixture","external_id":"b","domain_id":"school","kind":"note","title":"B","content_hash":"b"},
        {"connector":"fixture","external_id":"c","domain_id":"school","kind":"note","title":"C","content_hash":"c"}
    ]))).unwrap();
    let source = &added.results[0].node_id;
    let target = &added.results[1].node_id;
    let before = db.neighborhood(&owner.allowed_domains, source, 1).unwrap();
    let merged = db
        .apply(
            &owner,
            &input(json!([
                {"op":"merge_nodes","source_id":source,"target_id":target}
            ])),
        )
        .unwrap();
    let after = db.neighborhood(&owner.allowed_domains, target, 1).unwrap();
    assert_eq!(after.sources.len(), 2);
    assert_eq!(after.edges[0].id, before.edges[0].id);
    assert_eq!(after.edges[0].from_node_id, *target);
    assert!(after.node.user_locked);
    assert!(
        db.neighborhood(&owner.allowed_domains, source, 0)
            .unwrap()
            .node
            .archived
    );
    db.revert(&owner, &merged.batch_id).unwrap();
    let restored = db.neighborhood(&owner.allowed_domains, source, 1).unwrap();
    assert_eq!(restored.node, before.node);
    assert_eq!(restored.edges, before.edges);
    assert_eq!(restored.sources, before.sources);
    db.revert(&owner, &added.batch_id.unwrap()).unwrap();
    assert!(db
        .graph(&owner.allowed_domains, None, &[], 10)
        .unwrap()
        .nodes
        .is_empty());
}

#[test]
fn proposal_review_and_undo_are_scoped_and_atomic() {
    let mut db = Store::in_memory().unwrap();
    let owner = client(
        &mut db,
        &["school", "personal"],
        WritePolicy::AutoWithUndo,
        true,
    );
    let restricted = client(&mut db, &["school"], WritePolicy::AutoWithUndo, true);
    let proposer = client(&mut db, &["personal"], WritePolicy::ProposeOnly, false);
    let change = input(
        json!([{"op":"create_node","domain_id":"personal","kind":"note","title":"Suggestion"}]),
    );
    let proposed = db.apply(&proposer, &change).unwrap();
    assert_eq!(proposed.status, BatchStatus::Proposed);
    assert!(db
        .graph(&owner.allowed_domains, None, &[], 10)
        .unwrap()
        .nodes
        .is_empty());
    assert_eq!(db.proposals(&proposer).unwrap().len(), 1);
    assert!(db.proposals(&restricted).unwrap().is_empty());
    let proposal_id = proposed.proposal_id.unwrap();
    assert!(matches!(
        db.review_proposal(&restricted, &proposal_id, true),
        Err(Error::NotFound(_))
    ));
    let applied = db
        .review_proposal(&owner, &proposal_id, true)
        .unwrap()
        .unwrap();
    assert_eq!(title_of(&db, &owner, &created_id(&applied)), "Suggestion");
    assert!(db.proposals(&owner).unwrap().is_empty());
    db.revert(&owner, &applied.batch_id).unwrap();
    assert!(db
        .graph(&owner.allowed_domains, None, &[], 10)
        .unwrap()
        .nodes
        .is_empty());
}

#[test]
fn background_checkpoint_is_atomic_and_refuses_locked_edits() {
    let mut db = Store::in_memory().unwrap();
    let owner = client(
        &mut db,
        &["school", "personal"],
        WritePolicy::AutoWithUndo,
        true,
    );
    let worker = client(&mut db, &["school"], WritePolicy::AutoWithUndo, false);
    let ingested = db.ingest(&owner,&records(json!([
        {"connector":"fixture","external_id":"job","domain_id":"school","kind":"note","title":"Evidence","content_hash":"a"},
        {"connector":"fixture","external_id":"other","domain_id":"personal","kind":"note","title":"Private","content_hash":"b"}
    ]))).unwrap();
    let pending = db.pending_background_sources(&worker, "school").unwrap();
    assert_eq!(pending.len(), 1);
    assert!(matches!(
        db.pending_background_sources(&worker, "personal"),
        Err(Error::Forbidden(_))
    ));
    let node_id = &ingested.results[0].node_id;
    db.apply(
        &owner,
        &input(json!([{"op":"update_node","id":node_id,"title":"Manual"}])),
    )
    .unwrap();
    let checkpoint = || BackgroundCheckpoint::Source {
        id: &pending[0].id,
        synced_at: &pending[0].synced_at,
    };
    let batch = input(json!([{"op":"update_node","id":node_id,"title":"AI"}]));
    assert!(matches!(
        db.finish_background(&worker, "school", &batch.operations, checkpoint()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(title_of(&db, &owner, node_id), "Manual");
    assert_eq!(
        db.pending_background_sources(&worker, "school")
            .unwrap()
            .len(),
        1
    );
    db.finish_background(&worker, "school", &[], checkpoint())
        .unwrap();
    assert!(db
        .pending_background_sources(&worker, "school")
        .unwrap()
        .is_empty());
    assert!(matches!(
        db.finish_background(&worker, "school", &[], checkpoint()),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn source_link_snapshot_replaces_reassigned_subject_and_undo_restores_it() {
    let mut db = Store::in_memory().unwrap();
    let owner = client(&mut db, &["school"], WritePolicy::AutoWithUndo, true);
    let item = |id: &str| {
        json!({"connector":"organato","external_id":id,"domain_id":"school",
        "kind":"subject","title":id,"content_hash":id})
    };
    let assignment = |hash: &str, subject: Option<&str>| {
        let mut value = item("assignment");
        value["content_hash"] = json!(hash);
        value["links_complete"] = json!(true);
        value["links"] = json!(subject
            .into_iter()
            .map(|id| json!({"target":{"external_id":id},"relation":"subject"}))
            .collect::<Vec<_>>());
        value
    };
    let initial = db
        .ingest(
            &owner,
            &records(json!([item("A"), item("B"), assignment("1", Some("A"))])),
        )
        .unwrap();
    let id = &initial.results[2].node_id;
    let before = db
        .neighborhood(&owner.allowed_domains, id, 1)
        .unwrap()
        .edges;
    let changed = db
        .ingest(&owner, &records(json!([assignment("2", Some("B"))])))
        .unwrap();
    let after = db
        .neighborhood(&owner.allowed_domains, id, 1)
        .unwrap()
        .edges;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].to_node_id, initial.results[1].node_id);
    let cleared = db
        .ingest(&owner, &records(json!([assignment("3", None)])))
        .unwrap();
    assert!(db
        .neighborhood(&owner.allowed_domains, id, 1)
        .unwrap()
        .edges
        .is_empty());
    db.revert(&owner, &cleared.batch_id.unwrap()).unwrap();
    assert_eq!(
        db.neighborhood(&owner.allowed_domains, id, 1)
            .unwrap()
            .edges,
        after
    );
    db.revert(&owner, &changed.batch_id.unwrap()).unwrap();
    assert_eq!(
        db.neighborhood(&owner.allowed_domains, id, 1)
            .unwrap()
            .edges,
        before
    );
}
