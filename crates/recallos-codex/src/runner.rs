use std::{env, io, path::PathBuf, process::Stdio, time::Duration};

use axum::{Json, Router, extract::DefaultBodyLimit, http::HeaderMap, routing::post};
use serde_json::{Value, value::RawValue};
use tempfile::TempDir;
use thiserror::Error;
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::Command,
    sync::mpsc,
    time::timeout,
};

use crate::{
    CancellationToken, ChatCatalog, ChatModel, ChatOptions, ChatSpeed, CodexEvent, CodexProgress,
    Proposal, ProposalRequest, ProposalTask, app_server::AppServer,
};

const SCHEMA: &str = include_str!("proposal.schema.json");
const PROMPT: &str = include_str!("prompt.txt");
const MAX_AUTH_BYTES: usize = 256 * 1024;
const MAX_REQUEST_BYTES: usize = 128 * 1024;
const MAX_RESPONSE_BYTES: usize = 128 * 1024;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub enum CodexError {
    #[error("Codex executable could not be started or an isolated file could not be accessed")]
    Io(#[source] io::Error),
    #[error("Codex turn was cancelled")]
    Cancelled,
    #[error("Codex process exceeded its time limit")]
    Timeout,
    #[error("Codex process failed. Check the installation, authentication, and model availability")]
    Failed,
    #[error("Codex tool isolation could not be verified")]
    Isolation,
    #[error("Codex file authentication is missing or unreadable")]
    Authentication,
    #[error("Invalid Codex proposal request: {0}")]
    InvalidRequest(&'static str),
    #[error("Codex returned an invalid or out-of-scope proposal")]
    InvalidProposal,
}

impl From<io::Error> for CodexError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// A trusted, locally installed Codex CLI and the file login it should reuse.
#[derive(Clone)]
pub struct CodexRunner {
    binary: PathBuf,
    auth_file: PathBuf,
    model: Option<String>,
    time_limit: Duration,
}

impl CodexRunner {
    pub fn new(binary: impl Into<PathBuf>, auth_file: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            auth_file: auth_file.into(),
            model: None,
            time_limit: Duration::from_secs(120),
        }
    }

    pub fn from_env() -> Result<Self, CodexError> {
        let binary = env::var_os("RECALLOS_CODEX_BIN")
            .map(PathBuf::from)
            .or_else(|| {
                let name = if cfg!(windows) { "codex.exe" } else { "codex" };
                env::split_paths(&env::var_os("PATH")?)
                    .map(|directory| directory.join(name))
                    .find(|path| path.is_file())
            })
            .ok_or(CodexError::Failed)?;
        let auth_file = env::var_os("RECALLOS_CODEX_AUTH_FILE")
            .map(PathBuf::from)
            .or_else(|| env::var_os("CODEX_HOME").map(|home| PathBuf::from(home).join("auth.json")))
            .or_else(|| env::home_dir().map(|home| home.join(".codex").join("auth.json")))
            .ok_or(CodexError::Authentication)?;
        let mut runner = Self::new(binary, auth_file);
        runner.model = env::var("RECALLOS_CODEX_MODEL").ok();
        Ok(runner)
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_timeout(mut self, time_limit: Duration) -> Self {
        self.time_limit = time_limit;
        self
    }

    pub async fn propose(&self, request: &ProposalRequest) -> Result<Proposal, CodexError> {
        self.propose_stream(request, &CancellationToken::new(), |_| {})
            .await
    }

    /// Read the installed CLI's bundled model metadata without loading credentials.
    pub async fn chat_catalog(&self) -> Result<ChatCatalog, CodexError> {
        let binary = fs::canonicalize(&self.binary).await?;
        let sandbox = Sandbox::new(binary).await?;
        let catalog = sandbox.read_catalog().await?;
        chat_catalog(models(&catalog)?, self.model.as_deref())
    }

    /// Resolve the model used by background turns without loading credentials.
    pub async fn background_model(&self) -> Result<String, CodexError> {
        let binary = fs::canonicalize(&self.binary).await?;
        let sandbox = Sandbox::new(binary).await?;
        let catalog = sandbox.read_catalog().await?;
        select_model(models(&catalog)?, self.model.as_deref(), None)
    }

    pub async fn propose_stream(
        &self,
        request: &ProposalRequest,
        cancellation: &CancellationToken,
        emit: impl FnMut(CodexEvent) + Send,
    ) -> Result<Proposal, CodexError> {
        self.run_proposal(request, cancellation, None, emit).await
    }

    /// Apply model and speed choices to one interactive Chat turn.
    pub async fn propose_stream_with_options(
        &self,
        request: &ProposalRequest,
        cancellation: &CancellationToken,
        options: &ChatOptions,
        emit: impl FnMut(CodexEvent) + Send,
    ) -> Result<Proposal, CodexError> {
        self.run_proposal(request, cancellation, Some(options), emit)
            .await
    }

    async fn run_proposal(
        &self,
        request: &ProposalRequest,
        cancellation: &CancellationToken,
        options: Option<&ChatOptions>,
        mut emit: impl FnMut(CodexEvent) + Send,
    ) -> Result<Proposal, CodexError> {
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err(CodexError::Cancelled),
            result = self.generate(request, options, &mut emit) => result,
        }
    }

    async fn generate(
        &self,
        request: &ProposalRequest,
        options: Option<&ChatOptions>,
        emit: &mut (impl FnMut(CodexEvent) + Send),
    ) -> Result<Proposal, CodexError> {
        if options.is_some() && !matches!(request.task, ProposalTask::Chat { .. }) {
            return Err(CodexError::InvalidRequest(
                "model and speed options require Chat",
            ));
        }
        crate::validation::check_request(request)?;
        let data = serde_json::to_string(request)
            .map_err(|_| CodexError::InvalidRequest("request cannot be encoded"))?;
        if data.len() > MAX_REQUEST_BYTES {
            return Err(CodexError::InvalidRequest("request exceeds 128 KiB"));
        }

        emit(CodexEvent::Progress(CodexProgress::CheckingIsolation));
        let binary = fs::canonicalize(&self.binary).await?;
        let sandbox = Sandbox::new(binary).await?;
        let model = sandbox.configure(self.model.as_deref(), options).await?;
        let speed = options.map(|options| options.speed);
        let schema = proposal_schema()?;
        sandbox.verify_registry(&model, speed, &schema).await?;

        let auth = fs::File::open(&self.auth_file)
            .await
            .map_err(|_| CodexError::Authentication)?;
        let auth = read_bounded(auth, MAX_AUTH_BYTES)
            .await
            .map_err(|_| CodexError::Authentication)?;
        if !serde_json::from_slice::<Value>(&auth).is_ok_and(|value| value.is_object()) {
            return Err(CodexError::Authentication);
        }
        let mut file = fs::OpenOptions::new();
        file.write(true).create_new(true);
        #[cfg(unix)]
        file.mode(0o600);
        file.open(sandbox.home.join("auth.json"))
            .await?
            .write_all(&auth)
            .await?;

        emit(CodexEvent::Progress(CodexProgress::Generating));
        let (raw, emitted) = timeout(self.time_limit, async {
            let mut server =
                AppServer::start(sandbox.command(&["app-server", "--strict-config"])).await?;
            let (thread, turn) = server
                .start_turn(&model, "openai", PROMPT, &data, &schema, options)
                .await?;
            server.collect(&thread, &turn, emit).await
        })
        .await
        .map_err(|_| CodexError::Timeout)??;
        emit(CodexEvent::Progress(CodexProgress::Validating));
        if raw.len() > MAX_RESPONSE_BYTES {
            return Err(CodexError::InvalidProposal);
        }
        let proposal = crate::validation::decode(raw.as_bytes(), request)?;
        let tail = proposal
            .message
            .strip_prefix(&emitted)
            .ok_or(CodexError::InvalidProposal)?;
        if !tail.is_empty() {
            emit(CodexEvent::AnswerDelta(tail.to_owned()));
        }
        Ok(proposal)
    }
}

fn proposal_schema() -> Result<Box<RawValue>, CodexError> {
    // Keep schema property order while fitting the app-server's JSON Lines protocol.
    RawValue::from_string(SCHEMA.lines().map(str::trim).collect())
        .map_err(|_| CodexError::Isolation)
}

const MODEL_UNAVAILABLE: CodexError =
    CodexError::InvalidRequest("model is missing from the installed Codex catalog");

fn models(catalog: &Value) -> Result<&[Value], CodexError> {
    catalog["models"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or(CodexError::Isolation)
}

fn visible_model(model: &Value) -> bool {
    model["visibility"] == "list" && model["supported_in_api"] == true
}

fn model_priority(model: &Value) -> u64 {
    model["priority"].as_u64().unwrap_or(u64::MAX)
}

fn chat_catalog(
    models: &[Value],
    configured_model: Option<&str>,
) -> Result<ChatCatalog, CodexError> {
    let mut visible: Vec<_> = models.iter().filter(|model| visible_model(model)).collect();
    visible.sort_by_key(|model| model_priority(model));
    let models = visible
        .into_iter()
        .map(|model| {
            let id = model["slug"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or(CodexError::Isolation)?;
            let label = model["display_name"].as_str().unwrap_or(id).to_owned();
            let supports_fast = model["service_tiers"].as_array().is_some_and(|tiers| {
                tiers
                    .iter()
                    .any(|tier| tier["id"] == ChatSpeed::Fast.service_tier())
            });
            Ok(ChatModel {
                id: id.to_owned(),
                label,
                supports_fast,
                reasoning_efforts: model["supported_reasoning_levels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|level| level["effort"].as_str().map(str::to_owned))
                    .collect(),
            })
        })
        .collect::<Result<Vec<_>, CodexError>>()?;
    let default = match configured_model {
        Some(id) => models.iter().find(|model| model.id == id),
        None => models.first(),
    }
    .ok_or(MODEL_UNAVAILABLE)?;
    Ok(ChatCatalog {
        default_model: default.id.clone(),
        models,
    })
}

fn select_model(
    entries: &[Value],
    configured_model: Option<&str>,
    options: Option<&ChatOptions>,
) -> Result<String, CodexError> {
    if let Some(options) = options {
        let catalog = chat_catalog(entries, options.model.as_deref().or(configured_model))?;
        if options.speed == ChatSpeed::Fast
            && !catalog
                .models
                .iter()
                .any(|model| model.id == catalog.default_model && model.supports_fast)
        {
            return Err(CodexError::InvalidRequest(
                "the selected Codex model does not support Fast",
            ));
        }
        if let Some(effort) = &options.effort {
            if !catalog.models.iter().any(|model| {
                model.id == catalog.default_model && model.reasoning_efforts.contains(effort)
            }) {
                return Err(CodexError::InvalidRequest(
                    "the selected Codex model does not support that reasoning effort",
                ));
            }
        }
        return Ok(catalog.default_model);
    }

    match configured_model {
        Some(name) => entries.iter().find(|model| model["slug"] == name),
        None => entries
            .iter()
            .filter(|model| visible_model(model))
            .min_by_key(|model| model_priority(model)),
    }
    .and_then(|model| model["slug"].as_str())
    .map(str::to_owned)
    .ok_or(MODEL_UNAVAILABLE)
}

struct Sandbox {
    _root: TempDir,
    binary: PathBuf,
    work: PathBuf,
    home: PathBuf,
}

impl Sandbox {
    async fn new(binary: PathBuf) -> Result<Self, CodexError> {
        let root = tempfile::Builder::new()
            .prefix("recallos-codex-")
            .tempdir()?;
        let location = fs::canonicalize(root.path()).await?;
        let work = location.join("work");
        let home = location.join("codex");
        fs::create_dir(&work).await?;
        fs::create_dir(&home).await?;
        Ok(Self {
            _root: root,
            binary,
            work,
            home,
        })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .current_dir(&self.work)
            .env_clear()
            .env("HOME", &self.work)
            .env("USERPROFILE", &self.work)
            .env("CODEX_HOME", &self.home)
            .kill_on_drop(true);

        for key in ["PATH", "SystemRoot", "WINDIR"] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
        }
        command
    }

    async fn read_catalog(&self) -> Result<Value, CodexError> {
        let catalog = run(
            self.command(&["debug", "models", "--bundled"]),
            DISCOVERY_TIMEOUT,
            4 * 1024 * 1024,
        )
        .await?;
        serde_json::from_slice(&catalog).map_err(|_| CodexError::Isolation)
    }

    async fn configure(
        &self,
        configured_model: Option<&str>,
        options: Option<&ChatOptions>,
    ) -> Result<String, CodexError> {
        let features = run(
            self.command(&["features", "list"]),
            DISCOVERY_TIMEOUT,
            64 * 1024,
        )
        .await?;
        let features = String::from_utf8(features).map_err(|_| CodexError::Isolation)?;
        let features: Vec<_> = features
            .lines()
            .filter_map(|line| {
                let (name, state) = line.split_once(char::is_whitespace)?;
                let state = state.trim();
                (!state.starts_with("removed")
                    && !state.starts_with("deprecated")
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.".contains(&byte)
                    }))
                .then_some(name)
            })
            .collect();
        if !["shell_tool", "plugins", "view_image"]
            .iter()
            .all(|feature| features.contains(feature))
        {
            return Err(CodexError::Isolation);
        }

        let mut catalog = self.read_catalog().await?;
        let model = select_model(models(&catalog)?, configured_model, options)?;
        for entry in catalog["models"]
            .as_array_mut()
            .ok_or(CodexError::Isolation)?
        {
            let entry = entry.as_object_mut().ok_or(CodexError::Isolation)?;
            entry.extend([
                ("shell_type".into(), "disabled".into()),
                ("apply_patch_tool_type".into(), Value::Null),
                ("experimental_supported_tools".into(), Value::Array(vec![])),
                ("supports_search_tool".into(), false.into()),
                ("supports_experimental_context".into(), false.into()),
                ("node_repl_disabled".into(), true.into()),
                ("include_skills_usage_instructions".into(), false.into()),
                ("include_plugin_usage_instructions".into(), false.into()),
                ("include_apps_usage_instructions".into(), false.into()),
                ("tool_mode".into(), "standard".into()),
            ]);
        }
        let catalog_path = self.home.join("models.json");
        let catalog = serde_json::to_vec(&catalog).map_err(|_| CodexError::Isolation)?;
        fs::write(&catalog_path, catalog).await?;
        let catalog_path = catalog_path.to_str().ok_or(CodexError::Isolation)?;
        let catalog_path =
            serde_json::to_string(catalog_path).map_err(|_| CodexError::Isolation)?;
        let mut config = format!(
            r#"model_catalog_json = {catalog_path}
model_provider = "openai"
approval_policy = "never"
sandbox_mode = "read-only"
web_search = "disabled"
agents.enabled = false
cli_auth_credentials_store = "file"
[tools.update_plan]
enabled = false
[tools.experimental_request_user_input]
enabled = false
[features]
"#
        );
        for feature in features {
            let enabled = feature == "fast_mode"
                && options.is_some_and(|options| options.speed == ChatSpeed::Fast);
            config.push_str(&format!("\"{feature}\" = {enabled}\n"));
        }
        fs::write(self.home.join("config.toml"), config).await?;
        Ok(model)
    }

    async fn verify_registry(
        &self,
        model: &str,
        speed: Option<ChatSpeed>,
        schema: &RawValue,
    ) -> Result<(), CodexError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let suffix = self._root.path().file_name().ok_or(CodexError::Isolation)?;
        let path = format!("/{}/responses", suffix.to_string_lossy());
        let base_url = path.trim_end_matches("/responses");
        let config = format!(
            r#"model_providers.recallos_probe={{name="RecallOS registry check",base_url="http://{address}{base_url}",wire_api="responses",requires_openai_auth=false}}"#
        );
        let mut command = self.command(&["app-server", "--strict-config"]);
        command.args(["-c", "model_provider=\"recallos_probe\"", "-c", &config]);

        let (report, mut reports) = mpsc::channel(1);
        let expected_model = model.to_owned();
        let expected_schema: Value =
            serde_json::from_str(schema.get()).map_err(|_| CodexError::Isolation)?;
        let router = Router::new()
            .route(&path, post(move |headers: HeaderMap, Json(body): Json<Value>| async move {
                let empty_tools = body.get("tools").is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty));
                let correct_tier = match speed {
                    None => true,
                    Some(ChatSpeed::Fast) => body["service_tier"] == ChatSpeed::Fast.service_tier(),
                    Some(ChatSpeed::Standard) => body["service_tier"].is_null() || body["service_tier"] == ChatSpeed::Standard.service_tier(),
                };
                let _ = report.try_send(
                    !headers.contains_key("authorization")
                        && body["model"] == expected_model
                        && empty_tools
                        && correct_tier
                        && body["text"]["format"]["type"] == "json_schema"
                        && body["text"]["format"]["strict"] == true
                        && body["text"]["format"]["schema"] == expected_schema,
                );
                (
                    [("content-type", "text/event-stream")],
                    concat!(
                        "event: response.completed\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"probe\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":0,\"output_tokens\":0,\"total_tokens\":0}}}\n\n"
                    ),
                )
            }))
            .layer(DefaultBodyLimit::max(4 * 1024 * 1024));
        let result = timeout(DISCOVERY_TIMEOUT, async {
            let server = axum::serve(listener, router);
            let probe = async {
                let mut process = AppServer::start(command).await?;
                let options = speed.map(|speed| ChatOptions {
                    speed,
                    ..Default::default()
                });
                let (thread, turn) = process
                    .start_turn(
                        model,
                        "recallos_probe",
                        PROMPT,
                        "Synthetic tool registry check.",
                        schema,
                        options.as_ref(),
                    )
                    .await?;
                process.collect(&thread, &turn, &mut |_| {}).await
            };
            tokio::select! {
                biased;
                result = reports.recv() => result == Some(true),
                _ = probe => {
                    reports.try_recv() == Ok(true)
                }
                _ = server => false,
            }
        })
        .await;
        if result != Ok(true) {
            return Err(CodexError::Isolation);
        }
        Ok(())
    }
}

async fn run(
    mut command: Command,
    time_limit: Duration,
    max_output_bytes: usize,
) -> Result<Vec<u8>, CodexError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().ok_or(CodexError::Failed)?;
    let (status, output) = timeout(time_limit, async {
        tokio::try_join!(child.wait(), read_bounded(stdout, max_output_bytes))
    })
    .await
    .map_err(|_| CodexError::Timeout)??;

    if !status.success() {
        return Err(CodexError::Failed);
    }
    Ok(output)
}

async fn read_bounded(reader: impl AsyncRead + Unpin, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Codex output is too large",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    #[ignore = "requires an installed Codex CLI; uses a credential-free loopback probe"]
    async fn installed_cli_has_no_tools_and_uses_the_proposal_schema() {
        let runner = CodexRunner::from_env().unwrap();
        let sandbox = Sandbox::new(fs::canonicalize(runner.binary).await.unwrap())
            .await
            .unwrap();
        let model = sandbox
            .configure(runner.model.as_deref(), None)
            .await
            .unwrap();
        let schema = proposal_schema().unwrap();
        sandbox
            .verify_registry(&model, None, &schema)
            .await
            .unwrap();
        assert!(!sandbox.home.join("auth.json").exists());
    }

    #[tokio::test]
    #[ignore = "requires an installed Codex CLI; uses credential-free metadata and loopback"]
    async fn installed_cli_catalog_and_chat_speed_match_responses_wire() {
        let runner = CodexRunner {
            model: None,
            ..CodexRunner::from_env().unwrap()
        };
        let catalog = runner.chat_catalog().await.unwrap();
        assert_eq!(catalog.default_model, catalog.models[0].id);
        let sandbox = Sandbox::new(fs::canonicalize(&runner.binary).await.unwrap())
            .await
            .unwrap();
        let metadata = sandbox.read_catalog().await.unwrap();
        let entries = models(&metadata).unwrap();
        let fast_model = catalog
            .models
            .iter()
            .find(|model| {
                model.supports_fast
                    && entries.iter().any(|entry| {
                        entry["slug"] == model.id && entry["default_service_tier"] != "priority"
                    })
            })
            .expect("a model that supports Fast and has a non-priority default");
        let schema = proposal_schema().unwrap();

        if let Some(priority_default) = entries.iter().find_map(|entry| {
            (visible_model(entry) && entry["default_service_tier"] == "priority")
                .then(|| entry["slug"].as_str())
                .flatten()
        }) {
            let options = ChatOptions {
                model: Some(priority_default.to_owned()),
                speed: ChatSpeed::Fast,
                effort: None,
            };
            // Prove Standard can override a priority default even with fast_mode enabled.
            let selected = sandbox.configure(None, Some(&options)).await.unwrap();
            sandbox
                .verify_registry(&selected, Some(ChatSpeed::Standard), &schema)
                .await
                .unwrap();
        }

        let options = ChatOptions {
            model: Some(fast_model.id.clone()),
            speed: ChatSpeed::Fast,
            effort: None,
        };
        let selected = sandbox.configure(None, Some(&options)).await.unwrap();
        assert_eq!(selected, fast_model.id);
        sandbox
            .verify_registry(&selected, Some(ChatSpeed::Fast), &schema)
            .await
            .unwrap();
        assert!(!sandbox.home.join("auth.json").exists());
    }

    #[test]
    fn chat_catalog_filters_models_and_uses_declared_tier_ids() {
        let fixture = json!({ "models": [
            { "slug": "quick", "display_name": "Quick", "visibility": "list", "supported_in_api": true,
              "priority": 2, "service_tiers": [{"id": "priority", "name": "High priority"}],
              "supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}] },
            { "slug": "internal", "visibility": "hide", "supported_in_api": true, "priority": 0 },
            { "slug": "standard", "display_name": "Standard", "visibility": "list",
              "supported_in_api": true, "priority": 1, "service_tiers": [{"id": "other", "name": "Fast"}] },
            { "slug": "non-api", "visibility": "list", "supported_in_api": false, "priority": 0 },
        ] });
        let entries = models(&fixture).unwrap();
        let catalog = chat_catalog(entries, None).unwrap();
        assert_eq!(catalog.default_model, "standard");
        assert_eq!(
            catalog.models,
            [
                ChatModel {
                    id: "standard".into(),
                    label: "Standard".into(),
                    supports_fast: false,
                    reasoning_efforts: vec![],
                },
                ChatModel {
                    id: "quick".into(),
                    label: "Quick".into(),
                    supports_fast: true,
                    reasoning_efforts: vec!["low".into(), "high".into()],
                },
            ]
        );
        assert_eq!(
            chat_catalog(entries, Some("quick")).unwrap().default_model,
            "quick"
        );
        for invalid in ["internal", "non-api", "unknown"] {
            assert!(matches!(
                chat_catalog(entries, Some(invalid)),
                Err(CodexError::InvalidRequest(_))
            ));
        }
        assert_eq!(
            select_model(entries, Some("internal"), None).unwrap(),
            "internal"
        );
        let mut options = ChatOptions {
            model: Some("quick".into()),
            speed: ChatSpeed::Fast,
            effort: None,
        };
        assert_eq!(
            select_model(entries, Some("standard"), Some(&options)).unwrap(),
            "quick"
        );
        options.effort = Some("high".into());
        assert_eq!(
            select_model(entries, None, Some(&options)).unwrap(),
            "quick"
        );
        options.effort = Some("unknown".into());
        assert!(matches!(
            select_model(entries, None, Some(&options)),
            Err(CodexError::InvalidRequest(_))
        ));
        options.effort = None;
        options.model = Some("standard".into());
        assert!(matches!(
            select_model(entries, Some("quick"), Some(&options)),
            Err(CodexError::InvalidRequest(
                "the selected Codex model does not support Fast"
            ))
        ));
    }
}
