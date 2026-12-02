use std::{collections::HashSet, path::Path};

use async_trait::async_trait;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;
use url::Url;

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, MAX_FILE_BYTES, Result, Scope, SyncResult,
    document, fields, hash, http::MAX_PAGES, id, list, string,
};

#[derive(Clone, Copy)]
pub enum GraphService {
    Outlook,
    OneNote,
}

impl GraphService {
    pub fn name(self) -> &'static str {
        match self {
            Self::Outlook => "outlook",
            Self::OneNote => "onenote",
        }
    }

    pub fn scope(self) -> &'static str {
        match self {
            Self::Outlook => {
                "https://graph.microsoft.com/Mail.Read https://graph.microsoft.com/Calendars.Read"
            }
            Self::OneNote => "https://graph.microsoft.com/Notes.Read",
        }
    }
}

pub struct MicrosoftGraph {
    api: ApiClient,
    scope: Scope,
    service: GraphService,
}

impl MicrosoftGraph {
    pub fn new(service: GraphService, token: String, scope: Scope) -> Result<Self> {
        Self::with_base("https://graph.microsoft.com/v1.0", service, token, scope)
    }

    pub fn with_base(
        base: &str,
        service: GraphService,
        token: String,
        scope: Scope,
    ) -> Result<Self> {
        let mut headers = HeaderMap::new();
        if matches!(service, GraphService::Outlook) {
            headers.insert(
                "prefer",
                HeaderValue::from_static(
                    "IdType=\"ImmutableId\", outlook.body-content-type=\"text\"",
                ),
            );
        }
        Ok(Self {
            api: ApiClient::new(base, token)?.with_headers(headers),
            scope,
            service,
        })
    }

    async fn pages(&self, mut url: Url) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            if !seen.insert(url.clone()) {
                return Err(Error::Limit);
            }
            let page = self.api.json(url.clone()).await?;
            if !page["value"].is_array() {
                return Err(Error::Format);
            }
            all.extend_from_slice(list(&page, "value")?);
            let Some(next) = page["@odata.nextLink"].as_str() else {
                return Ok(all);
            };
            url = self.api.checked_link(&url, next)?;
        }
        Err(Error::Limit)
    }

    async fn outlook(&self) -> Result<SyncResult> {
        let mut messages = self.api.endpoint(&["me", "messages"])?;
        messages.query_pairs_mut().extend_pairs([
            ("$select", "id,subject,body,from,toRecipients,ccRecipients,receivedDateTime,conversationId,internetMessageId,webLink,hasAttachments"),
            ("$top", "50"),
        ]);
        let mut result = SyncResult::default();
        for message in self.pages(messages).await? {
            let message_id = id(&message, "id")?;
            let mut record = IngestedRecord::new(
                "outlook",
                format!("graph:message:{message_id}"),
                &self.scope,
                "email",
                string(&message, "subject"),
            );
            record.raw_text = graph_body(&message)?;
            record.raw_uri = message["webLink"].as_str().map(str::to_owned);
            record.properties = fields(
                &message,
                &[
                    "from",
                    "toRecipients",
                    "ccRecipients",
                    "receivedDateTime",
                    "conversationId",
                    "internetMessageId",
                ],
            );
            let key = record.external_id.clone();
            result.push(record)?;
            if message["hasAttachments"] == true {
                self.outlook_attachments(&mut result, &key, &message_id)
                    .await?;
            }
        }
        let mut events = self.api.endpoint(&["me", "events"])?;
        events.query_pairs_mut().append_pair(
            "$select",
            "id,subject,body,start,end,isAllDay,isCancelled,recurrence,location,webLink,organizer",
        );
        for event in self.pages(events).await? {
            let mut record = IngestedRecord::new(
                "outlook",
                format!("graph:event:{}", id(&event, "id")?),
                &self.scope,
                "event",
                string(&event, "subject"),
            );
            record.raw_text = graph_body(&event)?;
            record.raw_uri = event["webLink"].as_str().map(str::to_owned);
            record.properties = fields(
                &event,
                &[
                    "start",
                    "end",
                    "isAllDay",
                    "isCancelled",
                    "recurrence",
                    "location",
                    "organizer",
                ],
            );
            if let Some(start) = event["start"]["dateTime"].as_str() {
                let start = if event["isAllDay"] == true {
                    start.get(..10).unwrap_or(start).to_owned()
                } else if event["start"]["timeZone"] == "UTC" && !start.ends_with('Z') {
                    format!("{start}Z")
                } else {
                    start.to_owned()
                };
                record.properties.insert("start_at".into(), start.into());
            }
            result.push(record)?;
        }
        Ok(result)
    }

    async fn outlook_attachments(
        &self,
        result: &mut SyncResult,
        parent: &str,
        message_id: &str,
    ) -> Result<()> {
        let path = ["me", "messages", message_id, "attachments"];
        let mut url = self.api.endpoint(&path)?;
        url.query_pairs_mut()
            .append_pair("$select", "id,name,contentType,size,isInline");
        for attachment in self.pages(url).await? {
            let name = string(&attachment, "name");
            let mime = string(&attachment, "contentType");
            if attachment["isInline"] == true
                || attachment["@odata.type"] != "#microsoft.graph.fileAttachment"
                || !(document::supported(Path::new(name)) || mime.starts_with("text/"))
            {
                continue;
            }
            if attachment["size"]
                .as_u64()
                .is_some_and(|size| size > MAX_FILE_BYTES as u64)
            {
                result.warnings += 1;
                continue;
            }
            let attachment_id = id(&attachment, "id")?;
            let url = self.api.endpoint(&[
                path[0],
                path[1],
                path[2],
                path[3],
                &attachment_id,
                "$value",
            ])?;
            let data = match self.api.download(url, MAX_FILE_BYTES).await {
                Ok((_, bytes)) => bytes,
                Err(Error::Limit | Error::Http(404)) => {
                    result.warnings += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let text = match document::extract(Path::new(name), mime, &data) {
                Ok(text) => text,
                Err(_) => {
                    result.warnings += 1;
                    continue;
                }
            };
            let mut record = IngestedRecord::new(
                "outlook",
                format!("graph:attachment:{}", hash(attachment_id.as_bytes())),
                &self.scope,
                "file",
                name,
            );
            record.raw_text = text;
            record.link("ATTACHED_TO", parent);
            result.push(record)?;
        }
        Ok(())
    }

    async fn onenote(&self) -> Result<SyncResult> {
        let mut result = SyncResult::default();
        let mut known = HashSet::new();
        for notebook in self.onenote_list("notebooks").await? {
            let record = self.onenote_record(&notebook, "notebook")?;
            known.insert(record.external_id.clone());
            result.push(record)?;
        }
        let mut groups = self.onenote_list("sectionGroups").await?;
        let mut pending = Vec::new();
        for _ in 0..MAX_PAGES {
            let count = groups.len();
            for group in groups.drain(..) {
                let parent = parent_key(&group, "parentSectionGroup", "group");
                if parent.as_ref().is_some_and(|key| !known.contains(key)) {
                    pending.push(group);
                    continue;
                }
                let mut record = self.onenote_record(&group, "group")?;
                let parent = parent.or_else(|| parent_key(&group, "parentNotebook", "notebook"));
                link_known(&mut record, parent, &known);
                known.insert(record.external_id.clone());
                result.push(record)?;
            }
            if pending.is_empty() {
                break;
            }
            if pending.len() == count {
                // Missing parents can occur if access changed during pagination.
                result.warnings += pending.len();
                break;
            }
            std::mem::swap(&mut groups, &mut pending);
        }
        if !groups.is_empty() {
            return Err(Error::Limit);
        }
        for section in self.onenote_list("sections").await? {
            let mut record = self.onenote_record(&section, "section")?;
            let parent = parent_key(&section, "parentSectionGroup", "group")
                .filter(|key| known.contains(key))
                .or_else(|| parent_key(&section, "parentNotebook", "notebook"));
            link_known(&mut record, parent, &known);
            known.insert(record.external_id.clone());
            result.push(record)?;
        }
        for page in self.onenote_list("pages").await? {
            let page_id = id(&page, "id")?;
            let url = self
                .api
                .endpoint(&["me", "onenote", "pages", &page_id, "content"])?;
            let bytes = match self.api.download(url.clone(), MAX_FILE_BYTES).await {
                Ok((_, bytes)) => bytes,
                Err(Error::Limit | Error::Http(404)) => {
                    result.warnings += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let html = std::str::from_utf8(&bytes).map_err(|_| Error::Format)?;
            let mut record = self.onenote_record(&page, "page")?;
            record.raw_text = document::html(html)?;
            record.raw_uri = page["links"]["oneNoteWebUrl"]["href"]
                .as_str()
                .map(str::to_owned);
            record.properties = fields(&page, &["createdDateTime", "lastModifiedDateTime"]);
            link_known(
                &mut record,
                parent_key(&page, "parentSection", "section"),
                &known,
            );
            let key = record.external_id.clone();
            result.push(record)?;
            self.onenote_attachments(&mut result, &url, &key, html)
                .await?;
        }
        Ok(result)
    }

    async fn onenote_list(&self, collection: &str) -> Result<Vec<Value>> {
        let mut url = self.api.endpoint(&["me", "onenote", collection])?;
        if matches!(collection, "sections" | "sectionGroups") {
            url.query_pairs_mut()
                .append_pair("$expand", "parentNotebook,parentSectionGroup");
        }
        self.pages(url).await
    }

    fn onenote_record(&self, item: &Value, kind: &str) -> Result<IngestedRecord> {
        let title = item["displayName"]
            .as_str()
            .unwrap_or_else(|| string(item, "title"));
        let mut record = IngestedRecord::new(
            "onenote",
            format!("graph:{kind}:{}", id(item, "id")?),
            &self.scope,
            "note",
            title,
        );
        record.properties.insert("onenote_type".into(), kind.into());
        Ok(record)
    }

    async fn onenote_attachments(
        &self,
        result: &mut SyncResult,
        page: &Url,
        parent: &str,
        html: &str,
    ) -> Result<()> {
        let resource_root = self.api.endpoint(&["me", "onenote", "resources"])?;
        let prefix = format!("{}/", resource_root.path());
        for (name, resource) in onenote_resources(html)? {
            let Ok(url) = self.api.checked_link(page, &resource) else {
                continue;
            };
            let Some(resource) = url
                .path()
                .strip_prefix(&prefix)
                .and_then(|tail| tail.strip_suffix("/$value"))
                .filter(|id| !id.is_empty() && !id.contains('/'))
            else {
                continue;
            };
            if url.query().is_some() {
                continue;
            }
            let (headers, bytes) = match self.api.download(url.clone(), MAX_FILE_BYTES).await {
                Ok(data) => data,
                Err(Error::Limit | Error::Http(404)) => {
                    result.warnings += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let mime = headers
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            let text = match document::extract(Path::new(&name), mime, &bytes) {
                Ok(text) => text,
                Err(_) => {
                    result.warnings += 1;
                    continue;
                }
            };
            let mut record = IngestedRecord::new(
                "onenote",
                format!("{parent}:attachment:{}", hash(resource.as_bytes())),
                &self.scope,
                "file",
                &name,
            );
            record.raw_text = text;
            record.link("ATTACHED_TO", parent);
            result.push(record)?;
        }
        Ok(())
    }
}

#[async_trait]
impl ConnectorSync for MicrosoftGraph {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        match self.service {
            GraphService::Outlook => self.outlook().await,
            GraphService::OneNote => self.onenote().await,
        }
    }
}

fn graph_body(value: &Value) -> Result<String> {
    let content = string(&value["body"], "content");
    if string(&value["body"], "contentType").eq_ignore_ascii_case("html") {
        document::html(content)
    } else {
        Ok(content.to_owned())
    }
}

fn parent_key(item: &Value, field: &str, kind: &str) -> Option<String> {
    item[field]["id"]
        .as_str()
        .map(|id| format!("graph:{kind}:{id}"))
}

fn link_known(record: &mut IngestedRecord, parent: Option<String>, known: &HashSet<String>) {
    if let Some(parent) = parent.filter(|parent| known.contains(parent)) {
        record.link("BELONGS_TO", parent);
    }
}

fn onenote_resources(html: &str) -> Result<Vec<(String, String)>> {
    let html = scraper::Html::parse_document(html);
    let selector =
        scraper::Selector::parse("object[data][data-attachment]").map_err(|_| Error::Format)?;
    Ok(html
        .select(&selector)
        .filter_map(|item| {
            let name = item.value().attr("data-attachment")?;
            let url = item.value().attr("data")?;
            document::supported(Path::new(name)).then(|| (name.to_owned(), url.to_owned()))
        })
        .collect())
}
