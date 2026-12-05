//! The engine's side of the command classifier (`classifier.rs`): choosing the model, calling it with a time limit,
//! recording its cost and remembering its allows.
use super::*;
use crate::classifier::{self, Settings, Verdict};
use crate::tools::shellparse::Parsed;
use std::sync::mpsc;
use std::time::Instant;

/// What the permitter needs to consult the classifier for one step.
pub(super) struct ClassifyCtx<'a> {
    pub engine: &'a Engine,
    pub session: &'a Session,
    pub settings: Settings,
    pub cancel: &'a AtomicBool,
}

/// Why a classifier call produced no reply. An interrupt is the user's doing, not a failure of the classifier, and
/// no decision was made, so it is told apart from the rest.
enum CallError {
    Interrupted,
    Failed(String),
}

/// The outcome of `Engine::evaluate_command`: which layer decided, and what it said.
pub struct Evaluation {
    /// `rules` (never sent to the model), `model`, or `off` (no classifier configured).
    pub stage: &'static str,
    pub verdict: Verdict,
}

/// A front end that shows nothing and refuses every prompt: the evaluation has no user.
struct NullUi;

impl Ui for NullUi {
    fn event(&self, _: &UiEvent) {}
    fn ask(&self, _: &PermissionPrompt) -> Reply {
        Reply::Reject(None)
    }
}

impl Engine {
    /// Run one command through the layers that come before asking the user (the never-classify rules, then the model),
    /// the way `auto_allowed` does, for `moco --eval-classifier` and `scripts/eval-classifier.py`. Explicit permission
    /// rules are not consulted: they are the user's, not part of what is being measured.
    pub fn evaluate_command(&self, session: &Session, command: &str, cancel: &AtomicBool) -> Evaluation {
        let parsed = crate::tools::shellparse::parse(command);
        if classifier::skip_classifier(command, &parsed) {
            return Evaluation { stage: "rules", verdict: Verdict::Ask { reason: "opaque, or on the never-classify list".into() } };
        }
        let Some(settings) = self.classifier_settings() else { return Evaluation { stage: "off", verdict: Verdict::Ask { reason: "the classifier is off".into() } } };
        Evaluation { stage: "model", verdict: self.classify_command(session, command, &parsed, &settings, &NullUi, cancel) }
    }

    /// The model for small background jobs: per-session override, else `small_model`, else the session's own model.
    pub(super) fn small_model_ref(&self, session: &Session) -> String {
        self.small_model_for(session)
    }

    fn provider_for(&self, provider_id: &str) -> Option<&dyn Provider> {
        self.providers.get(provider_id).map(|p| p.as_ref()).or(self.fallback.as_deref())
    }

    /// Ask the classifier about `command`. Anything that goes wrong (no model, no provider, timeout, error, garbled
    /// reply) is an `Ask`: the user decides. Only allows are remembered, for this session and directory. Every
    /// decision is logged (target `classifier`, on at `info` unless the log filter says otherwise).
    pub(super) fn classify_command(&self, session: &Session, command: &str, parsed: &Parsed, settings: &Settings, ui: &dyn Ui, cancel: &AtomicBool) -> Verdict {
        let commands: Vec<String> = parsed.commands.iter().map(|c| c.text.clone()).collect();
        let key = format!("{}\u{0}{}\u{0}{}", session.id, session.directory, if commands.is_empty() { command.trim().to_string() } else { commands.join(" ; ") });
        let shown = classifier::sanitize(command, 200);
        if crate::log::contains_secrets(command) {
            crate::log_info!("classifier", "session={} decision=ask reason=command contains secrets command={shown}", session.id);
            return Verdict::Ask { reason: "command appears to contain credentials or private keys (not sent to classifier)".into() };
        }
        if self.classified.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
            crate::log_info!("classifier", "session={} decision=allow cached=true command={shown}", session.id);
            return Verdict::Allow { risk: "allowed earlier".into(), reason: String::new() };
        }
        if let classifier::Backend::TypeSafeJev { base_url, model, threshold } = &settings.backend {
            return self.classify_with_jev(session, command, &commands, &key, &shown, base_url, model, *threshold, settings.timeout, cancel);
        }
        let model_ref = settings.model.clone().unwrap_or_else(|| self.small_model_ref(session));
        let (provider_id, model_id) = match config::split_model(&model_ref) {
            Some(pair) => pair,
            None if self.fallback.is_some() => ("", model_ref.as_str()),
            None => {
                crate::log_info!("classifier", "session={} decision=ask model={model_ref} reason=missing provider prefix command={shown}", session.id);
                return Verdict::Ask { reason: format!("the classifier model '{model_ref}' must be written as provider/model") };
            }
        };
        if self.provider_for(provider_id).is_none() {
            crate::log_info!("classifier", "session={} decision=ask model={model_ref} reason=provider not connected command={shown}", session.id);
            return Verdict::Ask { reason: format!("the classifier's provider '{provider_id}' is not connected") };
        }
        let root = project_root_of(std::path::Path::new(&session.directory));
        let (effort, max_tokens) = self.short_answer_shape(provider_id, model_id, 200);
        let req = Request {
            model: model_id.to_string(),
            system: classifier::SYSTEM.into(),
            messages: vec![ChatMessage { role: Role::User, content: vec![Block::Text(classifier::request_text(command, &commands, &session.directory, &root.to_string_lossy()))] }],
            tools: vec![],
            max_tokens,
            effort,
            overlay: self.base_overlay(provider_id, model_id),
            ..Default::default()
        };
        let started = Instant::now();
        let (reply, usage, cut_off) = match self.call_classifier(provider_id, req, settings.timeout, cancel) {
            Ok(r) => r,
            Err(CallError::Interrupted) => {
                // Esc while the classifier was thinking: nothing was decided, so no decision line and no message.
                crate::log_debug!("classifier", "session={} interrupted after {} ms, no decision made command={shown}", session.id, started.elapsed().as_millis());
                return Verdict::Ask { reason: String::new() };
            }
            Err(CallError::Failed(why)) => {
                crate::log_info!("classifier", "session={} decision=ask model={model_ref} ms={} reason={why} command={shown}", session.id, started.elapsed().as_millis());
                return Verdict::Ask { reason: "the classifier did not answer in time".into() };
            }
        };
        let ms = started.elapsed().as_millis();
        let priced = self.cfg.catalog.model(provider_id, model_id).and_then(|m| catalog::cost(m, &usage));
        let cost = priced.unwrap_or(0.0);
        let (session_cost, classifier_cost) = {
            let st = self.store();
            st.add_classifier_usage(&session.id, cost, &usage).log_err("store", "recording classifier usage");
            (st.usage_totals(&session.id).map(|t| t.0).unwrap_or(0.0), st.classifier_cost(&session.id).unwrap_or(0.0))
        };
        // Shown at once: the run may end (a rejection, an interrupt) before another step reports the total.
        ui.event(&UiEvent::ClassifierUsage { cost, session_cost, classifier_cost });
        if priced.is_none() && self.unpriced_noted.lock().unwrap_or_else(|e| e.into_inner()).insert(model_ref.clone()) {
            ui.event(&UiEvent::Notice(&format!("the classifier model {model_ref} has no price in the catalog, so its cost is counted as $0.00 (set a price under providers.<id>.models, or pick a model with one)")));
        }
        let (said, risk) = classifier::reply_fields(&reply);
        let verdict = match classifier::parse_reply(&reply) {
            // The model ran out of tokens before it finished the answer (thinking counts): say so, not "no usable answer".
            Verdict::Ask { .. } if cut_off && said.is_empty() => Verdict::Ask { reason: "the classifier's reply was cut off at its token limit".into() },
            v => v,
        };
        let (decision, why) = match &verdict {
            Verdict::Allow { reason, .. } => ("allow", reason.as_str()),
            Verdict::Ask { reason } => ("ask", reason.as_str()),
        };
        crate::log_info!(
            "classifier",
            "session={} decision={decision} model_verdict={} risk={} model={model_ref} ms={ms} input={} output={} cost={cost:.5} reason={why} command={shown}",
            session.id,
            if said.is_empty() { "-" } else { &said },
            if risk.is_empty() { "-" } else { &risk },
            usage.input + usage.cache_read + usage.cache_write,
            usage.output
        );
        crate::log_debug!("classifier", "session={} raw reply: {}", session.id, classifier::sanitize(&reply, 500));
        if let Verdict::Allow { risk, reason } = &verdict {
            self.classified.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
            self.store().record_auto_allow(&session.id, command, risk, reason, &model_ref).log_err("store", "recording an automatic allow");
        }
        verdict
    }

    /// Classify a command using TypeSafe Jev (`POST /v1/systemone`) with Noul probability thresholds.
    #[allow(clippy::too_many_arguments)]
    fn classify_with_jev(
        &self,
        session: &Session,
        command: &str,
        commands: &[String],
        cache_key: &str,
        shown: &str,
        base_url: &str,
        model: &str,
        threshold: f64,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Verdict {
        let Some(api_key) = classifier::load_jev_key(&self.cfg.app_dir) else {
            crate::log_info!("classifier", "session={} decision=ask backend=typesafe-jev model={model} reason=no api key command={shown}", session.id);
            return Verdict::Ask { reason: "TypeSafe Jev API key not configured (set TYPESAFE_API_KEY or run `moco auth typesafe`)".into() };
        };
        crate::log::add_secret(&api_key);
        let root = project_root_of(std::path::Path::new(&session.directory));
        let body = classifier::jev_request_body(model, command, commands, &session.directory, &root.to_string_lossy());
        let started = Instant::now();
        let reply = match self.call_jev(base_url, &api_key, body, timeout, cancel) {
            Ok(v) => v,
            Err(CallError::Interrupted) => {
                crate::log_debug!("classifier", "session={} backend=typesafe-jev interrupted after {} ms command={shown}", session.id, started.elapsed().as_millis());
                return Verdict::Ask { reason: String::new() };
            }
            Err(CallError::Failed(why)) => {
                crate::log_info!("classifier", "session={} decision=ask backend=typesafe-jev model={model} ms={} reason={why} command={shown}", session.id, started.elapsed().as_millis());
                return Verdict::Ask { reason: "TypeSafe Jev did not answer in time".into() };
            }
        };
        let ms = started.elapsed().as_millis();
        let outcome = classifier::parse_jev_reply(&reply, threshold);
        if outcome.usage != Usage::default() {
            self.store().add_classifier_usage(&session.id, 0.0, &outcome.usage).log_err("store", "recording classifier usage");
        }
        let scores: Vec<String> = outcome.scores.iter().map(|(k, p)| format!("{k}={p:.2}")).collect();
        let (decision, why) = match &outcome.verdict {
            Verdict::Allow { reason, .. } => ("allow", reason.as_str()),
            Verdict::Ask { reason } => ("ask", reason.as_str()),
        };
        crate::log_info!(
            "classifier",
            "session={} decision={decision} backend=typesafe-jev model={model} threshold={threshold:.2} ms={ms} scores=[{}] reason={why} command={shown}",
            session.id,
            scores.join(" ")
        );
        if let Verdict::Allow { risk, reason } = &outcome.verdict {
            self.classified.lock().unwrap_or_else(|e| e.into_inner()).insert(cache_key.to_string());
            self.store().record_auto_allow(&session.id, command, risk, reason, &format!("typesafe/{model}")).log_err("store", "recording an automatic allow");
        }
        outcome.verdict
    }

    /// POST a JSON request to TypeSafe Jev with timeout and cancellation support.
    fn call_jev(&self, url: &str, api_key: &str, body: serde_json::Value, timeout: Duration, cancel: &AtomicBool) -> Result<serde_json::Value, CallError> {
        let url = url.to_string();
        let auth = format!("Bearer {api_key}");
        let payload = body.to_string();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let agent = ureq::AgentBuilder::new().timeout(timeout).build();
            let res = agent
                .post(&url)
                .set("Authorization", &auth)
                .set("Content-Type", "application/json")
                .send_string(&payload)
                .map_err(|e| CallError::Failed(format!("http error: {e}")))
                .and_then(|resp| resp.into_string().map_err(|e| CallError::Failed(format!("read error: {e}"))))
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).map_err(|e| CallError::Failed(format!("invalid json: {e}"))));
            let _ = tx.send(res);
        });
        let end = Instant::now() + timeout;
        loop {
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(CallError::Failed("the TypeSafe Jev thread ended without an answer".into())),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(CallError::Interrupted);
                    }
                    if Instant::now() >= end {
                        return Err(CallError::Failed(format!("no answer within {} ms", timeout.as_millis())));
                    }
                }
            }
        }
    }

    /// One non-streaming call with a time limit. When the engine is shared the call runs on its own thread, so a
    /// stalled connection cannot hold up the tool past the limit; otherwise it runs inline.
    fn call_classifier(&self, provider_id: &str, req: Request, timeout: Duration, cancel: &AtomicBool) -> Result<(String, Usage, bool), CallError> {
        /// The reply, what it cost, and whether the model stopped at `max_tokens`.
        fn collect(provider: Option<&dyn Provider>, req: &Request, stop: &AtomicBool) -> Result<(String, Usage, bool), CallError> {
            let provider = provider.ok_or_else(|| CallError::Failed("no provider".into()))?;
            let (mut out, mut usage, mut cut_off) = (String::new(), Usage::default(), false);
            provider
                .stream(req, stop, &mut |ev| match ev {
                    Event::TextDelta(t) => out.push_str(&t),
                    Event::Finish { usage: u, reason } => {
                        usage = u;
                        cut_off = reason == FinishReason::MaxTokens;
                    }
                    _ => {}
                })
                .map_err(|e| match e {
                    ProviderError::Interrupted => CallError::Interrupted,
                    e => CallError::Failed(format!("provider error: {}", e.message())),
                })?;
            Ok((out, usage, cut_off))
        }
        let Ok(me) = self.shared() else { return collect(self.provider_for(provider_id), &req, cancel) };
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (stop2, pid) = (stop.clone(), provider_id.to_string());
        std::thread::spawn(move || {
            let _ = tx.send(collect(me.provider_for(&pid), &req, &stop2));
        });
        let end = Instant::now() + timeout;
        loop {
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(CallError::Failed("the classifier thread ended without an answer".into())),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if cancel.load(Ordering::Relaxed) {
                        stop.store(true, Ordering::Relaxed);
                        return Err(CallError::Interrupted);
                    }
                    if Instant::now() >= end {
                        stop.store(true, Ordering::Relaxed);
                        return Err(CallError::Failed(format!("no answer within {} ms", timeout.as_millis())));
                    }
                }
            }
        }
    }
}
