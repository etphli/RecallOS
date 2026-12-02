use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use async_trait::async_trait;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use csv::StringRecord;
use roxmltree::{Document, ParsingOptions};
use serde::Deserialize;
use sha2::Digest;
use url::Url;

use crate::{
    ConnectorSync, Error, IngestedRecord, Result, Scope, SyncResult, bounded, document, hash,
    imports,
};

const CATALOG: &str =
    include_str!("../../../apps/desktop/src/views/connectors/import-presets.json");
pub const MAX_EXPORT_BYTES: usize = 8 * 1024 * 1024;
const MAX_FOLDER_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 25_000;
const MAX_DEPTH: usize = 32;
const MAX_CSV_COLUMNS: usize = 1024;
const MAX_FIELD_BYTES: usize = 4096;
const MAX_ROW_TEXT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Csv,
    Markdown,
    Bookmarks,
    Ics,
    Opml,
}

#[derive(Deserialize)]
pub struct ProviderPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub format: ExportFormat,
    category: &'static str,
}

impl ProviderPreset {
    pub fn find(id: &str) -> Result<&'static Self> {
        static PRESETS: OnceLock<serde_json::Result<Vec<ProviderPreset>>> = OnceLock::new();
        PRESETS
            .get_or_init(|| serde_json::from_str(CATALOG))
            .as_ref()
            .map_err(|_| Error::Configuration)?
            .iter()
            .find(|preset| preset.id == id)
            .ok_or(Error::Configuration)
    }

    pub fn accepts(&self, path: &Path) -> bool {
        let extension = document::extension(path);
        match self.format {
            ExportFormat::Csv => extension == "csv",
            ExportFormat::Markdown => {
                matches!(extension.as_str(), "md" | "markdown")
                    || self.id == "simplenote" && extension == "txt"
            }
            ExportFormat::Bookmarks => matches!(extension.as_str(), "html" | "htm"),
            ExportFormat::Ics => extension == "ics",
            ExportFormat::Opml => matches!(extension.as_str(), "opml" | "xml"),
        }
    }
}

pub struct ProviderExport {
    preset: &'static ProviderPreset,
    path: PathBuf,
    scope: Scope,
}

impl ProviderExport {
    pub fn new(provider: &str, path: PathBuf, scope: Scope) -> Result<Self> {
        Ok(Self {
            preset: ProviderPreset::find(provider)?,
            path,
            scope,
        })
    }
}

#[async_trait]
impl ConnectorSync for ProviderExport {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        let preset = self.preset;
        let path = self.path.clone();
        let scope = self.scope.clone();
        tokio::task::spawn_blocking(move || import_path(preset, &path, &scope))
            .await
            .map_err(|_| Error::Io)?
    }
}

/// Project bytes already read by the caller from an approved file. Keep the export key
/// stable when replacing that file. Only its hash is sent to the hub.
pub fn import_bytes(
    provider: &str,
    export_key: &str,
    bytes: &[u8],
    scope: &Scope,
) -> Result<SyncResult> {
    if export_key.is_empty() {
        return Err(Error::Configuration);
    }
    parse(
        ProviderPreset::find(provider)?,
        Path::new(export_key),
        &prefix(export_key.as_bytes()),
        bytes,
        scope,
    )
}

fn prefix(key: &[u8]) -> String {
    format!("export:{}:", hash(key))
}

fn import_path(preset: &ProviderPreset, path: &Path, scope: &Scope) -> Result<SyncResult> {
    let name = path.file_name().ok_or(Error::Configuration)?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|_| Error::Io)?;
    let key = parent.join(name);
    let dir = Dir::open_ambient_dir(parent, ambient_authority()).map_err(|_| Error::Io)?;
    let metadata = dir.symlink_metadata(name).map_err(|_| Error::Io)?;
    let namespace = prefix(key.as_os_str().as_encoded_bytes());

    if metadata.is_dir() && preset.format == ExportFormat::Markdown {
        let root = dir.open_dir_nofollow(name).map_err(|_| Error::Io)?;
        let mut scan = NotesScan {
            preset,
            namespace: &namespace,
            scope,
            entries: 0,
            bytes: 0,
            result: SyncResult::default(),
        };
        scan.visit(&root, Path::new(""), 0)?;
        return Ok(scan.result);
    }
    if !metadata.is_file() || !preset.accepts(path) {
        return Err(Error::Format);
    }
    parse(
        preset,
        path,
        &namespace,
        &read(&dir, Path::new(name))?,
        scope,
    )
}

fn read(dir: &Dir, name: &Path) -> Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        // The entry can be replaced between discovery and opening.
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    if name.to_string_lossy().contains(':') {
        return Err(Error::Format);
    }
    let file = dir.open_with(name, &options).map_err(|_| Error::Io)?;
    let metadata = file.metadata().map_err(|_| Error::Io)?;
    if !metadata.is_file() {
        return Err(Error::Format);
    }
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(Error::Format);
        }
    }
    document::read_bounded(file, MAX_EXPORT_BYTES)
}

struct NotesScan<'a> {
    preset: &'a ProviderPreset,
    namespace: &'a str,
    scope: &'a Scope,
    entries: usize,
    bytes: usize,
    result: SyncResult,
}

impl NotesScan<'_> {
    fn visit(&mut self, dir: &Dir, relative: &Path, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::Limit);
        }
        for entry in dir.entries().map_err(|_| Error::Io)? {
            self.entries += 1;
            if self.entries > MAX_ENTRIES {
                return Err(Error::Limit);
            }
            let entry = entry.map_err(|_| Error::Io)?;
            let name = entry.file_name();
            let name = Path::new(&name);
            let label = name.as_os_str().to_string_lossy();
            if label.starts_with('.') || label == "__MACOSX" {
                continue;
            }
            let kind = entry.file_type().map_err(|_| Error::Io)?;
            let relative = relative.join(name);
            if kind.is_dir() {
                let child = dir.open_dir_nofollow(name).map_err(|_| Error::Io)?;
                self.visit(&child, &relative, depth + 1)?;
            } else if kind.is_file() && self.preset.accepts(name) {
                let bytes = read(dir, name)?;
                self.bytes += bytes.len();
                if self.bytes > MAX_FOLDER_BYTES {
                    return Err(Error::Limit);
                }
                self.result.push(note(
                    self.preset.id,
                    &format!(
                        "{}note:{}",
                        self.namespace,
                        hash(relative.as_os_str().as_encoded_bytes())
                    ),
                    title_from_path(name),
                    utf8(&bytes)?,
                    self.scope,
                ))?;
            }
        }
        Ok(())
    }
}

fn title_from_path(path: &Path) -> &str {
    path.file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("Imported export")
}

fn utf8(bytes: &[u8]) -> Result<&str> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Format)?;
    Ok(text.trim_start_matches('\u{feff}'))
}

fn parse(
    preset: &ProviderPreset,
    path: &Path,
    namespace: &str,
    bytes: &[u8],
    scope: &Scope,
) -> Result<SyncResult> {
    if bytes.len() > MAX_EXPORT_BYTES {
        return Err(Error::Limit);
    }
    let text = utf8(bytes)?;
    let name = title_from_path(path);
    match preset.format {
        ExportFormat::Csv => table(preset, namespace, text, scope),
        ExportFormat::Markdown => {
            let mut result = SyncResult::default();
            result.push(note(preset.id, namespace, name, text, scope))?;
            Ok(result)
        }
        ExportFormat::Bookmarks => imports::bookmarks(text.as_bytes(), preset.id, namespace, scope),
        ExportFormat::Ics => imports::calendar(text.as_bytes(), name, preset.id, namespace, scope),
        ExportFormat::Opml => feeds(preset.id, namespace, text, scope),
    }
}

fn note(connector: &str, id: &str, name: &str, text: &str, scope: &Scope) -> IngestedRecord {
    let title = text
        .lines()
        .map(str::trim)
        .find_map(|line| {
            line.strip_prefix("# ")
                .filter(|title| !title.trim().is_empty())
        })
        .unwrap_or(name);
    let mut record = IngestedRecord::new(connector, id, scope, "note", title);
    record.raw_text = bounded(text, MAX_ROW_TEXT_BYTES);
    record
}

fn column_key(header: &str) -> String {
    header
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

// The csv reader accepts a quote in the middle of an unquoted field. During
// delimiter detection that permissiveness can make the wrong dialect look valid.
fn valid_quote_boundaries(text: &str, delimiter: u8) -> bool {
    let mut bytes = text.bytes().peekable();
    let mut quoted = false;
    let mut field_start = true;
    while let Some(byte) = bytes.next() {
        if quoted {
            if byte != b'"' {
                continue;
            }
            if bytes.next_if_eq(&b'"').is_some() {
                continue;
            }
            if bytes
                .peek()
                .is_some_and(|&next| next != delimiter && !matches!(next, b'\n' | b'\r'))
            {
                return false;
            }
            quoted = false;
        } else if byte == b'"' {
            if !field_start {
                return false;
            }
            quoted = true;
        }
        field_start = byte == delimiter || matches!(byte, b'\n' | b'\r');
    }
    !quoted
}

fn table(
    preset: &ProviderPreset,
    namespace: &str,
    text: &str,
    scope: &Scope,
) -> Result<SyncResult> {
    let (text, declared) = if preset.id == "excel" {
        match text
            .split_once('\n')
            .map(|(line, rest)| (line.trim_end_matches('\r'), rest))
        {
            Some(("sep=;", rest)) => (rest, Some(b';')),
            Some(("sep=,", rest)) => (rest, Some(b',')),
            _ => (text, None),
        }
    } else {
        (text, None)
    };
    let open = |delimiter| {
        csv::ReaderBuilder::new()
            .delimiter(delimiter)
            .from_reader(text.as_bytes())
    };
    let delimiter = if let Some(delimiter) = declared {
        delimiter
    } else if preset.id == "excel" && open(b';').headers().map_err(|_| Error::Format)?.len() > 1 {
        if open(b',').headers().map_err(|_| Error::Format)?.len() <= 1 {
            b';'
        } else {
            match (
                valid_quote_boundaries(text, b',') && open(b',').records().all(|r| r.is_ok()),
                valid_quote_boundaries(text, b';') && open(b';').records().all(|r| r.is_ok()),
            ) {
                (true, false) => b',',
                (false, true) => b';',
                (true, true) => return Err(Error::AmbiguousDelimiter),
                (false, false) => return Err(Error::Format),
            }
        }
    } else {
        b','
    };
    let mut reader = open(delimiter);
    let headers = reader.headers().map_err(|_| Error::Format)?.clone();
    if headers.is_empty() || headers.iter().all(|header| header.trim().is_empty()) {
        return Err(Error::Format);
    }
    if headers.len() > MAX_CSV_COLUMNS {
        return Err(Error::Limit);
    }
    let keys: Vec<_> = headers.iter().map(column_key).collect();
    let column = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| keys.iter().position(|key| key == name))
    };
    let title = column(&[
        "title",
        "summary",
        "task name",
        "card name",
        "name",
        "subject",
        "content",
    ]);
    let id = column(&[
        "issue key",
        "issue id",
        "task id",
        "card id",
        "record id",
        "work item id",
        "id",
        "identifier",
        "key",
    ]);
    let kind = if preset.category == "Tasks" {
        "task"
    } else {
        "note"
    };
    let mut repeated = HashSet::new();
    if preset.category == "Tables"
        && let Some(index) = id
    {
        let mut seen = HashSet::new();
        for row in open(delimiter).records() {
            let row = row.map_err(|_| Error::Format)?;
            if let Some(value) = row.get(index).map(str::trim).filter(|s| !s.is_empty()) {
                if !seen.insert(value.to_owned()) {
                    repeated.insert(value.to_owned());
                }
                if seen.len() > MAX_ENTRIES {
                    return Err(Error::Limit);
                }
            }
        }
    }
    let row_type = column(&["type"]);
    let properties = [
        ("status", column(&["status", "state", "list name"])),
        ("due_at", column(&["due date", "due", "date"])),
        (
            "assignee",
            column(&["assignee", "assigned to", "assignees"]),
        ),
    ];
    let mut result = SyncResult::default();
    let mut counts = HashMap::<String, usize>::new();
    let mut known_ids = HashSet::new();
    for row in reader.records() {
        let row = row.map_err(|_| Error::Format)?;
        let cell = |index: Option<usize>| {
            index
                .and_then(|index| row.get(index))
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        if preset.id == "todoist"
            && cell(row_type).is_some_and(|value| !value.eq_ignore_ascii_case("task"))
        {
            continue;
        }
        let Some(first) = row.iter().map(str::trim).find(|s| !s.is_empty()) else {
            continue;
        };
        let key = if let Some(id) = cell(id).filter(|v| !repeated.contains(*v)) {
            let id = hash(id.as_bytes());
            if !known_ids.insert(id.clone()) {
                return Err(Error::Format);
            }
            format!("id:{id}")
        } else {
            // Content keys avoid reassigning evidence when an ID-less table is reordered.
            let mut fingerprint = sha2::Sha256::new();
            for value in row.iter() {
                fingerprint.update((value.len() as u64).to_le_bytes());
                fingerprint.update(value.as_bytes());
            }
            let key = format!("{:x}", fingerprint.finalize());
            let index = counts.entry(key.clone()).or_default();
            *index += 1;
            format!("row:{key}:{index}")
        };
        let mut record = IngestedRecord::new(
            preset.id,
            format!("{namespace}{key}"),
            scope,
            kind,
            cell(title).unwrap_or(first),
        );
        record.raw_text = row_text(&headers, &row);
        if kind == "task" {
            for (name, index) in properties {
                if let Some(value) = cell(index) {
                    let formatted = if preset.id == "clickup" && name == "due_at" {
                        value
                            .parse::<i64>()
                            .ok()
                            .and_then(chrono::DateTime::from_timestamp_millis)
                            .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
                    } else {
                        None
                    };
                    record.properties.insert(
                        name.into(),
                        formatted
                            .unwrap_or_else(|| bounded(value, MAX_FIELD_BYTES))
                            .into(),
                    );
                }
            }
        }
        result.push(record)?;
    }
    Ok(result)
}

fn row_text(headers: &StringRecord, row: &StringRecord) -> String {
    let mut text = String::new();
    for (index, (header, value)) in headers.iter().zip(row).enumerate() {
        if text.len() >= MAX_ROW_TEXT_BYTES {
            break;
        }
        if value.trim().is_empty() {
            continue;
        }
        let label = if header.trim().is_empty() {
            format!("Column {}", index + 1)
        } else {
            bounded(header.trim(), 256)
        };
        text.push_str(&label);
        text.push_str(": ");
        text.push_str(&bounded(
            value.trim(),
            MAX_ROW_TEXT_BYTES.saturating_sub(text.len()),
        ));
        text.push('\n');
    }
    bounded(text.trim_end(), MAX_ROW_TEXT_BYTES)
}

fn feeds(connector: &str, namespace: &str, text: &str, scope: &Scope) -> Result<SyncResult> {
    let options = ParsingOptions {
        nodes_limit: MAX_ENTRIES as u32,
        ..ParsingOptions::default()
    };
    let xml = Document::parse_with_options(text, options).map_err(|error| match error {
        roxmltree::Error::NodesLimitReached => Error::Limit,
        _ => Error::Format,
    })?;
    let body = xml
        .root_element()
        .children()
        .find(|node| node.has_tag_name("body"))
        .filter(|_| xml.root_element().has_tag_name("opml"))
        .ok_or(Error::Format)?;
    let mut result = SyncResult::default();
    let mut seen = HashSet::new();
    for outline in body
        .descendants()
        .filter(|node| node.has_tag_name("outline"))
    {
        let Some(link) = outline.attribute("xmlUrl") else {
            continue;
        };
        let Some(mut url) = safe_url(link) else {
            result.warnings += 1;
            continue;
        };
        url.set_fragment(None);
        if !seen.insert(url.clone()) {
            continue;
        }
        let title = outline
            .attribute("title")
            .or_else(|| outline.attribute("text"))
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(url.as_str());
        let mut record = IngestedRecord::new(
            connector,
            format!("{namespace}feed:{}", hash(url.as_str().as_bytes())),
            scope,
            "note",
            title,
        );
        if let Some(description) = outline.attribute("description") {
            record.raw_text = bounded(description, MAX_ROW_TEXT_BYTES);
        }
        if let Some(site) = outline.attribute("htmlUrl").and_then(safe_url) {
            record
                .properties
                .insert("website".into(), site.to_string().into());
        }
        record.raw_uri = Some(url.into());
        result.push(record)?;
    }
    Ok(result)
}

fn safe_url(link: &str) -> Option<Url> {
    if link.len() > MAX_FIELD_BYTES {
        return None;
    }
    Url::parse(link).ok().filter(|url| {
        matches!(url.scheme(), "https" | "http")
            && url.username().is_empty()
            && url.password().is_none()
    })
}
