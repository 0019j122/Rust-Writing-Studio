//! 外部 OpenAI 相容 Chat Completions API：設定驗證、金鑰遮罩、請求與回應解析。
//! API Key 只留在本機 `settings.json`，所有錯誤訊息與回傳都會先遮罩金鑰。

use super::{Settings, truncate_chars};
use serde_json::{Value, json};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

const CHAT_TIMEOUT: Duration = Duration::from_secs(300);
const TEST_TIMEOUT: Duration = Duration::from_secs(45);
const MODELS_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_KEY_CHARS: usize = 512;
const MAX_MODEL_CHARS: usize = 200;
const MAX_MODELS: usize = 200;
const CHAT_MAX_RETRIES: u32 = 2;

pub(crate) struct ChatOutcome {
    pub(crate) text: String,
    pub(crate) prompt_tokens: u32,
    pub(crate) completion_tokens: u32,
    pub(crate) response_model: String,
}

pub(crate) fn is_enabled(settings: &Settings) -> bool {
    settings.api_enabled.unwrap_or(false)
}

pub(crate) fn clean_api_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer "))
    {
        trimmed[7..].trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn mask_api_key(key: &str) -> String {
    let key = key.trim();
    let count = key.chars().count();
    if count == 0 {
        return String::new();
    }
    if count <= 8 {
        return "••••••••".to_owned();
    }
    let prefix: String = key.chars().take(3).collect();
    let suffix: String = key.chars().skip(count - 4).collect();
    format!("{prefix}…{suffix}")
}

pub(crate) fn validate_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("請輸入 API Base URL（例如 https://api.openai.com/v1）。".to_owned());
    }
    if trimmed.chars().count() > 500 {
        return Err("API Base URL 過長（上限 500 字）。".to_owned());
    }
    if trimmed.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return Err("API Base URL 不可包含空白或控制字元。".to_owned());
    }
    let url = reqwest::Url::parse(trimmed)
        .map_err(|_| "API Base URL 格式不正確，需以 http:// 或 https:// 開頭。".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("API Base URL 只接受 http:// 或 https://。".to_owned());
    }
    if url.host_str().is_none() {
        return Err("API Base URL 缺少主機名稱。".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("請不要把帳號或密碼寫在 API Base URL，改用 API Key 欄位。".to_owned());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("API Base URL 不可包含 ? 查詢字串或 # 片段。".to_owned());
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

pub(crate) fn validate_model_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("請輸入外部 API 的模型名稱（例如 gpt-4o-mini、deepseek-chat）。".to_owned());
    }
    if trimmed.chars().count() > MAX_MODEL_CHARS {
        return Err(format!("模型名稱過長（上限 {MAX_MODEL_CHARS} 字）。"));
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err("模型名稱不可包含控制字元。".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_api_key(raw: &str) -> Result<String, String> {
    let key = clean_api_key(raw);
    if key.chars().count() > MAX_KEY_CHARS {
        return Err(format!("API Key 過長（上限 {MAX_KEY_CHARS} 字）。"));
    }
    if key.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("API Key 不可包含空白或換行；請確認只貼上金鑰本身。".to_owned());
    }
    Ok(key)
}

pub(crate) fn chat_endpoint(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.to_ascii_lowercase().ends_with("/chat/completions") {
        base.to_owned()
    } else {
        format!("{base}/chat/completions")
    }
}

pub(crate) fn models_endpoint(base_url: &str) -> String {
    let mut base = base_url.trim().trim_end_matches('/').to_owned();
    if base.to_ascii_lowercase().ends_with("/chat/completions") {
        let keep = base.len() - "/chat/completions".len();
        base.truncate(keep);
        base = base.trim_end_matches('/').to_owned();
    }
    format!("{base}/models")
}

pub(crate) fn host_label(base_url: &str) -> String {
    reqwest::Url::parse(base_url.trim())
        .ok()
        .and_then(|url| {
            let host = url.host_str()?.to_owned();
            match url.port() {
                Some(port) => Some(format!("{host}:{port}")),
                None => Some(host),
            }
        })
        .unwrap_or_default()
}

/// 同一 scheme＋主機＋port 視為同一端點；變更主機時不得沿用舊金鑰。
pub(crate) fn same_origin(a: &str, b: &str) -> bool {
    let Ok(a) = reqwest::Url::parse(a.trim()) else {
        return false;
    };
    let Ok(b) = reqwest::Url::parse(b.trim()) else {
        return false;
    };
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default()
}

/// 本機或區網端點（Ollama、LM Studio、自架服務）允許不填 API Key。
pub(crate) fn requires_api_key(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url.trim()) else {
        return true;
    };
    let Some(host) = url.host_str() else {
        return true;
    };
    let host = host
        .trim_matches(|ch| ch == '[' || ch == ']')
        .to_ascii_lowercase();
    if host == "localhost" || host == "0.0.0.0" || host == "::1" || host.ends_with(".localhost") {
        return false;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => !(v4.is_loopback() || v4.is_private() || v4.is_link_local()),
            IpAddr::V6(v6) => !(v6.is_loopback() || v6.is_unique_local()),
        };
    }
    if host.ends_with(".local") {
        return false;
    }
    true
}

pub(crate) fn readiness(settings: &Settings) -> Result<(), String> {
    if !is_enabled(settings) {
        return Ok(());
    }
    let base = validate_base_url(settings.api_base_url.as_deref().unwrap_or(""))?;
    validate_model_name(settings.api_model.as_deref().unwrap_or(""))?;
    if requires_api_key(&base) {
        let has_key = settings
            .api_key
            .as_deref()
            .map(clean_api_key)
            .is_some_and(|key| !key.is_empty());
        if !has_key {
            return Err(
                "外部 API 位於非本機端點，請先設定 API Key（localhost／區網自架服務可免）。"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

fn token_count(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32
}

fn message_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| part.as_str())
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

pub(crate) fn parse_chat_response(value: &Value) -> Result<ChatOutcome, String> {
    let choice = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .ok_or_else(|| "外部 API 回傳格式缺少 choices，無法讀取模型輸出。".to_owned())?;
    let message = choice.get("message");
    let content = message
        .and_then(|message| message.get("content"))
        .or_else(|| choice.get("text"));
    let text = message_text(content);
    if text.trim().is_empty() {
        let has_reasoning = message
            .and_then(|message| message.get("reasoning_content"))
            .and_then(Value::as_str)
            .is_some_and(|reasoning| !reasoning.trim().is_empty());
        if has_reasoning {
            return Err(
                "外部模型只回傳推理內容（reasoning_content），沒有正文。請改用非推理模型、提高目標字數，或關閉推理模式。"
                    .to_owned(),
            );
        }
        let finish_reason = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .unwrap_or("");
        if finish_reason == "length" {
            return Err(
                "外部模型回傳空白內容，且已達 token 上限（finish_reason=length）。請提高目標字數或改用其他模型。"
                    .to_owned(),
            );
        }
        return Err("外部 API 回傳了空白內容；請檢查模型名稱、配額與內容審查設定。".to_owned());
    }
    let usage = value.get("usage");
    Ok(ChatOutcome {
        text,
        prompt_tokens: token_count(usage.and_then(|u| u.get("prompt_tokens"))),
        completion_tokens: token_count(usage.and_then(|u| u.get("completion_tokens"))),
        response_model: value
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    })
}

fn provider_error_message(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        for pointer in ["/error/message", "/message", "/error"] {
            if let Some(message) = value.pointer(pointer).and_then(Value::as_str) {
                let message = message.trim();
                if !message.is_empty() {
                    return message.to_owned();
                }
            }
        }
    }
    body.trim().to_owned()
}

fn redact_secret(message: &str, secret: &str) -> String {
    let secret = secret.trim();
    if secret.chars().count() < 4 {
        return message.to_owned();
    }
    message.replace(secret, "***")
}

fn status_hint(status: u16) -> &'static str {
    match status {
        400 => "請求遭拒（模型名稱、參數或內容格式可能不支援）",
        401 => "API Key 無效、過期或未授權",
        403 => "API Key 權限不足或帳號未開通此模型",
        404 => "找不到 API 端點或模型",
        408 => "外部 API 等待逾時",
        413 => "提示詞超過外部模型上下文上限",
        429 => "觸發速率限制或額度不足，請稍後再試",
        500..=599 => "外部 API 伺服器暫時異常，請稍後再試",
        _ => "外部 API 回傳錯誤",
    }
}

fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504)
}

fn retry_delay(response: &reqwest::Response, attempt: u32) -> Duration {
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(|seconds| Duration::from_secs(seconds.min(5)));
    let backoff = Duration::from_millis(700 * (1u64 << attempt.min(3)));
    retry_after
        .unwrap_or(backoff)
        .max(Duration::from_millis(200))
        .min(Duration::from_secs(5))
}

fn network_error(error: &reqwest::Error, base_url: &str, timeout: Duration) -> String {
    let host = host_label(base_url);
    let target = if host.is_empty() {
        base_url.trim().to_owned()
    } else {
        host
    };
    if error.is_timeout() {
        format!(
            "連線外部 API 逾時（{} 秒）：{target}。請檢查網路、端點或模型回應速度。",
            timeout.as_secs()
        )
    } else if error.is_connect() {
        format!("無法連線到外部 API：{target}。請檢查 Base URL、網路或防火牆設定。")
    } else {
        format!("外部 API 連線失敗：{error}")
    }
}

async fn send_chat(
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    max_tokens: i32,
    temperature: f64,
    top_p: f64,
    timeout: Duration,
    max_retries: u32,
) -> Result<ChatOutcome, String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(15))
        .user_agent("Rust-Writing-Studio/0.1")
        .build()
        .map_err(|error| format!("無法初始化外部 API 連線：{error}"))?;
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "temperature": temperature,
        "top_p": top_p,
        "max_tokens": max_tokens,
        "stream": false
    });
    let url = chat_endpoint(base_url);
    let mut retries_left = max_retries;
    let mut attempt = 0u32;
    loop {
        let mut request = client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&body);
        if !api_key.is_empty() {
            request = request.bearer_auth(api_key);
        }
        let response = request
            .send()
            .await
            .map_err(|error| network_error(&error, base_url, timeout))?;
        let status = response.status();
        if !status.is_success()
            && retries_left > 0
            && is_retryable_status(status.as_u16())
        {
            let delay = retry_delay(&response, attempt);
            drop(response);
            tokio::time::sleep(delay).await;
            retries_left -= 1;
            attempt += 1;
            continue;
        }
        let raw_body = response
            .text()
            .await
            .map_err(|error| network_error(&error, base_url, timeout))?;
        if !status.is_success() {
            let detail = redact_secret(&provider_error_message(&raw_body), api_key);
            let detail = truncate_chars(detail.trim(), 300);
            let hint = status_hint(status.as_u16());
            return Err(if detail.is_empty() {
                format!("外部 API 錯誤（HTTP {}）：{hint}。", status.as_u16())
            } else {
                format!(
                    "外部 API 錯誤（HTTP {}）：{hint}。回應：{detail}",
                    status.as_u16()
                )
            });
        }
        let value: Value = serde_json::from_str(&raw_body).map_err(|_| {
            format!(
                "外部 API 回傳不是有效 JSON（HTTP {}）：{}",
                status.as_u16(),
                truncate_chars(raw_body.trim(), 160)
            )
        })?;
        let parsed = parse_chat_response(&value)?;
        return Ok(ChatOutcome {
            text: parsed.text,
            prompt_tokens: parsed.prompt_tokens,
            completion_tokens: parsed.completion_tokens,
            response_model: if parsed.response_model.is_empty() {
                model.to_owned()
            } else {
                parsed.response_model
            },
        });
    }
}

pub(crate) async fn chat_completion(
    settings: &Settings,
    prompt: &str,
    n_predict: i32,
    temperature: f64,
) -> Result<ChatOutcome, String> {
    readiness(settings)?;
    let base_url = settings.api_base_url.as_deref().unwrap_or("").trim();
    let api_key = clean_api_key(settings.api_key.as_deref().unwrap_or(""));
    let model = settings.api_model.as_deref().unwrap_or("").trim();
    let top_p = settings.top_p.unwrap_or(0.92).clamp(0.1, 1.0);
    send_chat(
        base_url,
        &api_key,
        model,
        prompt,
        n_predict.clamp(64, 4096),
        temperature.clamp(0.05, 1.5),
        top_p,
        CHAT_TIMEOUT,
        CHAT_MAX_RETRIES,
    )
    .await
}

pub(crate) async fn test_connection(
    base_url: &str,
    api_key: &str,
    model: &str,
) -> Result<(ChatOutcome, u64), String> {
    let started = Instant::now();
    let outcome = send_chat(
        base_url,
        api_key,
        model,
        "請只回覆「OK」兩個英文字母，不要加任何其他文字、標點或解釋。",
        24,
        0.2,
        1.0,
        TEST_TIMEOUT,
        0,
    )
    .await?;
    Ok((outcome, started.elapsed().as_millis() as u64))
}

pub(crate) fn parse_models_response(value: &Value) -> Vec<String> {
    let entries = if let Some(list) = value.as_array() {
        list
    } else if let Some(list) = value.get("data").and_then(Value::as_array) {
        list
    } else if let Some(list) = value.get("models").and_then(Value::as_array) {
        list
    } else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    for entry in entries {
        let raw = match entry {
            Value::String(text) => text.trim(),
            Value::Object(_) => ["id", "name", "model"]
                .iter()
                .find_map(|key| entry.get(*key).and_then(Value::as_str))
                .map(str::trim)
                .unwrap_or(""),
            _ => "",
        };
        let raw = raw.strip_prefix("models/").unwrap_or(raw);
        if raw.is_empty() || raw.chars().count() > MAX_MODEL_CHARS {
            continue;
        }
        if seen.insert(raw.to_owned()) {
            models.push(raw.to_owned());
        }
    }
    models.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    models.truncate(MAX_MODELS);
    models
}

pub(crate) async fn list_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let client = reqwest::Client::builder()
        .timeout(MODELS_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .user_agent("Rust-Writing-Studio/0.1")
        .build()
        .map_err(|error| format!("無法初始化外部 API 連線：{error}"))?;
    let mut request = client.get(models_endpoint(base_url));
    if !api_key.is_empty() {
        request = request.bearer_auth(api_key);
    }
    let response = request
        .send()
        .await
        .map_err(|error| network_error(&error, base_url, MODELS_TIMEOUT))?;
    let status = response.status();
    let raw_body = response
        .text()
        .await
        .map_err(|error| network_error(&error, base_url, MODELS_TIMEOUT))?;
    if !status.is_success() {
        let detail = redact_secret(&provider_error_message(&raw_body), api_key);
        let detail = truncate_chars(detail.trim(), 300);
        let hint = status_hint(status.as_u16());
        return Err(if detail.is_empty() {
            format!("查詢模型失敗（HTTP {}）：{hint}。", status.as_u16())
        } else {
            format!(
                "查詢模型失敗（HTTP {}）：{hint}。回應：{detail}",
                status.as_u16()
            )
        });
    }
    let value: Value = serde_json::from_str(&raw_body).map_err(|_| {
        format!(
            "外部 API 模型清單回傳不是有效 JSON（HTTP {}）：{}",
            status.as_u16(),
            truncate_chars(raw_body.trim(), 160)
        )
    })?;
    let models = parse_models_response(&value);
    if models.is_empty() {
        return Err(
            "外部 API 沒有回傳可用模型；請確認端點支援 /models，或直接手動輸入模型名稱。"
                .to_owned(),
        );
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_validates_base_urls() {
        assert_eq!(
            validate_base_url(" https://api.openai.com/v1/ ").unwrap(),
            "https://api.openai.com/v1"
        );
        assert!(validate_base_url("ftp://example.com/v1").is_err());
        assert!(validate_base_url("https://user:pass@example.com/v1").is_err());
        assert!(validate_base_url("https://example.com/v1?x=1").is_err());
        assert!(validate_base_url("").is_err());
    }

    #[test]
    fn builds_chat_endpoint_without_double_suffix() {
        assert_eq!(
            chat_endpoint("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            chat_endpoint("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            models_endpoint("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_endpoint("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com/v1/models"
        );
    }

    #[test]
    fn parses_model_lists_from_common_provider_shapes() {
        let data = json!({
            "data": [
                {"id": "gpt-4o-mini"},
                {"id": "models/gemini-2.5-flash"},
                {"id": "gpt-4o-mini"},
                {"name": "deepseek-chat"},
                "claude-like-string"
            ]
        });
        assert_eq!(
            parse_models_response(&data),
            vec![
                "claude-like-string",
                "deepseek-chat",
                "gemini-2.5-flash",
                "gpt-4o-mini"
            ]
        );
        let list = json!(["b-model", "a-model"]);
        assert_eq!(parse_models_response(&list), vec!["a-model", "b-model"]);
        assert!(parse_models_response(&json!({"data": []})).is_empty());
    }

    #[test]
    fn masks_keys_without_revealing_middle() {
        assert_eq!(mask_api_key("sk-1234567890abcdef"), "sk-…cdef");
        assert_eq!(mask_api_key("short"), "••••••••");
        assert_eq!(mask_api_key(""), "");
        assert_eq!(clean_api_key("Bearer abc123"), "abc123");
    }

    #[test]
    fn detects_same_api_origin_across_paths_only() {
        assert!(same_origin(
            "https://api.openai.com/v1",
            "https://api.openai.com/v2/models"
        ));
        assert!(same_origin(
            "http://localhost:11434/v1",
            "http://localhost:11434/chat/completions"
        ));
        assert!(!same_origin(
            "https://api.openai.com/v1",
            "https://api.deepseek.com/v1"
        ));
        assert!(!same_origin(
            "http://127.0.0.1:11434/v1",
            "http://127.0.0.1:1234/v1"
        ));
        assert!(!same_origin(
            "https://api.example.com/v1",
            "http://api.example.com/v1"
        ));
    }

    #[test]
    fn local_endpoints_do_not_require_key_but_cloud_does() {
        assert!(!requires_api_key("http://localhost:11434/v1"));
        assert!(!requires_api_key("http://127.0.0.1:1234/v1"));
        assert!(!requires_api_key("http://192.168.1.20:8000/v1"));
        assert!(requires_api_key("https://api.openai.com/v1"));
        let mut settings = Settings::default();
        settings.api_enabled = Some(true);
        settings.api_base_url = Some("http://localhost:11434/v1".to_owned());
        settings.api_model = Some("llama3.1:8b".to_owned());
        assert!(readiness(&settings).is_ok());
        settings.api_base_url = Some("https://api.openai.com/v1".to_owned());
        assert!(readiness(&settings).is_err());
        settings.api_key = Some("sk-test-key-123456".to_owned());
        assert!(readiness(&settings).is_ok());
    }

    #[test]
    fn parses_string_and_array_content_with_usage() {
        let value = json!({
            "model": "gpt-4o-mini",
            "choices": [{"message": {"role": "assistant", "content": "雪落了下來。"}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 120, "completion_tokens": 30}
        });
        let parsed = parse_chat_response(&value).unwrap();
        assert_eq!(parsed.text, "雪落了下來。");
        assert_eq!(parsed.prompt_tokens, 120);
        assert_eq!(parsed.completion_tokens, 30);
        assert_eq!(parsed.response_model, "gpt-4o-mini");

        let parts = json!({
            "choices": [{"message": {"content": [{"type": "text", "text": "第一段"}, {"type": "text", "text": "第二段"}]}}]
        });
        assert_eq!(parse_chat_response(&parts).unwrap().text, "第一段第二段");
    }

    #[test]
    fn reports_reasoning_only_and_empty_responses() {
        let value = json!({
            "choices": [{"message": {"content": "", "reasoning_content": "thinking"}, "finish_reason": "stop"}]
        });
        let error = parse_chat_response(&value).err().unwrap();
        assert!(error.contains("reasoning_content"));
        let length = json!({
            "choices": [{"message": {"content": null}, "finish_reason": "length"}]
        });
        assert!(parse_chat_response(&length).err().unwrap().contains("length"));
    }

    #[test]
    fn extracts_provider_error_and_redacts_key() {
        let body = r#"{"error":{"message":"Incorrect API key provided: sk-secret-123456"}}"#;
        let detail = redact_secret(&provider_error_message(body), "sk-secret-123456");
        assert_eq!(detail, "Incorrect API key provided: ***");
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;

        let mut buf = Vec::new();
        let mut temp = [0u8; 4096];
        loop {
            let n = socket.read(&mut temp).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&temp[..n]);
            let text = String::from_utf8_lossy(&buf);
            if let Some(pos) = text.find("\r\n\r\n") {
                let content_length = text[..pos]
                    .lines()
                    .find_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .map(|value| value.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if buf.len() >= pos + 4 + content_length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    #[tokio::test]
    async fn sends_chat_completion_request_and_reads_reply() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut temp = [0u8; 4096];
            let request = loop {
                let n = socket.read(&mut temp).await.unwrap();
                if n == 0 {
                    break String::from_utf8_lossy(&buf).into_owned();
                }
                buf.extend_from_slice(&temp[..n]);
                let text = String::from_utf8_lossy(&buf);
                if let Some(pos) = text.find("\r\n\r\n") {
                    let content_length = text[..pos]
                        .lines()
                        .find_map(|line| {
                            let lower = line.to_ascii_lowercase();
                            lower
                                .strip_prefix("content-length:")
                                .map(|value| value.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + content_length {
                        break text.into_owned();
                    }
                }
            };
            let body = r#"{"model":"mock-model","choices":[{"message":{"role":"assistant","content":"OK"}}],"usage":{"prompt_tokens":9,"completion_tokens":2}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            request
        });

        let mut settings = Settings::default();
        settings.api_enabled = Some(true);
        settings.api_base_url = Some(format!("http://{addr}/v1"));
        settings.api_model = Some("mock-model".to_owned());
        settings.api_key = Some("sk-mock-key-123456".to_owned());

        let outcome = chat_completion(&settings, "hello", 64, 0.2)
            .await
            .unwrap();
        assert_eq!(outcome.text, "OK");
        assert_eq!(outcome.completion_tokens, 2);
        assert_eq!(outcome.response_model, "mock-model");

        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(request.starts_with("POST /v1/chat/completions "));
        assert!(lower.contains("authorization: bearer sk-mock-key-123456"));
        assert!(request.contains("\"model\":\"mock-model\""));
        assert!(request.contains("\"max_tokens\":64"));
    }

    #[tokio::test]
    async fn retries_transient_provider_errors_once() {
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = read_http_request(&mut socket).await;
                let (status, extra, body) = if attempt == 0 {
                    (
                        "HTTP/1.1 503 Service Unavailable",
                        "Retry-After: 0\r\n",
                        r#"{"error":{"message":"busy"}}"#,
                    )
                } else {
                    (
                        "HTTP/1.1 200 OK",
                        "",
                        r#"{"model":"mock-model","choices":[{"message":{"content":"OK"}}]}"#,
                    )
                };
                let response = format!(
                    "{status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });

        let mut settings = Settings::default();
        settings.api_enabled = Some(true);
        settings.api_base_url = Some(format!("http://{addr}/v1"));
        settings.api_model = Some("mock-model".to_owned());

        let outcome = chat_completion(&settings, "hello", 64, 0.2).await.unwrap();
        assert_eq!(outcome.text, "OK");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn lists_models_over_get_with_bearer_auth() {
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = read_http_request(&mut socket).await;
            let body = r#"{"data":[{"id":"model-b"},{"id":"models/model-a"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            request
        });

        let models = list_models(&format!("http://{addr}/v1"), "sk-mock-key-123456")
            .await
            .unwrap();
        assert_eq!(models, vec!["model-a", "model-b"]);

        let request = server.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(request.starts_with("GET /v1/models "));
        assert!(lower.contains("authorization: bearer sk-mock-key-123456"));
    }
}
