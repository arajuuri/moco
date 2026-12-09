//! The built-in slash commands of the full-screen UI, and the transcript of a stored session.
use super::app::{App, PickItem, PickKind, Picker, Row, ToolState};
use super::Host;
use moco_core::engine::{DiffResult, Engine, UndoReport, UndoResult};
use moco_core::permission::PermissionMode;
use moco_core::store::{Message, Session};

#[allow(clippy::large_enum_variant)]
/// What the event loop must do after a built-in command.
pub enum Effect {
    None,
    /// Continue in another session (new, resumed, forked).
    Switch(Session),
    /// The conversation changed underneath the transcript (undo, redo): rebuild it.
    Reload,
    /// Summarize older messages; slow, so the loop runs it on a worker.
    Compact,
    /// A prompt was queued; start a run if none is going.
    Enqueued,
    /// Sign in to a remote MCP server with OAuth on a worker thread.
    McpAuth(String),
}

pub const NAMES: &[(&str, &str)] = &[
    ("model", "pick the model"),
    ("agent", "pick the agent"),
    ("mode", "ask before acting (manual) or run tools without asking (auto); Shift-Tab switches"),
    ("effort", "set the reasoning effort"),
    ("sessions", "list and resume sessions"),
    ("new", "start a new session"),
    ("undo", "undo the last turn's file changes and messages"),
    ("redo", "bring an undone turn back"),
    ("diff", "changes in the working tree since the session started"),
    ("compact", "summarize older messages to free up context"),
    ("fork", "copy this conversation into a new session"),
    ("rename", "name this session"),
    ("export", "write this conversation to a Markdown file"),
    ("archive", "hide a session from the list"),
    ("theme", "pick a color theme"),
    ("queue", "send a prompt after the current turn, or manage waiting prompts"),
    ("jobs", "background commands and subagents"),
    ("permissions", "classifier allows and saved always-allow rules (remove <n>, clear)"),
    ("classifier", "configure the auto-mode command classifier (typesafe-jev, llm, threshold, off)"),
    ("skills", "list skills"),
    ("commands", "list custom commands"),
    ("mcp", "MCP servers"),
];

fn human(n: u64) -> String {
    crate::human(n)
}

fn files(app: &mut App, r: &UndoReport) {
    for f in &r.restored {
        app.push_info(format!("  restored {f}"));
    }
    for f in &r.deleted {
        app.push_info(format!("  removed {f}"));
    }
    // A modified file is listed twice (old and new version), so count paths.
    let n = r.skipped.iter().map(|s| s.path.as_str()).collect::<std::collections::BTreeSet<_>>().len();
    if n > 0 {
        app.push_info(format!("{n} file(s) could not be restored (too large or unreadable)"));
    }
}

/// Switch the session's permission mode, from `/mode` or Shift-Tab, and say what it now means.
pub fn set_permission_mode(engine: &Engine, sid: &str, app: &mut App, mode: PermissionMode) {
    let stored = engine.store.lock().unwrap().set_permission_mode(sid, Some(mode.name()));
    if stored_ok(app, "the permission mode", stored) {
        app.permission_mode = mode;
        app.push_info(format!("permission mode: {} ({})", mode.name(), mode.describe()));
    }
}

/// `true` when a change to the session was stored. Otherwise the user gets an error row saying what was not saved,
/// instead of the success message the caller would have printed.
pub fn stored_ok<T>(app: &mut App, what: &str, r: Result<T, moco_core::store::StoreError>) -> bool {
    match r {
        Ok(_) => true,
        Err(e) => {
            moco_core::log_warn!("store", "saving {what} failed: {e}");
            err(app, format!("{what} could not be saved: {e}"));
            false
        }
    }
}

/// Choose the model for the session and report it (`note` is appended to the message).
pub fn choose_model(engine: &Engine, sid: &str, app: &mut App, model: &str, note: &str) {
    let r = engine.store.lock().unwrap().set_model(sid, Some(model));
    if stored_ok(app, "the model choice", r) {
        app.push_info(format!("model: {model}{note}"));
    }
}

/// Choose the model for the session and save it as the user's default in `moco.json[c]`.
pub fn choose_default_model(host: &Host, sid: &str, app: &mut App, model: &str, note: &str) {
    let r = host.engine.store.lock().unwrap().set_model(sid, Some(model));
    if !stored_ok(app, "the model choice", r) {
        return;
    }
    match moco_core::config::save_default_model(&host.app_dir, model) {
        Ok(path) => app.push_info(format!("default model: {model} (saved to {}){note}", crate::tilde(&path.display().to_string()))),
        Err(e) => {
            app.push_info(format!("model: {model}{note} (this session only)"));
            err(app, format!("could not save default model: {e}"));
        }
    }
}

/// Choose the small model for this session only and report it.
pub fn choose_small_model(engine: &Engine, sid: &str, app: &mut App, model: &str, note: &str) {
    engine.set_session_small_model(sid, Some(model));
    app.push_info(format!("small model: {model}{note}"));
}

/// Choose the small model for this session and save it as `"small_model"` in the user config.
pub fn choose_default_small_model(host: &Host, sid: &str, app: &mut App, model: &str, note: &str) {
    host.engine.set_session_small_model(sid, Some(model));
    match moco_core::config::save_small_model(&host.app_dir, model) {
        Ok(path) => {
            host.engine.set_default_small_model(Some(model));
            app.push_info(format!("default small model: {model} (saved to {}){note}", crate::tilde(&path.display().to_string())));
        }
        Err(e) => {
            app.push_info(format!("small model: {model}{note} (this session only)"));
            err(app, format!("could not save default small model: {e}"));
        }
    }
}

/// Choose the reasoning effort (`None` = the provider's default) and report it.
pub fn choose_effort(engine: &Engine, sid: &str, app: &mut App, level: Option<&str>) {
    let r = engine.store.lock().unwrap().set_variant(sid, level);
    if stored_ok(app, "the reasoning effort", r) {
        app.push_info(format!("reasoning effort: {}", level.unwrap_or("default")));
    }
}

/// Choose the agent (`label` is its display name) and report it.
pub fn choose_agent(engine: &Engine, sid: &str, app: &mut App, id: &str, label: &str) {
    let r = engine.store.lock().unwrap().set_agent(sid, id);
    if stored_ok(app, "the agent choice", r) {
        app.push_info(format!("agent: {label}"));
    }
}

fn err(app: &mut App, msg: impl Into<String>) {
    app.rows.push(Row::Error(msg.into()));
}

/// Apply `/classifier <args>` (used by both TUI and `--plain`), updating the running engine and saving to user config.
pub fn apply_classifier_cmd(engine: &Engine, app_dir: &std::path::Path, args: &str) -> Result<String, String> {
    let args = args.trim();
    let cur = engine.classifier_settings();
    if args.is_empty() {
        let status = match &cur {
            None => "off".to_string(),
            Some(s) => match &s.backend {
                moco_core::classifier::Backend::Llm => format!("llm ({})", s.model.as_deref().unwrap_or("small_model / session model")),
                moco_core::classifier::Backend::TypeSafeJev { model, threshold, .. } => format!("typesafe-jev ({model}, threshold {threshold:.2})"),
            },
        };
        return Ok(format!(
            "classifier: {status}\nusage: /classifier typesafe-jev [threshold] | /classifier llm [provider/model] | /classifier threshold <0..1> | /classifier off"
        ));
    }
    let parts: Vec<&str> = args.split_whitespace().collect();
    let base = cur.clone().unwrap_or_default();
    let parse_threshold = |s: &str| -> Result<f64, String> {
        let t: f64 = s.parse().map_err(|_| format!("threshold must be a number in (0, 1], not '{s}'"))?;
        if !t.is_finite() || t <= 0.0 || t > 1.0 {
            return Err(format!("threshold must be in (0, 1], not {t}"));
        }
        Ok(t)
    };
    let (next, desc): (Option<moco_core::classifier::Settings>, String) = match parts[0].to_ascii_lowercase().as_str() {
        "off" | "disable" | "disabled" => (None, "off".into()),
        "typesafe-jev" | "typesafe" | "jev" => {
            let (cur_url, cur_model, cur_threshold) = match &base.backend {
                moco_core::classifier::Backend::TypeSafeJev { base_url, model, threshold } => (base_url.clone(), model.clone(), *threshold),
                moco_core::classifier::Backend::Llm => (moco_core::classifier::JEV_DEFAULT_URL.into(), moco_core::classifier::JEV_DEFAULT_MODEL.into(), moco_core::classifier::JEV_DEFAULT_THRESHOLD),
            };
            let threshold = if let Some(raw) = parts.get(1) { parse_threshold(raw)? } else { cur_threshold };
            let s = moco_core::classifier::Settings {
                backend: moco_core::classifier::Backend::TypeSafeJev { base_url: cur_url, model: cur_model.clone(), threshold },
                ..base
            };
            let key_note = if moco_core::classifier::load_jev_key(app_dir).is_none() {
                " (note: set TYPESAFE_API_KEY or run `moco auth typesafe`)"
            } else {
                ""
            };
            (Some(s), format!("typesafe-jev ({cur_model}, threshold {threshold:.2}){key_note}"))
        }
        "llm" | "default" => {
            let model = parts.get(1).copied();
            if let Some(m) = model {
                let Some((pid, _)) = moco_core::config::split_model(m) else {
                    return Err(format!("model '{m}' must be written as provider/model (see `moco models`)"));
                };
                if !engine.connected_providers().iter().any(|c| c == pid) {
                    return Err(format!("provider '{pid}' is not connected; run `moco auth {pid}`"));
                }
            }
            let s = moco_core::classifier::Settings { model: model.map(String::from), backend: moco_core::classifier::Backend::Llm, ..base };
            (Some(s), format!("llm ({})", model.unwrap_or("small_model / session model")))
        }
        "threshold" => {
            let Some(raw) = parts.get(1) else {
                return Err("usage: /classifier threshold <0..1> (e.g. 0.2; TypeSafe Jev only)".into());
            };
            let threshold = parse_threshold(raw)?;
            let (base_url, model) = match &base.backend {
                moco_core::classifier::Backend::TypeSafeJev { base_url, model, .. } => (base_url.clone(), model.clone()),
                moco_core::classifier::Backend::Llm => {
                    return Err("threshold only applies to TypeSafe Jev; switch first with `/classifier typesafe-jev <threshold>`".into());
                }
            };
            let s = moco_core::classifier::Settings {
                backend: moco_core::classifier::Backend::TypeSafeJev { base_url, model: model.clone(), threshold },
                ..base
            };
            (Some(s), format!("typesafe-jev ({model}, threshold {threshold:.2})"))
        }
        _ => return Err("usage: /classifier [typesafe-jev [threshold] | llm [provider/model] | threshold <0..1> | off]".into()),
    };
    engine.set_classifier_settings(next.clone());
    let cfg = moco_core::config::ClassifierConfig::from_settings(next.as_ref());
    match moco_core::config::save_classifier_config(app_dir, &cfg) {
        Ok(path) => Ok(format!("classifier: {desc} (saved to {})", crate::tilde(&path.display().to_string()))),
        Err(e) => Err(format!("classifier updated for this session ({desc}), but could not save config: {e}")),
    }
}

fn classifier_items(engine: &Engine) -> Vec<PickItem> {
    let cur = engine.classifier_settings();
    let tag = |active: bool| if active { "  (current)" } else { "" };
    let is_jev = |t: f64| matches!(&cur, Some(s) if matches!(s.backend, moco_core::classifier::Backend::TypeSafeJev { threshold, .. } if (threshold - t).abs() < 0.001));
    let is_llm = matches!(&cur, Some(s) if matches!(s.backend, moco_core::classifier::Backend::Llm));
    let is_off = cur.is_none();
    vec![
        PickItem { label: "typesafe-jev (threshold 0.10)".into(), detail: format!("strict — ask on any risk >= 0.10{}", tag(is_jev(0.10))), value: "typesafe-jev 0.1".into() },
        PickItem { label: "typesafe-jev (threshold 0.20)".into(), detail: format!("default — ask on any risk >= 0.20{}", tag(is_jev(0.20))), value: "typesafe-jev 0.2".into() },
        PickItem { label: "typesafe-jev (threshold 0.35)".into(), detail: format!("relaxed — ask on any risk >= 0.35{}", tag(is_jev(0.35))), value: "typesafe-jev 0.35".into() },
        PickItem { label: "llm".into(), detail: format!("uses small_model or session model{}", tag(is_llm)), value: "llm".into() },
        PickItem { label: "off".into(), detail: format!("always ask for shell commands in auto mode{}", tag(is_off)), value: "off".into() },
    ]
}

pub(super) fn model_items(host: &Host, current: &str) -> Vec<PickItem> {
    let connected = host.engine.connected_providers();
    let mut listed = host.engine.catalog().listed_models(Some(&connected), false);
    if listed.is_empty() {
        listed = host.engine.catalog().listed_models(Some(&connected), true);
    }
    let mut out = vec![];
    for (pid, _, m) in listed {
        let full = format!("{pid}/{}", m.id);
        let price = m.cost.as_ref().map_or("no price".to_string(), |c| format!("${}/{} per M", c.input, c.output));
        let tag = m.status_tag().map_or(String::new(), |s| format!(" [{s}]"));
        let now = if full == current { "  (current)" } else { "" };
        out.push(PickItem { detail: format!("ctx {}  {price}  {}{tag}{now}", human(m.limit.context), m.name), label: full.clone(), value: full });
    }
    out
}

fn session_items(host: &Host, all: bool, archived: bool) -> Vec<PickItem> {
    let dir = host.cwd.as_str();
    let list = host.engine.store.lock().unwrap().list_sessions(if all { None } else { Some(dir) }, archived, 100).unwrap_or_default();
    list.iter()
        .map(|s| PickItem {
            label: s.title.clone().unwrap_or_else(|| "(untitled)".into()),
            detail: format!("{}  {}  {} msgs  ${:.2}{}", crate::short(&s.id), crate::ago(s.time_updated), s.messages, s.cost, if all { format!("  {}", crate::tilde(&s.directory)) } else { String::new() }),
            value: s.id.clone(),
        })
        .collect()
}

pub fn set_theme(host: &Host, app: &mut App, name: &str) {
    match super::theme::load(name, &host.app_dir, std::path::Path::new(&host.cwd), super::theme::truecolor()) {
        Ok(t) => {
            app.theme = t;
            app.push_info(format!("theme: {name}"));
        }
        Err(e) => err(app, e),
    }
}

pub fn queue_items(app: &App) -> Vec<PickItem> {
    app.queued
        .iter()
        .map(|q| PickItem { label: crate::clip(q.text.lines().next().unwrap_or(""), 60), detail: if q.steer { "next step".into() } else { "after the turn".into() }, value: q.id.clone() })
        .collect()
}

pub fn palette_items(host: &Host) -> Vec<PickItem> {
    let mut v: Vec<PickItem> = vec![];
    let mut add = |name: &str, desc: &str, run: bool| v.push(PickItem { label: format!("/{name}"), detail: desc.to_string(), value: format!("{}/{name}{}", if run { "run:" } else { "ins:" }, if run { "" } else { " " }) });
    for (n, d) in NAMES {
        // Commands that need an argument are inserted into the composer; the rest run at once.
        add(n, d, !matches!(*n, "rename" | "export" | "fork" | "archive" | "mcp" | "queue"));
    }
    add("help", "show the keys", true);
    add("exit", "quit", true);
    for (n, d) in &host.custom_commands {
        add(n, d, false);
    }
    v
}

/// Run built-in command `name`. `None` means it is not a built-in.
pub fn run(host: &Host, app: &mut App, sid: &str, agent: &str, name: &str, args: &str) -> Option<Effect> {
    let engine = host.engine;
    let args = args.trim();
    match name {
        "model" => {
            let connected = engine.connected_providers();
            let sess = engine.store.lock().unwrap().session(sid).ok().flatten();
            let current = sess.as_ref().map(|s| engine.model_ref_for(s)).unwrap_or_default();
            if args == "small" || args.starts_with("small ") {
                let rest = args.strip_prefix("small").unwrap().trim();
                let current_small = sess.as_ref().map(|s| engine.small_model_for(s)).unwrap_or_else(|| current.clone());
                if rest == "default" || rest.starts_with("default ") {
                    let target = rest.strip_prefix("default").unwrap().trim();
                    let target = if target.is_empty() { current_small.as_str() } else { target };
                    if let Some((pid, mid)) = moco_core::config::split_model(target) {
                        if connected.iter().any(|c| c == pid) {
                            let known = engine.catalog().model(pid, mid).is_some();
                            choose_default_small_model(host, sid, app, target, if known { "" } else { " (not in the catalog: no price or context limit)" });
                        } else {
                            err(app, format!("provider '{pid}' is not connected; run `moco auth {pid}`"));
                        }
                    } else {
                        err(app, format!("model '{target}' must be written as provider/model (see `moco models`)"));
                    }
                } else if rest == "clear" {
                    engine.set_session_small_model(sid, None);
                    app.push_info("small model: reset to default");
                } else if let Some((pid, mid)) = moco_core::config::split_model(rest).filter(|(p, _)| connected.iter().any(|c| c == p) && !rest.contains(' ')) {
                    let known = engine.catalog().model(pid, mid).is_some();
                    choose_small_model(engine, sid, app, rest, if known { "" } else { " (not in the catalog: no price or context limit)" });
                } else {
                    let items = model_items(host, &current_small);
                    if items.is_empty() {
                        err(app, "no connected provider: set an API key variable or run `moco auth <provider>`");
                    } else {
                        app.open_picker(Picker::new(PickKind::SmallModel, "small model", items, rest));
                    }
                }
            } else if args == "default" || args.starts_with("default ") {
                let target = args.strip_prefix("default").unwrap().trim();
                let target = if target.is_empty() { current.as_str() } else { target };
                if let Some((pid, mid)) = moco_core::config::split_model(target) {
                    if connected.iter().any(|c| c == pid) {
                        let known = engine.catalog().model(pid, mid).is_some();
                        choose_default_model(host, sid, app, target, if known { "" } else { " (not in the catalog: no price or context limit)" });
                    } else {
                        err(app, format!("provider '{pid}' is not connected; run `moco auth {pid}`"));
                    }
                } else {
                    err(app, format!("model '{target}' must be written as provider/model (see `moco models`)"));
                }
            } else if let Some((pid, _)) = args.split_once('/').filter(|(p, _)| connected.iter().any(|c| c == p) && !args.contains(' ')) {
                let known = engine.catalog().model(pid, &args[pid.len() + 1..]).is_some();
                choose_model(engine, sid, app, args, if known { "" } else { " (not in the catalog: no price or context limit)" });
            } else {
                let items = model_items(host, &current);
                if items.is_empty() {
                    err(app, "no connected provider: set an API key variable or run `moco auth <provider>`");
                } else {
                    app.open_picker(Picker::new(PickKind::Model, "model", items, args));
                }
            }
        }
        "effort" => {
            let Some(sess) = engine.store.lock().unwrap().session(sid).ok().flatten() else { return Some(Effect::None) };
            let info = engine.effort_info(&sess);
            if info.levels.is_empty() {
                app.push_info("this model has no reasoning levels to choose from");
            } else if args == "default" {
                choose_effort(engine, sid, app, None);
            } else if !args.is_empty() {
                if info.levels.iter().any(|l| l == args) {
                    choose_effort(engine, sid, app, Some(args));
                } else {
                    err(app, format!("this model offers: {}", info.levels.join(", ")));
                }
            } else {
                let cur = info.desired.clone();
                let mut items = vec![PickItem { label: "default".into(), detail: format!("the provider's own choice{}", if cur.is_none() { "  (current)" } else { "" }), value: "default".into() }];
                items.extend(info.levels.iter().map(|l| PickItem { label: l.clone(), detail: if cur.as_ref() == Some(l) { "(current)".into() } else { String::new() }, value: l.clone() }));
                app.open_picker(Picker::new(PickKind::Effort, "reasoning effort", items, ""));
            }
        }
        "mode" => {
            if args.is_empty() {
                let current = engine.store.lock().unwrap().session(sid).ok().flatten().map(|s| engine.permission_mode_of(&s)).unwrap_or_default();
                app.push_info(format!("permission mode: {} ({}). Shift-Tab switches it.", current.name(), current.describe()));
            } else {
                match PermissionMode::parse(args) {
                    Some(m) => set_permission_mode(engine, sid, app, m),
                    None => err(app, "usage: /mode [manual|auto]"),
                }
            }
        }
        "agent" => {
            let selectable: Vec<_> = engine.agents().iter().filter(|a| a.selectable()).collect();
            match selectable.iter().find(|a| a.id == args) {
                Some(a) => {
                    choose_agent(engine, sid, app, &a.id, &a.name);
                }
                None if args.is_empty() => {
                    let items = selectable.iter().map(|a| PickItem { label: a.id.clone(), detail: format!("{}{}", a.description, if a.id == agent { "  (current)" } else { "" }), value: a.id.clone() }).collect();
                    app.open_picker(Picker::new(PickKind::Agent, "agent", items, ""));
                }
                None => err(app, format!("unknown agent; available: {}", selectable.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", "))),
            }
        }
        "sessions" | "resume" => {
            if name == "resume" && !args.is_empty() {
                let found = engine.store.lock().unwrap().find_sessions(args).unwrap_or_default();
                return Some(match found.len() {
                    0 => {
                        err(app, format!("no session matches '{args}'"));
                        Effect::None
                    }
                    1 => resume(host, app, found.into_iter().next().unwrap()),
                    n => {
                        err(app, format!("'{args}' matches {n} sessions; type more of the id"));
                        Effect::None
                    }
                });
            }
            let (all, archived) = (args == "all", args == "archived");
            let items = session_items(host, all, archived);
            if items.is_empty() {
                app.push_info("no sessions");
            } else {
                app.open_picker(Picker::new(PickKind::Session, if archived { "archived sessions" } else if all { "all sessions" } else { "sessions" }, items, ""));
            }
        }
        "new" => {
            let created = engine.store.lock().unwrap().create_session(&host.cwd, agent);
            return Some(match created {
                Ok(s) => Effect::Switch(s),
                Err(e) => {
                    err(app, e.to_string());
                    Effect::None
                }
            });
        }
        "rename" => {
            if args.is_empty() {
                err(app, "usage: /rename <new title>");
            } else if engine.store.lock().unwrap().set_title(sid, args).is_ok() {
                app.title = Some(args.to_string());
                app.push_info("renamed");
            }
        }
        "export" => {
            let path = if args.is_empty() { format!("moco-{}.md", crate::short(sid)) } else { args.to_string() };
            let path = std::path::Path::new(&host.cwd).join(path);
            let text = moco_core::export::export(&engine.store.lock().unwrap(), sid, &moco_core::export::Options::default()).map_err(|e| e.to_string());
            let write = |t: String| moco_core::auth::create_private(&path, false).and_then(|mut f| std::io::Write::write_all(&mut f, t.as_bytes())).map_err(|e| e.to_string());
            match text.and_then(write) {
                Ok(()) => app.push_info(format!("exported to {} (not redacted: check it for secrets before sharing)", crate::tilde(&path.to_string_lossy()))),
                Err(e) => err(app, format!("export failed: {e}")),
            }
        }
        "fork" => {
            let n =if args.is_empty() { Some(0) } else { args.parse::<usize>().ok() };
            match n {
                None => err(app, "usage: /fork [N]   (N = branch off before the Nth most recent prompt; no N copies everything)"),
                Some(n) => match engine.fork(sid, n) {
                    Ok(Some(f)) => return Some(Effect::Switch(f)),
                    Ok(None) => err(app, format!("this session has fewer than {n} prompt(s)")),
                    Err(e) => err(app, format!("store error: {e}")),
                },
            }
        }
        "archive" | "unarchive" => {
            let unarchive = name == "unarchive";
            let target = if args.is_empty() && !unarchive {
                engine.store.lock().unwrap().session(sid).ok().flatten()
            } else {
                let found = engine.store.lock().unwrap().find_sessions(args).unwrap_or_default();
                if found.len() != 1 {
                    err(app, format!("{} sessions match '{args}'", found.len()));
                    return Some(Effect::None);
                }
                found.into_iter().next()
            };
            if let Some(t) = target {
                engine.store.lock().unwrap().set_archived(&t.id, !unarchive).ok();
                app.push_info(format!("{} {}", if unarchive { "unarchived" } else { "archived" }, crate::short(&t.id)));
                if !unarchive && t.id == sid {
                    if let Ok(n) = engine.store.lock().unwrap().create_session(&host.cwd, agent) {
                        return Some(Effect::Switch(n));
                    }
                }
            }
        }
        "undo" => match engine.undo(sid) {
            Ok(UndoResult::Done(r)) => {
                app.push_info(format!("undone: {} message(s) hidden{}", r.hidden_messages, if r.files_restored { format!(", {} file(s) restored, {} removed", r.restored.len(), r.deleted.len()) } else { "; no file snapshot for this turn, so only the conversation was rolled back".into() }));
                files(app, &r);
                app.push_info("/undo goes further back, /redo brings it all back, sending a message makes the undo permanent");
                return Some(Effect::Reload);
            }
            Ok(UndoResult::NothingToUndo) => app.push_info("nothing to undo"),
            Ok(UndoResult::Busy) => err(app, "session is busy"),
            Ok(UndoResult::Failed(e)) => err(app, format!("undo failed: {e}")),
            Err(e) => err(app, format!("store error: {e}")),
        },
        "redo" => match engine.redo(sid) {
            Ok(UndoResult::Done(r)) => {
                app.push_info(format!("redone: {} file(s) restored, {} removed", r.restored.len(), r.deleted.len()));
                files(app, &r);
                return Some(Effect::Reload);
            }
            Ok(UndoResult::NothingToUndo) => app.push_info("nothing to redo"),
            Ok(UndoResult::Busy) => err(app, "session is busy"),
            Ok(UndoResult::Failed(e)) => err(app, format!("redo failed: {e}")),
            Err(e) => err(app, format!("store error: {e}")),
        },
        "diff" => match engine.session_diff(sid) {
            Ok(DiffResult::Files(d)) if d.is_empty() => app.push_info("no changes since the session started"),
            Ok(DiffResult::Files(d)) => {
                app.viewer = Some(super::app::Viewer {
                    files: d.into_iter().map(|f| super::app::ViewFile { path: f.path, adds: f.additions, dels: f.deletions, binary: f.binary, patch: f.patch }).collect(),
                    scroll: 0,
                });
            }
            Ok(DiffResult::NoSnapshots) => app.push_info("no snapshots yet: nothing has run in this session"),
            Ok(DiffResult::Failed(e)) => err(app, format!("diff failed: {e}")),
            Err(e) => err(app, format!("store error: {e}")),
        },
        "compact" => return Some(Effect::Compact),
        "classifier" => {
            if args.is_empty() {
                app.open_picker(Picker::new(PickKind::Classifier, "classifier (saves to user config)", classifier_items(engine), ""));
            } else {
                match apply_classifier_cmd(engine, &host.app_dir, args) {
                    Ok(msg) => app.push_info(msg),
                    Err(e) => err(app, e),
                }
            }
        }
        "theme" => {
            if args.is_empty() {
                let items = super::theme::available(&host.app_dir, std::path::Path::new(&host.cwd)).into_iter().map(|n| PickItem { detail: String::new(), label: n.clone(), value: n }).collect();
                app.open_picker(Picker::new(PickKind::Theme, "theme", items, ""));
            } else {
                set_theme(host, app, args);
            }
        }
        "queue" => {
            if args.is_empty() {
                let items = queue_items(app);
                if items.is_empty() {
                    app.push_info("no prompts are waiting (type while a turn runs: Enter steers it into the turn, Ctrl-Q or /queue <text> waits for the end)");
                } else {
                    app.open_picker(Picker::new(PickKind::Queue, "waiting prompts: Enter switches next-step/after-turn, Ctrl-D removes", items, ""));
                }
            } else {
                match (host.submit)(sid, args, moco_core::store::Mode::Queue, &moco_core::mentions::Origin::User) {
                    Ok((id, notes)) => {
                        for n in notes {
                            app.push_info(n);
                        }
                        app.queued.push(super::app::Queued { id, steer: false, text: args.to_string() });
                        return Some(Effect::Enqueued);
                    }
                    Err(e) => err(app, e),
                }
            }
        }
        "permissions" => match if args.is_empty() { engine.permissions_report(sid).map_err(|e| e.to_string()) } else { engine.manage_saved_permissions(sid, args).map_err(|e| e.to_string()) } {
            Ok(lines) => {
                for l in lines {
                    app.push_info(l);
                }
            }
            Err(e) => err(app, e),
        },
        "jobs" => {
            if args.is_empty() {
                let jobs = engine.background_jobs(None);
                if jobs.is_empty() {
                    app.push_info("no background jobs");
                } else {
                    let items = jobs.iter().map(|j| PickItem { label: format!("{} {}", j.id, crate::clip(j.title.lines().next().unwrap_or(""), 50)), detail: format!("{} {} {}s", j.kind, j.status, j.seconds), value: j.id.clone() }).collect();
                    app.open_picker(Picker::new(PickKind::Job, "background jobs: Enter shows output, Ctrl-D stops", items, ""));
                }
            } else if let Some(id) = args.strip_prefix("output") {
                match engine.job_output(id.trim(), 40) {
                    Ok(t) => app.rows.push(Row::Shell(t)),
                    Err(e) => err(app, e),
                }
            } else if let Some(id) = args.strip_prefix("kill") {
                match engine.kill_job(id.trim()) {
                    Ok(t) => app.push_info(t),
                    Err(e) => err(app, e),
                }
            } else {
                err(app, "usage: /jobs [output <id> | kill <id>]");
            }
        }
        "skills" => {
            if host.skills.is_empty() {
                app.push_info("no skills found (put SKILL.md folders in .moco/skills, .claude/skills or the config skills dir)");
            }
            for (n, d) in &host.skills {
                app.push_info(format!("  {n:<20} {}", crate::clip(d, 90)));
            }
        }
        "commands" => {
            if let Some(m) = &host.manager {
                for p in m.prompts() {
                    app.push_info(format!("  /{:<18} {}  [mcp]", p.command, crate::clip(&p.description, 70)));
                }
            }
            for (n, d) in &host.custom_commands {
                app.push_info(format!("  /{n:<18} {}", crate::clip(d, 80)));
            }
        }
        "mcp" => {
            let Some(m) = &host.manager else {
                app.push_info("no MCP servers configured (add `mcp.servers` to moco.jsonc)");
                return Some(Effect::None);
            };
            if let Some(n) = args.strip_prefix("reconnect") {
                if m.reconnect(n.trim()) {
                    app.push_info(format!("reconnecting '{}'; /mcp shows its state", n.trim()));
                } else {
                    err(app, format!("no enabled MCP server '{}'", n.trim()));
                }
            } else if let Some(n) = args.strip_prefix("logout") {
                match m.logout(n.trim()) {
                    Ok(true) => app.push_info(format!("forgot the stored sign-in for '{}'", n.trim())),
                    Ok(false) => app.push_info(format!("no stored sign-in for '{}'", n.trim())),
                    Err(e) => err(app, e),
                }
            } else if let Some(n) = args.strip_prefix("auth") {
                let name = n.trim();
                if name.is_empty() {
                    err(app, "usage: /mcp auth <name>");
                    return Some(Effect::None);
                }
                if app.auth.is_some() {
                    err(app, "a sign-in is already in progress");
                    return Some(Effect::None);
                }
                return Some(Effect::McpAuth(name.to_string()));
            }
            for i in m.status() {
                app.push_info(format!("  {:<14} {}   [{}]", i.name, moco_core::mcp::manager::describe(&i), crate::clip(&i.command, 50)));
            }
        }
        _ => return None,
    }
    Some(Effect::None)
}

/// Resume a session of this directory.
pub fn resume(host: &Host, app: &mut App, s: Session) -> Effect {
    if s.directory != host.cwd {
        err(app, format!("that session belongs to {}; start moco there, or use `moco --session {}`", crate::tilde(&s.directory), crate::short(&s.id)));
        return Effect::None;
    }
    Effect::Switch(s)
}

/// Transcript rows for a stored conversation. Messages hidden by a pending undo are left out.
pub fn history_rows(messages: &[Message], hidden_from: Option<&str>) -> Vec<Row> {
    let mut rows = vec![];
    for m in messages.iter().filter(|m| hidden_from.is_none_or(|h| m.id.as_str() < h)) {
        match m.kind.as_str() {
            "user" => {
                if let Some(t) = m.data["text"].as_str().filter(|t| !t.is_empty()) {
                    rows.push(Row::User(t.to_string()));
                }
            }
            "synthetic" => {
                if let Some(t) = m.data["text"].as_str().filter(|t| !t.is_empty()) {
                    rows.push(Row::Info(format!("[{}]", t.lines().next().unwrap_or(""))));
                }
            }
            "compaction" => rows.push(Row::Info("(earlier messages were summarized)".into())),
            "assistant" => {
                for p in m.data["parts"].as_array().into_iter().flatten() {
                    match p["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = p["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                rows.push(Row::Assistant(t.to_string()));
                            }
                        }
                        Some("tool") => {
                            let name = p["name"].as_str().unwrap_or("").to_string();
                            let state = match p["state"]["status"].as_str() {
                                Some("completed") => ToolState::Done,
                                Some("error") => ToolState::Failed(p["state"]["error"].as_str().unwrap_or("error").to_string()),
                                _ => ToolState::Failed("interrupted".into()),
                            };
                            let output = super::diff::output_head(p["state"]["output"].as_str().unwrap_or(""), 12);
                            rows.push(Row::Tool { id: p["callID"].as_str().unwrap_or("").to_string(), depth: 0, agent: String::new(), summary: crate::summary(&name, &p["input"]), detail: super::diff::tool_detail(&name, &p["input"]), output, name, state, auto: None });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn engine_with_session() -> (Engine, String) {
        use moco_core::provider::fake::FakeProvider;
        let store = moco_core::store::Store::open_memory().unwrap();
        let sid = store.create_session("/tmp", "build").unwrap().id;
        let cfg = moco_core::engine::EngineConfig::new("test-model", std::env::temp_dir().join("moco-builtin-test"));
        (Engine::new(store, Box::new(FakeProvider::new(vec![])), cfg), sid)
    }

    fn rows_text(app: &App) -> Vec<String> {
        app.rows.iter().map(|r| match r {
            Row::Error(t) => format!("error: {t}"),
            Row::Info(t) => format!("info: {t}"),
            _ => String::new(),
        }).collect()
    }

    #[test]
    fn a_failing_set_model_shows_an_error_and_not_the_success_message() {
        let (engine, sid) = engine_with_session();
        let mut app = App::new("test-model", "build");
        choose_model(&engine, &sid, &mut app, "anthropic/x", "");
        assert_eq!(rows_text(&app), ["info: model: anthropic/x"]);

        engine.store().exec_for_test("create trigger no_model before update of model on session begin select raise(abort, 'disk full'); end");
        let mut app = App::new("test-model", "build");
        choose_model(&engine, &sid, &mut app, "anthropic/y", "");
        let rows = rows_text(&app);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].starts_with("error: the model choice could not be saved") && rows[0].contains("disk full"), "{rows:?}");
        assert!(!rows.iter().any(|r| r.contains("model: anthropic/y")));
    }

    #[test]
    fn failing_effort_agent_and_mode_changes_do_not_report_success() {
        let (engine, sid) = engine_with_session();
        engine.store().exec_for_test(
            "create trigger no_variant before update of variant on session begin select raise(abort, 'disk full'); end;
             create trigger no_agent before update of agent on session begin select raise(abort, 'disk full'); end;
             create trigger no_mode before update of permission_mode on session begin select raise(abort, 'disk full'); end",
        );
        let mut app = App::new("test-model", "build");
        choose_effort(&engine, &sid, &mut app, Some("high"));
        choose_agent(&engine, &sid, &mut app, "plan", "Plan");
        set_permission_mode(&engine, &sid, &mut app, PermissionMode::Auto);
        let rows = rows_text(&app);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(rows.iter().all(|r| r.starts_with("error: ") && r.contains("could not be saved")), "{rows:?}");
    }

    fn msg(id: &str, kind: &str, data: serde_json::Value) -> Message {
        Message { id: id.into(), session_id: "s".into(), kind: kind.into(), data }
    }

    #[test]
    fn stored_conversations_become_rows_without_the_undone_part() {
        let ms = vec![
            msg("m1", "user", json!({"text": "read it"})),
            msg("m2", "assistant", json!({"parts": [
                {"type": "text", "text": "Sure."},
                {"type": "tool", "name": "read", "input": {"path": "a.rs"}, "state": {"status": "completed", "output": "x"}},
                {"type": "tool", "name": "read", "input": {"path": "b.rs"}, "state": {"status": "error", "error": "no such file"}},
                {"type": "native", "provider": "p", "data": {}}]})),
            msg("m3", "synthetic", json!({"text": "job done\nmore"})),
            msg("m4", "user", json!({"text": "undone prompt"})),
            msg("m5", "assistant", json!({"parts": [{"type": "text", "text": "undone answer"}]})),
        ];
        let rows = history_rows(&ms, Some("m4"));
        assert_eq!(rows.len(), 5);
        assert!(matches!(&rows[0], Row::User(t) if t == "read it"));
        assert!(matches!(&rows[1], Row::Assistant(t) if t == "Sure."));
        assert!(matches!(&rows[2], Row::Tool { name, summary, state: ToolState::Done, .. } if name == "read" && summary == "a.rs"));
        assert!(matches!(&rows[3], Row::Tool { state: ToolState::Failed(e), .. } if e == "no such file"));
        assert!(matches!(&rows[4], Row::Info(t) if t == "[job done]"));
        assert_eq!(history_rows(&ms, None).len(), 7);
    }

    #[test]
    fn classifier_command_switches_backends_threshold_and_persists_user_config() {
        let (engine, _) = engine_with_session();
        let app_dir = std::env::temp_dir().join(moco_core::id::new_id("moco-cls-cmd"));
        std::fs::create_dir_all(&app_dir).unwrap();

        let msg = apply_classifier_cmd(&engine, &app_dir, "typesafe-jev 0.15").unwrap();
        assert!(msg.contains("typesafe-jev") && msg.contains("0.15"), "{msg}");
        let loaded = moco_core::config::load(&app_dir, &app_dir).classifier.settings().unwrap();
        assert!(matches!(loaded.backend, moco_core::classifier::Backend::TypeSafeJev { threshold, .. } if (threshold - 0.15).abs() < 1e-6));

        let msg = apply_classifier_cmd(&engine, &app_dir, "threshold 0.3").unwrap();
        assert!(msg.contains("0.30"), "{msg}");
        let loaded = moco_core::config::load(&app_dir, &app_dir).classifier.settings().unwrap();
        assert!(matches!(loaded.backend, moco_core::classifier::Backend::TypeSafeJev { threshold, .. } if (threshold - 0.3).abs() < 1e-6));

        apply_classifier_cmd(&engine, &app_dir, "llm").unwrap();
        assert!(matches!(engine.classifier_settings().unwrap().backend, moco_core::classifier::Backend::Llm));
        assert!(apply_classifier_cmd(&engine, &app_dir, "threshold 0.2").is_err(), "threshold is Jev-only");

        apply_classifier_cmd(&engine, &app_dir, "off").unwrap();
        assert!(engine.classifier_settings().is_none());
        assert!(moco_core::config::load(&app_dir, &app_dir).classifier.settings().is_none());

        let _ = std::fs::remove_dir_all(app_dir);
    }
}
