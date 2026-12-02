use std::{collections::HashSet, path::Path};

use async_trait::async_trait;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use serde_json::Value;

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, MAX_FILE_BYTES, Result, Scope, SyncResult,
    document, fields, http::MAX_PAGES, id, list, string,
};

pub struct Organato {
    api: ApiClient,
    scope: Scope,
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
        })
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
        let subjects = self.api.get_json(&["subjects"]).await?;
        let mut result = SyncResult::default();
        let mut subject_ids = HashSet::new();
        for subject in subjects["subjects"].as_array().ok_or(Error::Format)? {
            let subject_id = id(subject, "id")?;
            let mut record = IngestedRecord::new(
                "organato",
                format!("subject:{subject_id}"),
                &self.scope,
                "subject",
                string(subject, "displayName"),
            );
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
                Some(Value::Null) => return Ok(result),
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
