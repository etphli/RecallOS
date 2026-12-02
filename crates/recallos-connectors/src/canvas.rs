use async_trait::async_trait;
use serde_json::Value;

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, Result, Scope, SyncResult, document, fields,
    hash, id, list, string,
};

pub struct Canvas {
    api: ApiClient,
    scope: Scope,
}

impl Canvas {
    pub fn new(tenant_origin: &str, token: String, scope: Scope) -> Result<Self> {
        let url = url::Url::parse(tenant_origin).map_err(|_| Error::Configuration)?;
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            return Err(Error::Configuration);
        }
        let api = ApiClient::new(
            &format!("{}/api/v1", tenant_origin.trim_end_matches('/')),
            token,
        )?;
        Ok(Self { api, scope })
    }

    async fn pages(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Vec<Value>> {
        let mut url = self.api.endpoint(path)?;
        url.query_pairs_mut()
            .append_pair("per_page", "100")
            .extend_pairs(query);
        self.api.array_pages(url).await
    }

    fn record(
        &self,
        value: &Value,
        prefix: &str,
        kind: &str,
        title_field: &str,
    ) -> Result<IngestedRecord> {
        let mut record = IngestedRecord::new(
            "canvas",
            format!("{prefix}:{}", id(value, "id")?),
            &self.scope,
            kind,
            string(value, title_field),
        );
        record.raw_uri = value["html_url"].as_str().map(str::to_owned);
        Ok(record)
    }

    fn grade(
        &self,
        result: &mut SyncResult,
        parent: &IngestedRecord,
        key: &str,
        value: &Value,
        keys: &[&str],
    ) -> Result<()> {
        let mut grade = IngestedRecord::new(
            "canvas",
            format!("{key}:grade"),
            &self.scope,
            "grade",
            &format!("Grade · {}", parent.title),
        );
        grade.properties = fields(value, keys);
        grade.link("SCORED_ON", &parent.external_id);
        let snapshot = hash(&serde_json::to_vec(&grade.properties).map_err(|_| Error::Format)?);
        let mut historical = grade.clone();
        historical.external_id = format!("{key}:snapshot:{snapshot}");
        historical.link("RELATED_TO", &grade.external_id);
        result.push(grade)?;
        result.push(historical)
    }

    async fn course(&self, result: &mut SyncResult, course: &Value) -> Result<()> {
        let course_id = id(course, "id")?;
        let subject = self.record(course, "course", "subject", "name")?;
        let subject_id = subject.external_id.clone();
        result.push(subject.clone())?;

        for entry in list(course, "enrollments")? {
            if let Some(grades) = entry.get("grades").filter(|value| value.is_object()) {
                self.grade(
                    result,
                    &subject,
                    &subject_id,
                    grades,
                    &[
                        "current_grade",
                        "final_grade",
                        "current_score",
                        "final_score",
                    ],
                )?;
            } else if entry.get("computed_current_score").is_some()
                || entry.get("computed_final_score").is_some()
            {
                self.grade(
                    result,
                    &subject,
                    &subject_id,
                    entry,
                    &[
                        "computed_current_score",
                        "computed_final_score",
                        "computed_current_grade",
                        "computed_final_grade",
                    ],
                )?;
            }
        }

        let staff = self
            .pages(
                &["courses", &course_id, "users"],
                &[
                    ("enrollment_type[]", "teacher"),
                    ("enrollment_type[]", "ta"),
                    ("include[]", "enrollments"),
                ],
            )
            .await?;
        for user in staff {
            let mut record =
                self.record(&user, &format!("{subject_id}:staff"), "teacher", "name")?;
            let roles = list(&user, "enrollments")?
                .iter()
                .filter(|enrollment| {
                    matches!(
                        string(enrollment, "type"),
                        "TeacherEnrollment" | "TaEnrollment"
                    )
                })
                .map(|enrollment| string(enrollment, "type"))
                .collect::<std::collections::BTreeSet<_>>();
            record
                .properties
                .insert("roles".into(), serde_json::json!(roles));
            record.link("TEACHES", &subject_id);
            result.push(record)?;
        }

        let modules = self.pages(&["courses", &course_id, "modules"], &[]).await?;
        for module in modules {
            let module_id = id(&module, "id")?;
            let mut record =
                self.record(&module, &format!("{subject_id}:module"), "note", "name")?;
            record.properties = fields(&module, &["position", "unlock_at", "state"]);
            record.link("BELONGS_TO", &subject_id);
            let module_key = record.external_id.clone();
            result.push(record)?;
            for item in self
                .pages(
                    &["courses", &course_id, "modules", &module_id, "items"],
                    &[],
                )
                .await?
            {
                let mut record =
                    self.record(&item, &format!("{module_key}:item"), "note", "title")?;
                record.properties = fields(&item, &["type", "position", "content_id"]);
                record.link("BELONGS_TO", &module_key);
                result.push(record)?;
            }
        }

        let course_code = format!("course_{course_id}");
        let announcements = self
            .pages(&["announcements"], &[("context_codes[]", &course_code)])
            .await?;
        for announcement in announcements {
            let mut record = self.record(&announcement, "announcement", "note", "title")?;
            record.raw_text = document::html(string(&announcement, "message"))?;
            record.properties = fields(&announcement, &["posted_at", "updated_at"]);
            record.link("BELONGS_TO", &subject_id);
            result.push(record)?;
        }

        let assignments = self
            .pages(
                &["courses", &course_id, "assignments"],
                &[("include[]", "submission")],
            )
            .await?;
        for assignment in assignments {
            let mut record = self.record(&assignment, "assignment", "assignment", "name")?;
            record.raw_text = document::html(string(&assignment, "description"))?;
            record.properties = fields(
                &assignment,
                &[
                    "due_at",
                    "unlock_at",
                    "lock_at",
                    "points_possible",
                    "grading_type",
                    "rubric",
                    "rubric_settings",
                ],
            );
            record.link("BELONGS_TO", &subject_id);
            result.push(record.clone())?;
            if let Some(submission) = assignment
                .get("submission")
                .filter(|value| value.is_object())
            {
                let submission_key = format!("{}:submission", record.external_id);
                let mut evidence = IngestedRecord::new(
                    "canvas",
                    &submission_key,
                    &self.scope,
                    "note",
                    &format!("Submission · {}", record.title),
                );
                evidence.raw_text = document::html(string(submission, "body"))?;
                evidence.properties = fields(
                    submission,
                    &[
                        "workflow_state",
                        "submitted_at",
                        "attempt",
                        "late",
                        "missing",
                        "rubric_assessment",
                    ],
                );
                evidence.link("ATTACHED_TO", &record.external_id);
                result.push(evidence)?;
                if !submission["score"].is_null() || !submission["grade"].is_null() {
                    self.grade(
                        result,
                        &record,
                        &submission_key,
                        submission,
                        &["score", "grade", "graded_at", "attempt"],
                    )?;
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl ConnectorSync for Canvas {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        let mut result = SyncResult::default();
        for course in self
            .pages(&["courses"], &[("include[]", "total_scores")])
            .await?
        {
            self.course(&mut result, &course).await?;
        }
        Ok(result)
    }
}
