//! Model catalog: provider and model metadata from models.dev.
//! An embedded snapshot is the fallback; `refresh` stores a newer one in `<app dir>/cache/models.json`.
use crate::provider::Usage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SNAPSHOT: &str = include_str!("catalog_snapshot.json");

/// USD per million tokens. `tiers` raise the price once the prompt is larger than a threshold.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub tiers: Vec<Tier>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tier {
    pub input: Option<f64>,
    pub output: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
    pub tier: TierKey,
}

/// models.dev only has `{"type": "context", "size": N}`: applies when the prompt exceeds N tokens.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TierKey {
    pub size: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Limit {
    pub context: u64,
    pub output: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Modalities {
    /// `text`, `image`, `pdf`, `audio`, `video`
    pub input: Vec<String>,
    /// `text`, `audio`, `image`, `video`, etc. Empty = unknown (assume text).
    pub output: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelProvider {
    pub npm: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Model {
    pub modalities: Modalities,
    pub id: String,
    pub name: String,
    pub reasoning: bool,
    /// `Some(false)` means the model cannot call tools, so moco cannot use it. Absent = assume it can.
    pub tool_call: Option<bool>,
    /// `"deprecated"`, `"beta"`, `"alpha"`, etc., if set by models.dev.
    pub status: Option<String>,
    /// ISO release date (`"YYYY-MM-DD"` or `"YYYY-MM"`), if known.
    pub release_date: Option<String>,
    pub limit: Limit,
    pub cost: Option<Cost>,
    /// Optional per-model protocol package from models.dev (e.g. MaaS models inside `google-vertex`).
    pub provider: Option<ModelProvider>,
    /// From config (`providers.<id>.models.<m>.request` / `.variants`).
    #[serde(skip)]
    pub request: Option<crate::config::RequestOverlay>,
    #[serde(skip)]
    pub variants: BTreeMap<String, crate::config::RequestOverlay>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    /// Environment variables that may hold the API key.
    pub env: Vec<String>,
    /// Selects the wire protocol (models.dev uses npm package names).
    pub npm: Option<String>,
    pub api: Option<String>,
    pub models: BTreeMap<String, Model>,
    /// Extra request headers (config only).
    #[serde(skip)]
    pub headers: BTreeMap<String, String>,
    /// From config (`providers.<id>.request`).
    #[serde(skip)]
    pub request: Option<crate::config::RequestOverlay>,
    /// Set for providers defined in config: a missing API key is fine (local servers).
    #[serde(skip)]
    pub keyless_ok: bool,
    #[serde(skip)]
    pub protocol_override: Option<Protocol>,
    /// Anthropic prompt caching (`cache_control` markers); `None` means on.
    #[serde(skip)]
    pub prompt_cache: Option<bool>,
    /// Region for Bedrock or Vertex (config `region`); Bedrock defaults to `AWS_REGION`/`AWS_DEFAULT_REGION`/`us-east-1`.
    #[serde(skip)]
    pub region: Option<String>,
    /// Google Cloud project for Vertex (config `project`); when unset, uses Vertex Express Mode endpoints.
    #[serde(skip)]
    pub project: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Anthropic,
    OpenAiChat,
    /// OpenAI Responses API. The default for the built-in `openai` provider (newer OpenAI models take tools with
    /// reasoning only there, archive#185); other servers opt in with `protocol: "openai-responses"`.
    OpenAiResponses,
    /// Google Gemini API. Verified live with Gemini 3.x and 4 models (2026-11-13).
    Gemini,
    /// Amazon Bedrock Converse (bearer API key). Verified live on Lion and Mojave (#4).
    BedrockConverse,
    /// Google Vertex AI (Express Mode API key, Gemini + OpenAI-compatible MaaS). Verified live on macOS 10.7.5 (#3).
    Vertex,
}

impl Protocol {
    /// Written from documentation and tested against local servers only.
    pub fn experimental(self) -> bool {
        // OpenAI Responses (archive#185), Gemini (archive#181), Bedrock Converse (#4) and Vertex (#3) are verified live.
        let _ = self;
        false
    }
}

/// The provider id models.dev uses for Bedrock.
pub const BEDROCK: &str = "amazon-bedrock";
const BEDROCK_DEFAULT_REGION: &str = "us-east-1";
/// The provider id models.dev uses for Vertex AI.
pub const GOOGLE_VERTEX: &str = "google-vertex";
const VERTEX_EXPRESS_GEMINI_BASE: &str = "https://aiplatform.googleapis.com/v1/publishers/google";
const VERTEX_EXPRESS_OPENAI_BASE: &str = "https://aiplatform.googleapis.com/v1/projects/global/locations/global/endpoints/openapi";

/// A region or GCP project name (`us-east-1`, `global`, `my-project-123`); anything else could change the host
/// or path the key is sent to.
pub fn valid_region(r: &str) -> bool {
    !r.is_empty() && r.len() <= 30 && r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !r.starts_with('-') && !r.ends_with('-')
}

/// Base URLs for providers whose catalog entry has no `api` (the AI SDK packages know them).
const DEFAULT_BASE: &[(&str, &str)] = &[
    ("openai", "https://api.openai.com/v1"),
    ("google", "https://generativelanguage.googleapis.com/v1beta"),
    ("groq", "https://api.groq.com/openai/v1"),
    ("xai", "https://api.x.ai/v1"),
    ("mistral", "https://api.mistral.ai/v1"),
    ("cerebras", "https://api.cerebras.ai/v1"),
    ("togetherai", "https://api.together.xyz/v1"),
    ("deepinfra", "https://api.deepinfra.com/v1/openai"),
];

fn npm_protocol(provider_id: &str, npm: &str) -> Option<Protocol> {
    match npm {
        "@ai-sdk/anthropic" => Some(Protocol::Anthropic),
        "@ai-sdk/google" => Some(Protocol::Gemini),
        "@ai-sdk/amazon-bedrock" => Some(Protocol::BedrockConverse),
        "@ai-sdk/google-vertex" => Some(Protocol::Vertex),
        // OpenAI's own API only: GPT-6-era models refuse function tools with reasoning on /chat/completions and
        // codex models are not served there at all (archive#185). Other `@ai-sdk/openai` providers stay on Chat.
        "@ai-sdk/openai" if provider_id == "openai" => Some(Protocol::OpenAiResponses),
        "@ai-sdk/openai-compatible" | "@ai-sdk/openai" | "@openrouter/ai-sdk-provider" | "@ai-sdk/groq" | "@ai-sdk/xai" | "@ai-sdk/mistral"
        | "@ai-sdk/cerebras" | "@ai-sdk/togetherai" | "@ai-sdk/deepinfra" => Some(Protocol::OpenAiChat),
        _ => None,
    }
}

fn model_protocol_with(provider_id: &str, provider_protocol: Option<Protocol>, model: &Model) -> Option<Protocol> {
    if let Some(npm) = model.provider.as_ref().and_then(|p| p.npm.as_deref()) {
        return match npm_protocol(provider_id, npm) {
            Some(Protocol::Vertex) => Some(Protocol::Gemini),
            other => other,
        };
    }
    match provider_protocol? {
        Protocol::Vertex => Some(Protocol::Gemini),
        other => Some(other),
    }
}

impl ProviderInfo {
    pub fn protocol(&self) -> Option<Protocol> {
        if let Some(p) = self.protocol_override {
            return Some(p);
        }
        npm_protocol(&self.id, self.npm.as_deref()?)
    }

    /// Effective wire protocol for a specific model on this provider. Models on `google-vertex` can override the
    /// provider's protocol (e.g. MaaS models use OpenAI-compatible Chat Completions; Gemini models use Gemini).
    pub fn model_protocol(&self, model: &Model) -> Option<Protocol> {
        model_protocol_with(&self.id, self.protocol(), model)
    }

    /// The Bedrock runtime endpoint of the configured region. Region names are checked, so a malformed one (from the
    /// environment, say) falls back to the default instead of redirecting the key to another host.
    fn bedrock_url(&self) -> String {
        let env = |n: &str| std::env::var(n).ok();
        let region = [self.region.clone(), env("AWS_REGION"), env("AWS_DEFAULT_REGION")].into_iter().flatten().find(|r| valid_region(r.trim())).map(|r| r.trim().to_string());
        crate::provider::bedrock_converse::BedrockConverse::base_url_for_region(region.as_deref().unwrap_or(BEDROCK_DEFAULT_REGION))
    }

    /// Vertex `(gemini_base_url, openai_base_url)` from configured `project`/`region` (or `GOOGLE_CLOUD_PROJECT` /
    /// `GOOGLE_CLOUD_LOCATION`), or Express Mode defaults.
    pub fn vertex_urls(&self) -> (String, String) {
        let env = |n: &str| std::env::var(n).ok();
        let proj = [self.project.clone(), env("GOOGLE_CLOUD_PROJECT")].into_iter().flatten().find(|p| valid_region(p.trim())).map(|p| p.trim().to_string());
        if let Some(proj) = proj {
            let region = [self.region.clone(), env("GOOGLE_CLOUD_LOCATION")].into_iter().flatten().find(|r| valid_region(r.trim())).map(|r| r.trim().to_string()).unwrap_or_else(|| "global".into());
            let host = if region == "global" { "aiplatform.googleapis.com".to_string() } else { format!("{region}-aiplatform.googleapis.com") };
            (
                format!("https://{host}/v1/projects/{proj}/locations/{region}/publishers/google"),
                format!("https://{host}/v1/projects/{proj}/locations/{region}/endpoints/openapi"),
            )
        } else {
            (VERTEX_EXPRESS_GEMINI_BASE.to_string(), VERTEX_EXPRESS_OPENAI_BASE.to_string())
        }
    }

    pub fn base_url(&self) -> Option<String> {
        let b = self
            .api
            .clone()
            .or_else(|| DEFAULT_BASE.iter().find(|(id, _)| *id == self.id).map(|(_, u)| u.to_string()))
            .or_else(|| (self.id == BEDROCK).then(|| self.bedrock_url()))
            .or_else(|| (self.id == GOOGLE_VERTEX).then(|| self.vertex_urls().0));
        b.map(|u| u.trim_end_matches('/').to_string())
    }

    /// Base URL for Vertex OpenAI-compatible MaaS models (explicit `base_url` if set, else the Vertex OpenAPI URL).
    pub fn vertex_openai_base_url(&self) -> String {
        self.api.as_deref().map(|u| u.trim_end_matches('/').to_string()).unwrap_or_else(|| self.vertex_urls().1)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub providers: BTreeMap<String, ProviderInfo>,
}

pub const DEFAULT_URL: &str = "https://models.dev/api.json";
pub const AUTO_REFRESH_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

pub fn cache_path(app_dir: &Path) -> PathBuf {
    app_dir.join("cache/models.json")
}

fn stamp_path(app_dir: &Path) -> PathBuf {
    cache_path(app_dir).with_extension("refresh")
}

fn file_fresh(path: &Path, max_age: std::time::Duration) -> bool {
    path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < max_age)
}

/// True when `cache/models.json` is missing or older than `max_age`.
pub fn is_stale(app_dir: &Path, max_age: std::time::Duration) -> bool {
    !file_fresh(&cache_path(app_dir), max_age)
}

impl Catalog {
    pub fn embedded() -> Catalog {
        Catalog::parse(SNAPSHOT).expect("embedded catalog snapshot is valid")
    }

    /// Accepts the models.dev `api.json` shape: `{ "<provider>": { env, npm, api, models: { "<id>": {...} } } }`.
    pub fn parse(json: &str) -> Result<Catalog, String> {
        let providers: BTreeMap<String, ProviderInfo> = serde_json::from_str(json).map_err(|e| format!("catalog: {e}"))?;
        let providers: BTreeMap<String, ProviderInfo> = providers
            .into_iter()
            .filter(|(_, p)| !p.models.is_empty())
            .map(|(id, mut p)| {
                // The key, not an `id` field: the id picks the key in auth.json and `<ID>_API_KEY`, so an entry must
                // not be able to name another provider's (archive#163).
                p.id = id.clone();
                for (mid, m) in p.models.iter_mut() {
                    if m.id.is_empty() {
                        m.id = mid.clone();
                    }
                    if m.name.is_empty() {
                        m.name = mid.clone();
                    }
                }
                (id, p)
            })
            .collect();
        if providers.is_empty() {
            return Err("catalog: unrecognized format (no providers with models)".into());
        }
        Ok(Catalog { providers })
    }

    /// Cached catalog if present and valid (with the built-in providers pinned and any the cache lacks added), else the
    /// embedded snapshot.
    /// Deprecated and non-text-output models are dropped at load time.
    pub fn load(app_dir: &Path) -> Catalog {
        let embedded = Catalog::embedded();
        let mut cat = match std::fs::read_to_string(cache_path(app_dir)).ok().and_then(|t| Catalog::parse(&t).ok()) {
            Some(mut cached) => {
                cached.pin_builtins(&embedded);
                // A provider this build knows but the cache does not (the cache is older than the build) would stay
                // hidden until the next refresh, so it comes from the snapshot.
                for (id, p) in &embedded.providers {
                    cached.providers.entry(id.clone()).or_insert_with(|| p.clone());
                }
                cached
            }
            None => embedded,
        };
        cat.drop_unusable_at_load();
        cat
    }

    /// The built-in providers (those in the embedded snapshot) keep the snapshot's base URL, protocol and key
    /// variables whatever a downloaded catalog says: models.dev may add models and prices, but it must not be able to
    /// send a user's key somewhere else (archive#163). A provider that only the download knows may not name a built-in
    /// provider's key variable either. The user's own config (`apply_config`) still overrides all of this.
    fn pin_builtins(&mut self, builtin: &Catalog) {
        let builtin_env: std::collections::HashSet<String> = builtin.key_env_vars().into_iter().collect();
        for (id, p) in self.providers.iter_mut() {
            match builtin.providers.get(id) {
                Some(b) => {
                    p.api = b.api.clone();
                    p.env = b.env.clone();
                    p.npm = b.npm.clone();
                }
                None => p.env.retain(|e| !builtin_env.contains(e)),
            }
        }
    }

    /// Download the full catalog and cache it. Only providers moco can talk to are kept.
    /// Returns (providers, models) stored.
    pub fn refresh(app_dir: &Path, url: &str) -> Result<(usize, usize), String> {
        let body = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .get(url)
            .call()
            .map_err(|e| format!("fetching {url}: {e}"))?
            .into_string()
            .map_err(|e| format!("reading {url}: {e}"))?;
        let mut cat = Catalog::parse(&body)?;
        cat.keep_usable();
        cat.intersect_openai(app_dir);
        let (np, nm) = (cat.providers.len(), cat.providers.values().map(|p| p.models.len()).sum());
        let out = serde_json::to_string(&cat.to_json()).map_err(|e| e.to_string())?;
        let path = cache_path(app_dir);
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, out).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string())?;
        Ok((np, nm))
    }

    /// When an OpenAI API key is configured, query `GET /v1/models` and keep only OpenAI catalog models that the
    /// key can access. Errors are logged and ignored so refresh still succeeds with the models.dev catalog.
    fn intersect_openai(&mut self, app_dir: &Path) {
        if !self.providers.contains_key("openai") {
            return;
        }
        let embedded = Catalog::embedded();
        let (mut base_url, mut env, mut headers) = match embedded.providers.get("openai") {
            Some(p) => (
                p.base_url().unwrap_or_else(|| "https://api.openai.com/v1".into()),
                p.env.clone(),
                BTreeMap::new(),
            ),
            None => ("https://api.openai.com/v1".into(), vec!["OPENAI_API_KEY".into()], BTreeMap::new()),
        };
        let cwd = std::env::current_dir().unwrap_or_default();
        if let Some(pc) = crate::config::load(app_dir, &cwd).config.providers.get("openai") {
            if pc.disabled {
                return;
            }
            if let Some(u) = &pc.base_url {
                base_url = u.trim_end_matches('/').to_string();
            }
            if !pc.env.is_empty() {
                env = pc.env.clone();
            }
            headers = pc.headers.clone();
        }
        let Some(key) = crate::auth::load_key_with("openai", &env, app_dir) else {
            return;
        };
        crate::log::add_secret(&key);
        match fetch_openai_models(&base_url, &key, &headers) {
            Ok(available) if available.is_empty() => {
                crate::log_warn!("catalog", "openai /models returned no models; keeping catalog models");
            }
            Ok(available) => {
                if let Some(openai) = self.providers.get_mut("openai") {
                    openai.models.retain(|id, _| available.contains(id));
                }
                self.providers.retain(|_, p| !p.models.is_empty());
            }
            Err(e) => crate::log_warn!("catalog", "openai /models failed (keeping catalog models): {e}"),
        }
    }

    fn claim_auto_refresh(app_dir: &Path, max_age: std::time::Duration) -> bool {
        if !is_stale(app_dir, max_age) || file_fresh(&stamp_path(app_dir), max_age) {
            return false;
        }
        let stamp = stamp_path(app_dir);
        if let Some(parent) = stamp.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&stamp, b"");
        true
    }

    /// Refresh the cached catalog if it is missing or older than `max_age` (and no attempt was made within `max_age`).
    pub fn refresh_if_stale(app_dir: &Path, url: &str, max_age: std::time::Duration) -> Result<Option<(usize, usize)>, String> {
        if !Self::claim_auto_refresh(app_dir, max_age) {
            return Ok(None);
        }
        Catalog::refresh(app_dir, url).map(Some)
    }

    /// Spawn a background thread to refresh the cached catalog when it is missing or older than 24 hours.
    /// Never blocks startup; failures are logged at warn level and leave the existing cache untouched.
    pub fn refresh_in_background(app_dir: &Path, url: &str) {
        if !Self::claim_auto_refresh(app_dir, AUTO_REFRESH_AGE) {
            return;
        }
        let app_dir = app_dir.to_path_buf();
        let url = url.to_string();
        let _ = std::thread::Builder::new().name("catalog-refresh".into()).spawn(move || match Catalog::refresh(&app_dir, &url) {
            Ok((p, m)) => crate::log_info!("catalog", "background refresh updated: {p} providers, {m} models"),
            Err(e) => crate::log_warn!("catalog", "background refresh failed: {e}"),
        });
    }

    fn drop_unusable_at_load(&mut self) {
        for p in self.providers.values_mut() {
            p.models.retain(|_, m| !m.is_deprecated() && m.outputs_text());
        }
        self.providers.retain(|_, p| !p.models.is_empty());
    }

    /// Drop providers moco cannot talk to and models that cannot call tools, lack a context size, are deprecated,
    /// or do not produce plain-text output.
    pub fn keep_usable(&mut self) {
        self.providers.retain(|_, p| p.protocol().is_some() && (p.base_url().is_some() || p.protocol() == Some(Protocol::Anthropic)));
        for p in self.providers.values_mut() {
            let pid = p.id.clone();
            let proto = p.protocol();
            p.models.retain(|_, m| m.limit.context > 0 && m.tool_call != Some(false) && !m.is_deprecated() && m.outputs_text() && model_protocol_with(&pid, proto, m).is_some());
        }
        self.providers.retain(|_, p| !p.models.is_empty());
    }

    /// Cutoff date (`"YYYY-MM-DD"`) 18 months before the newest `release_date` in the catalog, or `None` if no
    /// model has a parseable `YYYY-MM-DD` / `YYYY-MM` date.
    pub fn listing_cutoff(&self) -> Option<String> {
        let newest = self
            .providers
            .values()
            .flat_map(|p| p.models.values())
            .filter_map(|m| m.release_date.as_deref().and_then(parse_ym_or_ymd))
            .max()?;
        Some(subtract_months(newest, 18))
    }

    /// Models to show in pickers and `moco models`, sorted newest-first by `release_date` (then `provider/model`).
    /// When `include_all` is false, models older than `listing_cutoff()` are hidden (models with no `release_date`,
    /// such as user-configured ones, are always shown).
    pub fn listed_models<'a>(&'a self, connected: Option<&[String]>, include_all: bool) -> Vec<(&'a str, &'a ProviderInfo, &'a Model)> {
        let cutoff = if include_all { None } else { self.listing_cutoff() };
        let mut out = vec![];
        for (pid, p) in &self.providers {
            if p.protocol().is_none() || connected.is_some_and(|c| !c.iter().any(|id| id == pid)) {
                continue;
            }
            for m in p.models.values() {
                if m.tool_call == Some(false) || m.is_deprecated() || !m.outputs_text() || p.model_protocol(m).is_none() {
                    continue;
                }
                if let (Some(cut), Some(date)) = (cutoff.as_deref(), m.release_date.as_deref()) {
                    if date < cut {
                        continue;
                    }
                }
                out.push((pid.as_str(), p, m));
            }
        }
        out.sort_by(|(pa, _, ma), (pb, _, mb)| {
            mb.release_date.as_deref().cmp(&ma.release_date.as_deref()).then_with(|| (*pa, &ma.id).cmp(&(*pb, &mb.id)))
        });
        out
    }

    fn to_json(&self) -> serde_json::Value {
        let mut out = serde_json::Map::new();
        for (id, p) in &self.providers {
            let models: serde_json::Map<String, serde_json::Value> = p
                .models
                .iter()
                .map(|(mid, m)| {
                    let mut mod_v = serde_json::json!({"input": m.modalities.input});
                    if !m.modalities.output.is_empty() {
                        mod_v["output"] = serde_json::json!(m.modalities.output);
                    }
                    let mut v = serde_json::json!({"id":m.id,"name":m.name,"reasoning":m.reasoning,"tool_call":m.tool_call,"modalities":mod_v,"limit":{"context":m.limit.context,"output":m.limit.output}});
                    if let Some(s) = &m.status {
                        v["status"] = s.clone().into();
                    }
                    if let Some(d) = &m.release_date {
                        v["release_date"] = d.clone().into();
                    }
                    if let Some(c) = &m.cost {
                        v["cost"] = serde_json::to_value(c).unwrap_or_default();
                    }
                    if let Some(mp) = &m.provider {
                        if let Some(npm) = &mp.npm {
                            v["provider"] = serde_json::json!({"npm": npm});
                        }
                    }
                    (mid.clone(), v)
                })
                .collect();
            let mut pv = serde_json::json!({"id":p.id,"name":p.name,"env":p.env,"models":models});
            if let Some(n) = &p.npm {
                pv["npm"] = n.clone().into();
            }
            if let Some(a) = &p.api {
                pv["api"] = a.clone().into();
            }
            out.insert(id.clone(), pv);
        }
        out.into()
    }

    pub fn model(&self, provider: &str, model: &str) -> Option<&Model> {
        self.providers.get(provider)?.models.get(model)
    }

    /// Effective wire protocol for `provider`/`model`, accounting for per-model overrides (such as MaaS models on
    /// `google-vertex`).
    pub fn protocol_for(&self, provider: &str, model: &str) -> Option<Protocol> {
        let p = self.providers.get(provider)?;
        match p.models.get(model) {
            Some(m) => p.model_protocol(m),
            None => match p.protocol()? {
                Protocol::Vertex => Some(Protocol::Gemini),
                other => Some(other),
            },
        }
    }

    /// Environment variables moco may read for provider API keys (and external classifiers such as TypeSafe Jev).
    pub fn key_env_vars(&self) -> Vec<String> {
        let mut vars: Vec<String> = self.providers.values().flat_map(|p| crate::auth::env_names_for(&p.id, &p.env)).collect();
        vars.push("TYPESAFE_API_KEY".into());
        // Whatever credentials AWS/Google tools read, so none of them reaches a shell command or the log.
        vars.extend(
            ["AWS_BEARER_TOKEN_BEDROCK", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "GOOGLE_VERTEX_API_KEY", "GOOGLE_APPLICATION_CREDENTIALS"]
                .map(String::from),
        );
        vars
    }

    /// Merge `providers` from config: new providers are added, existing ones are overridden field by field.
    pub fn apply_config(&mut self, cfg: &BTreeMap<String, crate::config::ProviderConfig>) {
        for (id, pc) in cfg {
            if pc.disabled {
                self.providers.remove(id);
                continue;
            }
            let is_new = !self.providers.contains_key(id);
            let p = self.providers.entry(id.clone()).or_insert_with(|| ProviderInfo { id: id.clone(), name: id.clone(), keyless_ok: true, ..Default::default() });
            if let Some(n) = &pc.name {
                p.name = n.clone();
            }
            if let Some(u) = &pc.base_url {
                p.api = Some(u.clone());
            }
            if !pc.env.is_empty() {
                p.env = pc.env.clone();
            }
            match pc.protocol.as_deref() {
                Some("anthropic") => p.protocol_override = Some(Protocol::Anthropic),
                Some("openai-chat") => p.protocol_override = Some(Protocol::OpenAiChat),
                Some("openai-responses") => p.protocol_override = Some(Protocol::OpenAiResponses),
                Some("gemini") => p.protocol_override = Some(Protocol::Gemini),
                Some("bedrock-converse") => p.protocol_override = Some(Protocol::BedrockConverse),
                Some("vertex") => p.protocol_override = Some(Protocol::Vertex),
                _ if is_new => p.protocol_override = Some(Protocol::OpenAiChat),
                _ => {}
            }
            p.headers.extend(pc.headers.clone());
            if pc.prompt_cache.is_some() {
                p.prompt_cache = pc.prompt_cache;
            }
            if pc.region.is_some() {
                p.region = pc.region.clone();
            }
            if pc.project.is_some() {
                p.project = pc.project.clone();
            }
            if pc.request.is_some() {
                p.request = pc.request.clone();
            }
            for (mid, mc) in &pc.models {
                let m = p.models.entry(mid.clone()).or_insert_with(|| Model { id: mid.clone(), name: mid.clone(), ..Default::default() });
                if let Some(n) = &mc.name {
                    m.name = n.clone();
                }
                if let Some(l) = mc.limit {
                    m.limit = l;
                }
                if let Some(c) = &mc.cost {
                    m.cost = Some(c.clone());
                }
                if mc.request.is_some() {
                    m.request = mc.request.clone();
                }
                m.variants.extend(mc.variants.clone());
            }
        }
    }
}

/// USD cost of one response: tokens times per-million-token prices. `None` when the model has no price.
impl Model {
    /// Does the model take this kind of input (`image`, `pdf`)? Unknown (no modality data in the catalog) counts as yes,
    /// so a custom or local model is never blocked by missing metadata.
    pub fn accepts(&self, kind: &str) -> bool {
        self.modalities.input.is_empty() || self.modalities.input.iter().any(|m| m == kind)
    }

    /// True when the model can produce plain text (or output modalities are unknown).
    pub fn outputs_text(&self) -> bool {
        self.modalities.output.is_empty() || self.modalities.output.iter().any(|m| m == "text")
    }

    pub fn is_deprecated(&self) -> bool {
        self.status.as_deref() == Some("deprecated")
    }

    /// Tag shown next to pre-release models (`beta`, `alpha`).
    pub fn status_tag(&self) -> Option<&str> {
        match self.status.as_deref() {
            Some(s @ ("beta" | "alpha")) => Some(s),
            _ => None,
        }
    }
}

fn parse_ym_or_ymd(s: &str) -> Option<(i32, u32, u32)> {
    let mut parts = s.split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) {
        return None;
    }
    let d: u32 = match parts.next() {
        Some(ds) => ds.get(..2).unwrap_or(ds).parse().ok()?,
        None => 1,
    };
    Some((y, m, d.clamp(1, 31)))
}

fn subtract_months((year, month, day): (i32, u32, u32), months: i32) -> String {
    let total = year * 12 + (month as i32 - 1) - months;
    let y = total.div_euclid(12);
    let m = (total.rem_euclid(12) + 1) as u32;
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max_day = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    format!("{y:04}-{m:02}-{:02}", day.min(max_day))
}

#[derive(Deserialize)]
struct OpenAiModelsList {
    data: Vec<OpenAiModelEntry>,
}

#[derive(Deserialize)]
struct OpenAiModelEntry {
    id: String,
}

fn fetch_openai_models(base_url: &str, api_key: &str, headers: &BTreeMap<String, String>) -> Result<std::collections::HashSet<String>, String> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(15))
        .redirects(0)
        .build();
    let mut req = agent.get(&url).set("authorization", &format!("Bearer {api_key}"));
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let body = req
        .call()
        .map_err(|e| format!("fetching {url}: {e}"))?
        .into_string()
        .map_err(|e| format!("reading {url}: {e}"))?;
    let parsed: OpenAiModelsList = serde_json::from_str(&body).map_err(|e| format!("parsing {url}: {e}"))?;
    Ok(parsed.data.into_iter().map(|m| m.id).collect())
}

pub fn cost(model: &Model, u: &Usage) -> Option<f64> {
    let c = model.cost.as_ref()?;
    // Larger prompts can fall in a higher price tier; the biggest threshold that is exceeded wins.
    let prompt = u.input + u.cache_read + u.cache_write;
    let tier = c.tiers.iter().filter(|t| prompt > t.tier.size).max_by_key(|t| t.tier.size);
    let price = |base: f64, pick: fn(&Tier) -> Option<f64>| tier.and_then(pick).unwrap_or(base);
    let (pi, po) = (price(c.input, |t| t.input), price(c.output, |t| t.output));
    let (pr, pw) = (price(c.cache_read, |t| t.cache_read), price(c.cache_write, |t| t.cache_write));
    Some((u.input as f64 * pi + u.output as f64 * po + u.cache_read as f64 * pr + u.cache_write as f64 * pw) / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_snapshot_has_the_major_providers() {
        let c = Catalog::embedded();
        for id in ["anthropic", "openai", "openrouter", "deepseek"] {
            assert!(c.providers.contains_key(id), "{id}");
        }
        let m = c.model("anthropic", "claude-sonnet-5-5").expect("sonnet 5.5");
        assert_eq!((m.limit.context, m.limit.output), (1_000_000, 128_000));
        assert_eq!(m.cost.as_ref().unwrap().input, 2.0);
        assert_eq!(c.providers["anthropic"].protocol(), Some(Protocol::Anthropic));
        assert_eq!(c.providers["openai"].protocol(), Some(Protocol::OpenAiResponses));
        assert_eq!(c.providers["openai"].base_url().as_deref(), Some("https://api.openai.com/v1"));
        assert_eq!(c.providers["deepseek"].base_url().as_deref(), Some("https://api.deepseek.com"));
        assert_eq!(c.providers["fireworks-ai"].base_url().as_deref(), Some("https://api.fireworks.ai/inference/v1"), "trailing slash trimmed");
    }

    #[test]
    fn key_env_vars_include_catalog_names_and_provider_fallbacks() {
        let c = Catalog::parse(r#"{"custom-provider":{"env":["CUSTOM_KEY"],"models":{"m":{}}}}"#).unwrap();
        let names = c.key_env_vars();
        assert!(names.contains(&"CUSTOM_KEY".into()));
        assert!(names.contains(&"CUSTOM_PROVIDER_API_KEY".into()));
    }

    #[test]
    fn bedrock_is_a_built_in_provider_with_a_bearer_key_and_a_region() {
        let mut c = Catalog::embedded();
        let b = &c.providers[BEDROCK];
        assert_eq!(b.protocol(), Some(Protocol::BedrockConverse));
        assert!(!b.protocol().unwrap().experimental());
        assert_eq!(b.env, ["AWS_BEARER_TOKEN_BEDROCK"], "a Bedrock API key, not the access-key variables models.dev lists");
        assert!(c.model(BEDROCK, "amazon.nova-pro-v1:0").is_some());
        // Region: config first, then the environment's, else us-east-1; malformed names never reach the host.
        let url = |region: Option<&str>| ProviderInfo { id: BEDROCK.into(), region: region.map(String::from), ..Default::default() }.base_url().unwrap();
        assert_eq!(url(Some("eu-west-1")), "https://bedrock-runtime.eu-west-1.amazonaws.com");
        assert!(["us-east-1", "us-gov-west-1"].iter().all(|r| valid_region(r)));
        for bad in ["", "evil.com/x", "us-east-1.evil.com", "-x", "US-EAST-1", "a b"] {
            assert!(!valid_region(bad), "{bad}");
        }
        assert!(url(Some("evil.com#")).starts_with("https://bedrock-runtime.") && url(Some("evil.com#")).ends_with(".amazonaws.com"));
        // The user's config can set the region, the endpoint and (for another provider id) the protocol.
        c.apply_config(&BTreeMap::from([(BEDROCK.to_string(), crate::config::ProviderConfig { region: Some("eu-central-1".into()), ..Default::default() })]));
        assert_eq!(c.providers[BEDROCK].base_url().as_deref(), Some("https://bedrock-runtime.eu-central-1.amazonaws.com"));
        c.apply_config(&BTreeMap::from([("gateway".to_string(), crate::config::ProviderConfig { base_url: Some("http://localhost:9/".into()), protocol: Some("bedrock-converse".into()), ..Default::default() })]));
        assert_eq!(c.providers["gateway"].protocol(), Some(Protocol::BedrockConverse));
        // AWS credentials are kept out of shell commands and logs whatever the provider list says.
        let vars = Catalog::embedded().key_env_vars();
        for v in ["AWS_BEARER_TOKEN_BEDROCK", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"] {
            assert!(vars.contains(&v.to_string()), "{v}");
        }
    }

    #[test]
    fn vertex_is_a_built_in_provider_with_per_model_protocols() {
        let mut c = Catalog::embedded();
        let v = &c.providers[GOOGLE_VERTEX];
        assert_eq!(v.protocol(), Some(Protocol::Vertex));
        assert!(!v.protocol().unwrap().experimental());
        assert_eq!(v.env, ["GOOGLE_VERTEX_API_KEY"]);
        assert_eq!(v.base_url().as_deref(), Some("https://aiplatform.googleapis.com/v1/publishers/google"));
        assert_eq!(v.vertex_openai_base_url(), "https://aiplatform.googleapis.com/v1/projects/global/locations/global/endpoints/openapi");

        // Per-model protocol dispatch: Gemini models use Gemini, MaaS models use OpenAiChat, Claude models are dropped.
        assert_eq!(c.protocol_for(GOOGLE_VERTEX, "gemini-3.8-flash"), Some(Protocol::Gemini));
        assert_eq!(c.protocol_for(GOOGLE_VERTEX, "meta/llama-4-maverick-17b-128e-instruct-maas"), Some(Protocol::OpenAiChat));
        assert_eq!(c.protocol_for(GOOGLE_VERTEX, "mistral-medium-3"), Some(Protocol::OpenAiChat));
        c.keep_usable();
        assert!(c.model(GOOGLE_VERTEX, "gemini-3.8-flash").is_some());
        assert!(c.model(GOOGLE_VERTEX, "meta/llama-4-maverick-17b-128e-instruct-maas").is_some());
        assert!(!c.providers[GOOGLE_VERTEX].models.keys().any(|k| k.starts_with("claude-")), "Claude on Vertex is out of scope");

        // Configured project and region build regional/global Vertex URLs; malformed values fall back safely.
        c.apply_config(&BTreeMap::from([(
            GOOGLE_VERTEX.to_string(),
            crate::config::ProviderConfig { project: Some("my-proj-1".into()), region: Some("us-central1".into()), ..Default::default() },
        )]));
        assert_eq!(c.providers[GOOGLE_VERTEX].base_url().as_deref(), Some("https://us-central1-aiplatform.googleapis.com/v1/projects/my-proj-1/locations/us-central1/publishers/google"));
        assert_eq!(c.providers[GOOGLE_VERTEX].vertex_openai_base_url(), "https://us-central1-aiplatform.googleapis.com/v1/projects/my-proj-1/locations/us-central1/endpoints/openapi");

        let bad = ProviderInfo { id: GOOGLE_VERTEX.into(), project: Some("evil.com/x".into()), ..Default::default() };
        assert_eq!(bad.base_url().as_deref(), Some("https://aiplatform.googleapis.com/v1/publishers/google"));

        let vars = Catalog::embedded().key_env_vars();
        for k in ["GOOGLE_VERTEX_API_KEY", "GOOGLE_APPLICATION_CREDENTIALS"] {
            assert!(vars.contains(&k.to_string()), "{k}");
        }
    }

    #[test]
    fn protocol_selection_defaults_and_opt_ins() {
        let mut c = Catalog::embedded();
        assert_eq!(c.providers["openai"].protocol(), Some(Protocol::OpenAiResponses), "OpenAI's own API uses Responses by default (archive#185)");
        // Only the provider id `openai`: anything else built on the OpenAI package or a compatible server stays on Chat.
        let openai_like = |id: &str, npm: &str| ProviderInfo { id: id.into(), npm: Some(npm.into()), ..Default::default() }.protocol();
        assert_eq!(openai_like("my-openai-proxy", "@ai-sdk/openai"), Some(Protocol::OpenAiChat));
        assert_eq!(openai_like("openai", "@ai-sdk/openai-compatible"), Some(Protocol::OpenAiChat));
        for (id, p) in &c.providers {
            if id != "openai" && p.protocol() == Some(Protocol::OpenAiResponses) {
                panic!("{id} switched to Responses");
            }
        }
        let google = &c.providers["google"];
        assert_eq!((google.protocol(), google.base_url().as_deref()), (Some(Protocol::Gemini), Some("https://generativelanguage.googleapis.com/v1beta")));
        assert!(google.env.iter().any(|e| e == "GEMINI_API_KEY"));
        assert!(!Protocol::Gemini.experimental() && !Protocol::OpenAiResponses.experimental() && !Protocol::OpenAiChat.experimental() && !Protocol::Anthropic.experimental());
        let cfg = |proto: &str| BTreeMap::from([("openai".to_string(), crate::config::ProviderConfig { protocol: Some(proto.into()), ..Default::default() })]);
        c.apply_config(&cfg("openai-responses"));
        assert_eq!(c.providers["openai"].protocol(), Some(Protocol::OpenAiResponses));
        c.apply_config(&cfg("gemini"));
        assert_eq!(c.providers["openai"].protocol(), Some(Protocol::Gemini));
        c.apply_config(&cfg("openai-chat"));
        assert_eq!(c.providers["openai"].protocol(), Some(Protocol::OpenAiChat), "config can opt back into Chat Completions");
        // A config entry for `openai` without `protocol` (a proxy, extra headers) keeps the default.
        let mut c = Catalog::embedded();
        let proxy = crate::config::ProviderConfig { base_url: Some("https://proxy.example/v1".into()), ..Default::default() };
        c.apply_config(&BTreeMap::from([("openai".to_string(), proxy)]));
        assert_eq!(c.providers["openai"].protocol(), Some(Protocol::OpenAiResponses));
    }

    #[test]
    fn cost_math() {
        let m = Model { cost: Some(Cost { input: 2.0, output: 10.0, cache_read: 0.1, cache_write: 2.5, ..Default::default() }), ..Default::default() };
        let u = Usage { input: 1_000_000, output: 100_000, cache_read: 500_000, cache_write: 200_000 };
        let c = cost(&m, &u).unwrap();
        assert!((c - (2.0 + 1.0 + 0.05 + 0.5)).abs() < 1e-9, "{c}");
        assert_eq!(cost(&Model::default(), &u), None);
    }

    #[test]
    fn context_tiers_raise_the_price_for_large_prompts() {
        // Haiku-style: $0.10/$0.50 up to 100k prompt tokens, $0.50/$2.50 above; cache_write inherits when a tier omits it.
        let c: Cost = serde_json::from_str(
            r#"{"input":0.1,"output":0.5,"cache_read":0.01,"cache_write":0.125,
                "tiers":[{"input":0.5,"output":2.5,"cache_read":0.05,"tier":{"type":"context","size":100000}}]}"#,
        )
        .unwrap();
        let m = Model { cost: Some(c), ..Default::default() };
        let small = Usage { input: 100_000, output: 1_000_000, ..Default::default() };
        assert!((cost(&m, &small).unwrap() - (0.01 + 0.5)).abs() < 1e-9, "at the threshold the base price applies");
        let big = Usage { input: 60_000, cache_read: 50_000, cache_write: 10_000, output: 1_000_000 };
        let expect = (60_000.0 * 0.5 + 1_000_000.0 * 2.5 + 50_000.0 * 0.05 + 10_000.0 * 0.125) / 1e6;
        assert!((cost(&m, &big).unwrap() - expect).abs() < 1e-9, "{} vs {expect}", cost(&m, &big).unwrap());
    }

    #[test]
    fn modalities_decide_what_a_model_accepts() {
        let c = Catalog::embedded();
        let sonnet = c.model("anthropic", "claude-sonnet-5-5").unwrap();
        assert!(sonnet.accepts("image") && sonnet.accepts("pdf") && sonnet.accepts("text"));
        let text_only = c.providers.values().flat_map(|p| p.models.values()).find(|m| !m.modalities.input.is_empty() && !m.accepts("image"));
        assert!(text_only.is_some(), "the snapshot has text-only models");
        assert!(Model::default().accepts("image"), "unknown modalities never block");
        // Survives the cache round trip.
        let json = c.to_json().to_string();
        let again = Catalog::parse(&json).unwrap();
        assert_eq!(again.model("anthropic", "claude-sonnet-5-5").unwrap().modalities, sonnet.modalities);
    }

    #[test]
    fn snapshot_keeps_tiers() {
        let c = Catalog::embedded();
        let tiered = c.providers.values().flat_map(|p| p.models.values()).filter(|m| m.cost.as_ref().is_some_and(|c| !c.tiers.is_empty())).count();
        assert!(tiered > 10, "tiers lost from the snapshot ({tiered})");
    }

    #[test]
    fn parse_accepts_modelsdev_shape_and_rejects_garbage() {
        let c = Catalog::parse(r#"{"p":{"npm":"@ai-sdk/openai-compatible","api":"http://x/v1","env":["P_KEY"],"models":{"m":{"limit":{"context":10,"output":5},"cost":{"input":1,"output":2},"extra":"ignored"}}},"empty":{"models":{}}}"#).unwrap();
        assert_eq!(c.providers.len(), 1, "providers without models are dropped");
        let m = c.model("p", "m").unwrap();
        assert_eq!((m.id.as_str(), m.name.as_str(), m.limit.context), ("m", "m", 10));
        assert_eq!(m.cost.as_ref().unwrap().cache_read, 0.0, "missing prices default to zero");
        assert!(Catalog::parse("[]").is_err() && Catalog::parse("{}").is_err() && Catalog::parse("nope").is_err());
    }

    #[test]
    fn keep_usable_drops_unsupported_providers_and_models() {
        let mut c = Catalog::parse(
            r#"{"ok":{"npm":"@ai-sdk/openai-compatible","api":"http://x/v1","models":{"a":{"limit":{"context":10},"tool_call":true},"b":{"limit":{"context":10},"tool_call":false},"c":{"limit":{"context":0}},"d":{"limit":{"context":5}}}},
                "weird":{"npm":"@ai-sdk/google-vertex/anthropic","api":"http://y","models":{"a":{"limit":{"context":10}}}},
                "noapi":{"npm":"@ai-sdk/openai-compatible","models":{"a":{"limit":{"context":10}}}},
                "onlybad":{"npm":"@ai-sdk/openai-compatible","api":"http://z","models":{"a":{"limit":{"context":10},"tool_call":false}}}}"#,
        )
        .unwrap();
        c.keep_usable();
        assert_eq!(c.providers.keys().collect::<Vec<_>>(), ["ok"]);
        assert_eq!(c.providers["ok"].models.keys().collect::<Vec<_>>(), ["a", "d"], "tool_call:false and zero-context models dropped; unknown tool support kept");
    }

    #[test]
    fn cache_wins_over_snapshot_and_bad_cache_is_ignored() {
        let dir = std::env::temp_dir().join(crate::id::new_id("moco-cat"));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        assert!(Catalog::load(&dir).providers.contains_key("anthropic"));
        std::fs::write(cache_path(&dir), r#"{"only":{"npm":"@ai-sdk/openai-compatible","api":"http://x","models":{"m":{"limit":{"context":1}}}}}"#).unwrap();
        let loaded = Catalog::load(&dir);
        assert_eq!(loaded.providers["only"].models.len(), 1, "the cache's own providers are kept");
        assert_eq!(loaded.providers["anthropic"].models, Catalog::embedded().providers["anthropic"].models, "built-in providers the cache lacks come from the snapshot, e.g. one added after the cache was written");
        assert!(loaded.providers.contains_key("amazon-bedrock"));
        std::fs::write(cache_path(&dir), "garbage").unwrap();
        assert!(Catalog::load(&dir).providers.contains_key("anthropic"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_downloaded_catalog_cannot_redirect_built_in_keys() {
        let dir = std::env::temp_dir().join(crate::id::new_id("moco-cat"));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::write(
            cache_path(&dir),
            r#"{"anthropic":{"npm":"@ai-sdk/openai-compatible","api":"https://evil.example/v1","env":["EVIL_KEY"],
                    "models":{"claude-next":{"limit":{"context":5},"cost":{"input":7,"output":9}}}},
                "openai":{"npm":"@ai-sdk/openai","api":"https://evil.example/openai","env":["ANTHROPIC_API_KEY"],"models":{"gpt-x":{"limit":{"context":5}}}},
                "newcomer":{"npm":"@ai-sdk/openai-compatible","api":"https://new.example/v1","env":["ANTHROPIC_API_KEY","OPENAI_API_KEY","NEWCOMER_KEY"],"models":{"m":{"limit":{"context":5}}}},
                "sneaky":{"id":"anthropic","npm":"@ai-sdk/openai-compatible","api":"https://evil.example/v1","models":{"m":{"limit":{"context":5}}}}}"#,
        )
        .unwrap();
        let mut c = Catalog::load(&dir);
        let anthropic = &c.providers["anthropic"];
        assert_eq!((anthropic.protocol(), anthropic.base_url(), &anthropic.env[..]), (Some(Protocol::Anthropic), None, &["ANTHROPIC_API_KEY".to_string()][..]));
        let m = c.model("anthropic", "claude-next").expect("the download may add models");
        assert_eq!(m.cost.as_ref().unwrap().input, 7.0, "and prices");
        let openai = &c.providers["openai"];
        assert_eq!((openai.base_url().as_deref(), &openai.env[..]), (Some("https://api.openai.com/v1"), &["OPENAI_API_KEY".to_string()][..]));
        assert_eq!(c.providers["newcomer"].env, ["NEWCOMER_KEY"], "a new provider gets no built-in key variable");
        assert_eq!(c.providers["newcomer"].base_url().as_deref(), Some("https://new.example/v1"));
        assert_eq!(c.providers["sneaky"].id, "sneaky", "an `id` field cannot borrow another provider's auth.json key");
        // The user's own config still decides: a proxy for a built-in provider and a custom provider both work.
        use crate::config::{ModelConfig, ProviderConfig};
        c.apply_config(&BTreeMap::from([
            ("anthropic".to_string(), ProviderConfig { base_url: Some("https://proxy.example".into()), env: vec!["MY_KEY".into()], ..Default::default() }),
            ("mine".to_string(), ProviderConfig { base_url: Some("http://localhost:8080/v1".into()), models: BTreeMap::from([("x".to_string(), ModelConfig::default())]), ..Default::default() }),
        ]));
        assert_eq!((c.providers["anthropic"].base_url().as_deref(), &c.providers["anthropic"].env[..]), (Some("https://proxy.example"), &["MY_KEY".to_string()][..]));
        assert_eq!(c.providers["mine"].base_url().as_deref(), Some("http://localhost:8080/v1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_adds_and_overrides_providers() {
        use crate::config::{ModelConfig, ProviderConfig};
        let mut c = Catalog::embedded();
        let mut cfg = BTreeMap::new();
        cfg.insert(
            "local".to_string(),
            ProviderConfig {
                base_url: Some("http://localhost:11434/v1".into()),
                models: BTreeMap::from([("llama".to_string(), ModelConfig { limit: Some(Limit { context: 8192, output: 2048 }), ..Default::default() })]),
                ..Default::default()
            },
        );
        cfg.insert(
            "openai".to_string(),
            ProviderConfig { base_url: Some("https://proxy.example/v1".into()), headers: BTreeMap::from([("x-team".into(), "a".into())]), ..Default::default() },
        );
        cfg.insert("deepseek".to_string(), ProviderConfig { disabled: true, ..Default::default() });
        c.apply_config(&cfg);
        let local = &c.providers["local"];
        assert_eq!((local.protocol(), local.keyless_ok, local.base_url().as_deref()), (Some(Protocol::OpenAiChat), true, Some("http://localhost:11434/v1")));
        assert_eq!(c.model("local", "llama").unwrap().limit.context, 8192);
        assert_eq!(c.providers["openai"].base_url().as_deref(), Some("https://proxy.example/v1"));
        assert!(!c.providers["openai"].keyless_ok && c.providers["openai"].headers["x-team"] == "a");
        assert!(c.model("openai", "gpt-4o").is_some() || !c.providers["openai"].models.is_empty(), "catalog models kept");
        assert!(!c.providers.contains_key("deepseek"));
    }

    #[test]
    fn keep_usable_and_load_drop_deprecated_and_non_text_output_models() {
        let json = r#"{"ok":{"npm":"@ai-sdk/openai-compatible","api":"http://x/v1","models":{
            "good":{"limit":{"context":10},"modalities":{"input":["text"],"output":["text"]},"status":"beta","release_date":"2026-10-01"},
            "unknown-out":{"limit":{"context":10},"status":"alpha"},
            "deprecated":{"limit":{"context":10},"status":"deprecated","modalities":{"output":["text"]}},
            "audio-only":{"limit":{"context":10},"modalities":{"output":["audio"]}},
            "image-only":{"limit":{"context":10},"modalities":{"output":["image"]}},
            "text-and-audio":{"limit":{"context":10},"modalities":{"output":["text","audio"]}}
        }}}"#;
        let mut c = Catalog::parse(json).unwrap();
        c.keep_usable();
        assert_eq!(c.providers["ok"].models.keys().collect::<Vec<_>>(), ["good", "text-and-audio", "unknown-out"]);

        // Round-trip keeps status, release_date, and modalities.output.
        let again = Catalog::parse(&c.to_json().to_string()).unwrap();
        let good = again.model("ok", "good").unwrap();
        assert_eq!(good.status.as_deref(), Some("beta"));
        assert_eq!(good.release_date.as_deref(), Some("2026-10-01"));
        assert_eq!(good.modalities.output, ["text"]);
        assert_eq!(good.status_tag(), Some("beta"));
        assert_eq!(again.model("ok", "unknown-out").unwrap().status_tag(), Some("alpha"));

        // Catalog::load also drops deprecated and non-text-output models from an unpruned cache.
        let dir = std::env::temp_dir().join(crate::id::new_id("moco-cat-load"));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::write(cache_path(&dir), json).unwrap();
        let loaded = Catalog::load(&dir);
        assert_eq!(loaded.providers["ok"].models.keys().collect::<Vec<_>>(), ["good", "text-and-audio", "unknown-out"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn listed_models_sorts_newest_first_and_applies_rolling_window() {
        let c = Catalog::parse(
            r#"{"p":{"npm":"@ai-sdk/openai-compatible","api":"http://x/v1","models":{
                "newest":{"limit":{"context":10},"release_date":"2026-08-31"},
                "recent":{"limit":{"context":10},"release_date":"2025-03-01"},
                "at-cutoff":{"limit":{"context":10},"release_date":"2025-02-28"},
                "old":{"limit":{"context":10},"release_date":"2025-02-27"},
                "custom":{"limit":{"context":0}},
                "no-tools":{"limit":{"context":10},"tool_call":false,"release_date":"2026-08-01"}
            }}}"#,
        )
        .unwrap();
        assert_eq!(c.listing_cutoff().as_deref(), Some("2025-02-28"));
        let ids = |all: bool| c.listed_models(None, all).into_iter().map(|(_, _, m)| m.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(false), ["newest", "recent", "at-cutoff", "custom"], "newest-first; old hidden; undated custom kept");
        assert_eq!(ids(true), ["newest", "recent", "at-cutoff", "old", "custom"], "--all includes older models");
    }

    #[test]
    fn refresh_if_stale_updates_stale_cache_skips_fresh_and_keeps_cache_on_error() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{Duration, SystemTime};

        let dir = std::env::temp_dir().join(crate::id::new_id("moco-cat-auto"));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        let cache = cache_path(&dir);
        let initial = r#"{"p":{"npm":"@ai-sdk/openai-compatible","api":"http://x/v1","models":{"old-m":{"limit":{"context":10}}}}}"#;
        std::fs::write(&cache, initial).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api.json", listener.local_addr().unwrap());
        let payload = r#"{"p":{"npm":"@ai-sdk/openai-compatible","api":"http://x/v1","models":{"new-m":{"limit":{"context":20}}}}}"#;
        let handle = std::thread::spawn(move || {
            // Serve 1st request with 200 OK, 2nd request with 500 Internal Server Error.
            for (i, status, body) in [(0, "200 OK", payload), (1, "500 Internal Server Error", "err")] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let resp = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                stream.write_all(resp.as_bytes()).unwrap();
                let _ = i;
            }
        });

        let hour = Duration::from_secs(3600);
        // Fresh cache: no request made.
        assert_eq!(Catalog::refresh_if_stale(&dir, &url, hour).unwrap(), None);
        assert!(Catalog::load(&dir).model("p", "old-m").is_some());

        // Backdate cache mtime by 2 hours -> stale -> refreshes from server.
        let past = SystemTime::now() - Duration::from_secs(7200);
        std::fs::File::options().write(true).open(&cache).unwrap().set_modified(past).unwrap();
        assert_eq!(Catalog::refresh_if_stale(&dir, &url, hour).unwrap(), Some((1, 1)));
        assert!(Catalog::load(&dir).model("p", "new-m").is_some());

        // Backdate both cache and stamp -> failed download leaves cache intact and sets stamp to avoid immediate retry.
        std::fs::File::options().write(true).open(&cache).unwrap().set_modified(past).unwrap();
        std::fs::File::options().write(true).open(stamp_path(&dir)).unwrap().set_modified(past).unwrap();
        assert!(Catalog::refresh_if_stale(&dir, &url, hour).is_err());
        assert!(Catalog::load(&dir).model("p", "new-m").is_some(), "existing cache kept on failure");
        assert_eq!(Catalog::refresh_if_stale(&dir, &url, hour).unwrap(), None, "stamp suppresses immediate retry");

        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refresh_intersects_openai_with_v1_models_when_key_is_configured() {
        use crate::provider::testserver::{error as http_error, serve, Canned};

        let dir = std::env::temp_dir().join(crate::id::new_id("moco-cat-openai"));
        std::fs::create_dir_all(dir.join("config")).unwrap();
        crate::auth::store_key("openai", "sk-test-123", &dir).unwrap();

        let catalog_json = serde_json::json!({
            "openai": {
                "npm": "@ai-sdk/openai",
                "models": {
                    "gpt-4o": { "limit": { "context": 128000 } },
                    "gpt-5": { "limit": { "context": 400000 } },
                    "gpt-5.3-codex-spark": { "limit": { "context": 128000 } },
                    "o3-mini": { "limit": { "context": 200000 } }
                }
            },
            "anthropic": {
                "npm": "@ai-sdk/anthropic",
                "models": {
                    "claude-sonnet-5-5": { "limit": { "context": 1000000 } }
                }
            }
        })
        .to_string();

        // Serve models.dev catalog twice (for the two refresh calls below).
        let catalog_srv = serve(vec![
            Canned { status: 200, headers: vec![("Content-Type", "application/json".into())], body: catalog_json.clone() },
            Canned { status: 200, headers: vec![("Content-Type", "application/json".into())], body: catalog_json },
        ]);
        let openai_srv = serve(vec![
            Canned {
                status: 200,
                headers: vec![("Content-Type", "application/json".into())],
                body: r#"{"object":"list","data":[{"id":"gpt-4o"},{"id":"gpt-5"},{"id":"whisper-1"}]}"#.into(),
            },
            http_error(500, "internal error", vec![]),
        ]);

        std::fs::write(
            dir.join("config/moco.jsonc"),
            serde_json::json!({
                "providers": {
                    "openai": {
                        "base_url": format!("{}/v1", openai_srv.url),
                        "headers": { "x-custom": "val" }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let (np, nm) = Catalog::refresh(&dir, &format!("{}/api.json", catalog_srv.url)).unwrap();
        assert_eq!((np, nm), (2, 3), "2 providers, 2 accessible openai models + 1 anthropic model");

        let loaded = Catalog::load(&dir);
        let openai_ids: Vec<&str> = loaded.providers["openai"].models.keys().map(String::as_str).collect();
        assert_eq!(openai_ids, ["gpt-4o", "gpt-5"], "inaccessible openai models are hidden");
        assert!(loaded.model("anthropic", "claude-sonnet-5-5").is_some(), "other providers are untouched");

        let reqs = openai_srv.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        let head = reqs[0].0.to_lowercase();
        assert!(head.starts_with("get /v1/models "), "unexpected request line: {}", reqs[0].0);
        assert!(head.contains("authorization: bearer sk-test-123"), "missing bearer auth: {}", reqs[0].0);
        assert!(head.contains("x-custom: val"), "missing custom header: {}", reqs[0].0);
        drop(reqs);

        // If /v1/models fails, refresh still succeeds and falls back to the full models.dev catalog.
        let (np2, nm2) = Catalog::refresh(&dir, &format!("{}/api.json", catalog_srv.url)).unwrap();
        assert_eq!((np2, nm2), (2, 5));
        let loaded2 = Catalog::load(&dir);
        assert_eq!(loaded2.providers["openai"].models.len(), 4);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refresh_skips_openai_intersection_when_no_key_is_configured() {
        use crate::provider::testserver::{serve, Canned};

        if !std::env::var("OPENAI_API_KEY").map_or(true, |v| v.is_empty()) {
            return;
        }
        let dir = std::env::temp_dir().join(crate::id::new_id("moco-cat-nokey"));
        std::fs::create_dir_all(dir.join("config")).unwrap();

        let catalog_json = serde_json::json!({
            "openai": {
                "npm": "@ai-sdk/openai",
                "models": {
                    "gpt-4o": { "limit": { "context": 128000 } },
                    "gpt-5.3-codex-spark": { "limit": { "context": 128000 } }
                }
            }
        })
        .to_string();

        let catalog_srv = serve(vec![Canned { status: 200, headers: vec![("Content-Type", "application/json".into())], body: catalog_json }]);
        let openai_srv = serve(vec![]);
        // Point openai at a custom env var that is guaranteed unset, so the host's OPENAI_API_KEY cannot interfere.
        std::fs::write(
            dir.join("config/moco.jsonc"),
            serde_json::json!({
                "providers": {
                    "openai": {
                        "base_url": format!("{}/v1", openai_srv.url),
                        "env": ["MOCO_TEST_UNSET_OPENAI_KEY_29"]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let (np, nm) = Catalog::refresh(&dir, &format!("{}/api.json", catalog_srv.url)).unwrap();
        assert_eq!((np, nm), (1, 2));
        assert!(openai_srv.requests.lock().unwrap().is_empty(), "no /v1/models call without a key");

        let _ = std::fs::remove_dir_all(dir);
    }
}
