use std::collections::BTreeSet;

use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Error, Google, IngestedRecord, Result, SyncResult, gmail_text, id, list, string};

const THREADS_PER_RUN: usize = 50;
// Five waves of at most 30 seconds leave time for pagination and ingest.
const THREAD_FETCH_CONCURRENCY: usize = 10;
const HISTORY_FIELDS: &str = concat!(
    "historyId,nextPageToken,history(id,messages(threadId),",
    "messagesAdded(message(threadId)),messagesDeleted(message(threadId)),",
    "labelsAdded(message(threadId)),labelsRemoved(message(threadId)))"
);

#[derive(Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum Position {
    Backfill {
        history_id: String,
        page_token: Option<String>,
    },
    History {
        history_id: String,
        partial: Option<PartialPage>,
    },
}

#[derive(Deserialize, Serialize)]
struct PartialPage {
    through_history_id: String,
    after_thread_id: String,
}

struct Batch {
    threads: Vec<String>,
    position: Position,
    more: bool,
}

impl Google {
    pub(super) async fn gmail(&self, cursor: Option<&str>) -> Result<SyncResult> {
        let position = match cursor {
            Some(saved) => serde_json::from_str(saved).map_err(|_| Error::Format)?,
            None => self.gmail_start().await?,
        };
        let incremental = matches!(position, Position::History { .. });
        let paged = matches!(
            position,
            Position::Backfill {
                page_token: Some(_),
                ..
            }
        );
        let batch = match self.gmail_batch(position).await {
            Err(Error::Http(404) | Error::Limit) if incremental => {
                self.gmail_batch(self.gmail_start().await?).await?
            }
            Err(Error::Http(400)) if paged => self.gmail_batch(self.gmail_start().await?).await?,
            result => result?,
        };
        let mut sync = SyncResult::default();
        let mut records = stream::iter(batch.threads)
            .map(|thread| async move { self.gmail_thread(&thread).await })
            .buffered(THREAD_FETCH_CONCURRENCY);
        let mut limited_threads = 0;
        while let Some(record) = records.next().await {
            match record {
                Ok(record) => sync.push(record)?,
                Err(Error::Http(404)) => continue,
                Err(Error::Limit) => limited_threads += 1,
                Err(error) => return Err(error),
            }
        }
        if matches!(batch.position, Position::Backfill { .. }) {
            sync.warning_message = Some("Gmail is importing older threads in batches.".into());
        }
        if limited_threads > 0 {
            sync.warning_message = Some(format!(
                "Gmail skipped {limited_threads} oversized thread(s) whose headers were unavailable. Other threads can still sync."
            ));
        }
        sync.follow_up_seconds = batch.more.then_some(60);
        sync.next_cursor = Some(serde_json::to_string(&batch.position).map_err(|_| Error::Format)?);
        Ok(sync)
    }

    async fn gmail_start(&self) -> Result<Position> {
        let mut url = self.api.endpoint(&["users", "me", "profile"])?;
        url.query_pairs_mut().append_pair("fields", "historyId");
        let profile = self.api.json(url).await?;
        Ok(Position::Backfill {
            history_id: id(&profile, "historyId")?,
            page_token: None,
        })
    }

    async fn gmail_batch(&self, position: Position) -> Result<Batch> {
        match position {
            Position::Backfill {
                history_id,
                page_token,
            } => {
                let mut url = self.api.endpoint(&["users", "me", "threads"])?;
                url.query_pairs_mut()
                    .append_pair("maxResults", &THREADS_PER_RUN.to_string());
                let page = self.page(&url, page_token.as_deref(), "pageToken").await?;
                let threads = list(&page, "threads")?
                    .iter()
                    .map(|thread| id(thread, "id"))
                    .collect::<Result<Vec<_>>>()?;
                if threads.len() > THREADS_PER_RUN {
                    return Err(Error::Limit);
                }
                let position = match next_token(&page) {
                    Some(token) if page_token.as_deref() == Some(token.as_str()) => {
                        return Err(Error::Format);
                    }
                    Some(token) if token.len() <= 4096 => Position::Backfill {
                        history_id,
                        page_token: Some(token),
                    },
                    Some(_) => return Err(Error::Limit),
                    None => Position::History {
                        history_id,
                        partial: None,
                    },
                };
                Ok(Batch {
                    threads,
                    position,
                    more: true,
                })
            }
            Position::History {
                history_id,
                partial,
            } => self.gmail_history(history_id, partial).await,
        }
    }

    async fn gmail_history(
        &self,
        history_id: String,
        partial: Option<PartialPage>,
    ) -> Result<Batch> {
        let page = self.gmail_history_page(&history_id).await?;
        let rows = list(&page, "history")?;
        let more = next_token(&page).is_some();
        let page_end = if more {
            id(rows.last().ok_or(Error::Format)?, "id")?
        } else {
            id(&page, "historyId")?
        };
        let page_end_id = parse_history_id(&page_end)?;
        let partial = match partial {
            Some(checkpoint)
                if parse_history_id(&checkpoint.through_history_id)? <= page_end_id =>
            {
                Some(checkpoint)
            }
            // A smaller response page cannot prove the rest of the pinned range
            // was visited. Replay this prefix and then advance normally.
            _ => None,
        };
        // History is ordered by increasing ID. Pin the end of a split page so newly
        // arriving changes can never move a thread behind the saved lexical position.
        let through_history_id = match &partial {
            Some(checkpoint) => checkpoint.through_history_id.clone(),
            None => page_end,
        };
        let limit = parse_history_id(&through_history_id)?;
        let after = partial
            .as_ref()
            .map(|checkpoint| checkpoint.after_thread_id.as_str());
        let mut threads = BTreeSet::new();
        let mut more_pages = more;
        let mut collect = |message: &Value| -> Result<()> {
            let thread = id(message, "threadId")?;
            if after.is_none_or(|after| thread.as_str() > after) {
                threads.insert(thread);
                if threads.len() > THREADS_PER_RUN + 1 {
                    threads.pop_last();
                }
            }
            Ok(())
        };
        for row in rows {
            if parse_history_id(&id(row, "id")?)? > limit {
                more_pages = true;
                break;
            }
            for field in [
                "messagesAdded",
                "messagesDeleted",
                "labelsAdded",
                "labelsRemoved",
            ] {
                for event in list(row, field)? {
                    collect(&event["message"])?;
                }
            }
            for message in list(row, "messages")? {
                collect(message)?;
            }
        }
        let needs_more_threads = threads.len() > THREADS_PER_RUN;
        let threads: Vec<_> = threads.into_iter().take(THREADS_PER_RUN).collect();
        let position = if needs_more_threads {
            Position::History {
                history_id,
                partial: Some(PartialPage {
                    through_history_id,
                    after_thread_id: threads.last().ok_or(Error::Format)?.clone(),
                }),
            }
        } else {
            Position::History {
                history_id: through_history_id,
                partial: None,
            }
        };
        Ok(Batch {
            threads,
            position,
            more: needs_more_threads || more_pages,
        })
    }

    async fn gmail_history_page(&self, history_id: &str) -> Result<Value> {
        let endpoint = self.api.endpoint(&["users", "me", "history"])?;
        for max_results in ["25", "5", "1"] {
            let mut url = endpoint.clone();
            url.query_pairs_mut().extend_pairs([
                ("startHistoryId", history_id),
                ("maxResults", max_results),
                ("fields", HISTORY_FIELDS),
            ]);
            match self.api.json(url).await {
                Err(Error::Limit) => continue,
                result => return result,
            }
        }
        Err(Error::Limit)
    }

    async fn gmail_thread(&self, thread_id: &str) -> Result<IngestedRecord> {
        let endpoint = self.api.endpoint(&["users", "me", "threads", thread_id])?;
        let mut url = endpoint.clone();
        url.query_pairs_mut().append_pair("format", "full");
        let (thread, body_unavailable) = match self.api.json(url).await {
            Ok(thread) => (thread, false),
            Err(Error::Limit) => {
                let mut metadata = endpoint;
                metadata.query_pairs_mut().extend_pairs([
                    ("format", "metadata"),
                    ("metadataHeaders", "Subject"),
                    ("metadataHeaders", "From"),
                    ("metadataHeaders", "To"),
                    ("metadataHeaders", "Date"),
                    ("metadataHeaders", "List-Id"),
                    ("metadataHeaders", "List-Unsubscribe"),
                    ("metadataHeaders", "Auto-Submitted"),
                ]);
                let timeout = std::time::Duration::from_secs(8);
                match tokio::time::timeout(timeout, self.api.json(metadata)).await {
                    Ok(Ok(thread)) => (thread, true),
                    Ok(Err(error)) => return Err(error),
                    Err(_) => return Err(Error::Transport),
                }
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
            let auto_submitted = header("Auto-Submitted");
            let automated = !header("List-Unsubscribe").is_empty()
                || !header("List-Id").is_empty()
                || (!auto_submitted.is_empty() && !auto_submitted.eq_ignore_ascii_case("no"));
            envelope.push(serde_json::json!({
                "id": message["id"], "from": header("From"), "to": header("To"),
                "date": header("Date"), "labels": message["labelIds"], "automated": automated,
            }));
        }
        let mut record = self.record(&thread, "email", subject, "")?;
        record.raw_text = body;
        record
            .properties
            .insert("messages".into(), Value::Array(envelope));
        if body_unavailable {
            record
                .properties
                .insert("body_unavailable".into(), Value::Bool(true));
            record
                .metadata
                .insert("body_unavailable".into(), Value::Bool(true));
        }
        Ok(record)
    }
}

fn next_token(response: &Value) -> Option<String> {
    let token = string(response, "nextPageToken");
    (!token.is_empty()).then(|| token.to_owned())
}

fn parse_history_id(value: &str) -> Result<u64> {
    value.parse().map_err(|_| Error::Format)
}
