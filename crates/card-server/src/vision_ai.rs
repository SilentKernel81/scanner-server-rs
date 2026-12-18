use crate::cards_db::{CardInfo, CardsDb};
use crate::db::ServerDb;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const SETTING_KEY: &str = "vision_ai";

const MTG_PROMPT: &str = r#"Identify this Magic: The Gathering card from the image.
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
}

impl VisionAiConfig {
    /// Turned on, with a provider: the review screen's "Search with AI" is offered.
    pub fn is_usable(&self) -> bool {
        self.enabled && !self.provider.is_empty() && self.provider != "none"
    }

    pub fn to_public(&self) -> VisionAiPublicConfig {
        VisionAiPublicConfig {
            enabled: self.enabled,
            provider: self.provider.clone(),
            model: self.model.clone(),
            base_url: self.base_url.clone(),
            has_api_key: !self.api_key.trim().is_empty(),
        }
    }

    pub fn load(db: &ServerDb) -> Self {
        db.get_server_setting(SETTING_KEY)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, db: &ServerDb) -> Result<(), crate::db::DbError> {
        let v = serde_json::to_value(self).unwrap_or(Value::Null);
        db.set_server_setting(SETTING_KEY, &v)
    }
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

/// Ask the Vision AI provider for one picture (the review screen's "Search with AI").
pub async fn identify_with_vision_ai(
    jpeg_bytes: &[u8],
    cfg: &VisionAiConfig,
    cards_db: &CardsDb,
) -> Result<VisionAiResult, String> {
    if !cfg.enabled || cfg.provider == "none" || cfg.provider.is_empty() {
        return Err("Vision AI is disabled".into());
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg_bytes);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("http client error: {e}"))?;

    let raw_text = match cfg.provider.to_ascii_lowercase().as_str() {
        "openai" => call_openai(&client, cfg, &b64).await?,
        "gemini" => call_gemini(&client, cfg, &b64).await?,
        "anthropic" => call_anthropic(&client, cfg, &b64).await?,
        "ollama" => call_ollama(&client, cfg, &b64).await?,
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
) -> Result<String, String> {
    if cfg.api_key.trim().is_empty() {
        return Err("OpenAI API key is not configured".into());
    }
    let base = if cfg.base_url.trim().is_empty() {
        "https://api.openai.com/v1"
    } else {
        cfg.base_url.trim().trim_end_matches('/')
    };
    let model = if cfg.model.trim().is_empty() {
        "gpt-4o-mini"
    } else {
        cfg.model.trim()
    };
    let body = json!({
        "model": model,
        "temperature": 0.0,
        "max_tokens": 180,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": MTG_PROMPT },
                { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{b64}") } }
            ]
        }]
    });
    let resp = client
        .post(format!("{base}/chat/completions"))
        .bearer_auth(cfg.api_key.trim())
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("OpenAI request failed: {e}"))?;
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
) -> Result<String, String> {
    if cfg.api_key.trim().is_empty() {
        return Err("Gemini API key is not configured".into());
    }
    let model = if cfg.model.trim().is_empty() {
        "gemini-2.5-flash"
    } else {
        cfg.model.trim()
    };
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={}",
        cfg.api_key.trim()
    );
    let body = json!({
        "contents": [{
            "parts": [
                { "text": MTG_PROMPT },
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
        .map_err(|e| format!("Gemini request failed: {e}"))?;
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
) -> Result<String, String> {
    if cfg.api_key.trim().is_empty() {
        return Err("Anthropic API key is not configured".into());
    }
    let model = if cfg.model.trim().is_empty() {
        "claude-3-5-haiku-latest"
    } else {
        cfg.model.trim()
    };
    let body = json!({
        "model": model,
        "max_tokens": 180,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": b64 } },
                { "type": "text", "text": MTG_PROMPT }
            ]
        }]
    });
    let resp = client
        .post("https://api.anthropic.com/v1/messages")
        .header("x-api-key", cfg.api_key.trim())
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Anthropic request failed: {e}"))?;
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
) -> Result<String, String> {
    let base = if cfg.base_url.trim().is_empty() {
        "http://127.0.0.1:11434"
    } else {
        cfg.base_url.trim().trim_end_matches('/')
    };
    let model = if cfg.model.trim().is_empty() {
        "llava"
    } else {
        cfg.model.trim()
    };
    let body = json!({
        "model": model,
        "stream": false,
        "messages": [{
            "role": "user",
            "content": MTG_PROMPT,
            "images": [b64]
        }]
    });
    let resp = client
        .post(format!("{base}/api/chat"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Ollama request failed: {e}"))?;
    let status = resp.status();
    let val: Value = resp.json().await.map_err(|e| format!("Ollama decode: {e}"))?;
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
