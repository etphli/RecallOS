use std::{collections::HashSet, time::Duration};

use reqwest::{
    Client, Method, RequestBuilder, Response,
    header::{HeaderMap, LINK},
};
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::{Error, Result};

const MAX_JSON: usize = 8 * 1024 * 1024;
pub(crate) const MAX_PAGES: usize = 100;

#[derive(Clone)]
pub struct ApiClient {
    client: Client,
    base: Url,
    token: Option<String>,
    headers: HeaderMap,
    google_errors: bool,
}

impl ApiClient {
    pub fn new(base: &str, token: String) -> Result<Self> {
        Self::with_optional_token(base, Some(token))
    }

    pub fn without_token(base: &str) -> Result<Self> {
        Self::with_optional_token(base, None)
    }

    pub fn with_token(mut self, token: String) -> Self {
        self.token = Some(token);
        self
    }

    pub(crate) fn with_optional_token(base: &str, token: Option<String>) -> Result<Self> {
        let mut base = Url::parse(base).map_err(|_| Error::Configuration)?;
        let loopback = match base.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(host)) => host == "localhost",
            None => false,
        };
        if !(base.scheme() == "https" || base.scheme() == "http" && loopback)
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || token.as_ref().is_some_and(|token| token.trim().is_empty())
        {
            return Err(Error::Configuration);
        }
        base.path_segments_mut()
            .map_err(|_| Error::Configuration)?
            .pop_if_empty();
        Ok(Self {
            base,
            token,
            client: client()?,
            headers: HeaderMap::new(),
            google_errors: false,
        })
    }

    pub(crate) fn with_headers(mut self, headers: HeaderMap) -> Self {
        self.headers = headers;
        self
    }

    pub(crate) fn with_google_errors(mut self) -> Self {
        self.google_errors = true;
        self
    }

    pub fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        if segments
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(Error::Format);
        }
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| Error::Configuration)?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    pub(crate) fn checked_link(&self, current: &Url, link: &str) -> Result<Url> {
        let target = current.join(link).map_err(|_| Error::Format)?;
        self.check_url(&target)?;
        Ok(target)
    }

    fn check_url(&self, url: &Url) -> Result<()> {
        let prefix = self.base.path().trim_end_matches('/');
        if self.base.origin() != url.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !(url.path() == prefix
                || url
                    .path()
                    .strip_prefix(prefix)
                    .is_some_and(|tail| tail.starts_with('/')))
        {
            return Err(Error::Format);
        }
        Ok(())
    }

    pub(crate) async fn download(&self, url: Url, max: usize) -> Result<(HeaderMap, Vec<u8>)> {
        self.check_url(&url)?;
        let response = self
            .request(Method::GET, url)
            .headers(self.headers.clone())
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let headers = response.headers().clone();
        if self.google_errors && response.status().as_u16() == 403 {
            return Err(google_forbidden(response).await);
        }
        let bytes = response_bytes(response, max).await?;
        Ok((headers, bytes))
    }

    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let request = self.client.request(method, url);
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    pub(crate) async fn json(&self, url: Url) -> Result<Value> {
        Ok(self.json_with_headers(url).await?.1)
    }

    pub(crate) async fn retry_limited_json(
        &self,
        method: Method,
        url: Url,
        document: Option<&Value>,
    ) -> Result<Value> {
        self.check_url(&url)?;
        for attempt in 0..3 {
            let mut request = self
                .request(method.clone(), url.clone())
                .headers(self.headers.clone());
            if let Some(body) = document {
                request = request.json(body);
            }
            let response = request.send().await.map_err(|_| Error::Transport)?;
            if response.status() != reqwest::StatusCode::TOO_MANY_REQUESTS || attempt == 2 {
                return serde_json::from_slice(&response_bytes(response, MAX_JSON).await?)
                    .map_err(|_| Error::Format);
            }
            let seconds = retry_seconds(response.headers(), 1);
            if seconds > 30 {
                return Err(Error::RateLimited(seconds));
            }
            drop(response);
            tokio::time::sleep(Duration::from_secs(seconds)).await;
        }
        Err(Error::RateLimited(60))
    }

    async fn json_with_headers(&self, url: Url) -> Result<(HeaderMap, Value)> {
        let (headers, bytes) = self.download(url, MAX_JSON).await?;
        let json = serde_json::from_slice(&bytes).map_err(|_| Error::Format)?;
        Ok((headers, json))
    }

    pub(crate) async fn array_pages(&self, mut url: Url) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            if !seen.insert(url.clone()) {
                return Err(Error::Limit);
            }
            let (headers, page) = self.json_with_headers(url.clone()).await?;
            let Value::Array(mut page) = page else {
                return Err(Error::Format);
            };
            all.append(&mut page);
            let Some(link) = next_link(&headers) else {
                return Ok(all);
            };
            url = self.checked_link(&url, link)?;
        }
        Err(Error::Limit)
    }

    pub async fn send_json<T: Serialize>(
        &self,
        method: reqwest::Method,
        segments: &[&str],
        input: &T,
    ) -> Result<Value> {
        let response = self
            .request(method, self.endpoint(segments)?)
            .json(input)
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let data = response_bytes(response, MAX_JSON).await?;
        serde_json::from_slice(&data).map_err(|_| Error::Format)
    }

    pub async fn get_json(&self, segments: &[&str]) -> Result<Value> {
        self.json(self.endpoint(segments)?).await
    }
}

fn next_link(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(LINK)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(","))
        .find_map(|value| {
            let (url, parameters) = value.trim().split_once('>')?;
            parameters
                .split(';')
                .map(str::trim)
                .any(|param| matches!(param, "rel=\"next\"" | "rel=next"))
                .then(|| url.strip_prefix('<'))
                .flatten()
        })
}

pub(crate) fn client() -> Result<Client> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .user_agent("RecallOS-Connectors/0.1")
        .build()
        .map_err(|_| Error::Configuration)
}

fn retry_seconds(headers: &HeaderMap, default: u64) -> u64 {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value.parse().ok().or_else(|| {
                let retry_at = httpdate::parse_http_date(value).ok()?;
                let delay = retry_at
                    .duration_since(std::time::SystemTime::now())
                    .unwrap_or_default();
                Some(delay.as_secs() + u64::from(delay.subsec_nanos() != 0))
            })
        })
        .unwrap_or(default)
}

async fn google_forbidden(response: Response) -> Error {
    let retry = retry_seconds(response.headers(), 60);
    let Ok(bytes) = bounded_bytes(response, 64 * 1024).await else {
        return Error::Http(403);
    };
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
        return Error::Http(403);
    };
    for key in ["details", "errors"] {
        for item in body["error"][key].as_array().into_iter().flatten() {
            match item["reason"].as_str() {
                Some(
                    "userRateLimitExceeded"
                    | "rateLimitExceeded"
                    | "RATE_LIMIT_EXCEEDED"
                    | "QUOTA_EXCEEDED"
                    | "dailyLimitExceeded",
                ) => return Error::RateLimited(retry),
                Some("SERVICE_DISABLED" | "accessNotConfigured") => {
                    return Error::GoogleApiDisabled;
                }
                Some("ACCESS_TOKEN_SCOPE_INSUFFICIENT" | "insufficientPermissions") => {
                    return Error::Reauth;
                }
                _ => {}
            }
        }
    }
    Error::Http(403)
}

pub(crate) async fn response_bytes(response: Response, max: usize) -> Result<Vec<u8>> {
    if response.status().as_u16() == 429 {
        return Err(Error::RateLimited(retry_seconds(response.headers(), 60)));
    }
    if !response.status().is_success() {
        return Err(Error::Http(response.status().as_u16()));
    }
    bounded_bytes(response, max).await
}

async fn bounded_bytes(mut response: Response, max: usize) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(Error::Limit);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > max - data.len() {
            return Err(Error::Limit);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
