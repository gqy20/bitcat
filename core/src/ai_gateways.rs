//! Discovers known AI gateways and reads compatible model catalogs.
//! Discovery is read-only and limits automatic network requests to Magpie's local identity endpoint.
//! The settings page selects model IDs from the catalog and tests them through the Messages API.

use crate::ai_config::{AiConfig, claude_gateway};
use crate::ai_connection::{
    ConnectionStatus, api_endpoint, http_client, network_status, same_service,
};
use crate::app_settings::AiKeySource;
use rig::rig_reqwest::reqwest;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

const MAGPIE_PORT: u16 = 3425;
const CATALOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_CATALOG_PAGES: usize = 16;

/// An available connection and its optional suggested model, without any credential.
#[derive(Debug, Serialize)]
pub struct GatewayChoice {
    pub key_source: AiKeySource,
    pub base_url: String,
    pub model: Option<String>,
}

/// Load a configured Claude Code route and check Magpie's documented loopback address.
pub async fn discover_gateways() -> Vec<GatewayChoice> {
    let claude = claude_gateway();
    let port = configured_magpie_port().unwrap_or(MAGPIE_PORT);
    let base = format!("http://127.0.0.1:{port}");
    let mut choices = Vec::new();
    if is_magpie(&base).await {
        let model = claude
            .as_ref()
            .filter(|(url, _)| same_service(url, &base))
            .and_then(|(_, model)| model.clone());
        choices.push(GatewayChoice {
            key_source: AiKeySource::Magpie,
            base_url: base,
            model,
        });
    }
    if let Some((base_url, model)) = claude {
        choices.push(GatewayChoice {
            key_source: AiKeySource::ClaudeCode,
            base_url,
            model,
        });
    }
    choices
}

fn configured_magpie_port() -> Option<u16> {
    #[derive(Deserialize)]
    struct Settings {
        port: u16,
    }

    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".config")))?;
    let raw = std::fs::read_to_string(config_root.join("magpie/settings.json")).ok()?;
    let settings: Settings = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    (settings.port != 0).then_some(settings.port)
}

async fn is_magpie(base: &str) -> bool {
    #[derive(Deserialize)]
    struct Identity {
        name: String,
    }

    let Ok(client) = http_client(base) else {
        return false;
    };
    let request = client
        .get(format!("{base}/api/hello"))
        .timeout(Duration::from_secs(1));
    let Ok(response) = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
    else {
        return false;
    };
    read_json::<Identity>(response, 4096)
        .await
        .is_ok_and(|identity| identity.name == "magpie")
}

/// Model catalog metadata for selecting a route, not an assertion of Messages compatibility.
#[derive(Debug, Serialize)]
pub struct CatalogModel {
    pub id: String,
    pub label: Option<String>,
    pub channel: Option<String>,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub images: Option<bool>,
}

#[derive(Deserialize)]
struct CatalogPage {
    data: Vec<serde_json::Value>,
    #[serde(default)]
    has_more: bool,
    last_id: Option<String>,
}

fn field(value: &serde_json::Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty() && text.chars().count() <= 256 && !text.chars().any(char::is_control))
        .then(|| text.to_string())
}

fn catalog_model(value: &serde_json::Value) -> Option<CatalogModel> {
    if value
        .get("kind")
        .and_then(|v| v.as_str())
        .is_some_and(|kind| !matches!(kind, "chat" | "text" | "language" | "llm"))
        || value
            .pointer("/modalities/output")
            .and_then(|v| v.as_array())
            .is_some_and(|output| !output.iter().any(|v| v.as_str() == Some("text")))
    {
        return None;
    }
    Some(CatalogModel {
        id: field(value, "id")?,
        label: field(value, "display_name").or_else(|| field(value, "name")),
        channel: field(value, "owned_by"),
        context_window: value["context_window"].as_u64(),
        max_output_tokens: value["max_output_tokens"].as_u64(),
        images: value
            .pointer("/modalities/input")
            .and_then(|v| v.as_array())
            .map(|items| items.iter().any(|item| item.as_str() == Some("image"))),
    })
}

/// List available text models, preserving IDs exactly as issued by the gateway.
pub async fn list_models(config: &AiConfig) -> Result<Vec<CatalogModel>, ConnectionStatus> {
    let endpoint =
        api_endpoint(&config.base_url, "models").map_err(|_| ConnectionStatus::InvalidConfig)?;
    let client = http_client(&config.base_url).map_err(|_| ConnectionStatus::NetworkError)?;
    tokio::time::timeout(
        Duration::from_secs(8),
        read_catalog(client, &endpoint, &config.api_key),
    )
    .await
    .unwrap_or(Err(ConnectionStatus::TimedOut))
}

async fn read_catalog(
    client: &reqwest::Client,
    endpoint: &str,
    key: &str,
) -> Result<Vec<CatalogModel>, ConnectionStatus> {
    let mut models = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut use_bearer = false;
    for _ in 0..MAX_CATALOG_PAGES {
        let mut page_url =
            reqwest::Url::parse(endpoint).map_err(|_| ConnectionStatus::InvalidConfig)?;
        if let Some(after) = cursor.as_deref() {
            page_url.query_pairs_mut().append_pair("after_id", after);
        }
        let request = || {
            client
                .get(page_url.clone())
                .header("anthropic-version", "2023-06-01")
        };
        let mut response = if use_bearer {
            request().bearer_auth(key).send().await
        } else {
            request().header("x-api-key", key).send().await
        }
        .map_err(network_status)?;
        if cursor.is_none() && matches!(response.status().as_u16(), 401 | 403) {
            use_bearer = true;
            response = request()
                .bearer_auth(key)
                .send()
                .await
                .map_err(network_status)?;
        }
        match response.status().as_u16() {
            200 => {}
            401 => return Err(ConnectionStatus::Unauthorized),
            403 => return Err(ConnectionStatus::Forbidden),
            404 | 405 | 501 => return Err(ConnectionStatus::ModelUnavailable),
            429 => return Err(ConnectionStatus::RateLimited),
            _ => return Err(ConnectionStatus::ServiceError),
        }
        let page: CatalogPage = read_json(response, CATALOG_BYTES).await?;
        models.extend(
            page.data
                .iter()
                .filter_map(catalog_model)
                .filter(|model| seen.insert(model.id.clone())),
        );
        if !page.has_more {
            return Ok(models);
        }
        let next = page
            .last_id
            .filter(|id| !id.is_empty() && Some(id) != cursor.as_ref())
            .ok_or(ConnectionStatus::InvalidResponse)?;
        cursor = Some(next);
    }
    Err(ConnectionStatus::InvalidResponse)
}

async fn read_json<T: serde::de::DeserializeOwned>(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<T, ConnectionStatus> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_status)? {
        if body.len() + chunk.len() > limit {
            return Err(ConnectionStatus::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| ConnectionStatus::InvalidResponse)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn discovers_running_magpie_by_identity() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/hello"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name":"magpie"})))
            .expect(1)
            .mount(&server)
            .await;
        assert!(is_magpie(&server.uri()).await);
    }

    #[tokio::test]
    async fn catalog_preserves_routes_and_ignores_non_chat_models() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/proxy/v1/models"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {"id":"group/creative","display_name":"Creative","owned_by":"routing"},
                    {"id":"provider/embed","kind":"embedding"},
                    {"id":"provider/image","modalities":{"output":["image"]}}
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let config = AiConfig::new(
            "test-key",
            format!("{}/proxy/v1/messages", server.uri()),
            None,
            None,
        );
        let models = list_models(&config).await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "group/creative");
        assert_eq!(models[0].label.as_deref(), Some("Creative"));
        assert_eq!(models[0].channel.as_deref(), Some("routing"));
    }

    #[tokio::test]
    async fn handles_bearer_only_catalogs_and_pagination() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer test-key"))
            .and(query_param("after_id", "first"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data":[{"id":"second"},{"id":"first"}],"has_more":false
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data":[{"id":"first"}],"has_more":true,"last_id":"first"
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        let config = AiConfig::new("test-key", server.uri(), None, None);
        let ids: Vec<_> = list_models(&config)
            .await
            .unwrap()
            .into_iter()
            .map(|model| model.id)
            .collect();
        assert_eq!(ids, ["first", "second"]);
    }
}
