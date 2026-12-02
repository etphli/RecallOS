use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use url::Url;

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, MAX_FILE_BYTES, Result, Scope, SyncResult,
    document, fields, http::MAX_PAGES, id, list, string,
};

const DRIVE_FIELDS: &str = "id,name,mimeType,description,webViewLink,modifiedTime,parents,trashed";

#[derive(Clone, Copy)]
pub enum GoogleService {
    Drive,
    Gmail,
    Calendar,
}

impl GoogleService {
    pub fn scope(self) -> &'static str {
        match self {
            Self::Drive => "https://www.googleapis.com/auth/drive.readonly",
            Self::Gmail => "https://www.googleapis.com/auth/gmail.readonly",
            Self::Calendar => "https://www.googleapis.com/auth/calendar.events.readonly",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Drive => "gdrive",
            Self::Gmail => "gmail",
            Self::Calendar => "gcal",
        }
    }

    fn base(self) -> &'static str {
        match self {
            Self::Drive => "https://www.googleapis.com/drive/v3",
            Self::Gmail => "https://gmail.googleapis.com/gmail/v1",
            Self::Calendar => "https://www.googleapis.com/calendar/v3",
        }
    }
}

pub struct Google {
    api: ApiClient,
    scope: Scope,
    service: GoogleService,
    folder_domains: BTreeMap<String, String>,
}

impl Google {
    pub fn new(
        service: GoogleService,
        token: String,
        scope: Scope,
        folder_domains: BTreeMap<String, String>,
    ) -> Result<Self> {
        Self::with_base(service, service.base(), token, scope, folder_domains)
    }

    pub fn with_base(
        service: GoogleService,
        base: &str,
        token: String,
        scope: Scope,
        folder_domains: BTreeMap<String, String>,
    ) -> Result<Self> {
        Ok(Self {
            api: ApiClient::new(base, token)?,
            scope,
            service,
            folder_domains,
        })
    }

    async fn page(&self, initial: &Url, token: Option<&str>, key: &str) -> Result<Value> {
        let mut url = initial.clone();
        if let Some(token) = token {
            url.query_pairs_mut().append_pair(key, token);
        }
        self.api.json(url).await
    }

    async fn pages(&self, initial: Url, collection: &str) -> Result<(Vec<Value>, Value)> {
        let mut items = Vec::new();
        let mut token = None::<String>;
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            let page = self.page(&initial, token.as_deref(), "pageToken").await?;
            if page["incompleteSearch"] == true {
                return Err(Error::Limit);
            }
            items.extend_from_slice(list(&page, collection)?);
            let next = string(&page, "nextPageToken");
            if next.is_empty() {
                return Ok((items, page));
            }
            if !seen.insert(next.to_owned()) {
                return Err(Error::Limit);
            }
            token = Some(next.to_owned());
        }
        Err(Error::Limit)
    }

    fn record(
        &self,
        value: &Value,
        kind: &str,
        title: &str,
        link_field: &str,
    ) -> Result<IngestedRecord> {
        let mut record = IngestedRecord::new(
            self.service.name(),
            id(value, "id")?,
            &self.scope,
            kind,
            title,
        );
        record.raw_uri = value[link_field].as_str().map(str::to_owned);
        Ok(record)
    }

    async fn drive_scope(
        &self,
        file: &Value,
        cache: &mut BTreeMap<String, Option<String>>,
    ) -> Result<Option<String>> {
        if self.folder_domains.is_empty() {
            return Ok(None);
        }
        let Some(mut parent) = list(file, "parents")?
            .first()
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        let mut ancestors = Vec::new();
        let domain = loop {
            if let Some(domain) = self.folder_domains.get(&parent) {
                break Some(domain.clone());
            }
            if let Some(domain) = cache.get(&parent) {
                break domain.clone();
            }
            if ancestors.len() >= 100 || ancestors.contains(&parent) {
                return Err(Error::Limit);
            }
            let mut url = self.api.endpoint(&["files", &parent])?;
            url.query_pairs_mut()
                .append_pair("fields", "parents")
                .append_pair("supportsAllDrives", "true");
            let folder = self.api.json(url).await?;
            ancestors.push(parent);
            let Some(next) = list(&folder, "parents")?.first().and_then(Value::as_str) else {
                break None;
            };
            parent = next.to_owned();
        };
        for ancestor in ancestors {
            cache.insert(ancestor, domain.clone());
        }
        Ok(domain)
    }

    async fn drive(&self, cursor: Option<&str>) -> Result<SyncResult> {
        let (files, cursor) = if let Some(cursor) = cursor {
            let mut url = self.api.endpoint(&["changes"])?;
            // The first page and subsequent pages use the same parameter name.
            url.query_pairs_mut().extend_pairs([
                ("fields", format!("nextPageToken,newStartPageToken,changes(fileId,removed,file({DRIVE_FIELDS}))").as_str()),
                ("pageSize", "1000"), ("supportsAllDrives", "true"), ("includeItemsFromAllDrives", "true"),
            ]);
            let mut next = cursor.to_owned();
            let mut seen = HashSet::new();
            let mut files = BTreeMap::new();
            let end = loop {
                if seen.len() >= MAX_PAGES || !seen.insert(next.clone()) {
                    return Err(Error::Limit);
                }
                let page = match self.page(&url, Some(&next), "pageToken").await {
                    Err(Error::Http(410)) => return self.drive_baseline().await,
                    page => page?,
                };
                for change in list(&page, "changes")? {
                    let key = id(change, "fileId")?;
                    if change["removed"] == true {
                        files.remove(&key);
                    } else if change["file"].is_object() {
                        files.insert(key, change["file"].clone());
                    }
                }
                let more = string(&page, "nextPageToken");
                if more.is_empty() {
                    break id(&page, "newStartPageToken")?;
                }
                next = more.to_owned();
            };
            // A moved folder can change its descendants' domains without generating individual changes.
            if !self.folder_domains.is_empty()
                && files
                    .values()
                    .any(|file| string(file, "mimeType") == "application/vnd.google-apps.folder")
            {
                return self.drive_baseline().await;
            }
            (files.into_values().collect(), end)
        } else {
            return self.drive_baseline().await;
        };
        self.drive_records(files, cursor).await
    }

    async fn drive_baseline(&self) -> Result<SyncResult> {
        let mut start_url = self.api.endpoint(&["changes", "startPageToken"])?;
        start_url
            .query_pairs_mut()
            .append_pair("supportsAllDrives", "true");
        let cursor = id(&self.api.json(start_url).await?, "startPageToken")?;
        let mut url = self.api.endpoint(&["files"])?;
        url.query_pairs_mut().extend_pairs([
            ("q", "trashed = false"),
            (
                "fields",
                &format!("nextPageToken,incompleteSearch,files({DRIVE_FIELDS})"),
            ),
            ("pageSize", "1000"),
            ("supportsAllDrives", "true"),
            ("includeItemsFromAllDrives", "true"),
        ]);
        let (files, _) = self.pages(url, "files").await?;
        self.drive_records(files, cursor).await
    }

    async fn drive_records(&self, files: Vec<Value>, cursor: String) -> Result<SyncResult> {
        let mut result = SyncResult {
            next_cursor: Some(cursor),
            ..Default::default()
        };
        let mut folder_cache = BTreeMap::new();
        for file in files {
            let mime = string(&file, "mimeType");
            if file["trashed"] == true
                || matches!(
                    mime,
                    "application/vnd.google-apps.folder" | "application/vnd.google-apps.shortcut"
                )
            {
                continue;
            }
            let mut record = self.record(&file, "file", string(&file, "name"), "webViewLink")?;
            if let Some(domain) = self.drive_scope(&file, &mut folder_cache).await? {
                record.domain_id = domain;
            } else if !self.folder_domains.is_empty() {
                record.confidence = Some(0.5);
            }
            record.properties = fields(&file, &["mimeType", "modifiedTime", "parents"]);
            let document_format = match mime {
                "application/vnd.google-apps.document" => Some("text/markdown"),
                "application/vnd.google-apps.spreadsheet" => Some("text/csv"),
                "application/vnd.google-apps.presentation" => Some("application/pdf"),
                _ => None,
            };
            let path = Path::new(&record.title);
            let url = if let Some(format) = document_format {
                let mut url = self
                    .api
                    .endpoint(&["files", &record.external_id, "export"])?;
                url.query_pairs_mut().append_pair("mimeType", format);
                Some(url)
            } else if document::supported(path)
                || mime.starts_with("text/")
                || matches!(
                    mime,
                    "application/pdf"
                        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                )
            {
                let mut url = self.api.endpoint(&["files", &record.external_id])?;
                url.query_pairs_mut()
                    .append_pair("alt", "media")
                    .append_pair("supportsAllDrives", "true");
                Some(url)
            } else {
                None
            };
            record.raw_text = string(&file, "description").to_owned();
            if let Some(url) = url {
                match self.api.download(url, MAX_FILE_BYTES).await {
                    Ok((_, bytes)) => {
                        match document::extract(path, document_format.unwrap_or(mime), &bytes) {
                            Ok(text) => record.raw_text = text,
                            Err(_) => result.warnings += 1,
                        }
                    }
                    // The file can disappear between the listing and the download.
                    Err(Error::Http(404) | Error::Limit) => result.warnings += 1,
                    Err(error) => return Err(error),
                }
            }
            result.push(record)?;
        }
        Ok(result)
    }

    async fn gmail(&self) -> Result<SyncResult> {
        let mut url = self.api.endpoint(&["users", "me", "threads"])?;
        url.query_pairs_mut().append_pair("maxResults", "100");
        let (threads, _) = self.pages(url, "threads").await?;
        let mut result = SyncResult::default();
        for ref_thread in threads {
            let thread_id = id(&ref_thread, "id")?;
            let mut url = self.api.endpoint(&["users", "me", "threads", &thread_id])?;
            url.query_pairs_mut().append_pair("format", "full");
            let thread = match self.api.json(url).await {
                Ok(thread) => thread,
                Err(Error::Http(404)) => {
                    result.warnings += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let messages = list(&thread, "messages")?;
            let mut subject = "";
            let mut body = String::new();
            let mut envelope = Vec::new();
            for message in messages {
                let payload = &message["payload"];
                let headers = list(payload, "headers")?;
                let header = |key: &str| {
                    headers
                        .iter()
                        .find(|header| string(header, "name").eq_ignore_ascii_case(key))
                        .map(|header| string(header, "value"))
                        .unwrap_or_default()
                };
                if subject.is_empty() {
                    subject = header("Subject");
                }
                let text = gmail_text(payload, 0)?;
                body.push_str(if text.is_empty() {
                    string(message, "snippet")
                } else {
                    &text
                });
                body.push_str("\n\n");
                envelope.push(serde_json::json!({
                    "id": message["id"], "from": header("From"), "to": header("To"),
                    "date": header("Date"), "labels": message["labelIds"],
                }));
            }
            let mut record = self.record(&thread, "email", subject, "")?;
            record.raw_text = body;
            record
                .properties
                .insert("messages".into(), Value::Array(envelope));
            result.push(record)?;
        }
        Ok(result)
    }

    async fn calendar(&self, cursor: Option<&str>) -> Result<SyncResult> {
        let (events, last) = match self.calendar_pages(cursor).await {
            Err(Error::Http(410)) if cursor.is_some() => self.calendar_pages(None).await?,
            result => result?,
        };
        let mut result = SyncResult {
            next_cursor: Some(id(&last, "nextSyncToken")?),
            ..Default::default()
        };
        for event in events {
            if event["status"] == "cancelled" {
                continue;
            }
            let mut record = self.record(&event, "event", string(&event, "summary"), "htmlLink")?;
            record.raw_text = document::html(string(&event, "description"))?;
            record.properties = fields(
                &event,
                &[
                    "start",
                    "end",
                    "location",
                    "status",
                    "updated",
                    "recurrence",
                ],
            );
            if let Some(start) = event["start"]["dateTime"]
                .as_str()
                .or_else(|| event["start"]["date"].as_str())
            {
                record.properties.insert("start_at".into(), start.into());
            }
            result.push(record)?;
        }
        Ok(result)
    }

    async fn calendar_pages(&self, cursor: Option<&str>) -> Result<(Vec<Value>, Value)> {
        let mut url = self.api.endpoint(&["calendars", "primary", "events"])?;
        url.query_pairs_mut()
            .extend_pairs([("showDeleted", "true"), ("maxResults", "2500")]);
        if let Some(cursor) = cursor {
            url.query_pairs_mut().append_pair("syncToken", cursor);
        }
        self.pages(url, "items").await
    }
}

#[async_trait]
impl ConnectorSync for Google {
    async fn sync(&self, cursor: Option<&str>) -> Result<SyncResult> {
        match self.service {
            GoogleService::Drive => self.drive(cursor).await,
            GoogleService::Gmail => self.gmail().await,
            GoogleService::Calendar => self.calendar(cursor).await,
        }
    }
}

fn gmail_text(part: &Value, depth: usize) -> Result<String> {
    if depth >= 100 {
        return Err(Error::Limit);
    }
    if !string(part, "filename").is_empty() {
        return Ok(String::new());
    }
    let mime = string(part, "mimeType");
    let parts = list(part, "parts")?;
    if mime.eq_ignore_ascii_case("multipart/alternative") {
        for kind in ["text/plain", "text/html"] {
            if let Some(part) = parts.iter().find(|part| string(part, "mimeType") == kind) {
                let body = gmail_text(part, depth + 1)?;
                if !body.is_empty() {
                    return Ok(body);
                }
            }
        }
    }
    if !parts.is_empty() {
        let bodies: Result<Vec<_>> = parts
            .iter()
            .map(|part| gmail_text(part, depth + 1))
            .collect();
        return Ok(bodies?
            .into_iter()
            .filter(|body| !body.is_empty())
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let data = string(&part["body"], "data");
    if data.is_empty() || !matches!(mime, "text/plain" | "text/html") {
        return Ok(String::new());
    }
    let data = URL_SAFE_NO_PAD
        .decode(data.trim_end_matches('='))
        .map_err(|_| Error::Format)?;
    let text = String::from_utf8_lossy(&data);
    if mime == "text/html" {
        document::html(&text)
    } else {
        Ok(text.into_owned())
    }
}
