//! Builds a client for every catalog provider that has credentials.
use super::{anthropic::Anthropic, bedrock_converse::BedrockConverse, gemini::Gemini, openai_chat::OpenAiChat, openai_responses::OpenAiResponses, vertex::Vertex, Provider};
use crate::auth;
use crate::catalog::{Catalog, Protocol, ProviderInfo};
use std::collections::HashMap;
use std::path::Path;

/// API key for a provider, or `None` if none is configured.
pub fn key_for(p: &ProviderInfo, app_dir: &Path) -> Option<String> {
    auth::load_key_with(&p.id, &p.env, app_dir)
}

/// A provider is connected when moco speaks its protocol, it has a base URL (or is Anthropic),
/// and it has a key (config-defined providers such as local servers need none).
pub fn is_connected(p: &ProviderInfo, app_dir: &Path) -> bool {
    p.protocol().is_some() && (p.protocol() == Some(Protocol::Anthropic) || p.base_url().is_some()) && (p.keyless_ok || key_for(p, app_dir).is_some())
}

pub fn build(catalog: &Catalog, app_dir: &Path) -> HashMap<String, Box<dyn Provider>> {
    let mut out: HashMap<String, Box<dyn Provider>> = HashMap::new();
    for (id, p) in &catalog.providers {
        if !is_connected(p, app_dir) {
            continue;
        }
        let key = key_for(p, app_dir);
        let client: Box<dyn Provider> = match p.protocol() {
            Some(Protocol::Anthropic) => {
                // ANTHROPIC_BASE_URL is honored for proxies and test servers.
                let base = (id == "anthropic").then(|| std::env::var("ANTHROPIC_BASE_URL").ok()).flatten().or_else(|| p.base_url());
                let base = base.map(|b| b.trim_end_matches("/v1").to_string());
                let mut client = Anthropic::new(key.unwrap_or_default(), base);
                client.prompt_cache = p.prompt_cache.unwrap_or(true);
                Box::new(client)
            }
            Some(Protocol::OpenAiChat) => Box::new(OpenAiChat::new(key, p.base_url().unwrap_or_default(), p.headers.clone())),
            Some(Protocol::OpenAiResponses) => Box::new(OpenAiResponses::new(key, p.base_url().unwrap_or_default(), p.headers.clone())),
            Some(Protocol::Gemini) => Box::new(Gemini::new(key, p.base_url().unwrap_or_default(), p.headers.clone())),
            Some(Protocol::BedrockConverse) => {
                let mut client = BedrockConverse::new(key, p.base_url().unwrap_or_default(), p.headers.clone());
                client.prompt_cache = p.prompt_cache.unwrap_or(false);
                Box::new(client)
            }
            Some(Protocol::Vertex) => {
                let openai_models = p.models.iter().filter(|(_, m)| p.model_protocol(m) == Some(Protocol::OpenAiChat)).map(|(id, _)| id.clone()).collect();
                Box::new(Vertex::new(key, p.base_url().unwrap_or_default(), p.vertex_openai_base_url(), p.headers.clone(), openai_models))
            }
            None => continue,
        };
        out.insert(id.clone(), Box::new(super::Logged::new(id, client)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ModelConfig, ProviderConfig};
    use std::collections::BTreeMap;

    #[test]
    fn connected_means_protocol_plus_key_unless_keyless() {
        let dir = std::env::temp_dir().join(crate::id::new_id("moco-reg"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("auth.json"), r#"{"deepseek":{"key":"k"},"mistral":{"key":"k2"}}"#).unwrap();
        let mut cat = Catalog::embedded();
        cat.apply_config(&BTreeMap::from([(
            "ollama".to_string(),
            ProviderConfig { base_url: Some("http://localhost:11434/v1".into()), models: BTreeMap::from([("llama3".to_string(), ModelConfig::default())]), ..Default::default() },
        )]));
        let built = build(&cat, &dir);
        let mut ids: Vec<_> = built.keys().cloned().collect();
        ids.sort();
        for expected in ["deepseek", "mistral", "ollama"] {
            assert!(ids.contains(&expected.to_string()), "{expected} missing from {ids:?}");
        }
        assert!(!ids.contains(&"fireworks-ai".to_string()), "no key, not connected");
        // Providers on the newer protocols are built like any other once they have a key.
        std::fs::write(dir.join("auth.json"), r#"{"google":{"key":"g"},"openai":{"key":"o"}}"#).unwrap();
        let mut cat2 = Catalog::embedded();
        cat2.apply_config(&BTreeMap::from([("openai".to_string(), ProviderConfig { protocol: Some("openai-responses".into()), ..Default::default() })]));
        let built2 = build(&cat2, &dir);
        assert!(built2.contains_key("google") && built2.contains_key("openai"));
        // Bedrock is connected by its bearer key alone: the endpoint comes from the region.
        std::fs::write(dir.join("auth.json"), r#"{"amazon-bedrock":{"key":"ABSK-x"}}"#).unwrap();
        assert!(build(&Catalog::embedded(), &dir).contains_key("amazon-bedrock"));
        // Vertex is connected by its API key alone: Express Mode endpoints are built-in.
        std::fs::write(dir.join("auth.json"), r#"{"google-vertex":{"key":"vk"}}"#).unwrap();
        assert!(build(&Catalog::embedded(), &dir).contains_key("google-vertex"));
        std::fs::write(dir.join("auth.json"), "{}").unwrap();
        assert!(!build(&Catalog::embedded(), &dir).contains_key("amazon-bedrock") || std::env::var("AWS_BEARER_TOKEN_BEDROCK").is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}
