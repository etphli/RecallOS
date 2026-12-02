use std::{collections::BTreeSet, fs};

use recallos_connectors::{
    ConnectorSync, Error, Scope, SyncResult,
    provider_exports::{MAX_EXPORT_BYTES, ProviderExport, import_bytes},
};

fn scope() -> Scope {
    Scope {
        domain: "school".into(),
        device: "fixture".into(),
    }
}

#[test]
fn rejects_over_limit_or_wrong_format_exports() {
    let scope = scope();
    let oversized = vec![b'a'; MAX_EXPORT_BYTES + 1];
    assert!(matches!(
        import_bytes("notion", "private.md", &oversized, &scope),
        Err(Error::Limit)
    ));
    for (provider, input) in [
        (
            "feedly",
            "<!DOCTYPE opml [<!ENTITY aid SYSTEM 'file:///etc/passwd'>]><opml><body>&aid;</body></opml>",
        ),
        ("feedly", "<html><body /></html>"),
        (
            "firefox",
            "<html><body><a href='https://example.test'>Example</a></body></html>",
        ),
        (
            "thunderbird",
            "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nUID:incomplete",
        ),
        ("jira", "ID,Title\n1,First\n1,Conflicting row\n"),
    ] {
        assert!(
            matches!(
                import_bytes(provider, "fixture", input.as_bytes(), &scope),
                Err(Error::Format)
            ),
            "{provider} accepted unexpected input"
        );
    }
}

#[test]
fn csv_rows_without_ids_keep_their_identity_when_reordered() {
    let project =
        |data: &str| import_bytes("excel", "sheet.csv", data.as_bytes(), &scope()).unwrap();
    let ids = |result: SyncResult| {
        result
            .records
            .into_iter()
            .map(|record| (record.external_id, record.title))
            .collect::<BTreeSet<_>>()
    };
    let first = ids(project(
        "Title,Description\nRed,Private note\nBlue,Other note\nRed,Private note\n",
    ));
    let reordered = ids(project(
        "Title,Description\nBlue,Other note\nRed,Private note\nRed,Private note\n",
    ));
    assert_eq!(first.len(), 3);
    assert_eq!(first, reordered);
}

#[cfg(unix)]
#[tokio::test]
async fn notes_folder_skips_hidden_files_and_symlinks() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("vault");
    let private = directory.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&private).unwrap();
    fs::write(private.join("secret.md"), "Outside the vault").unwrap();
    fs::write(root.join(".hidden.md"), "Hidden note").unwrap();
    fs::write(root.join("local.md"), "Approved note").unwrap();
    symlink(private.join("secret.md"), root.join("file-link.md")).unwrap();
    symlink(&private, root.join("folder-link")).unwrap();

    let connector = ProviderExport::new("obsidian", root.clone(), scope()).unwrap();
    let records = connector.sync(None).await.unwrap().records;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].title, "local");
    assert_eq!(records[0].raw_text, "Approved note");

    let connector = ProviderExport::new("obsidian", root.join("file-link.md"), scope()).unwrap();
    assert!(matches!(connector.sync(None).await, Err(Error::Format)));
}

#[test]
fn table_ids_need_not_be_unique_and_excel_accepts_locale_separators() {
    for (provider, file) in [
        ("google_sheets", "ID,Name\n42,Ada\n42,Grace\n"),
        ("excel", "ID;Name\n42;Ada\n42;Grace\n"),
    ] {
        let result = import_bytes(provider, "people.csv", file.as_bytes(), &scope()).unwrap();
        assert_eq!(result.records.len(), 2);
        assert_eq!(result.records[0].title, "Ada");
        assert_eq!(result.records[1].title, "Grace");
        assert_ne!(result.records[0].external_id, result.records[1].external_id);
    }
}

#[test]
fn bookmarks_preserve_section_destinations() {
    let html = br#"<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><DT><A HREF="https://example.org/manual#setup">Setup</A><DT><A HREF="https://example.org/manual#backup">Backup</A></DL>"#;
    let result = import_bytes("firefox", "bookmarks.html", html, &scope()).unwrap();
    assert_eq!(result.records.len(), 2);
    assert_eq!(
        result.records[1].raw_uri.as_deref(),
        Some("https://example.org/manual#backup")
    );
}

#[test]
fn calendar_and_clickup_instants_use_utc() {
    let ics = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:local-test\r\nDTSTART;TZID=Australia/Sydney:20260103T020000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let result = import_bytes("thunderbird", "calendar.ics", ics, &scope()).unwrap();
    assert_eq!(
        result.records[0].properties["start_at"],
        "2026-01-02T15:00:00Z"
    );
    let result = import_bytes(
        "clickup",
        "tasks.csv",
        b"Task ID,Task Name,Due Date\na,Send,1704067200000\n",
        &scope(),
    )
    .unwrap();
    assert_eq!(
        result.records[0].properties["due_at"],
        "2024-01-01T00:00:00Z"
    );
}

#[test]
fn ambiguous_excel_separators_require_an_explicit_choice() {
    let sample = "ID;Name;Price, incl. GST\r\n42;Ada;3,50\r\n";
    let read = |text: &str| import_bytes("excel", "prices.csv", text.as_bytes(), &scope());
    assert!(read(sample).is_err());
    let result = read(&format!("sep=;\r\n{sample}")).unwrap();
    assert_eq!(result.records[0].title, "Ada");
    assert!(
        result.records[0]
            .raw_text
            .contains("Price, incl. GST: 3,50")
    );
}

#[test]
fn excel_delimiters_inside_quoted_columns_are_data() {
    for (csv, evidence) in [
        (
            "ID,Name,\"Notes; comments\"\n42,Ada,\"left;right\"\n",
            "Notes; comments: left;right",
        ),
        (
            "ID;Name;\"Price, incl. GST\"\n42;Ada;\"3,50\"\n",
            "Price, incl. GST: 3,50",
        ),
    ] {
        let parsed = import_bytes("excel", "records.csv", csv.as_bytes(), &scope()).unwrap();
        assert_eq!(parsed.records[0].title, "Ada");
        assert!(parsed.records[0].raw_text.contains(evidence));
    }
}
