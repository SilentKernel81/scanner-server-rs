//! HTTP client talking to `card-server` over its authenticated JSON API
//! using a per-user `Authorization: Bearer <token>` API token.

use reqwest::StatusCode;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ApiError {}

#[derive(Clone)]
pub struct ScannerApi {
    base_url: String,
    token: Option<String>,
    client: reqwest::Client,
}

impl ScannerApi {
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self, ApiError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("card-mcp/0.1")
            .build()
            .map_err(|e| ApiError {
                status: None,
                message: format!("HTTP client init failed: {e}"),
            })?;
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.filter(|t| !t.trim().is_empty()),
            client,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("{}{}", self.base_url, path)
        } else {
            format!("{}/{}", self.base_url, path)
        }
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(ref tok) = self.token {
            req.bearer_auth(tok)
        } else {
            req
        }
    }

    async fn decode(resp: reqwest::Response) -> Result<Value, ApiError> {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| Value::String(text.clone()));
        if !status.is_success() {
            let msg = parsed
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if status == StatusCode::UNAUTHORIZED {
                        "Authentication failed — check CARD_SCANNER_TOKEN / --token".to_string()
                    } else {
                        format!("Server returned HTTP {}: {}", status.as_u16(), text)
                    }
                });
            return Err(ApiError {
                status: Some(status.as_u16()),
                message: msg,
            });
        }
        Ok(parsed)
    }

    pub async fn get(&self, path: &str) -> Result<Value, ApiError> {
        let req = self.apply_auth(self.client.get(self.url(path)));
        let resp = req.send().await.map_err(|e| ApiError {
            status: None,
            message: format!("Could not reach {}: {e}", self.base_url),
        })?;
        Self::decode(resp).await
    }

    pub async fn get_query(&self, path: &str, params: &[(&str, String)]) -> Result<Value, ApiError> {
        let req = self.apply_auth(self.client.get(self.url(path)).query(params));
        let resp = req.send().await.map_err(|e| ApiError {
            status: None,
            message: format!("Could not reach {}: {e}", self.base_url),
        })?;
        Self::decode(resp).await
    }

    pub async fn post_json(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        let req = self.apply_auth(self.client.post(self.url(path)).json(body));
        let resp = req.send().await.map_err(|e| ApiError {
            status: None,
            message: format!("Could not reach {}: {e}", self.base_url),
        })?;
        Self::decode(resp).await
    }

    /// Uploads files as one multipart form, each in a field named `field` (file name, bytes).
    pub async fn post_files(&self, path: &str, field: &str, files: Vec<(String, Vec<u8>)>) -> Result<Value, ApiError> {
        let mut form = reqwest::multipart::Form::new();
        for (name, bytes) in files {
            let part = reqwest::multipart::Part::bytes(bytes)
                .file_name(name)
                .mime_str("application/json")
                .map_err(|e| ApiError { status: None, message: format!("Upload failed: {e}") })?;
            form = form.part(field.to_string(), part);
        }
        let req = self.apply_auth(self.client.post(self.url(path)).multipart(form));
        let resp = req.send().await.map_err(|e| ApiError {
            status: None,
            message: format!("Could not reach {}: {e}", self.base_url),
        })?;
        Self::decode(resp).await
    }

    pub async fn patch_json(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        let req = self.apply_auth(self.client.patch(self.url(path)).json(body));
        let resp = req.send().await.map_err(|e| ApiError {
            status: None,
            message: format!("Could not reach {}: {e}", self.base_url),
        })?;
        Self::decode(resp).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value, ApiError> {
        let req = self.apply_auth(self.client.delete(self.url(path)));
        let resp = req.send().await.map_err(|e| ApiError {
            status: None,
            message: format!("Could not reach {}: {e}", self.base_url),
        })?;
        Self::decode(resp).await
    }

    /// Query the server's active price currency (`USD`, `EUR`, or `unknown` on failure).
    /// Never guesses USD on error so EUR prices are never mislabelled as dollars.
    pub async fn active_currency(&self) -> String {
        match self.get("/api/prices/source").await {
            Ok(v) => v
                .get("source")
                .and_then(|s| s.get("currency"))
                .and_then(Value::as_str)
                .or_else(|| v.get("currency").and_then(Value::as_str))
                .unwrap_or("unknown")
                .to_string(),
            Err(e) if e.status == Some(404) => "USD".to_string(),
            Err(_) => "unknown".to_string(),
        }
    }
}
