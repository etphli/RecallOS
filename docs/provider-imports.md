# Import provider exports

RecallOS can import files from 50 named providers. The desktop catalog includes the export steps and provider documentation for each one. The worker reads the same [provider list](https://github.com/etphli/RecallOS/blob/v0.2.0/apps/desktop/src/views/connectors/import-presets.json) to select a parser and register under that provider's ID.

## Import one file on a desktop

In a paired Mac or Windows app, open **Connectors**, search for the provider and open its setup or details. Choose the destination domain and select one supported export file. Review the file name, destination hub and record count in the native confirmation. Reimport the same file from the same path to refresh its records. For an entire Markdown folder or scheduled reimports, use a worker.

## Set up a worker

Export the data you want to import and copy it onto the worker host. Extract any ZIP before choosing a file or folder. On a Pi, put the export in the worker's private inbox and give the dedicated service account read access. The [worker setup guide](connectors.md#run-one-source) covers hub tokens, Pi service configuration, and credential encryption.

Use `provider_export` as the `source.type`. For example, an Asana worker config can use this source block.

```json
{
  "type": "provider_export",
  "provider": "asana",
  "path": "inbox/export.csv"
}
```

A relative `path` is relative to `state_dir`. An absolute path selects a file or folder elsewhere on the worker host. Use a distinct `device` and `state_dir` for each worker instance. Run `recallos-pi-browser-bridge run connector.json --once` for a one-time import. A running service rereads the export at its configured interval and accepts **Sync now** from the desktop.

## What the worker reads

| Format | Input | Stored in RecallOS |
| --- | --- | --- |
| CSV | One UTF-8, comma-delimited file with column headers. Excel also accepts semicolons. If both separators form valid columns, add `sep=;` or `sep=,` on its own first line to select one. Quoted cells can contain commas and line breaks. | Task or table records with the row's text. Task fields such as status and due date are captured when present. Todoist imports task rows. |
| Markdown | A `.md` or `.markdown` file or a folder of notes. Simplenote also accepts exported `.txt` notes. | One note per file. Attachments, archives, hidden entries, and symbolic links inside folders are skipped. |
| Bookmark HTML | A Netscape-format `.html` or `.htm` export. | HTTP and HTTPS URLs and bookmark titles. Links containing user information are skipped. |
| iCalendar | One UTF-8 `.ics` file. | Events and recurrence rules with their IDs and dates. The importer retains the rules without expanding each occurrence. |
| OPML | One UTF-8 `.opml` or `.xml` file containing subscriptions. | Feed URLs, titles and descriptions when supplied. Readers of the destination domain can see complete feed URLs, including private subscription tokens in paths or query parameters. Remove private feed links before importing into a shared domain. |

An export file can be up to 8 MiB. A notes folder can contain up to 64 MiB of eligible files across 25,000 examined entries and 32 directory levels. The worker imports up to 10,000 records per run, subject to the shared projection limits. CSV allows up to 1,024 columns.

## Refresh an export

Keep the same worker device and export path when replacing a file. Stage the replacement separately, then rename it over the previous export so a polling worker sees a complete file. CSV rows keep their identity when a recognized ID column has unique values. Without IDs, identical rows retain their keys even when reordered. Editing an ID-less row creates a new record. Folder notes use their relative paths, calendar events use `UID` and recurrence ID, and bookmarks and subscriptions use their URLs.

When the export omits a record, RecallOS keeps the earlier evidence. A parse failure also leaves earlier evidence intact. If the hub rejects a batch after earlier batches were accepted, rerunning updates or deduplicates those records using the same IDs.

The worker parses files on the host and sends the projected records to your configured RecallOS hub under the worker token's domain grants. It never signs into the provider or requests the URLs found in an export. For a hub that must keep imported content out of optional Codex processing, start it with `recallos-hub serve --without-codex`. [Codex configuration](ai.md)
