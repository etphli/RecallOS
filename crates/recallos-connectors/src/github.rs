use std::collections::HashSet;

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, Result, Scope, SyncResult, fields, id, string,
};

pub struct GitHub {
    api: ApiClient,
    scope: Scope,
    repositories: Option<Vec<(String, String)>>,
}

const API: &str = "https://api.github.com";

impl GitHub {
    pub fn new(token: String, scope: Scope) -> Result<Self> {
        Self::with_base(API, token, scope)
    }

    pub fn with_base(base: &str, token: String, scope: Scope) -> Result<Self> {
        Ok(Self {
            api: ApiClient::new(base, token)?,
            scope,
            repositories: None,
        })
    }

    pub fn for_repositories(
        repositories: &[String],
        token: Option<String>,
        scope: Scope,
    ) -> Result<Self> {
        Self::for_repositories_with_base(API, repositories, token, scope)
    }

    pub fn for_repositories_with_base(
        base: &str,
        repositories: &[String],
        token: Option<String>,
        scope: Scope,
    ) -> Result<Self> {
        if repositories.is_empty() {
            return Err(Error::GitHubRepositories);
        }
        let mut selected = Vec::new();
        let mut seen = HashSet::new();
        for repository in repositories {
            let (owner, name) = repository
                .split_once('/')
                .ok_or(Error::GitHubRepositories)?;
            let valid = |part: &str, punctuation: &[u8]| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
            };
            if !valid(owner, b"-_") || !valid(name, b"-_.") || matches!(name, "." | "..") {
                return Err(Error::GitHubRepositories);
            }
            if seen.insert(repository.to_ascii_lowercase()) {
                selected.push((owner.to_owned(), name.to_owned()));
            }
        }
        Ok(Self {
            api: ApiClient::with_optional_token(base, token)?,
            scope,
            repositories: Some(selected),
        })
    }

    fn record(
        &self,
        value: &Value,
        key: impl Into<String>,
        kind: &str,
        title: &str,
    ) -> IngestedRecord {
        let mut record = IngestedRecord::new("github", key, &self.scope, kind, title);
        record.raw_uri = value["html_url"].as_str().map(str::to_owned);
        record
    }

    async fn repository(&self, result: &mut SyncResult, repo: &Value) -> Result<()> {
        let (owner, name) = string(repo, "full_name")
            .split_once('/')
            .ok_or(Error::Format)?;
        let key = format!("repo:{}", id(repo, "id")?);
        let mut record = self.record(repo, &key, "project", string(repo, "full_name"));
        record.raw_text = string(repo, "description").to_owned();
        record.properties = fields(
            repo,
            &[
                "private",
                "archived",
                "language",
                "default_branch",
                "topics",
            ],
        );
        result.push(record)?;

        match self.api.get_json(&["repos", owner, name, "readme"]).await {
            Ok(readme) => {
                let content: String = string(&readme, "content")
                    .chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                let bytes = STANDARD.decode(content).map_err(|_| Error::Format)?;
                let mut record = self.record(
                    &readme,
                    format!("{key}:readme"),
                    "note",
                    &format!("{name} README"),
                );
                record.raw_text = String::from_utf8(bytes).map_err(|_| Error::Format)?;
                record.link("BELONGS_TO", &key);
                result.push(record)?;
            }
            Err(Error::Http(404)) => {}
            Err(error) => return Err(error),
        }

        for category in ["releases", "issues"] {
            let mut url = self.api.endpoint(&["repos", owner, name, category])?;
            url.query_pairs_mut().append_pair("per_page", "100");
            if category == "issues" {
                url.query_pairs_mut().append_pair("state", "all");
            }
            match self.api.array_pages(url).await {
                Ok(items) => {
                    for item in items {
                        let (kind, title) = if category == "releases" {
                            (
                                "release",
                                item["name"]
                                    .as_str()
                                    .filter(|name| !name.is_empty())
                                    .unwrap_or_else(|| string(&item, "tag_name")),
                            )
                        } else if !item["pull_request"].is_null() {
                            ("pull_request", string(&item, "title"))
                        } else {
                            ("issue", string(&item, "title"))
                        };
                        let mut record = self.record(
                            &item,
                            format!("{key}:{kind}:{}", id(&item, "id")?),
                            kind,
                            title,
                        );
                        record.raw_text = string(&item, "body").to_owned();
                        record.properties = fields(
                            &item,
                            &[
                                "number",
                                "state",
                                "created_at",
                                "updated_at",
                                "published_at",
                                "tag_name",
                                "prerelease",
                                "draft",
                            ],
                        );
                        record.link("BELONGS_TO", &key);
                        result.push(record)?;
                    }
                }
                Err(Error::Http(404 | 410)) => result.warnings += 1,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

#[async_trait]
impl ConnectorSync for GitHub {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        let mut result = SyncResult::default();
        if let Some(repositories) = &self.repositories {
            for (owner, name) in repositories {
                let repo = self.api.get_json(&["repos", owner, name]).await?;
                self.repository(&mut result, &repo).await?;
            }
            return Ok(result);
        }

        let mut url = self.api.endpoint(&["user", "repos"])?;
        url.query_pairs_mut().extend_pairs([
            ("per_page", "100"),
            ("affiliation", "owner,collaborator,organization_member"),
        ]);
        for repo in self.api.array_pages(url).await? {
            self.repository(&mut result, &repo).await?;
        }
        Ok(result)
    }
}
