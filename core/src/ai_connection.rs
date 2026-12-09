//! AI connection drafts and an isolated Anthropic Messages connectivity check.
//! Drafts preserve existing credentials unless replacement or removal is explicit.
//! Settings IPC resolves drafts through AiConfig, then checks without persisting or sending conversation history.

use crate::ai_config::{
    AiConfig, DEFAULT_MODEL, gateway_owns_key, is_local_magpie_base, is_official_endpoint,
};
use crate::app_settings::{AiKeySource, AiOverride, AppSettings};
use crate::token_tracker::TokenUsage;
use rig::http_client::ReqwestClient;
use rig::providers::anthropic::{AnthropicConfig, Messages};
use rig::rig_reqwest::reqwest;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// Settings-only edit payload; an absent key leaves the saved key bound to its service.
#[derive(Clone, Default, Deserialize)]
pub struct ConnectionDraft {
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_saved_key: bool,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub max_tokens: Option<u64>,
    pub key_source: Option<AiKeySource>,
    #[serde(default)]
    pub follow_claude: bool,
}

fn matches_profile(profile: &AiOverride, source: Option<AiKeySource>, base: &str) -> bool {
    if gateway_owns_key(source) || gateway_owns_key(profile.key_source) {
        return source == profile.key_source;
    }
    profile
        .base_url
        .as_deref()
        .is_some_and(|url| same_service(url, base))
}

impl ConnectionDraft {
    /// Use the selected service's saved key for catalog, checks and persistence alike.
    pub fn resolve(&self, settings: &AppSettings) -> Result<AiOverride, String> {
        let base = self.base_url.as_deref().unwrap_or_default();
        let prior = settings
            .ai_profiles
            .iter()
            .find(|p| matches_profile(p, self.key_source, base))
            .unwrap_or(&settings.ai);
        let mut draft = self.apply_to(prior)?;
        if gateway_owns_key(draft.key_source)
            || draft
                .api_key_base_url
                .as_deref()
                .is_some_and(|url| !same_service(url, base))
        {
            draft.api_key = None;
            draft.api_key_base_url = None;
        }
        Ok(draft)
    }

    /// Swap the active profile and keep one entry per manual endpoint or managed source.
    pub fn activate(&self, settings: &mut AppSettings) -> Result<(), String> {
        let next = self.resolve(settings)?;
        let base = next.base_url.as_deref().unwrap_or_default();
        let mut old = settings.ai.clone();
        if old.base_url.is_none() && old.api_key.is_some() {
            old.base_url = Some(AiConfig::effective_base_url(&old));
        }
        if let Some(binding) = old.api_key_base_url.as_deref()
            && old.api_key.is_some()
            && (gateway_owns_key(old.key_source)
                || !same_service(binding, old.base_url.as_deref().unwrap_or_default()))
        {
            old = AiOverride {
                base_url: Some(binding.to_owned()),
                api_key: old.api_key.take(),
                api_key_base_url: Some(binding.to_owned()),
                ..Default::default()
            };
        }
        settings
            .ai_profiles
            .retain(|p| !matches_profile(p, next.key_source, base));
        if let Some(url) = old.base_url.as_deref()
            && messages_url(url).is_ok()
            && !matches_profile(&old, next.key_source, base)
        {
            settings
                .ai_profiles
                .retain(|p| !matches_profile(p, old.key_source, url));
            if old.api_key.is_some() && old.api_key_base_url.is_none() {
                old.api_key_base_url = Some(url.to_string());
            }
            settings.ai_profiles.push(old);
        }
        settings.ai = next;
        Ok(())
    }

    /// Validate and merge a draft without modifying storage or exposing a saved key.
    pub fn apply_to(&self, current: &AiOverride) -> Result<AiOverride, String> {
        if self.clear_saved_key && self.api_key.is_some() {
            return Err("不能同时替换和清除密钥，请选择一种操作。".into());
        }
        if self
            .api_key
            .as_ref()
            .is_some_and(|key| key.trim().is_empty())
        {
            return Err("密钥不能只含空格，请重新粘贴或留空以保留现有密钥。".into());
        }
        let base_url = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(url) = base_url {
            messages_url(url).map_err(|_| {
                "服务地址无效，请填写完整的 http 或 https 地址，不要附带密钥或查询参数。"
                    .to_string()
            })?;
        }
        if self.max_tokens == Some(0) {
            return Err("回复长度上限必须大于零，或留空使用默认值。".into());
        }
        if self.key_source == Some(AiKeySource::Magpie)
            && !base_url.is_some_and(is_local_magpie_base)
        {
            return Err("本机 Magpie 地址无效，请重新选择服务。".into());
        }
        if gateway_owns_key(self.key_source) && (self.api_key.is_some() || self.clear_saved_key) {
            return Err("该连接使用服务自己的密钥。要手动填写密钥，请选择自定义兼容服务。".into());
        }
        let current_base = AiConfig::effective_base_url(current);
        let same_endpoint = base_url.is_none_or(|base| same_service(base, &current_base));
        let source_changed = match (self.key_source, current.key_source) {
            (None, None | Some(AiKeySource::MatchingService)) => false,
            (draft, saved) => draft != saved,
        };
        let key_source = self.key_source.or(if same_endpoint && !source_changed {
            current.key_source
        } else {
            Some(AiKeySource::MatchingService)
        });
        let target = base_url.unwrap_or(&current_base);
        let prior_binding = current.api_key_base_url.as_deref().unwrap_or(&current_base);
        let (api_key, api_key_base_url) = if let Some(key) = &self.api_key {
            (
                Some(key.trim().to_string()),
                Some(messages_url(target).unwrap_or_default()),
            )
        } else if self.clear_saved_key && same_service(target, prior_binding) {
            (None, None)
        } else if current.api_key.is_some() {
            // Keep a manual key when changing connections, but pin it to the service it came from.
            let binding = if same_endpoint && !source_changed {
                current.api_key_base_url.clone()
            } else {
                Some(messages_url(prior_binding).unwrap_or_default())
            };
            (current.api_key.clone(), binding)
        } else {
            (None, None)
        };
        Ok(AiOverride {
            api_key,
            api_key_base_url,
            base_url: base_url.map(str::to_string),
            model: self
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            max_tokens: self.max_tokens,
            key_source,
            follow_claude: self.follow_claude && key_source == Some(AiKeySource::ClaudeCode),
        })
    }
}

/// Only classified outcomes leave the check; raw provider errors may contain credentials.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Verified,
    MissingKey,
    InvalidConfig,
    Unauthorized,
    Forbidden,
    ModelUnavailable,
    RateLimited,
    NetworkError,
    TimedOut,
    InvalidResponse,
    ServiceError,
}

/// A check validates one minimal text response, not every tool or vision capability.
#[derive(Debug, Serialize)]
pub struct ConnectionCheck {
    pub status: ConnectionStatus,
    pub elapsed_ms: u64,
    #[serde(skip)]
    pub usage: Option<TokenUsage>,
}

impl ConnectionCheck {
    /// Construct a local failure before a request has been sent.
    pub fn local(status: ConnectionStatus) -> Self {
        Self {
            status,
            elapsed_ms: 0,
            usage: None,
        }
    }
}

pub(crate) fn messages_url(base: &str) -> Result<String, ()> {
    api_endpoint(base, "messages")
}

/// Compare the complete normalized API endpoint before reusing a credential.
pub(crate) fn same_service(first: &str, second: &str) -> bool {
    messages_url(first.trim())
        .ok()
        .zip(messages_url(second.trim()).ok())
        .is_some_and(|(a, b)| reqwest::Url::parse(&a).ok() == reqwest::Url::parse(&b).ok())
}

pub(crate) fn api_endpoint(base: &str, resource: &str) -> Result<String, ()> {
    let url = reqwest::Url::parse(base).map_err(|_| ())?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(());
    }
    // Match rig's Anthropic URL normalization, including gateway path prefixes.
    let trimmed = base.trim_end_matches('/');
    let root = ["/v1/messages", "/messages", "/v1"]
        .into_iter()
        .find_map(|suffix| trimmed.strip_suffix(suffix))
        .unwrap_or(trimmed);
    Ok(format!("{root}/v1/{resource}"))
}

fn request_body(model: &str, official: bool) -> serde_json::Value {
    let mut body = serde_json::json!({"model": model, "max_tokens": 8, "stream": false,
        "messages": [{"role": "user", "content": "Reply OK."}]});
    // On the official Sonnet 5.5 route, a text-only probe needs its tiny
    // budget for the reply rather than up-front adaptive thinking.
    if official && model == DEFAULT_MODEL {
        body["thinking"] = serde_json::json!({"type": "between_tools"});
        body["output_config"] = serde_json::json!({"effort": "low"});
    }
    body
}

pub(crate) fn http_client(
    base_url: &str,
) -> Result<&'static reqwest::Client, &'static reqwest::Error> {
    fn build(loopback: bool) -> Result<reqwest::Client, reqwest::Error> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(45))
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .referer(false);
        if loopback {
            client.no_proxy().build()
        } else {
            client.build()
        }
    }

    static CLIENT: LazyLock<Result<reqwest::Client, reqwest::Error>> =
        LazyLock::new(|| build(false));
    static LOOPBACK: LazyLock<Result<reqwest::Client, reqwest::Error>> =
        LazyLock::new(|| build(true));

    let loopback = reqwest::Url::parse(base_url).is_ok_and(|url| {
        url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    });
    if loopback {
        LOOPBACK.as_ref()
    } else {
        CLIENT.as_ref()
    }
}

/// Build an Anthropic Messages model with BitCat's shared connection policy.
pub(crate) fn completion_model(
    config: &AiConfig,
    model: &str,
) -> Result<rig::Model<Messages>, String> {
    messages_url(&config.base_url).map_err(|_| "AI 服务地址无效，请检查连接设置。".to_string())?;
    let client = http_client(&config.base_url).map_err(|err| format!("创建 AI 连接失败: {err}"))?;
    Ok(AnthropicConfig::new(config.api_key.as_str())
        .with_base_url(&config.base_url)
        .connect(ReqwestClient::from(client.clone()))
        .completion(model))
}

/// A single user-selected, synthetic capability check. Tools are never executed.
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Probe {
    Text,
    Stream,
    Tool,
    Image,
}

impl Probe {
    /// Stable lowercase name for usage records and logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Stream => "stream",
            Self::Tool => "tool",
            Self::Image => "image",
        }
    }
}

fn probe_body(config: &AiConfig, probe: Probe) -> serde_json::Value {
    use serde_json::json;
    let mut body = request_body(&config.model, is_official_endpoint(&config.base_url));
    if probe != Probe::Text {
        body["max_tokens"] = json!(256);
    }
    match probe {
        Probe::Text => {}
        Probe::Stream => body["stream"] = json!(true),
        Probe::Tool => {
            body["messages"][0]["content"] = json!("Call submit with value OK.");
            body["tools"] = json!([{"name":"submit","description":"Return a test value",
                "input_schema":{"type":"object","properties":{"value":{"type":"string"}},"required":["value"]}}]);
            body["tool_choice"] = json!({"type":"tool","name":"submit"});
        }
        Probe::Image => {
            body["messages"][0]["content"] = json!([
                {"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAIAAABt+uBvAAAAqUlEQVR4nO3QAQnAQBAEsfNv+itjBxqIgtzdS3nvUm4+IkiQIEEh8xFBggQJChEkSJAgQYIECRIUMR8RJEiQoBBBggQJEiRIkCBBEfMRQYIECQoRJEiQIEGCBAkSFDEfESRIkKAQQYIECRIkSJAgQRHzEUGCBAkKESRIkCBBggQJEhQxHxEkSJCgEEGCBAkSJEiQIEER8xFBggQJChEkSJAgQYIECfpr0AfjH80chfuuNQAAAABJRU5ErkJggg=="}},
                {"type":"text","text":"What colors are the left and right halves? Return only two English color names, left then right, separated by a space."}
            ]);
        }
    }
    body
}

fn validate_probe(data: &serde_json::Value, probe: Probe) -> bool {
    data["type"] == "message"
        && data["role"] == "assistant"
        && data["content"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                let text = item["text"].as_str().unwrap_or("").trim();
                match probe {
                    Probe::Tool => {
                        item["type"] == "tool_use"
                            && item["name"] == "submit"
                            && item["input"]["value"] == "OK"
                    }
                    Probe::Image => {
                        item["type"] == "text"
                            && text
                                .trim_end_matches('.')
                                .eq_ignore_ascii_case("blue yellow")
                    }
                    _ => item["type"] == "text" && !text.is_empty(),
                }
            })
        })
}

fn stream_message(body: &[u8]) -> Result<serde_json::Value, ConnectionStatus> {
    let invalid = ConnectionStatus::InvalidResponse;
    let mut message = serde_json::Value::Null;
    let mut text = String::new();
    for line in std::str::from_utf8(body).map_err(|_| invalid)?.lines() {
        let Some(raw) = line.strip_prefix("data:") else {
            continue;
        };
        let event: serde_json::Value = serde_json::from_str(raw.trim()).map_err(|_| invalid)?;
        match event["type"].as_str() {
            Some("message_start") => message = event["message"].clone(),
            Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                text.push_str(event["delta"]["text"].as_str().unwrap_or_default());
            }
            Some("message_delta") if message.is_object() => {
                message["usage"]["output_tokens"] = event["usage"]["output_tokens"].clone();
            }
            Some("message_stop") if message.is_object() => {
                message["content"] = serde_json::json!([{"type":"text","text":text}]);
                return Ok(message);
            }
            Some("error") => return Err(ConnectionStatus::ServiceError),
            _ => {}
        }
    }
    Err(invalid)
}

/// Send a user-triggered basic text probe without saving settings or sending conversation content.
pub async fn check_connection(config: &AiConfig) -> ConnectionCheck {
    check_capability(config, Probe::Text).await
}

/// Check one capability with a minimal request and a bounded response.
pub async fn check_capability(config: &AiConfig, probe: Probe) -> ConnectionCheck {
    let Ok(client) = http_client(&config.base_url) else {
        return ConnectionCheck::local(ConnectionStatus::NetworkError);
    };
    run_probe(config, client, probe).await
}

#[cfg(test)]
async fn check_with_client(config: &AiConfig, client: &reqwest::Client) -> ConnectionCheck {
    run_probe(config, client, Probe::Text).await
}

async fn run_probe(config: &AiConfig, client: &reqwest::Client, probe: Probe) -> ConnectionCheck {
    let started = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(15),
        check_response(config, client, probe),
    )
    .await
    .unwrap_or(Err(ConnectionStatus::TimedOut));
    let (status, usage) = match result {
        Ok(usage) => (ConnectionStatus::Verified, Some(usage)),
        Err(status) => (status, None),
    };
    ConnectionCheck {
        status,
        elapsed_ms: started.elapsed().as_millis() as u64,
        usage,
    }
}

pub(crate) fn network_status(error: reqwest::Error) -> ConnectionStatus {
    if error.is_timeout() {
        ConnectionStatus::TimedOut
    } else {
        ConnectionStatus::NetworkError
    }
}

async fn check_response(
    config: &AiConfig,
    client: &reqwest::Client,
    probe: Probe,
) -> Result<TokenUsage, ConnectionStatus> {
    if config.api_key.trim().is_empty() {
        return Err(ConnectionStatus::MissingKey);
    }
    if config.model.trim().is_empty() {
        return Err(ConnectionStatus::InvalidConfig);
    }
    let endpoint = messages_url(&config.base_url).map_err(|_| ConnectionStatus::InvalidConfig)?;
    let mut response = client
        .post(endpoint)
        .header("x-api-key", &config.api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&probe_body(config, probe))
        .send()
        .await
        .map_err(network_status)?;
    match response.status().as_u16() {
        200 => {}
        401 => return Err(ConnectionStatus::Unauthorized),
        403 => return Err(ConnectionStatus::Forbidden),
        400 | 404 => return Err(ConnectionStatus::ModelUnavailable),
        429 => return Err(ConnectionStatus::RateLimited),
        _ => return Err(ConnectionStatus::ServiceError),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_status)? {
        if body.len() + chunk.len() > 65_536 {
            return Err(ConnectionStatus::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    let data = if probe == Probe::Stream {
        stream_message(&body)?
    } else {
        serde_json::from_slice(&body).map_err(|_| ConnectionStatus::InvalidResponse)?
    };
    if !validate_probe(&data, probe) {
        return Err(ConnectionStatus::InvalidResponse);
    }
    let input = data["usage"]["input_tokens"].as_u64().unwrap_or(0);
    let output = data["usage"]["output_tokens"].as_u64().unwrap_or(0);
    Ok(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input.saturating_add(output),
        cache_read_tokens: data["usage"]["cache_read_input_tokens"]
            .as_u64()
            .unwrap_or(0),
        cache_write_tokens: data["usage"]["cache_creation_input_tokens"]
            .as_u64()
            .unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[rstest]
    #[case(None, false, Some("saved"))]
    #[case(Some(" new "), false, Some("new"))]
    #[case(None, true, None)]
    fn credential_changes_are_explicit(
        #[case] key: Option<&str>,
        #[case] clear: bool,
        #[case] expected: Option<&str>,
    ) {
        let current = AiOverride {
            api_key: Some("saved".into()),
            ..Default::default()
        };
        let draft = ConnectionDraft {
            api_key: key.map(str::to_string),
            clear_saved_key: clear,
            ..Default::default()
        };
        assert_eq!(
            draft.apply_to(&current).unwrap().api_key.as_deref(),
            expected
        );
        assert_eq!(current.api_key.as_deref(), Some("saved"));
    }

    #[rstest]
    #[case("https://example.com", "https://example.com/v1/messages")]
    #[case("https://example.com/v1/", "https://example.com/v1/messages")]
    #[case(
        "https://example.com/gateway/v1/messages",
        "https://example.com/gateway/v1/messages"
    )]
    fn endpoint_normalization(#[case] base: &str, #[case] expected: &str) {
        assert_eq!(messages_url(base).unwrap(), expected);
    }

    #[rstest]
    #[case(Some(" "), false, None, None)]
    #[case(Some("new"), true, None, None)]
    #[case(None, false, Some("https://example.com?key=secret"), None)]
    #[case(None, false, Some("ftp://example.com"), None)]
    #[case(None, false, None, Some(0))]
    fn rejects_invalid_drafts(
        #[case] key: Option<&str>,
        #[case] clear: bool,
        #[case] base: Option<&str>,
        #[case] max_tokens: Option<u64>,
    ) {
        let draft = ConnectionDraft {
            api_key: key.map(str::to_string),
            clear_saved_key: clear,
            base_url: base.map(str::to_string),
            max_tokens,
            ..Default::default()
        };
        assert!(draft.apply_to(&AiOverride::default()).is_err());
    }

    #[test]
    fn selecting_a_gateway_keeps_the_local_key_bound_to_its_previous_service() {
        let current = AiOverride {
            base_url: Some("https://old.example.com/anthropic/v1".into()),
            api_key: Some("local-test-key".into()),
            ..Default::default()
        };
        let gateway = ConnectionDraft {
            base_url: Some("http://127.0.0.1:3425".into()),
            key_source: Some(AiKeySource::Magpie),
            ..Default::default()
        }
        .apply_to(&current)
        .unwrap();
        assert_eq!(gateway.api_key.as_deref(), Some("local-test-key"));
        let loaded = AiConfig::load_with_override(&gateway).unwrap();
        assert_eq!(loaded.api_key, crate::ai_config::MAGPIE_APP_KEY);

        let manual = ConnectionDraft {
            base_url: Some("https://old.example.com/anthropic".into()),
            ..Default::default()
        }
        .apply_to(&gateway)
        .unwrap();
        let loaded = AiConfig::load_with_override(&manual).unwrap();
        assert_eq!(loaded.api_key, "local-test-key");
        assert!(
            crate::ai_config::saved_key_for(&manual, "https://old.example.com/other").is_none()
        );
    }

    #[test]
    fn magpie_key_mode_requires_a_loopback_endpoint() {
        let draft = ConnectionDraft {
            base_url: Some("https://gateway.example.com".into()),
            key_source: Some(AiKeySource::Magpie),
            ..Default::default()
        };
        assert!(draft.apply_to(&AiOverride::default()).is_err());
        let local = ConnectionDraft {
            base_url: Some("http://127.0.0.1:80".into()),
            ..draft
        };
        assert!(local.apply_to(&AiOverride::default()).is_ok());
    }

    #[test]
    fn profiles_restore_bound_keys_when_switching_back() {
        let mut settings = AppSettings::default();
        let mut draft = ConnectionDraft {
            base_url: Some("https://one.example.com/anthropic".into()),
            model: Some("one".into()),
            api_key: Some("test-one".into()),
            ..Default::default()
        };
        draft.activate(&mut settings).unwrap();
        draft.base_url = Some("https://two.example.com".into());
        draft.api_key = Some("test-two".into());
        draft.activate(&mut settings).unwrap();
        draft.base_url = Some("https://one.example.com/anthropic/v1".into());
        draft.api_key = None;
        assert_eq!(
            draft.resolve(&settings).unwrap().api_key.as_deref(),
            Some("test-one")
        );
        draft.activate(&mut settings).unwrap();
        assert_eq!(settings.ai_profiles.len(), 1);
        assert_eq!(settings.ai_profiles[0].api_key.as_deref(), Some("test-two"));
        draft.clear_saved_key = true;
        draft.activate(&mut settings).unwrap();
        assert!(settings.ai.api_key.is_none());
    }

    #[test]
    fn capability_checks_require_matching_content_and_complete_streams() {
        let stream = br#"data: {"type":"message_start","message":{"type":"message","role":"assistant","usage":{"input_tokens":3}}}
data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"OK"}}
data: {"type":"message_delta","usage":{"output_tokens":2}}
data: {"type":"message_stop"}
"#;
        let message = stream_message(stream).unwrap();
        assert!(validate_probe(&message, Probe::Stream));
        assert!(!validate_probe(&message, Probe::Image));
        assert!(!validate_probe(&message, Probe::Tool));
        assert!(stream_message(br#"data: {"type":"message_start"}"#).is_err());
    }

    #[test]
    fn request_and_result_contract() {
        insta::assert_yaml_snapshot!(request_body("test-model", false));
        insta::assert_yaml_snapshot!(ConnectionCheck::local(ConnectionStatus::MissingKey));
    }

    #[test]
    fn official_sonnet_probe_spends_its_budget_on_text() {
        let body = request_body(DEFAULT_MODEL, true);
        assert_eq!(body["thinking"]["type"], "between_tools");
        assert_eq!(body["output_config"]["effort"], "low");
        assert!(request_body(DEFAULT_MODEL, false).get("thinking").is_none());
    }

    #[rstest]
    #[case(200, ConnectionStatus::InvalidResponse)]
    #[case(401, ConnectionStatus::Unauthorized)]
    #[case(403, ConnectionStatus::Forbidden)]
    #[case(404, ConnectionStatus::ModelUnavailable)]
    #[case(429, ConnectionStatus::RateLimited)]
    #[case(500, ConnectionStatus::ServiceError)]
    #[tokio::test]
    async fn classifies_failures_without_provider_body(
        #[case] status: u16,
        #[case] expected: ConnectionStatus,
    ) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_string("secret provider error"))
            .mount(&server)
            .await;
        let cfg = AiConfig::new("key", server.uri(), Some("model".into()), None);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(check_with_client(&cfg, &client).await.status, expected);
    }

    #[tokio::test]
    async fn checks_an_actual_message_and_collects_usage() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "type": "message", "role": "assistant", "content": [{"type":"text", "text":"OK"}],
                "usage": {"input_tokens": 4, "output_tokens": 1}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let cfg = AiConfig::new("key", server.uri(), Some("model".into()), None);
        let result = check_with_client(&cfg, &client).await;
        assert_eq!(result.status, ConnectionStatus::Verified);
        assert_eq!(result.usage.unwrap().total_tokens, 5);
        let requests = server.received_requests().await.unwrap();
        insta::assert_yaml_snapshot!(
            serde_json::from_slice::<serde_json::Value>(&requests[0].body).unwrap()
        );
    }

    #[tokio::test]
    async fn redirects_are_rejected_by_both_probe_and_rig_transport() {
        let source = MockServer::start().await;
        let destination = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&destination)
            .await;
        Mock::given(method("POST"))
            .and(path("/gateway/v1/messages"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("Location", format!("{}/v1/messages", destination.uri())),
            )
            .expect(2)
            .mount(&source)
            .await;
        let config = AiConfig::new(
            "test-key",
            format!("{}/gateway/v1", source.uri()),
            Some("model".into()),
            None,
        );
        assert_eq!(
            check_connection(&config).await.status,
            ConnectionStatus::ServiceError
        );
        let model = completion_model(&config, &config.model).unwrap();
        let error = model
            .call(rig::completion::CompletionRequest::new("test").max_tokens(8))
            .await
            .unwrap_err();
        assert_eq!(
            error
                .provider_response_status()
                .map(|status| status.as_u16()),
            Some(307)
        );
    }

    #[tokio::test]
    async fn request_deadline_is_reported() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(200)))
            .mount(&server)
            .await;
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(30))
            .build()
            .unwrap();
        let cfg = AiConfig::new("key", server.uri(), Some("model".into()), None);
        assert_eq!(
            check_with_client(&cfg, &client).await.status,
            ConnectionStatus::TimedOut
        );
    }
}
