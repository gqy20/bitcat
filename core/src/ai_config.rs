//! AI service configuration loading and precedence merging.
//!
//! The effective AI connection fields are resolved independently from the
//! settings UI overlay, the `.env` file next to the executable, Claude's
//! read-only settings file, and system environment variables. The precedence is:
//! app settings > exe `.env` > `~/.claude/settings.json` > system environment >
//! built-in defaults.
//! Known GLM context hints inherited from a CLI are removed from the wire model id.

use crate::ai_connection::{messages_url, same_service};
use crate::app_settings::{AiKeySource, AiOverride};
use rig::providers::anthropic::AnthropicConfig;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

/// Default endpoint for the official Anthropic Messages API.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
/// Official fallback when the user and inherited configuration omit a model.
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";
/// BitCat's default per-call output budget, below the provider's model limit.
pub const DEFAULT_CHAT_OUTPUT_TOKENS: u64 = 8_192;
pub(crate) const MAGPIE_APP_KEY: &str = "magpie-bitcat";
const LEGACY_GATEWAY_MODEL: &str = "claude-sonnet-4-20250514";

/// Effective AI connection and output budget captured for one configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct AiConfig {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    max_output_tokens: u64,
}

impl std::fmt::Debug for AiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiConfig")
            .field("model", &self.model)
            .field("max_output_tokens", &self.max_output_tokens)
            .finish_non_exhaustive()
    }
}

impl AiConfig {
    /// Construct a snapshot from connection values and an optional per-call output budget.
    pub fn new(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: Option<String>,
        max_tokens: Option<u64>,
    ) -> Self {
        let base_url = base_url.into();
        let official = is_official_endpoint(&base_url);
        let model = model
            .as_deref()
            .map(normalize_model_name)
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| {
                if official {
                    DEFAULT_MODEL
                } else {
                    LEGACY_GATEWAY_MODEL
                }
                .into()
            });
        let mut max_output_tokens = max_tokens
            .filter(|&budget| budget > 0)
            .unwrap_or(DEFAULT_CHAT_OUTPUT_TOKENS);
        if official
            && let Some(limit) = AnthropicConfig::new("")
                .completion(&model)
                .default_max_tokens
        {
            max_output_tokens = max_output_tokens.min(limit);
        }
        Self {
            api_key: api_key.into(),
            base_url,
            model,
            max_output_tokens,
        }
    }

    /// Resolve each field with this precedence:
    /// settings UI > exe `.env` > Claude settings > system environment > default.
    ///
    /// File-based sources are read-only. They are parsed directly instead of
    /// being loaded into the process environment, so system variables cannot
    /// accidentally outrank the configured app sources.
    pub fn load() -> Result<Self, String> {
        Self::load_with_override(&crate::app_settings::AppSettings::load().ai)
    }

    /// Resolve a settings draft with the same read-only fallback sources, without saving it.
    pub fn load_with_override(overlay: &AiOverride) -> Result<Self, String> {
        let exe = load_exe_env().unwrap_or_default();
        let claude = load_claude_settings().unwrap_or_default();
        let process = EnvSection::from_process();
        let following =
            overlay.follow_claude && overlay.key_source == Some(AiKeySource::ClaudeCode);
        let base_url = if following {
            non_empty(claude.env.ANTHROPIC_BASE_URL.as_ref())
                .filter(|base| messages_url(base).is_ok())
                .ok_or("Claude Code 的中转地址不可用，请重新选择连接。")?
                .trim()
                .to_string()
        } else {
            effective_base(overlay, &exe, &claude.env, &process)
        };
        let api_key = saved_key_for(overlay, &base_url)
            .cloned()
            .or_else(|| inherited_key(overlay.key_source, &base_url, &exe, &claude.env, &process))
            .ok_or_else(|| "当前 AI 服务没有可用密钥，请检查连接设置。".to_string())?;

        let model = if following {
            Some(
                claude
                    .gateway_model()
                    .ok_or("Claude Code 没有可用的模型，请选择固定模型。")?,
            )
        } else {
            non_empty(overlay.model.as_ref())
                .cloned()
                .or_else(|| non_empty(exe.ANTHROPIC_MODEL.as_ref()).cloned())
                .or_else(|| claude.gateway_model_for(&base_url))
                .or_else(|| non_empty(claude.env.ANTHROPIC_MODEL.as_ref()).cloned())
                .or(process.ANTHROPIC_MODEL)
        };
        let max_tokens = overlay
            .max_tokens
            .filter(|&budget| budget > 0)
            .or_else(|| parse_output_budget(exe.ANTHROPIC_MAX_TOKENS.as_deref()))
            .or_else(|| parse_output_budget(claude.env.ANTHROPIC_MAX_TOKENS.as_deref()))
            .or_else(|| parse_output_budget(process.ANTHROPIC_MAX_TOKENS.as_deref()));

        Ok(Self::new(api_key, base_url, model, max_tokens))
    }

    /// Resolve the connection address even when a key is missing.
    pub(crate) fn effective_base_url(overlay: &AiOverride) -> String {
        effective_base(
            overlay,
            &load_exe_env().unwrap_or_default(),
            &load_claude_settings().unwrap_or_default().env,
            &EnvSection::from_process(),
        )
    }

    /// The resolved output budget used for each completion in this chat configuration.
    pub fn max_tokens(&self) -> u64 {
        self.max_output_tokens
    }
}

fn effective_base(
    overlay: &AiOverride,
    exe: &EnvSection,
    claude: &EnvSection,
    process: &EnvSection,
) -> String {
    [
        overlay.base_url.as_ref(),
        exe.ANTHROPIC_BASE_URL.as_ref(),
        claude.ANTHROPIC_BASE_URL.as_ref(),
        process.ANTHROPIC_BASE_URL.as_ref(),
    ]
    .into_iter()
    .find_map(non_empty)
    .map_or_else(
        || DEFAULT_BASE_URL.to_string(),
        |base| base.trim().to_string(),
    )
}

fn non_empty(value: Option<&String>) -> Option<&String> {
    value.filter(|value| !value.trim().is_empty())
}

pub(crate) fn gateway_owns_key(source: Option<AiKeySource>) -> bool {
    matches!(source, Some(AiKeySource::Magpie | AiKeySource::ClaudeCode))
}

pub(crate) fn saved_key_for<'a>(overlay: &'a AiOverride, base: &str) -> Option<&'a String> {
    if gateway_owns_key(overlay.key_source) {
        return None;
    }
    let saved_base = overlay.api_key_base_url.as_deref();
    if saved_base.is_some_and(|saved| !same_service(saved, base)) {
        return None;
    }
    non_empty(overlay.api_key.as_ref())
}

fn inherited_key(
    source: Option<AiKeySource>,
    base: &str,
    exe: &EnvSection,
    claude: &EnvSection,
    process: &EnvSection,
) -> Option<String> {
    match source {
        Some(AiKeySource::Magpie) => is_local_magpie_base(base).then(|| MAGPIE_APP_KEY.to_string()),
        Some(AiKeySource::ClaudeCode) => claude
            .ANTHROPIC_BASE_URL
            .as_deref()
            .filter(|url| same_service(url, base))
            .and_then(|_| claude.key())
            .cloned(),
        Some(AiKeySource::MatchingService) => [exe, claude, process]
            .into_iter()
            .filter(|env| {
                same_service(
                    env.ANTHROPIC_BASE_URL
                        .as_deref()
                        .unwrap_or(DEFAULT_BASE_URL),
                    base,
                )
            })
            .find_map(EnvSection::key)
            .cloned(),
        None => exe
            .key()
            .or_else(|| claude.key())
            .or_else(|| process.key())
            .cloned(),
    }
}

pub(crate) fn is_local_magpie_base(base: &str) -> bool {
    reqwest::Url::parse(base).is_ok_and(|url| {
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.path() == "/"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

/// Whether this endpoint is the official Anthropic API.
pub(crate) fn is_official_endpoint(base_url: &str) -> bool {
    reqwest::Url::parse(base_url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("api.anthropic.com")
            && url.port_or_known_default() == Some(443)
    })
}

fn parse_output_budget(value: Option<&str>) -> Option<u64> {
    value?.trim().parse().ok().filter(|&budget| budget > 0)
}

/// GLM 的 `[1m]` 是 CLI 上下文提示，不属于已验证的 Anthropic 兼容接口模型名。
/// 保留实际 GLM 型号、其他模型和自定义部署名，不隐式切换模型或修改配置文件。
fn normalize_model_name(model: &str) -> String {
    let model = model.trim();
    if model.to_ascii_lowercase().starts_with("glm-") {
        model.strip_suffix("[1m]").unwrap_or(model).to_string()
    } else {
        model.to_string()
    }
}

#[derive(Deserialize, Default, Clone)]
struct SettingsFile {
    model: Option<serde_json::Value>,
    #[serde(default)]
    env: EnvSection,
}

#[derive(Deserialize, Default, Clone)]
#[allow(non_snake_case)]
struct EnvSection {
    #[serde(default, alias = "anthropic_auth_token")]
    ANTHROPIC_AUTH_TOKEN: Option<String>,
    #[serde(default, alias = "anthropic_api_key")]
    ANTHROPIC_API_KEY: Option<String>,
    #[serde(default, alias = "anthropic_base_url")]
    ANTHROPIC_BASE_URL: Option<String>,
    #[serde(default, alias = "anthropic_model")]
    ANTHROPIC_MODEL: Option<String>,
    ANTHROPIC_DEFAULT_SONNET_MODEL: Option<String>,
    ANTHROPIC_DEFAULT_OPUS_MODEL: Option<String>,
    ANTHROPIC_DEFAULT_HAIKU_MODEL: Option<String>,
    #[serde(default, alias = "anthropic_max_tokens")]
    ANTHROPIC_MAX_TOKENS: Option<String>,
}

impl EnvSection {
    fn key(&self) -> Option<&String> {
        non_empty(self.ANTHROPIC_AUTH_TOKEN.as_ref())
            .or_else(|| non_empty(self.ANTHROPIC_API_KEY.as_ref()))
    }

    fn from_process() -> Self {
        // Preserve the process environment's API key preference over the auth token.
        Self {
            ANTHROPIC_AUTH_TOKEN: non_empty_env("ANTHROPIC_API_KEY")
                .or_else(|| non_empty_env("ANTHROPIC_AUTH_TOKEN")),
            ANTHROPIC_BASE_URL: non_empty_env("ANTHROPIC_BASE_URL"),
            ANTHROPIC_MODEL: non_empty_env("ANTHROPIC_MODEL"),
            ANTHROPIC_MAX_TOKENS: non_empty_env("ANTHROPIC_MAX_TOKENS"),
            ..Self::default()
        }
    }
}

impl SettingsFile {
    fn gateway_model(&self) -> Option<String> {
        let model = non_empty(self.env.ANTHROPIC_MODEL.as_ref())
            .map(|value| value.as_str())
            .or_else(|| self.model.as_ref().and_then(|value| value.as_str()))
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let configured = match model {
            Some("sonnet") | None => &self.env.ANTHROPIC_DEFAULT_SONNET_MODEL,
            Some("opus") => &self.env.ANTHROPIC_DEFAULT_OPUS_MODEL,
            Some("haiku") => &self.env.ANTHROPIC_DEFAULT_HAIKU_MODEL,
            _ => return model.map(str::to_string),
        };
        non_empty(configured.as_ref())
            .cloned()
            .or_else(|| model.map(str::to_string))
    }

    fn gateway_model_for(&self, base: &str) -> Option<String> {
        self.env
            .ANTHROPIC_BASE_URL
            .as_deref()
            .filter(|url| !is_official_endpoint(url) && same_service(url, base))
            .and_then(|_| self.gateway_model())
    }
}

/// Read the address and suggested model of a Claude Code gateway, without exposing its key.
pub(crate) fn claude_gateway() -> Option<(String, Option<String>)> {
    let config = load_claude_settings()?;
    config.env.key()?;
    let base = non_empty(config.env.ANTHROPIC_BASE_URL.as_ref())?.trim();
    (!is_official_endpoint(base) && messages_url(base).is_ok())
        .then(|| (base.to_string(), config.gateway_model()))
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn non_empty_dotenv(env: &HashMap<String, String>, name: &str) -> Option<String> {
    env.get(name).cloned().filter(|v| !v.is_empty())
}

/// Read the executable's .env without mutating the process.
fn load_exe_env() -> Option<EnvSection> {
    let path = exe_env_path()?;
    let env: HashMap<String, String> = dotenvy::from_path_iter(path).ok()?.flatten().collect();
    Some(EnvSection {
        ANTHROPIC_AUTH_TOKEN: non_empty_dotenv(&env, "ANTHROPIC_AUTH_TOKEN"),
        ANTHROPIC_API_KEY: non_empty_dotenv(&env, "ANTHROPIC_API_KEY"),
        ANTHROPIC_BASE_URL: non_empty_dotenv(&env, "ANTHROPIC_BASE_URL"),
        ANTHROPIC_MODEL: non_empty_dotenv(&env, "ANTHROPIC_MODEL"),
        ANTHROPIC_MAX_TOKENS: non_empty_dotenv(&env, "ANTHROPIC_MAX_TOKENS"),
        ..EnvSection::default()
    })
}

/// Read Claude Code settings, including files written with a Windows UTF-8 BOM.
fn load_claude_settings() -> Option<SettingsFile> {
    let raw = fs::read_to_string(settings_path()).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

#[allow(dead_code)]
fn env_fallback(a: &str, b: &str) -> Result<String, ()> {
    let a_val = std::env::var(a);
    let b_val = std::env::var(b);
    if let Ok(v) = a_val
        && !v.is_empty()
    {
        return Ok(v);
    }
    if let Ok(v) = b_val
        && !v.is_empty()
    {
        return Ok(v);
    }
    Err(())
}

fn settings_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".claude/settings.json")
}

fn exe_env_path() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(|dir| dir.join(".env"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_from_real_settings_json() {
        match AiConfig::load() {
            Ok(cfg) => {
                assert!(!cfg.api_key.is_empty(), "API key should not be empty");
                assert!(!cfg.base_url.is_empty(), "base_url should not be empty");
            }
            Err(e) => {
                eprintln!("skip real config test: no API key configured ({e})");
            }
        }
    }

    #[test]
    fn test_parse_settings_with_all_fields() {
        let cfg: SettingsFile = serde_json::from_str(
            r#"{
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "sk-test",
                "ANTHROPIC_BASE_URL": "https://proxy.example.com",
                "ANTHROPIC_MODEL": "glm-5.1",
                "ANTHROPIC_MAX_TOKENS": "1234"
            }
        }"#,
        )
        .unwrap();

        assert_eq!(cfg.env.ANTHROPIC_AUTH_TOKEN, Some("sk-test".into()));
        assert_eq!(
            cfg.env.ANTHROPIC_BASE_URL,
            Some("https://proxy.example.com".into())
        );
        assert_eq!(cfg.env.ANTHROPIC_MODEL, Some("glm-5.1".into()));
        assert_eq!(cfg.env.ANTHROPIC_MAX_TOKENS, Some("1234".into()));

        let cfg2: SettingsFile = serde_json::from_str(
            r#"{
            "env": {
                "anthropic_auth_token": "sk-test2",
                "anthropic_base_url": "https://proxy2.example.com"
            }
        }"#,
        )
        .unwrap();
        assert_eq!(cfg2.env.ANTHROPIC_AUTH_TOKEN, Some("sk-test2".into()));
    }

    #[rstest::rstest]
    #[case(None, Some("auto/deepseek[1m]"), Some("auto/deepseek[1m]"))]
    #[case(
        Some("explicit/model"),
        Some("auto/deepseek[1m]"),
        Some("explicit/model")
    )]
    #[case(None, Some("sonnet"), Some("group/sonnet"))]
    #[case(None, None, Some("group/sonnet"))]
    fn claude_gateway_model_belongs_to_the_matching_service(
        #[case] env_model: Option<&str>,
        #[case] top_level_model: Option<&str>,
        #[case] expected: Option<&str>,
    ) {
        let settings = SettingsFile {
            model: top_level_model.map(serde_json::Value::from),
            env: EnvSection {
                ANTHROPIC_BASE_URL: Some("http://127.0.0.1:3425".into()),
                ANTHROPIC_MODEL: env_model.map(str::to_string),
                ANTHROPIC_DEFAULT_SONNET_MODEL: Some("group/sonnet".into()),
                ..EnvSection::default()
            },
        };
        assert_eq!(
            settings
                .gateway_model_for("http://127.0.0.1:3425/v1")
                .as_deref(),
            expected
        );
        assert!(
            settings
                .gateway_model_for("http://127.0.0.1:3426")
                .is_none()
        );
    }

    #[test]
    fn an_imported_claude_key_follows_only_its_configured_endpoint() {
        let settings = EnvSection {
            ANTHROPIC_AUTH_TOKEN: Some("claude-test-token".into()),
            ANTHROPIC_BASE_URL: Some("https://relay.example.com/anthropic".into()),
            ..EnvSection::default()
        };
        let exe = EnvSection {
            ANTHROPIC_API_KEY: Some("unrelated-test-key".into()),
            ..EnvSection::default()
        };
        let process = EnvSection::default();
        for source in [AiKeySource::ClaudeCode, AiKeySource::MatchingService] {
            assert_eq!(
                inherited_key(
                    Some(source),
                    "https://relay.example.com/anthropic/v1/messages",
                    &exe,
                    &settings,
                    &process
                )
                .as_deref(),
                Some("claude-test-token")
            );
            assert!(
                inherited_key(
                    Some(source),
                    "https://relay.example.com/other",
                    &exe,
                    &settings,
                    &process
                )
                .is_none()
            );
        }
    }

    #[test]
    fn test_parse_settings_missing_optional_fields() {
        let cfg: SettingsFile = serde_json::from_str(
            r#"{
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "sk-only-key"
            }
        }"#,
        )
        .unwrap();

        assert_eq!(cfg.env.ANTHROPIC_AUTH_TOKEN, Some("sk-only-key".into()));
        assert_eq!(cfg.env.ANTHROPIC_BASE_URL, None);
        assert_eq!(cfg.env.ANTHROPIC_MODEL, None);
    }

    #[test]
    fn test_env_fallback_both_missing() {
        let r = env_fallback("NONEXISTENT_VAR_XYZ", "ALSO_NONEXISTENT");
        assert!(r.is_err());
    }

    #[test]
    fn test_default_values_when_missing() {
        let cfg: SettingsFile = serde_json::from_str(
            r#"{
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "sk-key"
            }
        }"#,
        )
        .unwrap();

        let url = cfg
            .env
            .ANTHROPIC_BASE_URL
            .unwrap_or_else(|| DEFAULT_BASE_URL.into());
        let model = cfg
            .env
            .ANTHROPIC_MODEL
            .unwrap_or_else(|| DEFAULT_MODEL.into());

        assert_eq!(url, "https://api.anthropic.com");
        assert_eq!(model, DEFAULT_MODEL);
    }

    #[test]
    fn test_settings_path_returns_claude_dir() {
        let path = settings_path();
        assert!(path.to_str().unwrap().ends_with(".claude/settings.json"));
    }

    #[rstest::rstest]
    #[case(
        DEFAULT_BASE_URL,
        None,
        None,
        DEFAULT_MODEL,
        DEFAULT_CHAT_OUTPUT_TOKENS
    )]
    #[case(DEFAULT_BASE_URL, None, Some(256_000), DEFAULT_MODEL, 128_000)]
    #[case(
        DEFAULT_BASE_URL,
        Some(LEGACY_GATEWAY_MODEL),
        Some(256_000),
        LEGACY_GATEWAY_MODEL,
        64_000
    )]
    #[case(
        "https://gateway.example.test",
        None,
        None,
        LEGACY_GATEWAY_MODEL,
        DEFAULT_CHAT_OUTPUT_TOKENS
    )]
    #[case(
        "https://gateway.example.test",
        Some("glm-5.3[1m]"),
        Some(200_000),
        "glm-5.3",
        200_000
    )]
    fn resolves_output_budget_and_model(
        #[case] endpoint: &str,
        #[case] explicit_model: Option<&str>,
        #[case] limit: Option<u64>,
        #[case] expected_model: &str,
        #[case] expected_limit: u64,
    ) {
        let cfg = AiConfig::new("test", endpoint, explicit_model.map(str::to_owned), limit);
        assert_eq!(cfg.model, expected_model);
        assert_eq!(cfg.max_tokens(), expected_limit);
    }

    #[rstest::rstest]
    #[case("glm-5.3[1m]", "glm-5.3")]
    #[case(" GLM-5.3[1m] ", "GLM-5.3")]
    #[case("glm-5.3", "glm-5.3")]
    #[case("claude-sonnet-4-6", "claude-sonnet-4-6")]
    #[case("deployment[1m]", "deployment[1m]")]
    #[case("glm-5.3[custom]", "glm-5.3[custom]")]
    fn test_wire_model_preserves_type_and_handles_glm_context_hint(
        #[case] configured: &str,
        #[case] wire_name: &str,
    ) {
        assert_eq!(normalize_model_name(configured), wire_name);
    }

    #[test]
    fn test_config_max_tokens_from_real_settings() {
        if let Ok(cfg) = AiConfig::load() {
            let mt = cfg.max_tokens();
            assert!(mt > 0);
            tracing::debug!(model = %cfg.model, max_tokens = mt, "validated AI output budget");
        }
    }
}
