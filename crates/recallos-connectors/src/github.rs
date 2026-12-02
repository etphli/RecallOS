use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, Result, Scope, SyncResult, fields, id, string,
};

pub struct GitHub {
    api: ApiClient,
    scope: Scope,
}

impl GitHub {
    pub fn new(token: String, scope: Scope) -> Result<Self> {
        Self::with_base("https://api.github.com", token, scope)
    }

    pub fn with_base(base: &str, token: String, scope: Scope) -> Result<Self> {
        Ok(Self {
            api: ApiClient::new(base, token)?,
            scope,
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
        let mut url = self.api.endpoint(&["user", "repos"])?;
        url.query_pairs_mut().extend_pairs([
            ("per_page", "100"),
            ("affiliation", "owner,collaborator,organization_member"),
        ]);
        let mut result = SyncResult::default();
        for repo in self.api.array_pages(url).await? {
            self.repository(&mut result, &repo).await?;
        }
        Ok(result)
    }
}
