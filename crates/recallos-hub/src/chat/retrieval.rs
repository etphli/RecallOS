use std::collections::BTreeSet;

use recallos_codex::{ChatConnector, ChatWorkspace};
use recallos_core::{Client, SourceLookup, SourcePageAfter, Store, WritePolicy};

use super::{CompletedTurn, HubResult};

#[derive(Clone)]
pub(super) struct Intent {
    sources: Vec<SourceQuery>,
    topic: String,
    repository: Option<String>,
    more: bool,
}

#[derive(Clone)]
struct SourceQuery {
    connector: &'static str,
    kinds: &'static [&'static str],
    automated_mail: bool,
    after: Option<SourcePageAfter>,
    exhausted: bool,
}

impl SourceQuery {
    fn new(connector: &'static str, kinds: &'static [&'static str], automated_mail: bool) -> Self {
        Self {
            connector,
            kinds,
            automated_mail,
            after: None,
            exhausted: false,
        }
    }

    fn same_source(&self, other: &Self) -> bool {
        self.connector == other.connector && self.kinds == other.kinds
    }
}

impl Intent {
    pub(super) fn for_turn(
        message: &str,
        domains: &[String],
        previous: &[(String, CompletedTurn)],
    ) -> Self {
        let mut intent = Self::from_message(message);
        if intent.more {
            if let Some((entry, prior)) = previous
                .iter()
                .rev()
                .find_map(|(_, entry)| entry.retrieval.as_ref().map(|intent| (entry, intent)))
            {
                let same_lookup = (intent.sources.is_empty()
                    || intent.sources.len() == prior.sources.len()
                        && intent.sources.iter().zip(&prior.sources).all(|(a, b)| {
                            a.same_source(b) && (!a.automated_mail || b.automated_mail)
                        }))
                    && (intent.topic.is_empty() || intent.topic == prior.topic)
                    && (intent.repository.is_none() || intent.repository == prior.repository);
                if same_lookup {
                    intent = prior.clone();
                    intent.more = true;
                    if domains.iter().any(|domain| !entry.domains.contains(domain)) {
                        for query in &mut intent.sources {
                            query.after = None;
                            query.exhausted = false;
                        }
                    }
                }
            }
        }
        intent
    }

    fn from_message(message: &str) -> Self {
        let lower = message.to_lowercase().replace('’', "'");
        let words: BTreeSet<_> = lower.split(|ch: char| !ch.is_alphanumeric()).collect();
        let has = |alternatives: &[&str]| alternatives.iter().any(|word| words.contains(word));
        let more = lower.trim() == "more"
            || has(&["next", "older", "another", "more"])
                && has(&[
                    "page", "show", "list", "load", "find", "fetch", "emails", "threads",
                    "projects",
                ]);
        let automated_mail = lower.contains("no-reply")
            || lower.contains("noreply")
            || lower.contains("no reply")
            || lower.contains("don't reply")
            || lower.contains("dont reply")
            || lower.contains("don't respond")
            || (has(&["company", "companies"]) && has(&["spam", "reply", "respond"]))
            || has(&["promotions", "newsletters", "automated"]);
        let mail = has(&[
            "email",
            "emails",
            "mail",
            "inbox",
            "promotions",
            "newsletters",
        ]);
        let outlook = has(&["outlook"]) || (mail && has(&["school"]) && !has(&["gmail"]));
        let separate_mail_request = outlook
            && automated_mail
            && lower.split_once(" and all ").is_some_and(|(_, rest)| {
                rest.split(|ch: char| !ch.is_alphanumeric())
                    .any(|word| matches!(word, "spam" | "company" | "companies"))
            });
        let gmail = has(&["gmail"]) || mail && !outlook || separate_mail_request;
        let mut sources = Vec::new();
        if outlook {
            let kinds: &'static [&'static str] =
                if has(&["calendar", "event", "events", "meeting", "meetings"]) && !mail {
                    &["event"]
                } else {
                    &["email"]
                };
            sources.push(SourceQuery::new(
                "outlook",
                kinds,
                automated_mail && !separate_mail_request,
            ));
        }
        if gmail {
            sources.push(SourceQuery::new("gmail", &["email"], automated_mail));
        }
        let mut topic = lower
            .split_once(" about ")
            .map(|(_, topic)| topic)
            .or_else(|| lower.split_once(" subject ").map(|(_, subject)| subject))
            .unwrap_or_default()
            .chars()
            .take(240)
            .collect::<String>();
        let repository = has(&["github"])
            .then(|| {
                lower
                    .split_whitespace()
                    .filter_map(|part| {
                        part.trim_matches(|ch: char| {
                            !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-'
                        })
                        .trim_start_matches("https://github.com/")
                        .trim_start_matches("github.com/")
                        .split_once('/')
                    })
                    .find(|(owner, name)| {
                        !owner.is_empty()
                            && !name.is_empty()
                            && owner
                                .bytes()
                                .all(|ch| ch.is_ascii_alphanumeric() || b"-_".contains(&ch))
                            && name
                                .bytes()
                                .all(|ch| ch.is_ascii_alphanumeric() || b"-_.".contains(&ch))
                    })
                    .map(|(owner, name)| format!("{owner}/{name}"))
            })
            .flatten();
        if has(&["github"]) {
            let kinds: &'static [&'static str] = if has(&["issue", "issues", "pr", "prs", "pull"]) {
                &["issue", "pull_request"]
            } else if has(&["readme", "readmes"]) {
                &["note"]
            } else if has(&["release", "releases"]) {
                &["release"]
            } else if repository.is_some() {
                &["project", "note"]
            } else {
                &["project"]
            };
            if repository.is_some() {
                if topic.split_whitespace().any(|part| part.contains('/')) {
                    topic.clear();
                }
            } else if topic.is_empty() {
                topic = [" repo ", " repository ", " project "]
                    .into_iter()
                    .find_map(|marker| {
                        lower
                            .split_once(marker)
                            .and_then(|(_, tail)| tail.split_whitespace().next())
                    })
                    .filter(|name| {
                        !matches!(
                            *name,
                            "is" | "do" | "does" | "have" | "list" | "from" | "did" | "in"
                        )
                    })
                    .unwrap_or_default()
                    .to_owned();
            }
            sources.push(SourceQuery::new("github", kinds, false));
        }
        for (connector, name) in [
            ("organato", "organato"),
            ("canvas", "canvas"),
            ("onenote", "onenote"),
            ("notion", "notion"),
            ("gdrive", "google drive"),
            ("gcal", "google calendar"),
        ] {
            if has(&[name]) || name.contains(' ') && lower.contains(name) {
                sources.push(SourceQuery::new(connector, &[], false));
            }
        }
        Self {
            sources,
            topic,
            repository,
            more,
        }
    }

    pub(super) fn requests_sources(&self) -> bool {
        !self.sources.is_empty()
    }

    pub(super) fn is_page_request(&self) -> bool {
        self.more
    }

    pub(super) fn lookup(&mut self, db: &Store, domains: &[String]) -> HubResult<Vec<String>> {
        let limit = (15 / self.sources.len().max(1)).max(1);
        let mut ids = Vec::new();
        for query in &mut self.sources {
            if query.exhausted {
                continue;
            }
            let mut found = db.context_source_nodes(
                domains,
                SourceLookup {
                    connector: query.connector,
                    kinds: query.kinds,
                    automated_mail: query.automated_mail,
                    topic: &self.topic,
                    repository: (query.connector == "github")
                        .then_some(self.repository.as_deref())
                        .flatten(),
                    after: query.after.as_ref(),
                    limit: limit + 1,
                },
            )?;
            query.exhausted = found.len() <= limit;
            found.truncate(limit);
            if let Some(last) = found.last() {
                query.after = Some(SourcePageAfter {
                    created_at: last.created_at.clone(),
                    id: last.id.clone(),
                });
            }
            for node in found {
                if !ids.contains(&node.id) {
                    ids.push(node.id);
                }
            }
        }
        Ok(ids)
    }
}

pub(super) fn workspace(db: &Store, client: &Client, intent: &Intent) -> HubResult<ChatWorkspace> {
    let counts = db.context_source_counts(&client.allowed_domains)?;
    let workers = db.connector_workers(client)?;
    let requested_connectors: Vec<_> = intent
        .sources
        .iter()
        .map(|source| source.connector.to_owned())
        .collect();
    let names: BTreeSet<_> = counts
        .keys()
        .map(String::as_str)
        .chain(requested_connectors.iter().map(String::as_str))
        .chain(
            workers
                .iter()
                .filter_map(|worker| worker["connector"].as_str()),
        )
        .collect();
    let mut connectors = Vec::new();
    for id in names {
        let active = workers
            .iter()
            .filter(|worker| worker["connector"] == id && worker["continuous"] == true);
        let mut ready = active.clone().filter(|worker| {
            worker["online"] == true
                && worker["worker_authorized"] == true
                && worker["available_domains"]
                    .as_array()
                    .is_some_and(|domains| !domains.is_empty())
        });
        let first = ready.next().and_then(|worker| worker["device"].as_str());
        let sync_device = first.filter(|_| ready.next().is_none()).map(str::to_owned);
        let status = active
            .clone()
            .find(|worker| worker["online"] == true)
            .or_else(|| active.clone().next())
            .map(|worker| {
                match (
                    worker["online"].as_bool(),
                    worker["last_run"]["status"].as_str(),
                ) {
                    (Some(false), _) => "offline",
                    (_, Some("connected")) => "connected",
                    (_, Some("needs_reauth")) => "sign_in_needed",
                    (_, Some("error")) => "last_sync_failed",
                    _ => "ready",
                }
                .to_owned()
            });
        connectors.push(ChatConnector {
            id: id.to_owned(),
            indexed_sources: counts.get(id).copied().unwrap_or(0),
            worker_status: status,
            can_sync: sync_device.is_some(),
            sync_device,
        });
    }
    Ok(ChatWorkspace {
        cached_graph: false,
        can_edit_graph: client.write_policy != WritePolicy::None,
        connectors,
        requested_connectors,
        search_exhausted: !intent.sources.is_empty()
            && intent.sources.iter().all(|query| query.exhausted),
        automated_mail: intent.sources.iter().any(|query| query.automated_mail),
    })
}
