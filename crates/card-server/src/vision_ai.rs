use crate::cards_db::{CardInfo, CardsDb};
use crate::db::ServerDb;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const SETTING_KEY: &str = "vision_ai";

pub const DEFAULT_MTG_PROMPT: &str = r#"Identify this Magic: The Gathering card from the image.
Return ONLY a compact JSON object with these fields (no markdown, no explanation):
{"name":"exact English card name","set_code":"3-5 char set code from bottom-left or empty","collector_number":"collector number from bottom-left or empty","foil":false}"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisionAiConfig {
    #[serde(default)]
    pub enabled: bool,
    /// "none" | "openai" | "gemini" | "anthropic" | "ollama"
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub base_url: String,
    /// Per-provider saved API keys (so switching providers never loses a saved key)
    #[serde(default)]
    pub api_keys: HashMap<String, String>,
    /// Per-provider remembered model name
    #[serde(default)]
    pub models: HashMap<String, String>,
    /// Optional custom identification prompt (empty = `DEFAULT_MTG_PROMPT`)
    #[serde(default)]
    pub prompt: String,
}

fn default_provider() -> String {
    "none".to_string()
}

impl Default for VisionAiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "none".to_string(),
            model: String::new(),
            api_key: String::new(),
            base_url: String::new(),
            api_keys: HashMap::new(),
            models: HashMap::new(),
            prompt: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VisionAiPublicConfig {
    pub enabled: bool,
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub has_api_key: bool,
    pub saved_key_providers: Vec<String>,
    pub provider_models: HashMap<String, String>,
    pub prompt: String,
    pub default_prompt: String,
    pub prompt_is_custom: bool,
}

impl VisionAiConfig {
    /// Turned on, with a provider: the review screen's "Search with AI" is offered.
    pub fn is_usable(&self) -> bool {
        self.enabled && !self.provider.is_empty() && self.provider != "none"
    }

    pub fn effective_api_key(&self) -> &str {
        let p = self.provider.trim().to_ascii_lowercase();
        if let Some(k) = self.api_keys.get(&p).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            return k;
        }
        self.api_key.trim()
    }

    pub fn effective_model(&self) -> String {
        let p = self.provider.trim().to_ascii_lowercase();
        if !self.model.trim().is_empty() {
            return self.model.trim().to_string();
        }
        if let Some(m) = self.models.get(&p).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            return m.to_string();
        }
        default_model_for(&p).to_string()
    }

    pub fn effective_prompt(&self) -> &str {
        let t = self.prompt.trim();
        if t.is_empty() {
            DEFAULT_MTG_PROMPT
        } else {
            t
        }
    }

    pub fn set_provider_key(&mut self, provider: &str, key: &str) {
        let p = provider.trim().to_ascii_lowercase();
        let k = key.trim().to_string();
        if !p.is_empty() && p != "none" && !k.is_empty() {
            self.api_keys.insert(p, k.clone());
        }
        self.api_key = k;
    }

    pub fn clear_provider_key(&mut self, provider: &str) {
        let p = provider.trim().to_ascii_lowercase();
        self.api_keys.remove(&p);
        if self.provider.eq_ignore_ascii_case(&p) {
            self.api_key.clear();
        }
    }

    pub fn to_public(&self) -> VisionAiPublicConfig {
        let mut saved: Vec<String> = self
            .api_keys
            .iter()
            .filter(|(_, v)| !v.trim().is_empty())
            .map(|(k, _)| k.clone())
            .collect();
        if !self.api_key.trim().is_empty()
            && !self.provider.is_empty()
            && self.provider != "none"
            && !saved.iter().any(|p| p == &self.provider)
        {
            saved.push(self.provider.clone());
        }
        saved.sort();
        VisionAiPublicConfig {
            enabled: self.enabled,
            provider: self.provider.clone(),
            model: self.model.clone(),
            base_url: self.base_url.clone(),
            has_api_key: !self.effective_api_key().is_empty(),
            saved_key_providers: saved,
            provider_models: self.models.clone(),
            prompt: self.effective_prompt().to_string(),
            default_prompt: DEFAULT_MTG_PROMPT.to_string(),
            prompt_is_custom: !self.prompt.trim().is_empty()
                && self.prompt.trim() != DEFAULT_MTG_PROMPT.trim(),
        }
    }

    pub fn load(db: &ServerDb) -> Self {
        let mut cfg: Self = db
            .get_server_setting(SETTING_KEY)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        // Auto-populate per-provider map from legacy single api_key / model fields
        let p = cfg.provider.trim().to_ascii_lowercase();
        if !p.is_empty() && p != "none" {
            if !cfg.api_key.trim().is_empty() && !cfg.api_keys.contains_key(&p) {
                cfg.api_keys.insert(p.clone(), cfg.api_key.trim().to_string());
            }
            if !cfg.model.trim().is_empty() && !cfg.models.contains_key(&p) {
                cfg.models.insert(p, cfg.model.trim().to_string());
            }
        }
        cfg
    }

    pub fn save(&self, db: &ServerDb) -> Result<(), crate::db::DbError> {
        let v = serde_json::to_value(self).unwrap_or(Value::Null);
        db.set_server_setting(SETTING_KEY, &v)
    }
}

pub fn default_model_for(provider: &str) -> &'static str {
    match provider {
        "openai" => "gpt-4o-mini",
        "gemini" => "gemini-2.5-flash",
        "anthropic" => "claude-3-5-haiku-latest",
        "ollama" => "llava",
        _ => "",
    }
}

pub fn curated_models(provider: &str) -> Vec<String> {
    let list: &[&str] = match provider {
        "openai" => &["gpt-4o-mini", "gpt-4o", "gpt-4.1-mini", "gpt-4.1"],
        "gemini" => &["gemini-2.5-flash", "gemini-2.5-pro", "gemini-2.0-flash"],
        "anthropic" => &[
            "claude-3-5-haiku-latest",
            "claude-3-5-sonnet-latest",
            "claude-sonnet-4-0",
        ],
        "ollama" => &["qwen2.5vl:7b", "llama3.2-vision", "minicpm-v", "llava"],
        _ => &[],
    };
    list.iter().map(|s| (*s).to_string()).collect()
}

/// Discover locally installed models from an Ollama server (`GET {base}/api/tags`).
pub async fn discover_ollama_models(base_url: &str) -> Result<Vec<String>, String> {
    let base = if base_url.trim().is_empty() {
        "http://127.0.0.1:11434"
    } else {
        base_url.trim().trim_end_matches('/')
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let resp = client
        .get(format!("{base}/api/tags"))
        .send()
        .await
        .map_err(|e| format!("Cannot reach Ollama at {base}: {e}"))?;
    let status = resp.status();
    let val: Value = resp.json().await.map_err(|e| format!("Ollama decode: {e}"))?;
    if !status.is_success() {
        return Err(format!("Ollama HTTP {status}"));
    }
    let models = val["models"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("name").and_then(Value::as_str).map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(models)
}

/// Live model discovery for any provider (Ollama via `/api/tags`; cloud providers when an API key is available).
pub async fn discover_provider_models(
    provider: &str,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<String>, String> {
    let p = provider.trim().to_ascii_lowercase();
    if p == "ollama" {
        return discover_ollama_models(base_url).await;
    }
    let key = api_key.trim();
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let timeout_secs = 8;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    match p.as_str() {
        "openai" => {
            let base = if base_url.trim().is_empty() {
                "https://api.openai.com/v1"
            } else {
                base_url.trim().trim_end_matches('/')
            };
            let resp = client
                .get(format!("{base}/models"))
                .bearer_auth(key)
                .send()
                .await
                .map_err(|e| describe_reqwest_err("OpenAI", &e, timeout_secs))?;
            if !resp.status().is_success() {
                return Err(format!("OpenAI HTTP {}", resp.status()));
            }
            let val: Value = resp.json().await.map_err(|e| format!("OpenAI decode: {e}"))?;
            let mut list: Vec<String> = val["data"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("id").and_then(Value::as_str))
                        .filter(|id| {
                            (id.starts_with("gpt-4") || id.starts_with("gpt-5") || id.starts_with("o3") || id.starts_with("o4"))
                                && !id.contains("audio")
                                && !id.contains("realtime")
                                && !id.contains("transcribe")
                                && !id.contains("tts")
                        })
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            list.sort();
            list.dedup();
            Ok(list)
        }
        "gemini" => {
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models?key={key}&pageSize=100"
            );
            let resp = client
                .get(&url)
                .send()
                .await
                .map_err(|e| describe_reqwest_err("Gemini", &e, timeout_secs))?;
            if !resp.status().is_success() {
                return Err(format!("Gemini HTTP {}", resp.status()));
            }
            let val: Value = resp.json().await.map_err(|e| format!("Gemini decode: {e}"))?;
            let mut list: Vec<String> = val["models"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter(|m| {
                            m["supportedGenerationMethods"]
                                .as_array()
                                .is_some_and(|ms| ms.iter().any(|x| x.as_str() == Some("generateContent")))
                        })
                        .filter_map(|m| m.get("name").and_then(Value::as_str))
                        .map(|n| n.strip_prefix("models/").unwrap_or(n))
                        .filter(|n| n.starts_with("gemini-"))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            list.sort();
            list.dedup();
            Ok(list)
        }
        "anthropic" => {
            let resp = client
                .get("https://api.anthropic.com/v1/models")
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01")
                .send()
                .await
                .map_err(|e| describe_reqwest_err("Anthropic", &e, timeout_secs))?;
            if !resp.status().is_success() {
                return Err(format!("Anthropic HTTP {}", resp.status()));
            }
            let val: Value = resp.json().await.map_err(|e| format!("Anthropic decode: {e}"))?;
            let mut list: Vec<String> = val["data"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            list.sort();
            list.dedup();
            Ok(list)
        }
        _ => Ok(Vec::new()),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VisionAiTestResult {
    pub ok: bool,
    pub provider: String,
    pub model: String,
    pub latency_ms: u64,
    pub detail: String,
}

/// Lightweight live connectivity & credential check for the configured Vision AI provider.
pub async fn test_provider(cfg: &VisionAiConfig) -> Result<VisionAiTestResult, String> {
    let p = cfg.provider.trim().to_ascii_lowercase();
    if p.is_empty() || p == "none" {
        return Err("Select a provider first".into());
    }
    let model = cfg.effective_model();
    let t0 = Instant::now();
    let timeout_secs = 12;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("http client: {e}"))?;

    let detail = match p.as_str() {
        "ollama" => {
            let models = discover_ollama_models(&cfg.base_url).await?;
            let found = models.iter().any(|m| m == &model || m.starts_with(&format!("{model}:")));
            if found {
                format!("Ollama reachable ({} model(s), '{}' ready)", models.len(), model)
            } else if models.is_empty() {
                "Ollama reachable, but no models are installed yet (run `ollama pull ...`)".into()
            } else {
                format!(
                    "Ollama reachable ({} model(s)), but '{}' is not pulled yet",
                    models.len(),
                    model
                )
            }
        }
        "openai" => {
            let key = cfg.effective_api_key();
            if key.is_empty() {
                return Err("OpenAI API key is not configured".into());
            }
            let base = if cfg.base_url.trim().is_empty() {
                "https://api.openai.com/v1"
            } else {
                cfg.base_url.trim().trim_end_matches('/')
            };
            let resp = client
                .get(format!("{base}/models"))
                .bearer_auth(key)
                .send()
                .await
                .map_err(|e| describe_reqwest_err("OpenAI", &e, timeout_secs))?;
            if !resp.status().is_success() {
                return Err(format!("OpenAI HTTP {}", resp.status()));
            }
            format!("OpenAI API key verified (model '{model}')")
        }
        "gemini" => {
            let key = cfg.effective_api_key();
            if key.is_empty() {
                return Err("Gemini API key is not configured".into());
            }
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}?key={key}"
            );
            let resp = client
                .get(&url)
                .send()
                .await
                .map_err(|e| describe_reqwest_err("Gemini", &e, timeout_secs))?;
            if !resp.status().is_success() {
                return Err(format!("Gemini HTTP {}", resp.status()));
            }
            format!("Gemini API key & model '{model}' verified")
        }
        "anthropic" => {
            let key = cfg.effective_api_key();
            if key.is_empty() {
                return Err("Anthropic API key is not configured".into());
            }
            let resp = client
                .get("https://api.anthropic.com/v1/models")
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01")
                .send()
                .await
                .map_err(|e| describe_reqwest_err("Anthropic", &e, timeout_secs))?;
            if !resp.status().is_success() {
                return Err(format!("Anthropic HTTP {}", resp.status()));
            }
            format!("Anthropic API key verified (model '{model}')")
        }
        other => return Err(format!("Unsupported provider: {other}")),
    };

    Ok(VisionAiTestResult {
        ok: true,
        provider: p,
        model,
        latency_ms: t0.elapsed().as_millis() as u64,
        detail,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisionAiGuess {
    pub name: String,
    pub set_code: String,
    pub collector_number: String,
    pub foil: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct VisionAiResult {
    pub guess: VisionAiGuess,
    pub matched: Option<CardInfo>,
    pub provider: String,
}

fn describe_reqwest_err(provider: &str, err: &reqwest::Error, timeout_secs: u64) -> String {
    if err.is_timeout() {
        return format!("{provider} timed out after {timeout_secs}s (model may still be loading)");
    }
    if err.is_connect() {
        return format!("Cannot connect to {provider}: {err}");
    }
    format!("{provider} request failed: {err}")
}

/// Ask the Vision AI provider for one picture (the review screen's "Search with AI").
pub async fn identify_with_vision_ai(
    jpeg_bytes: &[u8],
    cfg: &VisionAiConfig,
    cards_db: &CardsDb,
) -> Result<VisionAiResult, String> {
    if !cfg.enabled || cfg.provider == "none" || cfg.provider.is_empty() {
        return Err("Vision AI is disabled".into());
    }
    let provider_low = cfg.provider.to_ascii_lowercase();
    // Local/LAN Ollama models often take 30-90s on cold VRAM load + vision tokens.
    let timeout_secs = if provider_low == "ollama" { 120 } else { 45 };
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg_bytes);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("http client error: {e}"))?;

    let raw_text = match provider_low.as_str() {
        "openai" => call_openai(&client, cfg, &b64, timeout_secs).await?,
        "gemini" => call_gemini(&client, cfg, &b64, timeout_secs).await?,
        "anthropic" => call_anthropic(&client, cfg, &b64, timeout_secs).await?,
        "ollama" => call_ollama(&client, cfg, &b64, timeout_secs).await?,
        other => return Err(format!("Unsupported Vision AI provider: {other}")),
    };

    let guess = parse_guess_json(&raw_text)?;
    let matched = resolve_guess(&guess, cards_db);
    Ok(VisionAiResult {
        guess,
        matched,
        provider: format!("vision:{}", cfg.provider),
    })
}

async fn call_openai(
    client: &reqwest::Client,
    cfg: &VisionAiConfig,
    b64: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let key = cfg.effective_api_key();
    if key.is_empty() {
        return Err("OpenAI API key is not configured".into());
    }
    let base = if cfg.base_url.trim().is_empty() {
        "https://api.openai.com/v1"
    } else {
        cfg.base_url.trim().trim_end_matches('/')
    };
    let model = cfg.effective_model();
    let prompt = cfg.effective_prompt();
    let body = json!({
        "model": model,
        "temperature": 0.0,
        "max_tokens": 180,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": prompt },
                { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{b64}") } }
            ]
        }]
    });
    let resp = client
        .post(format!("{base}/chat/completions"))
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .map_err(|e| describe_reqwest_err("OpenAI", &e, timeout_secs))?;
    let status = resp.status();
    let val: Value = resp.json().await.map_err(|e| format!("OpenAI decode: {e}"))?;
    if !status.is_success() {
        return Err(format!("OpenAI HTTP {status}: {val}"));
    }
    val["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "OpenAI returned empty content".into())
}

async fn call_gemini(
    client: &reqwest::Client,
    cfg: &VisionAiConfig,
    b64: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let key = cfg.effective_api_key();
    if key.is_empty() {
        return Err("Gemini API key is not configured".into());
    }
    let model = cfg.effective_model();
    let prompt = cfg.effective_prompt();
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={key}"
    );
    let body = json!({
        "contents": [{
            "parts": [
                { "text": prompt },
                { "inline_data": { "mime_type": "image/jpeg", "data": b64 } }
            ]
        }],
        "generationConfig": { "temperature": 0.0, "maxOutputTokens": 200 }
    });
    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| describe_reqwest_err("Gemini", &e, timeout_secs))?;
    let status = resp.status();
    let val: Value = resp.json().await.map_err(|e| format!("Gemini decode: {e}"))?;
    if !status.is_success() {
        return Err(format!("Gemini HTTP {status}: {val}"));
    }
    val["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Gemini returned empty text".into())
}

async fn call_anthropic(
    client: &reqwest::Client,
    cfg: &VisionAiConfig,
    b64: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let key = cfg.effective_api_key();
    if key.is_empty() {
        return Err("Anthropic API key is not configured".into());
    }
    let model = cfg.effective_model();
    let prompt = cfg.effective_prompt();
    let body = json!({
        "model": model,
        "max_tokens": 180,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": b64 } },
                { "type": "text", "text": prompt }
            ]
        }]
    });
    let resp = client
        .post("https://api.anthropic.com/v1/messages")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(|e| describe_reqwest_err("Anthropic", &e, timeout_secs))?;
    let status = resp.status();
    let val: Value = resp.json().await.map_err(|e| format!("Anthropic decode: {e}"))?;
    if !status.is_success() {
        return Err(format!("Anthropic HTTP {status}: {val}"));
    }
    val["content"][0]["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Anthropic returned empty content".into())
}

async fn call_ollama(
    client: &reqwest::Client,
    cfg: &VisionAiConfig,
    b64: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let base = if cfg.base_url.trim().is_empty() {
        "http://127.0.0.1:11434"
    } else {
        cfg.base_url.trim().trim_end_matches('/')
    };
    let model = cfg.effective_model();
    let prompt = cfg.effective_prompt();
    let url = format!("{base}/api/chat");

    // Disable thinking tokens by default so thinking+vision models (e.g. Qwen3.5, Gemma4)
    // respond in seconds instead of spending 30s+ on hidden reasoning tokens. If an older
    // non-thinking model rejects `think: false` with HTTP 400, retry once without it.
    let mut body = json!({
        "model": model,
        "stream": false,
        "think": false,
        "format": "json",
        "options": { "temperature": 0.0 },
        "messages": [{
            "role": "user",
            "content": prompt,
            "images": [b64]
        }]
    });
    let mut resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| describe_reqwest_err("Ollama", &e, timeout_secs))?;
    let mut status = resp.status();
    let mut val: Value = resp.json().await.map_err(|e| format!("Ollama decode: {e}"))?;
    if status == reqwest::StatusCode::BAD_REQUEST
        && val
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|e| e.to_ascii_lowercase().contains("think"))
    {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("think");
        }
        resp = client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| describe_reqwest_err("Ollama", &e, timeout_secs))?;
        status = resp.status();
        val = resp.json().await.map_err(|e| format!("Ollama decode: {e}"))?;
    }
    if !status.is_success() {
        return Err(format!("Ollama HTTP {status}: {val}"));
    }
    val["message"]["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Ollama returned empty message".into())
}

pub fn parse_guess_json(raw: &str) -> Result<VisionAiGuess, String> {
    let trimmed = raw.trim();
    let start = trimmed.find('{').ok_or("No JSON object in Vision AI reply")?;
    let end = trimmed.rfind('}').ok_or("Unclosed JSON object in Vision AI reply")?;
    let slice = &trimmed[start..=end];
    let val: Value = serde_json::from_str(slice).map_err(|e| format!("Invalid Vision AI JSON: {e}"))?;
    Ok(VisionAiGuess {
        name: val["name"].as_str().unwrap_or("").trim().to_string(),
        set_code: val["set_code"].as_str().unwrap_or("").trim().to_ascii_uppercase(),
        collector_number: val["collector_number"].as_str().unwrap_or("").trim().to_string(),
        foil: val["foil"].as_bool().unwrap_or(false),
    })
}

fn resolve_guess(guess: &VisionAiGuess, cards_db: &CardsDb) -> Option<CardInfo> {
    if !guess.set_code.is_empty() && !guess.collector_number.is_empty() {
        if let Some(c) = cards_db.get_by_set_number(&guess.set_code, &guess.collector_number) {
            return Some(c);
        }
    }
    if !guess.name.is_empty() {
        if !guess.set_code.is_empty() {
            if let Some(c) = cards_db.search(&guess.name, Some(&guess.set_code), 1).into_iter().next() {
                return Some(c);
            }
        }
        if let Some(c) = cards_db.search(&guess.name, None, 1).into_iter().next() {
            return Some(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_provider_keys_and_custom_prompt_roundtrip() {
        let mut cfg = VisionAiConfig::default();
        cfg.provider = "openai".into();
        cfg.set_provider_key("openai", "sk-openai-1");
        cfg.provider = "gemini".into();
        cfg.set_provider_key("gemini", "AIza-gem-2");
        assert_eq!(cfg.effective_api_key(), "AIza-gem-2");

        // Switching back to openai restores its saved key
        cfg.provider = "openai".into();
        cfg.api_key = cfg.api_keys.get("openai").cloned().unwrap_or_default();
        assert_eq!(cfg.effective_api_key(), "sk-openai-1");

        // Custom prompt & reset
        assert_eq!(cfg.effective_prompt(), DEFAULT_MTG_PROMPT);
        assert!(!cfg.to_public().prompt_is_custom);
        cfg.prompt = "Return JSON with name only".into();
        assert!(cfg.to_public().prompt_is_custom);
        assert_eq!(cfg.effective_prompt(), "Return JSON with name only");
        cfg.prompt.clear();
        assert!(!cfg.to_public().prompt_is_custom);

        // Clearing one provider leaves the other intact
        cfg.clear_provider_key("openai");
        assert!(cfg.effective_api_key().is_empty());
        assert_eq!(cfg.api_keys.get("gemini").map(String::as_str), Some("AIza-gem-2"));
    }
}
