use std::{collections::BTreeMap, fs, io::Write};

use axum::{Router, body::Body, extract::Request, response::Response};
use recallos_connectors::{
    ConnectorSync, Error, MAX_FILE_BYTES, Scope,
    canvas::Canvas,
    files::LocalFiles,
    github::GitHub,
    google::{Google, GoogleService},
    imports::{ImportFormat, import},
    microsoft::{GraphService, MicrosoftGraph},
    organato::Organato,
};
use serde_json::{Value, json};

fn scope() -> Scope {
    Scope {
        domain: "school".into(),
        device: "fixture".into(),
    }
}

fn json_response(data: Value) -> Response {
    Response::builder()
        .header("content-type", "application/json")
        .body(Body::from(data.to_string()))
        .unwrap()
}

async fn serve(
    handler: impl Fn(String, String) -> Response + Send + Sync + Clone + 'static,
) -> String {
    serve_with_auth(Some("Bearer sample-token"), handler).await
}

async fn serve_with_auth(
    authorization: Option<&'static str>,
    handler: impl Fn(String, String) -> Response + Send + Sync + Clone + 'static,
) -> String {
    let app = Router::new().fallback(move |req: Request| {
        let handler = handler.clone();
        async move {
            assert_eq!(
                req.headers()
                    .get("authorization")
                    .map(|value| value.to_str().unwrap()),
                authorization
            );
            handler(
                req.uri().path().to_owned(),
                req.uri().query().unwrap_or_default().to_owned(),
            )
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

#[tokio::test]
async fn organato_follows_cursor_preserves_versions_and_reads_capped_briefs() {
    let base = serve(|path, query| match path.as_str() {
        "/api/v1/subjects" => json_response(json!({"subjects":[{"id":"s1","displayName":"Fictional subject","active":true}]})),
        "/api/v1/items" if query == "limit=200&archived=false" => json_response(json!({
            "items": [{
                "id":"w1","kind":"work","displayName":"Fixture assignment","subjectId":"s1",
                "dueAt":"2035-05-21T10:00:00Z","dueDateLocal":"2035-05-21","workingStatus":"in_progress",
                "version":7,"notesMarkdown":"# Notes",
                "attachments":[
                    {"id":"a1","label":"Instructions","url":"kv://briefs/a1","linkType":"brief"},
                    {"id":"a2","label":"Over limit","url":"kv://briefs/a2","linkType":"brief"},
                    {"id":"a3","label":"External","url":"https://example.invalid/brief","linkType":"brief"}
                ]
            }], "nextCursor":"next + /"
        })),
        "/api/v1/items" if query == "limit=200&archived=false&cursor=next+%2B+%2F" => json_response(json!({
            "items":[{"id":"t1","kind":"todo","displayName":"Synthetic event","dueDateLocal":"2035-05-22","calendarEnabled":true,"version":1}],"nextCursor":null
        })),
        "/api/v1/attachments/a1/file" => Response::builder().header("content-type","text/plain; charset=utf-8")
            .body(Body::from("Test instructions")).unwrap(),
        "/api/v1/attachments/a2/file" => {
            Response::builder().header("content-type","text/plain")
                .body(Body::from(vec![b'x'; MAX_FILE_BYTES + 1])).unwrap()
        },
        "/api/v1/canvas/resources" => Response::builder().status(404).body(Body::empty()).unwrap(),
        _ => panic!("Unexpected Organato request {path}?{query}"),
    }).await;
    let connector =
        Organato::new(&format!("{base}/api/v1/"), "sample-token".into(), scope()).unwrap();
    let sync = connector.sync(None).await.unwrap();
    assert_eq!(sync.warnings, 1);
    assert_eq!(
        sync.records
            .iter()
            .map(|r| r.kind.as_str())
            .collect::<Vec<_>>(),
        ["subject", "assignment", "file", "todo", "event"]
    );
    assert_eq!(sync.records[1].properties["version"], 7);
    assert_eq!(sync.records[1].properties["dueDateLocal"], "2035-05-21");
    assert_eq!(sync.records[2].raw_text, "Test instructions");
    assert_eq!(sync.records[2].links[0].target.external_id, "item:w1");
    assert_eq!(sync.records, connector.sync(None).await.unwrap().records);
}

#[tokio::test]
async fn organato_imports_opt_in_canvas_pages_with_stable_links() {
    let base = serve(|path, query| match (path.as_str(), query.as_str()) {
        ("/api/v1/subjects", "") => json_response(json!({"subjects":[
            {"id":"s1","canvasCourseId":"42","displayName":"Science"}
        ]})),
        ("/api/v1/items", _) => json_response(json!({"items":[{
            "id":"w1","kind":"work","displayName":"Assignment","subjectId":"s1",
            "canvasCourseId":"42","canvasAssignmentId":"7"
        }],"nextCursor":null})),
        ("/api/v1/canvas/resources", "limit=50") => json_response(json!({"resources":[{
            "kind":"assignments","courseId":"42","id":"7","title":"Assignment rubric",
            "observedAt":"2035-05-21T10:00:00Z","data":{"rubric":"Reference your field notes"}
        }],"nextCursor":"assignments/42/7"})),
        ("/api/v1/canvas/resources", "limit=50&cursor=assignments%2F42%2F7") => json_response(json!({
            "resources":[{"kind":"calendar","courseId":null,"id":"7","title":"Whole-school event",
                "date":"2035-05-22T09:00:00Z","data":{}}],"nextCursor":null
        })),
        _ => panic!("Unexpected Organato request {path}?{query}"),
    }).await;
    let source = Organato::new(&format!("{base}/api/v1"), "sample-token".into(), scope()).unwrap();
    let sync = source.sync(None).await.unwrap();
    let [_, _, rubric, event] = sync.records.as_slice() else {
        panic!("Expected four records")
    };
    assert_eq!(rubric.kind, "note");
    assert!(rubric.raw_text.contains("Reference your field notes"));
    assert_eq!(rubric.metadata["observedAt"], "2035-05-21T10:00:00Z");
    assert_eq!(rubric.links[0].target.external_id, "subject:s1");
    assert_eq!(rubric.links[1].target.external_id, "item:w1");
    assert_eq!(event.kind, "event");
    assert_eq!(event.properties["start_at"], "2035-05-22T09:00:00Z");
    assert!(event.links.is_empty());
    assert_ne!(event.external_id, rubric.external_id);
    assert_eq!(source.sync(None).await.unwrap().records, sync.records);
}

#[tokio::test]
async fn canvas_maps_staff_modules_submission_rubric_and_grade_snapshots() {
    let base = serve(|path, query| match path.as_str() {
        "/api/v1/courses" if !query.contains("page=2") => {
            let mut response = json_response(json!([]));
            response.headers_mut().insert("link", "</api/v1/courses?page=2>; rel=\"next\"".parse().unwrap());
            response
        }
        "/api/v1/courses" => json_response(json!([{"id":7,"name":"Fixture course","enrollments":[{"computed_current_score":86}]}])),
        "/api/v1/courses/7/users" if query.contains("enrollment_type%5B%5D=teacher") =>
            json_response(json!([{"id":3,"name":"Example teacher","enrollments":[{"type":"TeacherEnrollment"}]}])),
        "/api/v1/courses/7/modules" => json_response(json!([{"id":4,"name":"Fixture module"}])),
        "/api/v1/courses/7/modules/4/items" => json_response(json!([{"id":5,"title":"Module note","type":"Page"}])),
        "/api/v1/announcements" => json_response(json!([{"id":1,"title":"Fixture announcement","message":"<p>Read &amp; reply</p>"}])),
        "/api/v1/courses/7/assignments" if query.contains("include%5B%5D=submission") =>
            json_response(json!([{"id":2,"name":"Fixture assignment","description":"<p>Example rubric</p>","rubric":[{"points":3}],
                "submission":{"body":"<p>Synthetic work</p>","score":3,"grade":"A","graded_at":"2035-12-10T00:00:00Z"}}])),
        _ => panic!("Unexpected Canvas request {path}?{query}"),
    }).await;
    let connector = Canvas::new(&base, "sample-token".into(), scope()).unwrap();
    let records = connector.sync(None).await.unwrap().records;
    assert!(
        records
            .iter()
            .any(|r| r.kind == "teacher" && r.links[0].relation == "TEACHES")
    );
    assert!(
        records
            .iter()
            .any(|r| r.kind == "assignment" && r.properties["rubric"][0]["points"] == 3)
    );
    assert!(
        records
            .iter()
            .any(|r| r.kind == "note" && r.raw_text.contains("Synthetic work"))
    );
    assert_eq!(records.iter().filter(|r| r.kind == "grade").count(), 4);
    assert_eq!(records, connector.sync(None).await.unwrap().records);
}

#[tokio::test]
async fn canvas_refuses_to_forward_token_to_other_origins_or_follow_redirects() {
    let base = serve(|_, _| {
        let mut response = json_response(json!([]));
        response.headers_mut().insert(
            "link",
            "<https://example.invalid/api/v1/courses?page=2>; rel=\"next\""
                .parse()
                .unwrap(),
        );
        response
    })
    .await;
    let connector = Canvas::new(&base, "sample-token".into(), scope()).unwrap();
    assert!(matches!(connector.sync(None).await, Err(Error::Format)));
    let redirected = serve(|_, _| {
        Response::builder()
            .status(302)
            .header("location", "https://example.invalid")
            .body(Body::empty())
            .unwrap()
    })
    .await;
    let connector = Canvas::new(&redirected, "sample-token".into(), scope()).unwrap();
    assert!(matches!(connector.sync(None).await, Err(Error::Http(302))));
}

#[tokio::test]
async fn discovery_and_changes_map_google_folder_domains() {
    let file = json!({"id":"f1","name":"Synthetic document","mimeType":"application/vnd.google-apps.document","parents":["nested"]});
    let base = serve(move |path, query| match path.as_str() {
        "/drive/v3/changes/startPageToken" => {
            json_response(json!({"startPageToken":"starting-cursor"}))
        }
        "/drive/v3/files" => json_response(json!({"files":[file]})),
        "/drive/v3/files/nested" => json_response(json!({"parents":["school-folder"]})),
        "/drive/v3/files/f1/export" if query == "mimeType=text%2Fmarkdown" => {
            Response::new(Body::from("# Fixture"))
        }
        "/drive/v3/changes" if query.contains("pageToken=starting-cursor") => {
            json_response(json!({
                "newStartPageToken":"new-cursor","changes":[{"fileId":"f1","file":file}]
            }))
        }
        "/drive/v3/changes" => Response::builder().status(410).body(Body::empty()).unwrap(),
        _ => panic!("Unexpected Drive request {path}?{query}"),
    })
    .await;
    let google = Google::with_base(
        GoogleService::Drive,
        &format!("{base}/drive/v3"),
        "sample-token".into(),
        scope(),
        BTreeMap::from([("school-folder".into(), "projects".into())]),
    )
    .unwrap();
    let initial = google.sync(None).await.unwrap();
    assert_eq!(initial.records[0].domain_id, "projects");
    assert_eq!(initial.records[0].raw_text, "# Fixture");
    let delta = google.sync(initial.next_cursor.as_deref()).await.unwrap();
    assert_eq!(delta.records, initial.records);
    assert_eq!(delta.next_cursor.as_deref(), Some("new-cursor"));
    assert_eq!(
        google.sync(Some("expired")).await.unwrap().next_cursor,
        initial.next_cursor
    );
}

#[tokio::test]
async fn github_gets_readmes_releases_issues_and_prs_via_supported_api() {
    let base = serve(|path, query| json_response(match path.as_str() {
        "/user/repos" if query == "per_page=100&affiliation=owner%2Ccollaborator%2Corganization_member" => json!([{"id":1,"full_name":"sample/demo","description":"Fixture repo"}]),
        "/repos/sample/demo/readme" => json!({"content":"IyBEZW1v\n", "html_url":"https://example.invalid/readme"}),
        "/repos/sample/demo/releases" => json!([{"id":5,"tag_name":"v0.1","body":"Fixture release"}]),
        "/repos/sample/demo/issues" => json!([{"id":2,"title":"Fixture issue"},{"id":3,"title":"Fixture PR","pull_request":{}}]),
        _ => panic!("Unexpected GitHub request {path}"),
    })).await;
    let source = GitHub::with_base(&base, "sample-token".into(), scope()).unwrap();
    let result = source.sync(None).await.unwrap();
    assert_eq!(result.records[1].raw_text, "# Demo");
    assert_eq!(
        result
            .records
            .iter()
            .map(|r| r.kind.as_str())
            .collect::<Vec<_>>(),
        ["project", "note", "release", "issue", "pull_request"]
    );
}

#[tokio::test]
async fn github_fetches_only_selected_repositories_with_optional_authentication() {
    for token in [None, Some("sample-token".to_owned())] {
        let authorization = token.as_ref().map(|_| "Bearer sample-token");
        let base = serve_with_auth(authorization, |path, query| match path.as_str() {
            "/repos/sample/demo" => json_response(json!({
                "id": 1, "full_name": "sample/Demo", "html_url": "https://example.invalid/Demo"
            })),
            "/repos/sample/Demo/readme" => json_response(json!({
                "content": "IyBEZW1v\n", "html_url": "https://example.invalid/Demo/blob/main/README.md"
            })),
            "/repos/example/other" => json_response(json!({"id": 2, "full_name": "example/other"})),
            "/repos/example/other/readme" => Response::builder()
                .status(404)
                .body(Body::empty())
                .unwrap(),
            "/repos/sample/Demo/releases" | "/repos/example/other/releases"
                if query == "per_page=100" =>
            {
                json_response(json!([]))
            }
            "/repos/sample/Demo/issues" | "/repos/example/other/issues"
                if query == "per_page=100&state=all" =>
            {
                json_response(json!([]))
            }
            _ => panic!("Unexpected GitHub request {path}?{query}"),
        })
        .await;
        let repositories = ["sample/demo", "SAMPLE/DEMO", "example/other"].map(str::to_owned);
        let source =
            GitHub::for_repositories_with_base(&base, &repositories, token, scope()).unwrap();
        let result = source.sync(None).await.unwrap();
        assert_eq!(
            result
                .records
                .iter()
                .map(|record| record.external_id.as_str())
                .collect::<Vec<_>>(),
            ["repo:1", "repo:1:readme", "repo:2"]
        );
        let readme = &result.records[1];
        assert_eq!(readme.raw_text, "# Demo");
        assert_eq!(
            readme.raw_uri.as_deref(),
            Some("https://example.invalid/Demo/blob/main/README.md")
        );
        assert_eq!(readme.links[0].target.external_id, "repo:1");
        assert_eq!(result.records, source.sync(None).await.unwrap().records);
    }
}

#[test]
fn github_rejects_empty_and_malformed_repository_selections() {
    for repositories in [
        vec![],
        vec!["sample"],
        vec!["/demo"],
        vec!["sample/"],
        vec!["sample/.."],
        vec!["sample/demo/extra"],
        vec!["https://github.com/sample/demo"],
        vec!["sample/%2e"],
    ] {
        let repositories = repositories
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert!(matches!(
            GitHub::for_repositories(&repositories, Some("sample-token".into()), scope()),
            Err(Error::GitHubRepositories)
        ));
    }
}

#[tokio::test]
async fn graph_imports_notes_through_delegated_api_and_surfaces_expired_tokens() {
    let base = serve(|path, _| match path.as_str() {
        "/v1.0/me/onenote/notebooks" => json_response(json!({"value":[{"id":"n1","displayName":"Notebook fixture"}]})),
        "/v1.0/me/onenote/sectionGroups" => json_response(json!({"value":[
            {"id":"nested","displayName":"Nested group","parentSectionGroup":{"id":"g1"}},
            {"id":"g1","displayName":"Group fixture","parentNotebook":{"id":"n1"}}
        ]})),
        "/v1.0/me/onenote/sections" => json_response(json!({"value":[{"id":"s1","displayName":"Section fixture","parentSectionGroup":{"id":"nested"}}]})),
        "/v1.0/me/onenote/pages" => json_response(json!({"value":[{"id":"p1","title":"Fixture page","parentSection":{"id":"s1"}}]})),
        "/v1.0/me/onenote/pages/p1/content" => Response::new(Body::from(concat!(
            "<p>Page content</p>",
            r#"<object data="/v1.0/me/onenote/resources/r1/$value" data-attachment="fixture.txt"></object>"#,
            r#"<object data="https://example.invalid/v1.0/me/onenote/resources/r2/$value" data-attachment="ignored.txt"></object>"#
        ))),
        "/v1.0/me/onenote/resources/r1/$value" => Response::new(Body::from("Page resource")),
        "/v1.0/me/messages" => Response::builder().status(401).body(Body::empty()).unwrap(),
        _ => panic!("Unexpected Graph request {path}"),
    }).await;
    let url = format!("{base}/v1.0");
    let onenote =
        MicrosoftGraph::with_base(&url, GraphService::OneNote, "sample-token".into(), scope())
            .unwrap();
    let records = onenote.sync(None).await.unwrap().records;
    assert_eq!(records.len(), 6);
    assert!(records[4].raw_text.contains("Page content"));
    assert_eq!(records[5].raw_text, "Page resource");
    for pair in records.windows(2) {
        assert_eq!(pair[1].links[0].target.external_id, pair[0].external_id);
    }
    let outlook =
        MicrosoftGraph::with_base(&url, GraphService::Outlook, "sample-token".into(), scope())
            .unwrap();
    assert!(matches!(outlook.sync(None).await, Err(Error::Http(401))));
}

#[tokio::test]
async fn local_folder_watches_changes_and_extracts_text_files_and_docx() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("selected");
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("node_modules")).unwrap();
    fs::write(root.join("node_modules/ignored.md"), "not imported").unwrap();
    fs::write(dir.path().join("outside.md"), "not imported").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("outside.md"), root.join("linked.md")).unwrap();
    let docx = fs::File::create(root.join("fixture.docx")).unwrap();
    let mut zip = zip::ZipWriter::new(docx);
    zip.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Fixture &amp; text</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
    zip.finish().unwrap();
    let source = LocalFiles::new(root.clone(), "root".into(), scope(), 8192).unwrap();
    let (send, mut recv) = tokio::sync::mpsc::channel(1);
    let _watcher = source.watch(send).unwrap();
    let initial = source.sync(None).await.unwrap().records;
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].raw_text, "Fixture & text\n");

    fs::write(root.join("fixture.md"), "First version").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), recv.recv())
        .await
        .unwrap()
        .unwrap();
    let previous = source.sync(None).await.unwrap().records;
    fs::write(root.join("fixture.md"), "Second version").unwrap();
    let updated = source.sync(None).await.unwrap().records;
    assert_eq!(previous[1].external_id, updated[1].external_id);
    assert_ne!(previous[1].content_hash, updated[1].content_hash);
}

#[test]
fn manual_exports_use_stable_keys_and_preserve_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.eml");
    fs::write(&path, concat!(
        "From: Fixture Sender <sender@example.invalid>\r\nTo: reader@example.invalid\r\nSubject: Fixture lesson\r\nMessage-ID: <synthetic@example.invalid>\r\n",
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=fixture\r\n\r\n",
        "--fixture\r\nContent-Type: text/plain\r\n\r\nLesson body\r\n",
        "--fixture\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=notes.txt\r\n\r\nAttached notes\r\n--fixture--\r\n",
    )).unwrap();
    let records = import(ImportFormat::Outlook, &path, None, &scope())
        .unwrap()
        .records;
    assert!(records[0].raw_text.contains("Lesson body"));
    assert!(records[1].raw_text.contains("Attached notes"));
    assert_eq!(
        records[1].links[0].target.external_id,
        records[0].external_id
    );
    let renamed = dir.path().join("renamed.eml");
    fs::rename(path, &renamed).unwrap();
    assert_eq!(
        import(ImportFormat::Outlook, &renamed, None, &scope())
            .unwrap()
            .records,
        records
    );

    let path = dir.path().join("fixture.ics");
    fs::write(&path, "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:fixture\r\nSUMMARY:Fixture meeting\r\nDTSTART:20350125T020000Z\r\nDESCRIPTION:Line one\\nLine two\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").unwrap();
    let result = import(ImportFormat::Outlook, &path, None, &scope()).unwrap();
    assert_eq!(
        result.records[0].properties["start_at"],
        "2035-01-25T02:00:00Z"
    );
    assert_eq!(result.records[0].raw_text, "Line one\nLine two");

    let path = dir.path().join("conversations.json");
    fs::write(&path, r#"[{"uuid":"c1","name":"Fixture chat","chat_messages":[{"sender":"human","content":[{"type":"text","text":"Question"}]}]}]"#).unwrap();
    let result = import(ImportFormat::Claude, &path, None, &scope()).unwrap();
    assert_eq!(result.records[0].external_id, "c1");
    assert!(result.records[0].raw_text.contains("Question"));

    let path = dir.path().join("fixture.html");
    fs::write(&path, r#"<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><DT><A HREF="https://example.invalid/page">Fixture &amp; notes</A><DT><A HREF="javascript:void(0)">Ignored</A></DL>"#).unwrap();
    let result = import(ImportFormat::Breezer, &path, None, &scope()).unwrap();
    assert_eq!(result.records.len(), 1);
    assert_eq!(result.records[0].title, "Fixture & notes");

    let path = dir.path().join("fixture.md");
    fs::write(&path, "# Manual OneNote page").unwrap();
    let result = import(ImportFormat::OneNote, &path, Some("page-1"), &scope()).unwrap();
    assert_eq!(result.records[0].external_id, "export:page-1");
    assert_eq!(result.records[0].raw_text, "# Manual OneNote page");
}

#[tokio::test]
async fn google_gmail_and_calendar_decode_bodies_and_keep_sync_tokens() {
    let base = serve(|path, query| match path.as_str() {
        "/gmail/v1/users/me/profile" => json_response(json!({"historyId":"100"})),
        "/gmail/v1/users/me/threads" if query == "maxResults=50" => json_response(json!({
            "threads":[{"id":"t1"}],"nextPageToken":"old-page"
        })),
        "/gmail/v1/users/me/threads" if query.contains("pageToken=old-page") => json_response(json!({"threads":[{"id":"older"}]})),
        "/gmail/v1/users/me/threads/older" => json_response(json!({"id":"older","messages":[]})),
        "/gmail/v1/users/me/history" if query.contains("startHistoryId=100") => json_response(json!({
            "historyId":"101","history":[{"id":"101","messagesAdded":[{"message":{"threadId":"t1"}}]}]
        })),
        "/gmail/v1/users/me/history" if query.contains("startHistoryId=101") => json_response(json!({"historyId":"102"})),
        "/gmail/v1/users/me/threads/t1" if query == "format=full" => json_response(json!({
            "id":"t1","messages":[{
                "id":"m1","payload":{"mimeType":"multipart/alternative",
                "headers":[{"name":"Subject","value":"Fixture subject"},{"name":"From","value":"fixture@example.invalid"}],
                "parts":[{"mimeType":"text/html","body":{"data":"PHA-SFRNTDwvcD4"}},{"mimeType":"text/plain","body":{"data":"UGxhaW4gZml4dHVyZQ"}}]}
            }]
        })),
        "/calendar/v3/calendars/primary/events" if query.contains("syncToken=original") =>
            json_response(json!({"items":[{"id":"deleted","status":"cancelled"}],"nextSyncToken":"incremental"})),
        "/calendar/v3/calendars/primary/events" => json_response(json!({
            "items":[{"id":"e1","summary":"All-day fixture","description":"<p>Calendar text</p>","start":{"date":"2035-05-21"}}],
            "nextSyncToken":"original"
        })),
        _ => panic!("Unexpected Google request {path}?{query}"),
    }).await;
    let gmail = Google::with_base(
        GoogleService::Gmail,
        &format!("{base}/gmail/v1"),
        "sample-token".into(),
        scope(),
        BTreeMap::new(),
    )
    .unwrap();
    let result = gmail.sync(None).await.unwrap();
    assert_eq!(result.follow_up_seconds, Some(60));
    assert_eq!(result.records[0].title, "Fixture subject");
    assert!(result.records[0].raw_text.contains("Plain fixture"));
    assert_eq!(
        result.records[0].properties["messages"][0]["from"],
        "fixture@example.invalid"
    );
    let older = gmail.sync(result.next_cursor.as_deref()).await.unwrap();
    assert_eq!(older.records[0].external_id, "older");
    let changed = gmail.sync(older.next_cursor.as_deref()).await.unwrap();
    assert_eq!(changed.records[0].external_id, "t1");
    let unchanged = gmail.sync(changed.next_cursor.as_deref()).await.unwrap();
    assert!(unchanged.records.is_empty());
    assert_eq!(unchanged.follow_up_seconds, None);

    let calendar = Google::with_base(
        GoogleService::Calendar,
        &format!("{base}/calendar/v3"),
        "sample-token".into(),
        scope(),
        BTreeMap::new(),
    )
    .unwrap();
    let result = calendar.sync(None).await.unwrap();
    assert_eq!(result.records[0].properties["start_at"], "2035-05-21");
    assert!(result.records[0].raw_text.contains("Calendar text"));
    let incremental = calendar.sync(result.next_cursor.as_deref()).await.unwrap();
    assert!(incremental.records.is_empty());
    assert_eq!(incremental.next_cursor.as_deref(), Some("incremental"));
}

#[tokio::test]
async fn gmail_advances_a_large_history_page_without_storing_thread_lists() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let arrived = Arc::new(AtomicBool::new(false));
    let incoming = arrived.clone();
    let thread_ids: Vec<_> = (0..1_201)
        .map(|index| format!("thread-{index:04}-with-a-synthetic-long-identifier"))
        .collect();
    let events: Vec<_> = thread_ids
        .iter()
        .map(|id| json!({"message":{"threadId":id}}))
        .collect();
    let base = serve(move |path, query| {
        if path.ends_with("/history") {
            if query.starts_with("startHistoryId=100&") {
                let mut rows = vec![json!({"id":"101","messagesAdded":events})];
                let history_id = if incoming.load(Ordering::Relaxed) {
                    rows.push(json!({"id":"102","messagesAdded":[{"message":{"threadId":"arrived-during-sync"}}]}));
                    "102"
                } else {
                    "101"
                };
                return json_response(json!({"historyId":history_id,"history":rows}));
            }
            assert!(query.starts_with("startHistoryId=101&"), "{query}");
            return json_response(json!({
                "historyId":"102", "history":[{"id":"102","messagesAdded":[{"message":{"threadId":"arrived-during-sync"}}]}]
            }));
        }
        let thread = path.strip_prefix("/gmail/v1/users/me/threads/").unwrap();
        json_response(json!({"id":thread,"messages":[]}))
    }).await;
    let gmail = Google::with_base(
        GoogleService::Gmail,
        &format!("{base}/gmail/v1"),
        "sample-token".into(),
        scope(),
        BTreeMap::new(),
    )
    .unwrap();
    let mut cursor = r#"{"phase":"history","history_id":"100"}"#.to_owned();
    let mut imported = Vec::new();
    for index in 0..thread_ids.len().div_ceil(50) {
        let result = gmail.sync(Some(&cursor)).await.unwrap();
        assert_eq!(result.follow_up_seconds, Some(60));
        assert!(!result.records.is_empty() && result.records.len() <= 50);
        imported.extend(result.records.into_iter().map(|record| record.external_id));
        cursor = result.next_cursor.unwrap();
        assert!(cursor.len() < 256);
        if index == 0 {
            arrived.store(true, Ordering::Relaxed);
        }
    }
    assert_eq!(imported, thread_ids);
    let newer = gmail.sync(Some(&cursor)).await.unwrap();
    assert_eq!(newer.records[0].external_id, "arrived-during-sync");
    assert_eq!(newer.follow_up_seconds, None);
}

#[tokio::test]
async fn gmail_reduces_the_history_page_when_the_response_exceeds_the_limit() {
    let base = serve(|path, query| match path.as_str() {
        "/gmail/v1/users/me/history" => {
            assert!(query.contains("fields=historyId"));
            if query.contains("maxResults=25") {
                Response::new(Body::from(vec![b' '; 8 * 1024 * 1024 + 1]))
            } else {
                assert!(query.contains("maxResults=5"));
                json_response(json!({
                    "historyId":"120","nextPageToken":"more","history":[
                        {"id":"101","messagesAdded":[{"message":{"threadId":"remaining"}}]}
                    ]
                }))
            }
        }
        "/gmail/v1/users/me/threads/remaining" => {
            json_response(json!({"id":"remaining","messages":[]}))
        }
        _ => panic!("Unexpected Google request {path}?{query}"),
    })
    .await;
    let gmail = Google::with_base(
        GoogleService::Gmail,
        &format!("{base}/gmail/v1"),
        "sample-token".into(),
        scope(),
        BTreeMap::new(),
    )
    .unwrap();
    let result = gmail.sync(Some(
        r#"{"phase":"history","history_id":"100","partial":{"through_history_id":"119","after_thread_id":"z-previous"}}"#,
    )).await.unwrap();
    assert_eq!(result.records[0].external_id, "remaining");
    assert_eq!(result.follow_up_seconds, Some(60));
    let cursor: Value = serde_json::from_str(result.next_cursor.as_deref().unwrap()).unwrap();
    assert_eq!(cursor["history_id"], "101");
    assert!(cursor["partial"].is_null());
}

#[tokio::test]
async fn gmail_reads_headers_for_a_large_thread_and_advances_its_batch() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let dropped = Arc::new(AtomicBool::new(false));
    let base = serve(move |path, query| match path.as_str() {
        "/gmail/v1/users/me/profile" => json_response(json!({"historyId":"100"})),
        "/gmail/v1/users/me/threads" => json_response(json!({"threads":[{"id":"large"},{"id":"normal"}]})),
        "/gmail/v1/users/me/threads/large" if query == "format=full" =>
            Response::new(Body::from(vec![b' '; 8 * 1024 * 1024 + 1])),
        "/gmail/v1/users/me/threads/large" if !dropped.swap(true, Ordering::Relaxed) =>
            Response::new(Body::from_stream(futures_util::stream::iter([
                Err::<axum::body::Bytes, _>(std::io::Error::other("fixture connection dropped")),
            ]))),
        "/gmail/v1/users/me/threads/large" if query.contains("format=metadata") =>
            json_response(json!({"id":"large","messages":[{
                "id":"m1","payload":{"headers":[{"name":"Subject","value":"Large fixture newsletter"}]}
            }]})),
        "/gmail/v1/users/me/threads/normal" => json_response(json!({"id":"normal","messages":[]})),
        _ => panic!("Unexpected Google request {path}?{query}"),
    }).await;
    let source = Google::with_base(
        GoogleService::Gmail,
        &format!("{base}/gmail/v1"),
        "sample-token".into(),
        scope(),
        BTreeMap::new(),
    )
    .unwrap();
    assert!(matches!(source.sync(None).await, Err(Error::Transport)));
    let result = source.sync(None).await.unwrap();
    assert_eq!(result.records[0].title, "Large fixture newsletter");
    assert_eq!(result.records[0].properties["body_unavailable"], true);
    assert_eq!(result.records[1].external_id, "normal");
    let cursor: Value = serde_json::from_str(result.next_cursor.as_deref().unwrap()).unwrap();
    assert_eq!(cursor["phase"], "history");
}

#[tokio::test]
async fn organato_retains_work_and_cooldown_for_a_throttled_canvas_catalogue() {
    let retry_at =
        httpdate::fmt_http_date(std::time::SystemTime::now() + std::time::Duration::from_secs(120));
    let base = serve(move |path, _| match path.as_str() {
        "/api/v1/subjects" => json_response(json!({
            "subjects":[{"id":"s1","displayName":"Science"}]
        })),
        "/api/v1/items" => json_response(json!({"items":[],"nextCursor":null})),
        "/api/v1/canvas/resources" => Response::builder()
            .status(429)
            .header("retry-after", &retry_at)
            .body(Body::empty())
            .unwrap(),
        _ => panic!("Unexpected Organato request {path}"),
    })
    .await;
    let source = Organato::new(&format!("{base}/api/v1"), "sample-token".into(), scope()).unwrap();
    let result = source.sync(None).await.unwrap();
    assert_eq!(result.records[0].external_id, "subject:s1");
    assert!(matches!(result.retry_after_seconds, Some(110..=121)));
    assert!(
        result
            .warning_message
            .unwrap()
            .contains("optional Canvas catalogue")
    );
}

#[tokio::test]
async fn provider_limits_preserve_retry_after_and_classify_google_quota() {
    let base = serve(|path, _| {
        let (status, retry, body) = if path == "/api/v1/subjects" {
            (429, "75", "{}")
        } else {
            (
                403,
                "90",
                r#"{"error":{"errors":[{"reason":"userRateLimitExceeded"}]}}"#,
            )
        };
        Response::builder()
            .status(status)
            .header("retry-after", retry)
            .body(Body::from(body))
            .unwrap()
    })
    .await;
    let organato =
        Organato::new(&format!("{base}/api/v1"), "sample-token".into(), scope()).unwrap();
    assert!(matches!(
        organato.sync(None).await,
        Err(Error::RateLimited(75))
    ));
    let gmail = Google::with_base(
        GoogleService::Gmail,
        &format!("{base}/gmail/v1"),
        "sample-token".into(),
        scope(),
        BTreeMap::new(),
    )
    .unwrap();
    assert!(matches!(
        gmail.sync(None).await,
        Err(Error::RateLimited(90))
    ));
}

#[tokio::test]
async fn graph_outlook_reads_mail_events_and_file_attachments() {
    let base = serve(|path, _| match path.as_str() {
        "/v1.0/me/messages" => json_response(json!({"value":[{
            "id":"m1","subject":"Fixture mail", "body":{"contentType":"html","content":"<p>Mail fixture</p>"},
            "hasAttachments":true, "conversationId":"conversation-fixture"
        }]})),
        "/v1.0/me/messages/m1/attachments" => json_response(json!({"value":[{
            "@odata.type":"#microsoft.graph.fileAttachment","id":"a1","name":"brief.txt","size":18,"contentType":"text/plain"
        }]})),
        "/v1.0/me/messages/m1/attachments/a1/$value" => Response::new(Body::from("Fixture attachment")),
        "/v1.0/me/events" => json_response(json!({"value":[{
            "id":"e1","subject":"Fixture event","start":{"dateTime":"2035-05-30T12:00:00","timeZone":"UTC"}
        }]})),
        _ => panic!("Unexpected Graph request {path}"),
    }).await;
    let outlook = MicrosoftGraph::with_base(
        &format!("{base}/v1.0"),
        GraphService::Outlook,
        "sample-token".into(),
        scope(),
    )
    .unwrap();
    let records = outlook.sync(None).await.unwrap().records;
    assert_eq!(
        records[0].properties["conversationId"],
        "conversation-fixture"
    );
    assert!(records[0].raw_text.contains("Mail fixture"));
    assert_eq!(records[1].raw_text, "Fixture attachment");
    assert_eq!(
        records[1].links[0].target.external_id,
        records[0].external_id
    );
    assert_eq!(records[2].properties["start_at"], "2035-05-30T12:00:00Z");
}

#[test]
fn onenote_pdf_export_extracts_the_searchable_text_layer() {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        {
            let stream = "BT /F1 12 Tf 20 200 Td (Fixture page text) Tj ET\n";
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len())
        },
    ];
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
    }
    let pos = pdf.len();
    pdf.push_str("xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{pos}\n%%EOF\n"
    ));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.pdf");
    fs::write(&path, pdf).unwrap();
    let result = import(ImportFormat::OneNote, &path, None, &scope()).unwrap();
    assert!(result.records[0].raw_text.contains("Fixture page text"));
}
