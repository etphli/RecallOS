use recallos_codex::ChatTurn;
use recallos_core::{Client, Store, WritePolicy};
use serde::Deserialize;
use std::{
    collections::{BTreeSet, VecDeque},
    time::{Duration, Instant},
};

pub(super) const MAX_PREVIOUS_TURNS: usize = 4;
const MAX_CACHED_TURNS: usize = 128;
const MAX_HISTORY_BYTES: usize = 24 * 1024;
const MAX_FIELD_BYTES: usize = 8 * 1024;
const MAX_CONTEXT_IDS: usize = 100;
const LIFETIME: Duration = Duration::from_secs(30 * 60);

#[derive(Deserialize)]
pub(super) struct PreviousTurn {
    pub id: String,
    #[serde(default)]
    pending_graph: bool,
    #[serde(default)]
    pending_file: bool,
}

#[derive(Default)]
pub(crate) struct History(VecDeque<(String, Instant, CompletedTurn)>);

#[derive(Clone, Default)]
pub(super) struct ContextIds {
    pub nodes: BTreeSet<String>,
    pub sources: BTreeSet<String>,
}

impl ContextIds {
    pub(super) fn include(&mut self, other: &Self) {
        self.nodes.extend(other.nodes.iter().cloned());
        self.sources.extend(other.sources.iter().cloned());
    }

    pub(super) fn in_scope(&self, db: &Store, domains: &[String]) -> bool {
        let nodes: Vec<_> = self.nodes.iter().cloned().collect();
        if !db
            .context_graph(domains, &nodes)
            .is_ok_and(|graph| graph.nodes.iter().all(|node| !node.archived))
        {
            return false;
        }
        if self.sources.is_empty() {
            return true;
        }
        let mut sources = BTreeSet::new();
        for chunk in nodes.chunks(20) {
            let Ok(visible) = db.context_sources(domains, chunk) else {
                return false;
            };
            sources.extend(visible.into_iter().map(|source| source.id));
        }
        self.sources.is_subset(&sources)
    }
}

#[derive(Clone)]
pub(super) struct CompletedTurn {
    pub owner: String,
    pub domains: Vec<String>,
    pub context: ContextIds,
    pub node_ids: Vec<String>,
    pub file: Option<[u8; 32]>,
    pub turn: ChatTurn,
    pub retrieval: Option<super::retrieval::Intent>,
}

impl History {
    pub(super) fn load(
        &mut self,
        owner: &str,
        file: Option<[u8; 32]>,
        previous: Vec<PreviousTurn>,
    ) -> Vec<(String, CompletedTurn)> {
        self.expire();
        let mut seen = BTreeSet::new();
        previous
            .into_iter()
            .filter(|turn| seen.insert(turn.id.clone()))
            .filter_map(|reference| {
                let (_, _, stored) = self.0.iter().find(|(id, _, cached)| {
                    *id == reference.id
                        && cached.owner == owner
                        && (cached.file.is_none() || cached.file == file)
                })?;
                let mut cached = stored.clone();
                if !reference.pending_graph {
                    cached.turn.pending_operations.clear();
                }
                if !reference.pending_file {
                    cached.turn.pending_replacement = None;
                }
                Some((reference.id, cached))
            })
            .collect()
    }

    pub(super) fn record(&mut self, id: String, mut entry: CompletedTurn) -> bool {
        if entry.context.nodes.len() > MAX_CONTEXT_IDS
            || entry.context.sources.len() > MAX_CONTEXT_IDS
        {
            return false;
        }
        let answer = &mut entry.turn.answer;
        answer.truncate(answer.floor_char_boundary(MAX_FIELD_BYTES));
        if !fits(&entry.turn.pending_operations) {
            entry.turn.pending_operations.clear();
        }
        if !fits(&entry.turn.pending_replacement) {
            entry.turn.pending_replacement = None;
        }
        self.expire();
        if self.0.len() == MAX_CACHED_TURNS {
            self.0.pop_front();
        }
        self.0.push_back((id, Instant::now(), entry));
        true
    }

    fn expire(&mut self) {
        while self
            .0
            .front()
            .is_some_and(|(_, time, _)| time.elapsed() >= LIFETIME)
        {
            self.0.pop_front();
        }
    }
}

fn fits(value: &impl serde::Serialize) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= MAX_FIELD_BYTES)
}

pub(super) fn scoped(
    mut turns: Vec<(String, CompletedTurn)>,
    db: &mut Store,
    client: &Client,
) -> Vec<(String, CompletedTurn)> {
    let mut bytes_left = MAX_HISTORY_BYTES;
    turns.reverse();
    turns.retain_mut(|(_, entry)| {
        if !entry
            .domains
            .iter()
            .all(|domain| client.allowed_domains.contains(domain))
            || !entry.context.in_scope(db, &entry.domains)
        {
            return false;
        }
        let ops = &mut entry.turn.pending_operations;
        if !ops.is_empty()
            && (client.write_policy == WritePolicy::None || db.validate_batch(client, ops).is_err())
        {
            ops.clear();
        }
        let Ok(encoded) = serde_json::to_vec(&entry.turn) else {
            return false;
        };
        // One byte per entry covers the separators of the JSON history array.
        let Some(remaining) = bytes_left.checked_sub(encoded.len() + 1) else {
            return false;
        };
        bytes_left = remaining;
        true
    });
    turns.reverse();
    turns
}
