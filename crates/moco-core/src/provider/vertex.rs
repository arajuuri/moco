//! Google Vertex AI (Express Mode API key via `x-goog-api-key`).
//! Dispatches Gemini models to [`Gemini`] (`.../publishers/google/models/{model}:streamGenerateContent?alt=sse`) and
//! OpenAI-compatible MaaS models to [`OpenAiChat`] (`.../endpoints/openapi/chat/completions`).
use super::{gemini::Gemini, openai_chat::OpenAiChat, *};
use std::collections::{BTreeMap, HashSet};

pub struct Vertex {
    pub gemini: Gemini,
    pub openai: OpenAiChat,
    pub openai_models: HashSet<String>,
}

impl Vertex {
    pub fn new(api_key: Option<String>, gemini_base: String, openai_base: String, headers: BTreeMap<String, String>, openai_models: HashSet<String>) -> Self {
        let mut openai = OpenAiChat::new(api_key.clone(), openai_base, headers.clone());
        openai.auth_header = Some("x-goog-api-key".into());
        Vertex {
            gemini: Gemini::new(api_key, gemini_base, headers),
            openai,
            openai_models,
        }
    }

    fn is_openai_model(&self, model: &str) -> bool {
        self.openai_models.contains(model) || (model.contains('/') && !model.starts_with("models/"))
    }
}

impl Provider for Vertex {
    fn stream(&self, req: &Request, cancel: &AtomicBool, on_event: &mut dyn FnMut(Event)) -> Result<(), ProviderError> {
        if self.is_openai_model(&req.model) {
            self.openai.stream(req, cancel, on_event)
        } else {
            self.gemini.stream(req, cancel, on_event)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::testserver::{serve, sse};

    #[test]
    fn dispatches_gemini_and_maas_models_with_x_goog_api_key() {
        let gem_sse = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"hi\"}]},\"finishReason\":\"STOP\"}]}\n\n";
        let g_srv = serve(vec![sse(gem_sse)]);
        let oai_sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"yo\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let o_srv = serve(vec![sse(oai_sse)]);

        let openai_models = HashSet::from(["meta/llama-4-maverick-17b-128e-instruct-maas".to_string()]);
        let client = Vertex::new(Some("vk-secret".into()), g_srv.url.clone(), o_srv.url.clone(), BTreeMap::new(), openai_models);
        let cancel = AtomicBool::new(false);

        let mut g_evs = vec![];
        client.stream(&Request { model: "gemini-3.8-flash".into(), ..Default::default() }, &cancel, &mut |e| g_evs.push(e)).unwrap();
        assert!(g_evs.iter().any(|e| matches!(e, Event::TextDelta(t) if t == "hi")));
        let g_req = &g_srv.requests.lock().unwrap()[0].0;
        assert!(g_req.starts_with("POST /models/gemini-3.8-flash:streamGenerateContent?alt=sse"), "{g_req}");
        assert!(g_req.to_ascii_lowercase().contains("x-goog-api-key: vk-secret"), "{g_req}");

        let mut o_evs = vec![];
        client
            .stream(&Request { model: "meta/llama-4-maverick-17b-128e-instruct-maas".into(), ..Default::default() }, &cancel, &mut |e| o_evs.push(e))
            .unwrap();
        assert!(o_evs.iter().any(|e| matches!(e, Event::TextDelta(t) if t == "yo")));
        let o_req = &o_srv.requests.lock().unwrap()[0].0;
        assert!(o_req.starts_with("POST /chat/completions"), "{o_req}");
        let o_low = o_req.to_ascii_lowercase();
        assert!(o_low.contains("x-goog-api-key: vk-secret"), "{o_req}");
        assert!(!o_low.contains("authorization:"), "{o_req}");
    }

    #[test]
    fn vertex_gemini_corrupted_thought_signature_retries_with_skip_signature() {
        let err_body = r#"{"error":{"code":400,"message":"Corrupted thought signature.","status":"INVALID_ARGUMENT"}}"#;
        let ok_sse = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"resumed\"}]},\"finishReason\":\"STOP\"}]}\n\n";
        let g_srv = serve(vec![crate::provider::testserver::error(400, err_body, vec![]), sse(ok_sse)]);
        let o_srv = serve(vec![]);
        let client = Vertex::new(Some("vk-secret".into()), g_srv.url.clone(), o_srv.url.clone(), BTreeMap::new(), HashSet::new());

        let req = Request {
            model: "gemini-4-neon".into(),
            messages: vec![
                ChatMessage { role: Role::User, content: vec![Block::Text("hi".into())] },
                ChatMessage {
                    role: Role::Assistant,
                    content: vec![
                        Block::Native { provider: crate::provider::gemini::PROVIDER.into(), data: serde_json::json!({"call_id":"c1","thoughtSignature":"BAD_SIG"}) },
                        Block::ToolUse { id: "c1".into(), name: "read".into(), input: serde_json::json!({"path":"a.rs"}) },
                    ],
                },
                ChatMessage { role: Role::User, content: vec![Block::ToolResult { id: "c1".into(), content: "ok".into(), is_error: false }] },
            ],
            ..Default::default()
        };
        let mut evs = vec![];
        client.stream(&req, &AtomicBool::new(false), &mut |e| evs.push(e)).unwrap();
        assert!(evs.iter().any(|e| matches!(e, Event::TextDelta(t) if t == "resumed")));
        let reqs = g_srv.requests.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        let second_body: Value = serde_json::from_str(&reqs[1].1).unwrap();
        assert_eq!(second_body["contents"][1]["parts"][0]["thoughtSignature"], crate::provider::gemini::SKIP_SIGNATURE);
    }
}
