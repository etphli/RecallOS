use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Duration,
};

use async_trait::async_trait;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use serde_json::Value;
use tokio::{sync::Mutex, time::Instant};

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, MAX_FILE_BYTES, Result, Scope, SyncResult,
    document, fields, http::MAX_PAGES, id, list, string,
};

pub struct Organato {
    api: ApiClient,
    scope: Scope,
    next_request: Mutex<Instant>,
}

impl Organato {
    pub fn new(mut base: &str, token: String, scope: Scope) -> Result<Self> {
        base = base.trim_end_matches('/');
        let url = url::Url::parse(base).map_err(|_| Error::Configuration)?;
        if url.path() != "/api/v1" {
            return Err(Error::Configuration);
        }
        Ok(Self {
            api: ApiClient::new(base, token)?,
            scope,
            next_request: Mutex::new(Instant::now()),
        })
    }

    async fn pace(&self) {
        let mut next = self.next_request.lock().await;
        tokio::time::sleep_until(*next).await;
        *next = Instant::now() + Duration::from_millis(600);
    }

    async fn canvas_resources(
        &self,
        subjects: &HashMap<String, String>,
        linked_items: &HashMap<(String, String), String>,
    ) -> Result<SyncResult> {
        let mut result = SyncResult::default();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            let mut url = self.api.endpoint(&["canvas", "resources"])?;
            url.query_pairs_mut().append_pair("limit", "50");
            if let Some(after) = &cursor {
                url.query_pairs_mut().append_pair("cursor", after);
            }
            self.pace().await;
            let page = match self.api.json(url).await {
                Ok(page) => page,
                Err(Error::Http(403 | 404)) if cursor.is_none() => return Ok(result),
                Err(err) => return Err(err),
            };
            for source in list(&page, "resources")? {
                let course = if source["courseId"].is_null() {
                    None
                } else {
                    Some(id(source, "courseId")?)
                };
                let kind = id(source, "kind")?;
                let item = id(source, "id")?;
                let stable_key =
                    serde_json::to_string(&(&kind, &course, &item)).map_err(|_| Error::Format)?;
                let linked_item = if kind == "assignments" {
                    course
                        .as_ref()
                        .and_then(|course| linked_items.get(&(course.clone(), item)))
                } else {
                    None
                };
                let node_kind = match kind.as_str() {
                    "assignments" if linked_item.is_none() => "assignment",
                    "courses" => "subject",
                    "calendar" | "planner" => "event",
                    "files" => "file",
                    _ => "note",
                };
                let mut record = IngestedRecord::new(
                    "organato",
                    format!("canvas:{stable_key}"),
                    &self.scope,
                    node_kind,
                    string(source, "title"),
                );
                record.raw_text =
                    serde_json::to_string(&source["data"]).map_err(|_| Error::Format)?;
                record.raw_uri = source["url"]
                    .as_str()
                    .filter(|url| url.starts_with("https://"))
                    .map(str::to_owned);
                record.metadata = fields(source, &["kind", "courseId", "truncated", "observedAt"]);
                if let Some(date) = source["date"].as_str() {
                    record.properties.insert(
                        if node_kind == "event" {
                            "start_at"
                        } else {
                            "due_at"
                        }
                        .into(),
                        date.into(),
                    );
                }
                if let Some(subject) = course.as_ref().and_then(|course| subjects.get(course)) {
                    record.link("BELONGS_TO", format!("subject:{subject}"));
                }
                if let Some(id) = linked_item {
                    record.link("RELATED_TO", id.clone());
                }
                result.push(record)?;
            }
            match page.get("nextCursor") {
                Some(Value::Null) => return Ok(result),
                Some(Value::String(after)) if !after.is_empty() && seen.insert(after.clone()) => {
                    cursor = Some(after.clone())
                }
                _ => return Err(Error::Format),
            }
        }
        Err(Error::Limit)
    }

    async fn brief(
        &self,
        link: &Value,
        item_id: &str,
        subject_id: Option<&str>,
    ) -> Result<IngestedRecord> {
        let attachment_id = id(link, "id")?;
        let url = self
            .api
            .endpoint(&["attachments", &attachment_id, "file"])?;
        self.pace().await;
        let (headers, bytes) = self.api.download(url, MAX_FILE_BYTES).await?;
        let mime = headers
            .get(CONTENT_TYPE)
            .and_then(|header| header.to_str().ok())
            .unwrap_or_default();
        let title = string(link, "label");
        let file_name = headers
            .get(CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once("filename=\""))
            .and_then(|(_, rest)| rest.split_once('"'))
            .map_or(title, |(name, _)| name);
        let mut record = IngestedRecord::new(
            "organato",
            format!("attachment:{attachment_id}"),
            &self.scope,
            "file",
            title,
        );
        record.raw_text = document::extract(Path::new(file_name), mime, &bytes)?;
        record.raw_uri = Some(string(link, "url").to_owned());
        record.metadata = fields(link, &["createdAt", "linkType"]);
        record.link("ATTACHED_TO", item_id);
        if let Some(subject_id) = subject_id {
            record.link("BELONGS_TO", format!("subject:{subject_id}"));
        }
        Ok(record)
    }
}

#[async_trait]
impl ConnectorSync for Organato {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        self.pace().await;
        let subjects = self.api.get_json(&["subjects"]).await?;
        let mut result = SyncResult::default();
        let mut subject_ids = HashSet::new();
        let mut canvas_subjects = HashMap::new();
        let mut canvas_items = HashMap::new();
        for subject in subjects["subjects"].as_array().ok_or(Error::Format)? {
            let subject_id = id(subject, "id")?;
            let mut record = IngestedRecord::new(
                "organato",
                format!("subject:{subject_id}"),
                &self.scope,
                "subject",
                string(subject, "displayName"),
            );
            if let Ok(course) = id(subject, "canvasCourseId") {
                canvas_subjects.insert(course, subject_id.clone());
            }
            subject_ids.insert(subject_id);
            record.properties = fields(subject, &["shortName", "colour", "active"]);
            result.push(record)?;
        }

        let mut seen = HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut url = self.api.endpoint(&["items"])?;
            url.query_pairs_mut()
                .extend_pairs([("limit", "200"), ("archived", "false")]);
            if let Some(cursor) = cursor.as_deref() {
                url.query_pairs_mut().append_pair("cursor", cursor);
            }
            self.pace().await;
            let page = self.api.json(url).await?;
            for item in page["items"].as_array().ok_or(Error::Format)? {
                if !item["archivedAt"].is_null() {
                    continue;
                }
                let item_id = id(item, "id")?;
                let kind = match string(item, "kind") {
                    "work" => "assignment",
                    "todo" => "todo",
                    _ => return Err(Error::Format),
                };
                let mut record = IngestedRecord::new(
                    "organato",
                    format!("item:{item_id}"),
                    &self.scope,
                    kind,
                    string(item, "displayName"),
                );
                let subject_id = item["subjectId"]
                    .as_str()
                    .filter(|id| subject_ids.contains(*id));
                if let Some(subject_id) = subject_id {
                    record.link("BELONGS_TO", format!("subject:{subject_id}"));
                }
                record.raw_text = string(item, "notesMarkdown").to_owned();
                record.properties = fields(
                    item,
                    &[
                        "version",
                        "dueAt",
                        "dueDateLocal",
                        "workingStatus",
                        "calendarEnabled",
                        "classification",
                        "subjectId",
                        "completedAt",
                        "estimatedMinutes",
                    ],
                );
                let record_id = record.external_id.clone();
                if let (Ok(course), Ok(assignment)) =
                    (id(item, "canvasCourseId"), id(item, "canvasAssignmentId"))
                {
                    canvas_items.insert((course, assignment), record_id.clone());
                }
                if kind == "todo"
                    && item["calendarEnabled"] == true
                    && (item["dueAt"].is_string() || item["dueDateLocal"].is_string())
                {
                    let mut event = record.clone();
                    event.kind = "event".into();
                    event.external_id = format!("event:{item_id}");
                    event.link("RELATED_TO", &record_id);
                    result.push(record)?;
                    result.push(event)?;
                } else {
                    result.push(record)?;
                }

                for link in list(item, "attachments")?.iter().filter(|link| {
                    link["linkType"] == "brief" && string(link, "url").starts_with("kv://")
                }) {
                    match self.brief(link, &record_id, subject_id).await {
                        Ok(record) => result.push(record)?,
                        Err(Error::Format | Error::Limit | Error::Http(404)) => {
                            result.warnings += 1
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            cursor = match page.get("nextCursor") {
                Some(Value::Null) => {
                    match self.canvas_resources(&canvas_subjects, &canvas_items).await {
                        Ok(canvas) => {
                            for record in canvas.records {
                                if let Err(error) = result.push(record) {
                                    if !matches!(error, Error::Limit) {
                                        return Err(error);
                                    }
                                    result.warnings += 1;
                                    result.warning_message = Some("The optional Canvas catalogue reached the import limit. Imported Organato work and the Canvas records that fit.".into());
                                    break;
                                }
                            }
                        }
                        Err(Error::RateLimited(seconds)) => {
                            result.warnings += 1;
                            result.retry_after_seconds = Some(seconds);
                            result.warning_message = Some("The provider limited the optional Canvas catalogue. RecallOS kept the Organato work items and will wait before trying again.".into());
                        }
                        Err(_) => {
                            result.warnings += 1;
                            result.warning_message = Some("Imported Organato work items. The optional Canvas catalog could not be read.".into());
                        }
                    }
                    return Ok(result);
                }
                Some(Value::String(cursor)) if !cursor.is_empty() => Some(cursor.clone()),
                _ => return Err(Error::Format),
            };
            if !seen.insert(cursor.clone()) {
                return Err(Error::Limit);
            }
        }
        Err(Error::Limit)
    }
}
