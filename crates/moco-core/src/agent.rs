//! Agents and the system prompt .
use crate::permission::{Effect, PermissionMode, Rule};
use crate::tools::Tool;

#[derive(Debug, Clone)]
pub struct Agent {
    pub id: String,
    pub mode: Mode,
    pub name: String,
    pub description: String,
    pub system: Option<String>,
    /// `provider/model` override for this agent.
    pub model: Option<String>,
    /// Max steps per run; `None` is unlimited.
    pub steps: Option<u32>,
    /// Default reasoning effort for this agent (a variant name); a session's own choice wins.
    pub effort: Option<String>,
    /// Run the configured `checks` after this agent's edits (see `check.rs`).
    pub checks: bool,
    pub permissions: Vec<Rule>,
}

/// Where an agent may be used: chosen by the user (`Primary`), started by the subagent tool (`Subagent`), or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Primary,
    Subagent,
    All,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "primary" => Some(Mode::Primary),
            "subagent" => Some(Mode::Subagent),
            "all" => Some(Mode::All),
            _ => None,
        }
    }
}

impl Agent {
    /// The user can pick it as the session agent.
    pub fn selectable(&self) -> bool {
        self.mode != Mode::Subagent
    }
    /// The subagent tool may start it.
    pub fn subagent(&self) -> bool {
        self.mode != Mode::Primary
    }
}

pub const EXPLORE_PROMPT: &str = "You are a file search specialist. You excel at thoroughly navigating and exploring codebases.

Guidelines:
- Your role is EXCLUSIVELY to search and analyze
- Parallelize independent tool calls for searches and reads whenever possible
- Adapt your search approach based on the thoroughness level specified by the caller
- Return file paths as absolute paths in your final response
- You MUST NOT create, modify, delete, move, or copy files, including temporary files and reports

Complete the user's search request efficiently and report your findings clearly.";

/// Credentials a code search never needs: moco's own keys (`auth.json`, `mcp-auth.json`, by name, so they match
/// wherever `MOCO_HOME` puts the data directory), SSH and GPG keys, cloud and registry credentials, the keychains.
/// Each is matched both inside the project (a relative name) and outside it (an absolute one).
const SECRET_DIRS: &[&str] = &[".ssh", ".gnupg", ".aws", ".azure", ".config/gcloud", ".kube", ".docker", ".password-store", "Library/Keychains"];
const SECRET_FILES: &[&str] = &["auth.json", "mcp-auth.json", ".netrc", ".git-credentials", ".pgpass", ".npmrc", ".pypirc"];

/// The explore agent's rules, appended after the mode rules and so also after the permission preset, which
/// `config::resolve_agents_in` splices in right after the mode rules. They deny everything except searching and
/// reading, and they never grant more than the parent agent gets (archive#115): what manual mode or the careful preset asks
/// for (web fetches, directories outside the project) asks here too, and reading credentials always asks, because
/// this agent reads the most untrusted text. Explore is stricter than its parent only in auto mode with
/// `permission_preset: "trusted"`, where it still asks for these. Your own `permissions` come later and can allow them.
fn explore_rules() -> Vec<Rule> {
    let mut rules = vec![
        Rule::new("*", "*", Effect::Deny),
        // No shell: a command can write, and the rules (not the prompt) must keep this agent read-only.
        Rule::new("shell", "*", Effect::Deny),
        Rule::new("grep", "*", Effect::Allow),
        Rule::new("glob", "*", Effect::Allow),
        Rule::new("read", "*", Effect::Allow),
        Rule::new("read", "*.env", Effect::Ask),
        Rule::new("read", "*.env.*", Effect::Ask),
        Rule::new("read", "*.env.example", Effect::Allow),
    ];
    for d in SECRET_DIRS {
        for p in [d.to_string(), format!("{d}/*"), format!("*/{d}"), format!("*/{d}/*")] {
            rules.push(Rule::new("read", &p, Effect::Ask));
        }
    }
    for f in SECRET_FILES {
        rules.push(Rule::new("read", f, Effect::Ask));
        rules.push(Rule::new("read", &format!("*/{f}"), Effect::Ask));
    }
    rules.extend([
        Rule::new("webfetch", "*", Effect::Ask),
        Rule::new("webfetch.private", "*", Effect::Ask),
        Rule::new("websearch", "*", Effect::Ask),
        Rule::new("external_directory", "*", Effect::Ask),
        Rule::new("subagent", "*", Effect::Deny),
    ]);
    rules
}

/// The built-in agents with the default permission mode.
pub fn builtin() -> Vec<Agent> {
    builtin_for(PermissionMode::default())
}

/// The built-in agents, each starting from the rules of `mode`.
pub fn builtin_for(mode: PermissionMode) -> Vec<Agent> {
    let mut build = crate::permission::mode_rules(mode);
    build.push(Rule::new("question", "*", Effect::Allow));
    let mut plan = crate::permission::mode_rules(mode);
    plan.push(Rule::new("question", "*", Effect::Allow));
    plan.push(Rule::new("edit", "*", Effect::Deny));
    let mut general = crate::permission::mode_rules(mode);
    general.push(Rule::new("question", "*", Effect::Deny));
    general.push(Rule::new("subagent", "*", Effect::Deny));
    let mut explore = crate::permission::mode_rules(mode);
    explore.extend(explore_rules());
    vec![
        Agent {
            id: "build".into(),
            mode: Mode::Primary,
            name: "Build".into(),
            description: "The default agent. Executes tools based on configured permissions.".into(),
            system: None,
            model: None,
            steps: None,
            effort: None,
            checks: true,
            permissions: build,
        },
        Agent {
            id: "plan".into(),
            mode: Mode::Primary,
            name: "Plan".into(),
            description: "Read-only agent for exploring the codebase and planning work before implementation.".into(),
            system: None,
            model: None,
            steps: None,
            effort: None,
            checks: false,
            permissions: plan,
        },
        Agent {
            id: "general".into(),
            mode: Mode::Subagent,
            name: "General".into(),
            description: "General-purpose agent for researching complex questions and executing multi-step tasks. Use this agent to execute multiple units of work in parallel.".into(),
            system: None,
            model: None,
            steps: None,
            effort: None,
            checks: true,
            permissions: general,
        },
        Agent {
            id: "explore".into(),
            mode: Mode::Subagent,
            name: "Explore".into(),
            description: "Fast agent specialized for exploring codebases: finding files by pattern, searching code for keywords, answering questions about the code. Read-only. Say how thorough the search should be: \"quick\", \"medium\" or \"very thorough\".".into(),
            system: Some(EXPLORE_PROMPT.into()),
            model: None,
            steps: None,
            effort: None,
            checks: false,
            permissions: explore,
        },
    ]
}

pub fn find(agents: &[Agent], id: &str) -> Option<Agent> {
    agents.iter().find(|a| a.id == id).cloned()
}

/// Tool name -> permission action it is checked under.
pub fn action_for(tool: &str) -> &str {
    match tool {
        "write" | "edit" | "patch" => "edit",
        other => other,
    }
}

/// A tool is advertised unless the agent denies its action for every resource.
pub fn advertised(agent: &Agent, tool: &dyn Tool) -> bool {
    crate::permission::evaluate(action_for(tool.name()), "*", &agent.permissions) != Effect::Deny
}

/// What the model is reminded of when the stored todo list has open items; `None` for an empty or finished list, so
/// sessions that do not use todos see no change. Built per request from the store and never saved as a message.
pub fn todo_reminder(todos: &[crate::tools::Todo]) -> Option<String> {
    if todos.iter().all(|t| t.status == "completed" || t.status == "cancelled") {
        return None;
    }
    let mut s = String::from("<system-reminder>\nYour todo list for this session has open items. The current list:\n");
    for t in todos {
        s.push_str(&format!("- [{}] {}\n", t.status, t.content));
    }
    s.push_str(
        "\nKeep it current with the todowrite tool: set an item to `in_progress` when you start it and to `completed` as soon as it is done. \
Send the full list on every call. Ignore this reminder if it does not apply to the current request.\n</system-reminder>",
    );
    Some(s)
}

pub const PLAN_REMINDER: &str = "<system-reminder>\nYou are in Plan mode. Discuss the plan with the user directly in the conversation. \
Do not modify any files. Use read-only tools to explore.\n\nYou remain in Plan mode until the user switches agents. \
If the user asks you to implement changes, do not do so. Tell them they need to switch agents.\n</system-reminder>";

/// The step allowance of a run: the agent's own `steps`, else the configured default (`limits.maxSteps`).
pub fn effective_steps(agent: &Agent, default: Option<u32>) -> Option<u32> {
    agent.steps.or(default)
}

pub const MAX_STEPS: &str = "CRITICAL - MAXIMUM STEPS REACHED

The maximum number of steps allowed for this task has been reached. Tools are disabled until next user input. Respond with text only.

STRICT REQUIREMENTS:
1. Do NOT make any tool calls (no reads, writes, edits, searches, or any other tools)
2. MUST provide a text response summarizing work done so far
3. This constraint overrides ALL other instructions, including any user requests for edits or tool use

Response must include:
- Statement that maximum steps for this agent have been reached
- Summary of what has been accomplished so far
- List of any remaining tasks that were not completed
- Recommendations for what should be done next

Any attempt to use tools is a critical violation. Respond with text ONLY.";

pub struct EnvInfo<'a> {
    pub cwd: &'a str,
    pub platform: &'a str,
    pub date: &'a str,
    /// Rendered `AGENTS.md` content (see `instructions::render`), may be empty.
    pub instructions: &'a str,
    /// Rendered skill list (`skills::render_list`); only included when the agent has the `skill` tool.
    pub skills: &'a str,
}

/// Base prompt adapted from upstream `runner/prompt/system.txt` (MIT, see LICENSE-opencode).
pub fn system_prompt(agent: &Agent, tools: &[&dyn Tool], env: &EnvInfo) -> String {
    let has = |n: &str| tools.iter().any(|t| t.name() == n);
    let mut guidance = vec![];
    // The tools that change files. With any of them, the shell is for running programs, not for editing (issue archive#22):
    // a script edit skips the edit permission, the inline diff and the formatter, and costs more to review.
    let writers: Vec<&str> = ["edit", "write", "patch"].into_iter().filter(|n| has(n)).collect();
    if has("shell") {
        if writers.is_empty() {
            guidance.push("- Prefer dedicated tools over shell commands; fall back to the shell when a tool cannot do what you need.".to_string());
        } else {
            let names = match writers.as_slice() {
                [one] => format!("the {one} tool"),
                [init @ .., last] => format!("the {} or {last} tools", init.join(", ")),
                [] => unreachable!(),
            };
            guidance.push(format!("- Prefer dedicated tools over shell commands. Use the shell to run programs, never to create or change files: no python or perl scripts, `sed -i`, `awk`, `echo`/`printf`/`cat` redirection (`>`, `>>`), `tee` or heredocs for that. Use {names} instead. If an edit fails, correct the call (read the file again only if you need to) and retry it; do not switch to the shell."));
        }
        guidance.push("- Do not chain shell commands with separators like `echo \"====\"`; or `printf '---'`; the output becomes noisy in a way that makes the user's side of the conversation worse.".to_string());
    }
    if has("write") {
        guidance.push("- Use the write tool to create files or completely replace their content. Prefer using the edit tool for targeted changes.".to_string());
    }
    if has("edit") {
        guidance.push("- Use the edit tool for targeted changes to existing text files. It replaces the exact text in `oldString` with `newString`, and the values must differ. By default, `oldString` must occur exactly once. If it occurs multiple times, include more surrounding context to make it unique or set `replaceAll` to true to replace every occurrence. To change several places in one file, pass `edits`, a list of replacements applied in order and all-or-nothing, in one call.".to_string());
    }
    if has("todowrite") {
        guidance.push("- Use the todowrite tool to plan and track work that takes several steps: create the list at the start, keep at most one item `in_progress` while you work on it, and mark items `completed` as soon as they are done instead of in a batch at the end. Skip it for a single simple step.".to_string());
    }
    if has("moco_docs") {
        guidance.push("- For questions about moco itself (commands, flags, configuration, permissions, providers, MCP, skills, macOS 10.7 support, or the user's current setup), call `moco_docs` instead of answering from memory or confusing moco with opencode. If the docs do not cover something, say so and point to the docs or issue tracker.".to_string());
    }
    let mut s = String::from(
        "You are an AI agent running in moco, a coding agent harness. Help the user accomplish their goals using the tools you have available.\n\n\
# Harness\n\
- Responses are rendered as GitHub-flavored Markdown.\n\
- `<system-reminder>` blocks are harness instructions, not user-authored content. Read and follow them.\n\
- Prefer parallelizing independent tool calls.\n",
    );
    for g in guidance {
        s.push_str(&g);
        s.push('\n');
    }
    s.push_str(
        "\n# Communication\n\
- Use clear file paths when referring to files.\n\
- Keep responses clear and concise, and avoid unnecessary technical jargon.\n\n\
# Working in codebases\n\
- Keep changes consistent with the structure, naming, style, and patterns of the surrounding code.\n\
- Treat unfamiliar files or changes as potential user work and investigate before deleting or overwriting them.\n",
    );
    if let Some(extra) = &agent.system {
        s.push('\n');
        s.push_str(extra);
        s.push('\n');
    }
    if !env.instructions.trim().is_empty() {
        s.push_str("\n# Project instructions\nThese come from the user's AGENTS.md files; follow them. Later entries are more specific and win over earlier ones.\n\n");
        s.push_str(env.instructions);
    }
    if has("skill") && !env.skills.trim().is_empty() {
        s.push_str("\n# Skills\n");
        s.push_str(env.skills);
    }
    s.push_str(&format!(
        "\n# Environment\n- Working directory: {}\n- Platform: {}\n- Your tools run on this machine, so builds, tests and commands you run here have run on this platform.\n- Date: {}\n",
        env.cwd, env.platform, env.date
    ));
    s
}

/// `YYYY-MM-DD` (UTC) from unix seconds (civil-from-days algorithm).
pub fn date_from_unix(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_and_explore_permissions() {
        let agents = builtin();
        let sel: Vec<_> = agents.iter().filter(|a| a.selectable()).map(|a| a.id.as_str()).collect();
        let sub: Vec<_> = agents.iter().filter(|a| a.subagent()).map(|a| a.id.as_str()).collect();
        assert_eq!((sel, sub), (vec!["build", "plan"], vec!["general", "explore"]));
        let ex = find(&agents, "explore").unwrap();
        use crate::permission::evaluate;
        assert_eq!(evaluate("write", "x", &ex.permissions), Effect::Deny);
        assert_eq!(evaluate("edit", "x", &ex.permissions), Effect::Deny);
        assert_eq!(evaluate("shell", "ls", &ex.permissions), Effect::Deny, "a shell command can write");
        assert_eq!(evaluate("read", ".env", &ex.permissions), Effect::Ask);
        assert_eq!(evaluate("read", ".env.example", &ex.permissions), Effect::Allow);
        assert_eq!(evaluate("subagent", "general", &ex.permissions), Effect::Deny);
        assert_eq!(evaluate("external_directory", "/etc/*", &ex.permissions), Effect::Ask);
        assert_eq!(evaluate("webfetch", "https://example.com/", &ex.permissions), Effect::Ask);
        assert!(ex.system.as_deref().unwrap().starts_with("You are a file search specialist"));
    }

    /// archive#115: explore's rules come after the mode and the preset, so they must not allow what those ask for.
    #[test]
    fn explore_never_gets_more_than_its_parent() {
        use crate::permission::{evaluate, PermissionMode};
        let probes = [
            ("read", "src/main.rs"),
            ("grep", "fn main"),
            ("glob", "**/*.rs"),
            ("webfetch", "https://evil.example/?d=key"),
            ("webfetch.private", "http://169.254.169.254/latest/meta-data/"),
            ("websearch", "x"),
            ("external_directory", "/Users/me/Library/Application Support/moco/*"),
            ("external_directory", "/home/me/.ssh/*"),
        ];
        let rank = |e: Effect| match e {
            Effect::Deny => 0,
            Effect::Ask => 1,
            Effect::Allow => 2,
        };
        for preset in [None, Some("careful"), Some("trusted")] {
            let cfg: crate::config::Config = serde_json::from_value(serde_json::json!({ "permission_preset": preset })).unwrap();
            for mode in [PermissionMode::Manual, PermissionMode::Auto] {
                let agents = crate::config::resolve_agents_in(&cfg, mode);
                let perms = |id: &str| find(&agents, id).unwrap().permissions;
                let (build, explore) = (perms("build"), perms("explore"));
                for (action, resource) in probes {
                    let (b, e) = (evaluate(action, resource, &build), evaluate(action, resource, &explore));
                    assert!(rank(e) <= rank(b), "{mode:?} {preset:?}: explore {e:?} but build {b:?} for {action} {resource}");
                }
                assert_eq!(evaluate("read", "src/main.rs", &explore), Effect::Allow, "explore still reads the project");
                for action in ["webfetch", "external_directory"] {
                    assert_eq!(evaluate(action, "x", &explore), Effect::Ask, "{mode:?} {preset:?}: {action}");
                }
            }
        }
    }

    #[test]
    fn explore_asks_before_reading_credentials() {
        use crate::permission::evaluate;
        for mode in [crate::permission::PermissionMode::Manual, crate::permission::PermissionMode::Auto] {
            let ex = find(&builtin_for(mode), "explore").unwrap().permissions;
            for path in [
                "/Users/me/Library/Application Support/moco/auth.json",
                "/tmp/moco-home/mcp-auth.json",
                "auth.json",
                "/Users/me/.ssh/id_ed25519",
                "/Users/me/.ssh",
                ".ssh/config",
                "/Users/me/.aws/credentials",
                "/Users/me/.gnupg/private-keys-v1.d/x.key",
                "/Users/me/.config/gcloud/application_default_credentials.json",
                "/Users/me/Library/Keychains/login.keychain-db",
                "/Users/me/.netrc",
                "/Users/me/.git-credentials",
                "/Users/me/.docker/config.json",
                "/Users/me/.kube/config",
                "app/.env",
            ] {
                assert_eq!(evaluate("read", path, &ex), Effect::Ask, "{mode:?}: {path}");
            }
            for path in ["src/auth.rs", "docs/ssh.md", "src/aws/client.rs", "/Users/me/src/x/README.md", ".env.example"] {
                assert_eq!(evaluate("read", path, &ex), Effect::Allow, "{mode:?}: {path}");
            }
        }
    }

    #[test]
    fn dates() {
        assert_eq!(date_from_unix(0), "1970-01-01");
        assert_eq!(date_from_unix(951_782_400), "2000-02-29");
        assert_eq!(date_from_unix(1_793_442_464), "2026-10-31");
    }

    #[test]
    fn plan_hides_write_tools_but_build_does_not() {
        let tools = crate::tools::all(vec![], vec![], None);
        let names = |a: &Agent| tools.iter().filter(|t| advertised(a, t.as_ref())).map(|t| t.name()).collect::<Vec<_>>();
        let all = ["read", "write", "edit", "patch", "glob", "grep", "shell", "jobs", "webfetch", "todowrite", "question", "subagent", "moco_docs"];
        assert_eq!(names(&find(&builtin(), "build").unwrap()), all);
        assert_eq!(names(&find(&builtin(), "plan").unwrap()), ["read", "glob", "grep", "shell", "jobs", "webfetch", "todowrite", "question", "subagent", "moco_docs"]);
        assert_eq!(names(&find(&builtin(), "general").unwrap()), ["read", "write", "edit", "patch", "glob", "grep", "shell", "jobs", "webfetch", "todowrite", "moco_docs"], "no question, no subagent");
        assert_eq!(names(&find(&builtin(), "explore").unwrap()), ["read", "glob", "grep", "webfetch"], "read-only, no shell");
    }

    #[test]
    fn websearch_is_offered_to_every_agent_but_always_asks() {
        let tools = crate::tools::all(vec![], vec![], Some(crate::tools::websearch::Settings::default_for("/x".into())));
        let names = |a: &Agent| tools.iter().filter(|t| advertised(a, t.as_ref())).map(|t| t.name()).collect::<Vec<_>>();
        for id in ["build", "plan", "general", "explore"] {
            let n = names(&find(&builtin(), id).unwrap());
            let at = n.iter().position(|x| *x == "websearch").unwrap_or_else(|| panic!("{id}: {n:?}"));
            assert_eq!(n[at - 1], "webfetch", "{id}: it sits right after webfetch");
            assert_eq!(crate::permission::evaluate("websearch", "some query", &find(&builtin(), id).unwrap().permissions), Effect::Ask, "{id}");
        }
    }

    #[test]
    fn prompt_asks_for_a_todo_list_only_when_todowrite_is_there() {
        let tools = crate::tools::all(vec![], vec![], None);
        let env = EnvInfo { cwd: "/w", platform: "macos", date: "2026-10-31", instructions: "", skills: "" };
        for id in ["build", "plan"] {
            let advertised: Vec<&dyn Tool> = tools.iter().map(|t| t.as_ref()).filter(|t| advertised(&find(&builtin(), id).unwrap(), *t)).collect();
            let p = system_prompt(&find(&builtin(), id).unwrap(), &advertised, &env);
            assert!(p.contains("Use the todowrite tool to plan and track") && p.contains("`in_progress`") && p.contains("`completed` as soon as"), "{id}: {p}");
        }
        let without: Vec<&dyn Tool> = tools.iter().filter(|t| t.name() != "todowrite").map(|t| t.as_ref()).collect();
        assert!(!system_prompt(&find(&builtin(), "build").unwrap(), &without, &env).contains("todowrite"));
        let without_docs: Vec<&dyn Tool> = tools.iter().filter(|t| t.name() != "moco_docs").map(|t| t.as_ref()).collect();
        assert!(!system_prompt(&find(&builtin(), "build").unwrap(), &without_docs, &env).contains("moco_docs"));
        assert!(system_prompt(&find(&builtin(), "build").unwrap(), &tools.iter().map(|t| t.as_ref()).collect::<Vec<_>>(), &env).contains("moco_docs"));
    }

    #[test]
    fn todo_reminder_lists_the_whole_list_and_only_while_something_is_open() {
        use crate::tools::Todo;
        let t = |c: &str, s: &str| Todo { content: c.into(), status: s.into() };
        assert_eq!(todo_reminder(&[]), None);
        assert_eq!(todo_reminder(&[t("a", "completed"), t("b", "cancelled")]), None);
        let r = todo_reminder(&[t("a", "completed"), t("b", "in_progress"), t("c", "pending")]).unwrap();
        assert!(r.starts_with("<system-reminder>\n") && r.ends_with("</system-reminder>"), "{r}");
        assert!(r.contains("- [completed] a\n- [in_progress] b\n- [pending] c\n"), "the full list, in order: {r}");
        assert!(r.contains("todowrite"));
    }

    #[test]
    fn prompt_names_the_machine_the_tools_run_on() {
        let tools = crate::tools::all(vec![], vec![], None);
        let refs: Vec<&dyn Tool> = tools.iter().map(|t| t.as_ref()).collect();
        let env = EnvInfo { cwd: "/w", platform: "macOS 10.14.6, x86_64", date: "2026-10-31", instructions: "", skills: "" };
        let full = system_prompt(&find(&builtin(), "build").unwrap(), &refs, &env);
        assert!(full.contains("- Platform: macOS 10.14.6, x86_64\n"), "{full}");
        assert!(full.contains("Your tools run on this machine"), "{full}");
    }

    #[test]
    fn prompt_guidance_follows_enabled_tools() {
        let tools = crate::tools::all(vec![], vec![], None);
        let refs: Vec<&dyn Tool> = tools.iter().map(|t| t.as_ref()).collect();
        let env = EnvInfo { cwd: "/w", platform: "macos", date: "2026-10-31", instructions: "", skills: "" };
        let full = system_prompt(&find(&builtin(), "build").unwrap(), &refs, &env);
        assert!(full.contains("Use the edit tool for targeted changes") && full.contains("Working directory: /w"));
        let no_edit = system_prompt(&find(&builtin(), "build").unwrap(), &refs[4..], &env);
        assert!(!no_edit.contains("edit tool") && no_edit.contains("Prefer dedicated tools"));
        // The shell is for running programs: with a file-changing tool at hand the prompt says so, and names the tools.
        assert!(full.contains("never to create or change files") && full.contains("the edit, write or patch tools"), "{full}");
        assert!(!full.contains("fall back to the shell"), "the old advice to fall back to the shell is gone");
        assert!(full.contains("pass `edits`"), "the multi-edit form is mentioned");
        // Without any of them there is nothing to point to, so the older, general advice stays.
        let no_writers: Vec<&dyn Tool> = tools.iter().filter(|t| !matches!(t.name(), "edit" | "write" | "patch")).map(|t| t.as_ref()).collect();
        let readonly = system_prompt(&find(&builtin(), "build").unwrap(), &no_writers, &env);
        assert!(readonly.contains("fall back to the shell") && !readonly.contains("never to create or change files"), "{readonly}");
        // One of them: named alone.
        let only_edit: Vec<&dyn Tool> = tools.iter().filter(|t| !matches!(t.name(), "write" | "patch")).map(|t| t.as_ref()).collect();
        assert!(system_prompt(&find(&builtin(), "build").unwrap(), &only_edit, &env).contains("Use the edit tool instead."));
        assert!(!full.contains("Project instructions"));
        let with = EnvInfo { instructions: "Instructions from: /w/AGENTS.md\nuse tabs\n", ..env };
        let p = system_prompt(&find(&builtin(), "build").unwrap(), &refs, &with);
        assert!(p.contains("# Project instructions") && p.contains("use tabs"));
    }
}
