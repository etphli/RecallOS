use std::{
    fs::File,
    io::{BufReader, Cursor},
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use mailparse::{DispositionType, MailHeaderMap, ParsedMail};
use scraper::{Html, Selector};
use serde_json::{Value, json};
use url::Url;

use crate::{
    ConnectorSync, Error, IngestedRecord, MAX_FILE_BYTES, Result, Scope, SyncResult, document,
    fields, hash, id, list, string,
};

#[derive(Clone, Copy)]
pub enum ImportFormat {
    Outlook,
    OneNote,
    Claude,
    Breezer,
    Canva,
}

impl ImportFormat {
    pub fn name(self) -> &'static str {
        match self {
            Self::Outlook => "outlook",
            Self::OneNote => "onenote",
            Self::Claude => "claude",
            Self::Breezer => "breezer",
            Self::Canva => "canva",
        }
    }
}

pub struct ExportImport {
    pub format: ImportFormat,
    pub path: PathBuf,
    pub import_id: Option<String>,
    pub scope: Scope,
}

#[async_trait]
impl ConnectorSync for ExportImport {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        let path = self.path.clone();
        let import_id = self.import_id.clone();
        let format = self.format;
        let scope = self.scope.clone();
        tokio::task::spawn_blocking(move || import(format, &path, import_id.as_deref(), &scope))
            .await
            .map_err(|_| Error::Io)?
    }
}

pub fn import(
    format: ImportFormat,
    path: &Path,
    import_id: Option<&str>,
    scope: &Scope,
) -> Result<SyncResult> {
    let reader = BufReader::new(File::open(path).map_err(|_| Error::Io)?);
    let bytes = document::read_bounded(reader, MAX_FILE_BYTES)?;
    import_bytes(format, path, import_id, scope, &bytes)
}

pub fn import_bytes(
    format: ImportFormat,
    path: &Path,
    import_id: Option<&str>,
    scope: &Scope,
    bytes: &[u8],
) -> Result<SyncResult> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Error::Limit);
    }
    let name = path
        .file_stem()
        .and_then(|x| x.to_str())
        .ok_or(Error::Format)?;
    let extension = document::extension(path);
    match (format, extension.as_str()) {
        (ImportFormat::Outlook, "eml") => outlook_mail(bytes, name, import_id, scope),
        (ImportFormat::Outlook, "ics") => calendar(bytes, name, "outlook", "", scope),
        (ImportFormat::Claude, "json") => claude(bytes, scope),
        (ImportFormat::Breezer, "htm" | "html") => bookmarks(bytes, "breezer", "", scope),
        (
            ImportFormat::OneNote,
            "pdf" | "png" | "jpg" | "jpeg" | "md" | "markdown" | "txt" | "docx" | "html" | "htm",
        )
        | (ImportFormat::Claude, "md" | "markdown" | "txt")
        | (ImportFormat::Canva, "pdf") => {
            let key = format!("export:{}", import_id.unwrap_or(name));
            let mut note = IngestedRecord::new(format.name(), key, scope, "note", name);
            let (text, warning) = match format {
                ImportFormat::OneNote => document::extract_with_ocr(path, bytes)?,
                _ => (document::extract(path, "", bytes)?, None),
            };
            note.raw_text = text;
            if matches!(format, ImportFormat::OneNote) && extension == "pdf" {
                note.metadata.insert(
                    "pdf_ocr".into(),
                    json!({ "input_sha256": hash(bytes), "complete": warning.is_none() }),
                );
            }
            let mut result = SyncResult::default();
            if let Some(warning) = warning {
                let guidance = match warning {
                    Error::Ocr(guidance) => format!("OCR reported \"{guidance}\"."),
                    Error::Limit => "OCR exceeded its size limit. Try splitting the PDF.".into(),
                    _ => "OCR could not read the PDF. Try a new export.".into(),
                };
                result.warnings = 1;
                result.warning_message = Some(format!(
                    "Partial PDF import. Image text could not be checked this time. {guidance}"
                ));
            }
            result.push(note)?;
            Ok(result)
        }
        _ => Err(Error::Format),
    }
}

fn outlook_mail(
    bytes: &[u8],
    name: &str,
    import_id: Option<&str>,
    scope: &Scope,
) -> Result<SyncResult> {
    let mail = mailparse::parse_mail(bytes).map_err(|_| Error::Format)?;
    let headers = &mail.headers;
    let key = headers
        .get_first_value("Message-ID")
        .filter(|value| !value.trim().is_empty())
        .or_else(|| import_id.map(str::to_owned))
        .unwrap_or_else(|| hash(bytes));
    let key = format!("eml:{}", key.trim());
    let subject = headers
        .get_first_value("Subject")
        .unwrap_or_else(|| name.to_owned());
    let mut record = IngestedRecord::new("outlook", &key, scope, "email", &subject);
    for (header, property) in [
        ("From", "from"),
        ("To", "to"),
        ("Cc", "cc"),
        ("Date", "date"),
        ("Message-ID", "message_id"),
    ] {
        if let Some(value) = headers.get_first_value(header) {
            record.properties.insert(property.into(), value.into());
        }
    }

    let mut plain = Vec::new();
    let mut html = Vec::new();
    let mut attachments = Vec::new();
    for part in mail.parts().filter(|part| part.subparts.is_empty()) {
        let disposition = part.get_content_disposition();
        let filename = disposition
            .params
            .get("filename")
            .or_else(|| part.ctype.params.get("name"));
        if filename.is_some() || disposition.disposition == DispositionType::Attachment {
            if let Some(filename) = filename {
                attachments.push((part, filename.to_owned()));
            }
        } else if part.ctype.mimetype == "text/plain" {
            plain.push(part.get_body().map_err(|_| Error::Format)?);
        } else if part.ctype.mimetype == "text/html" {
            html.push(document::html(
                &part.get_body().map_err(|_| Error::Format)?,
            )?);
        }
    }
    record.raw_text = if plain.is_empty() {
        html.join("\n\n")
    } else {
        plain.join("\n\n")
    };
    let mut result = SyncResult::default();
    result.push(record)?;
    for (index, (part, filename)) in attachments.into_iter().enumerate() {
        if let Err(error) = mail_attachment(&mut result, scope, &key, index, part, &filename) {
            match error {
                Error::Format | Error::Limit => result.warnings += 1,
                error => return Err(error),
            }
        }
    }
    Ok(result)
}

fn mail_attachment(
    result: &mut SyncResult,
    scope: &Scope,
    parent: &str,
    index: usize,
    part: &ParsedMail<'_>,
    filename: &str,
) -> Result<()> {
    let raw = part.get_body_raw().map_err(|_| Error::Format)?;
    let mut record = IngestedRecord::new(
        "outlook",
        format!("{parent}:attachment:{index}"),
        scope,
        "file",
        filename,
    );
    record.raw_text = document::extract(Path::new(filename), &part.ctype.mimetype, &raw)?;
    record.link("ATTACHED_TO", parent);
    result.push(record)
}

pub(crate) fn calendar(
    bytes: &[u8],
    name: &str,
    connector: &str,
    prefix: &str,
    scope: &Scope,
) -> Result<SyncResult> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut result = SyncResult::default();
    let mut valid_calendar = false;
    for calendar in ical::IcalParser::new(BufReader::new(Cursor::new(bytes))) {
        let calendar = calendar.map_err(|_| Error::Format)?;
        valid_calendar = true;
        for event in calendar.events {
            let value = |key: &str| {
                event
                    .properties
                    .iter()
                    .find(|p| p.name == key)
                    .and_then(|p| p.value.as_deref())
            };
            let uid = value("UID").ok_or(Error::Format)?;
            let instance = value("RECURRENCE-ID").unwrap_or_default();
            let identity = serde_json::to_vec(&(uid, instance)).map_err(|_| Error::Format)?;
            let mut record = IngestedRecord::new(
                connector,
                format!("{prefix}ics:{}", hash(&identity)),
                scope,
                "event",
                value("SUMMARY").unwrap_or(name),
            );
            record.raw_text = unescape_ical(value("DESCRIPTION").unwrap_or_default());
            record.title = unescape_ical(&record.title);
            for (source, target) in [
                ("UID", "uid"),
                ("DTSTART", "start"),
                ("DTEND", "end"),
                ("LOCATION", "location"),
                ("RECURRENCE-ID", "recurrence_id"),
                ("RRULE", "rrule"),
                ("STATUS", "status"),
            ] {
                if let Some(property) = event
                    .properties
                    .iter()
                    .find(|property| property.name == source)
                {
                    if let Some(value) = &property.value {
                        record
                            .properties
                            .insert(target.into(), unescape_ical(value).into());
                        if source == "DTSTART"
                            && let Some(date) = ical_date(value, property.params.as_deref())
                        {
                            record.properties.insert("start_at".into(), date.into());
                        }
                    }
                    if let Some(params) = &property.params {
                        record
                            .properties
                            .insert(format!("{target}_params"), serde_json::json!(params));
                    }
                }
            }
            result.push(record)?;
        }
    }
    if !valid_calendar {
        return Err(Error::Format);
    }
    Ok(result)
}

fn ical_date(value: &str, params: Option<&[(String, Vec<String>)]>) -> Option<String> {
    use chrono::{NaiveDate, NaiveDateTime, TimeZone, Utc};
    if value.len() == 8 {
        return NaiveDate::parse_from_str(value, "%Y%m%d")
            .ok()
            .map(|d| d.to_string());
    }
    let local = NaiveDateTime::parse_from_str(value.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?;
    let zone = params
        .unwrap_or_default()
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("TZID"))
        .and_then(|(_, values)| values.first());
    let utc = if value.ends_with('Z') {
        local.and_utc()
    } else if let Some(name) = zone {
        let zone: chrono_tz::Tz = name.trim_matches('"').parse().ok()?;
        zone.from_local_datetime(&local)
            .earliest()?
            .with_timezone(&Utc)
    } else {
        return Some(local.format("%Y-%m-%dT%H:%M:%S").to_string());
    };
    Some(utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn unescape_ical(text: &str) -> String {
    let mut value = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            value.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => value.push('\n'),
            Some(c @ ('\\' | ',' | ';')) => value.push(c),
            Some(c) => {
                value.push('\\');
                value.push(c);
            }
            None => value.push('\\'),
        }
    }
    value
}

fn claude(bytes: &[u8], scope: &Scope) -> Result<SyncResult> {
    let conversations: Vec<Value> = serde_json::from_slice(bytes).map_err(|_| Error::Format)?;
    let mut result = SyncResult::default();
    for conversation in conversations {
        let mut record = IngestedRecord::new(
            "claude",
            id(&conversation, "uuid")?,
            scope,
            "note",
            string(&conversation, "name"),
        );
        let unfiled = string(&conversation, "name").trim().is_empty();
        if unfiled {
            record.confidence = Some(0.5);
        }
        record.properties = fields(&conversation, &["created_at", "updated_at"]);
        for message in list(&conversation, "chat_messages")? {
            let text = string(message, "text");
            let mut blocks = Vec::new();
            if text.trim().is_empty() {
                blocks.extend(
                    list(message, "content")?
                        .iter()
                        .filter(|block| block["type"] == "text")
                        .map(|block| string(block, "text")),
                );
            } else {
                blocks.push(text);
            }
            if unfiled
                && record.raw_text.is_empty()
                && let Some(line) = blocks
                    .iter()
                    .flat_map(|text| text.lines())
                    .map(str::trim)
                    .find(|line| !line.is_empty())
            {
                record.title = crate::bounded(line, 100);
            }
            if blocks.iter().any(|text| !text.trim().is_empty()) {
                record.raw_text.push_str(string(message, "sender"));
                record.raw_text.push_str(":\n");
                record.raw_text.push_str(&blocks.join("\n"));
                record.raw_text.push_str("\n\n");
            }
        }
        result.push(record)?;
    }
    Ok(result)
}

pub(crate) fn bookmarks(
    bytes: &[u8],
    connector: &str,
    prefix: &str,
    scope: &Scope,
) -> Result<SyncResult> {
    let source = std::str::from_utf8(bytes).map_err(|_| Error::Format)?;
    if !source
        .to_ascii_lowercase()
        .contains("netscape-bookmark-file-1")
    {
        return Err(Error::Format);
    }
    let page = Html::parse_document(source);
    let anchors = Selector::parse("a[href]").map_err(|_| Error::Format)?;
    let mut result = SyncResult::default();
    let mut seen = std::collections::HashSet::new();
    for anchor in page.select(&anchors) {
        let Some(url) = anchor
            .value()
            .attr("href")
            .and_then(|href| Url::parse(href).ok())
        else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            continue;
        }
        if !seen.insert(url.clone()) {
            continue;
        }
        let title: String = anchor.text().collect();
        let title = if title.trim().is_empty() {
            url.as_str()
        } else {
            &title
        };
        let mut record = IngestedRecord::new(
            connector,
            format!("{prefix}{}", hash(url.as_str().as_bytes())),
            scope,
            "note",
            title,
        );
        record.raw_uri = Some(url.into());
        if let Some(date) = anchor.value().attr("add_date") {
            record
                .properties
                .insert("add_date_unix".into(), date.into());
        }
        result.push(record)?;
    }
    Ok(result)
}
