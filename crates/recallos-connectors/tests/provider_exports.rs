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
