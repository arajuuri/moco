//! Built-in `moco_docs` tool: grounds answers about moco itself in the running binary's embedded docs and live
//! runtime state, loaded on demand rather than injected into every system prompt (issue #64).
use super::*;

#[derive(Clone, Copy)]
pub struct DocEntry {
    pub id: &'static str,
    pub path: &'static str,
    pub summary: &'static str,
    pub content: &'static str,
}

pub const DOCS: &[DocEntry] = &[
    DocEntry {
        id: "readme",
        path: "README.md",
        summary: "Overview, supported macOS versions, feature list, and safety disclaimer",
        content: include_str!("../../../../README.md"),
    },
    DocEntry {
        id: "user-guide",
        path: "USER-GUIDE.md",
        summary: "Getting started, quick reference, and day-to-day usage guide",
        content: include_str!("../../../../USER-GUIDE.md"),
    },
    DocEntry {
        id: "usage",
        path: "docs/usage.md",
        summary: "Authoritative CLI flags, subcommands, slash commands, config, providers, MCP, skills, permissions, sandbox, and logs",
        content: include_str!("../../../../docs/usage.md"),
    },
    DocEntry {
        id: "macos-10.7",
        path: "docs/macos-10.7.md",
        summary: "macOS 10.7 (Lion) through 10.14 (Mojave) support, Core 2 Duo build, libc shim, and verified behavior",
        content: include_str!("../../../../docs/macos-10.7.md"),
    },
    DocEntry {
        id: "architecture",
        path: "docs/architecture.md",
        summary: "Internal architecture: modules, step loop, storage, permissions, providers, MCP, and invariants",
        content: include_str!("../../../../docs/architecture.md"),
    },
];

pub struct MocoDocs;

impl Tool for MocoDocs {
    fn name(&self) -> &'static str {
        "moco_docs"
    }

    fn description(&self) -> String {
        "Read moco's own built-in documentation and live runtime setup. Use this whenever the user asks about moco \
         itself (CLI flags, subcommands, slash commands, config keys, providers, permissions, sandbox, MCP, skills, \
         sessions, macOS 10.7 support, or their current setup) instead of answering from memory."
            .into()
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "doc": {
                    "type": "string",
                    "description": "Which document or view to read: 'index' (default), 'runtime' (live version, mode, providers, MCP, skills, paths), 'readme', 'user-guide', 'usage', 'macos-10.7', or 'architecture'."
                },
                "section": {
                    "type": "string",
                    "description": "Optional heading substring (case-insensitive) to return only that section of 'doc'."
                },
                "query": {
                    "type": "string",
                    "description": "Optional keyword search (case-insensitive) across 'doc', or across all embedded docs when 'doc' is omitted or 'index'."
                }
            }
        })
    }

    fn run(&self, input: &Value, ctx: &ToolCtx) -> Result<ToolOutput, ToolError> {
        let doc_id = opt_str(input, "doc").unwrap_or("index");
        let section = opt_str(input, "section");
        let query = opt_str(input, "query");

        ctx.permit("moco_docs", vec![doc_id.to_string()], vec!["*".into()])?;

        if doc_id == "runtime" {
            return Ok(ToolOutput { text: ctx.host.runtime_info(), metadata: json!({"doc": "runtime"}) });
        }

        if let Some(q) = query {
            let scope: Vec<&DocEntry> = if doc_id == "index" {
                DOCS.iter().collect()
            } else {
                vec![find_doc(doc_id)?]
            };
            let text = search_docs(&scope, q);
            return Ok(ToolOutput { text, metadata: json!({"doc": doc_id, "query": q}) });
        }

        if doc_id == "index" {
            return Ok(ToolOutput { text: render_index(), metadata: json!({"doc": "index"}) });
        }

        let entry = find_doc(doc_id)?;
        let text = if let Some(sec) = section {
            extract_section(entry, sec)?
        } else {
            format!("# {} ({})\n\n{}", entry.id, entry.path, entry.content)
        };
        Ok(ToolOutput { text, metadata: json!({"doc": entry.id, "path": entry.path}) })
    }
}

fn find_doc(id: &str) -> Result<&'static DocEntry, ToolError> {
    DOCS.iter().find(|d| d.id == id || d.path == id).ok_or_else(|| {
        let ids: Vec<&str> = DOCS.iter().map(|d| d.id).collect();
        ToolError::fail(format!("Unknown doc '{id}'. Available: index, runtime, {}", ids.join(", ")))
    })
}

fn headings(content: &str) -> Vec<(usize, &str, usize)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let level = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=4).contains(&level) && trimmed.as_bytes().get(level) == Some(&b' ') {
            out.push((idx, trimmed[level + 1..].trim(), level));
        }
    }
    out
}

fn render_index() -> String {
    let mut out = String::from("# moco built-in documentation\n\n");
    out.push_str("Call `moco_docs` with `doc` (plus optional `section` or `query`), or `doc: \"runtime\"` for live session/config facts.\n\n");
    for d in DOCS {
        out.push_str(&format!("## `{}` (`{}`)\n{}\n", d.id, d.path, d.summary));
        let top: Vec<&str> = headings(d.content).into_iter().filter(|(_, _, lvl)| *lvl == 2).map(|(_, t, _)| t).collect();
        if !top.is_empty() {
            out.push_str(&format!("Sections: {}\n", top.join(" | ")));
        }
        out.push('\n');
    }
    out
}

fn extract_section(entry: &DocEntry, query: &str) -> Result<String, ToolError> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Err(ToolError::fail("section must not be empty"));
    }
    let hs = headings(entry.content);
    let Some(pos) = hs.iter().position(|(_, title, _)| title.to_ascii_lowercase().contains(&q)) else {
        let available: Vec<&str> = hs.iter().filter(|(_, _, lvl)| *lvl <= 3).map(|(_, t, _)| *t).collect();
        return Err(ToolError::fail(format!(
            "No section matching '{query}' in `{}`. Available: {}",
            entry.id,
            available.join(", ")
        )));
    };
    let (start_line, title, level) = hs[pos];
    let end_line = hs[pos + 1..].iter().find(|(_, _, lvl)| *lvl <= level).map(|(l, _, _)| *l);
    let lines: Vec<&str> = entry.content.lines().collect();
    let slice = match end_line {
        Some(end) => &lines[start_line..end],
        None => &lines[start_line..],
    };
    Ok(format!("# {} ({} — {title})\n\n{}", entry.id, entry.path, slice.join("\n")))
}

fn search_docs(scope: &[&DocEntry], query: &str) -> String {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return "Query must not be empty.".into();
    }
    let mut matches = Vec::new();
    for d in scope {
        let hs = headings(d.content);
        let mut current_section = "(top)";
        let mut h_idx = 0;
        let mut count_in_doc = 0;
        for (line_no, line) in d.content.lines().enumerate() {
            while h_idx < hs.len() && hs[h_idx].0 <= line_no {
                current_section = hs[h_idx].1;
                h_idx += 1;
            }
            if line.to_ascii_lowercase().contains(&q) {
                matches.push(format!("- `{}` ({} § {}): {}", d.id, d.path, current_section, line.trim()));
                count_in_doc += 1;
                if count_in_doc >= 15 || matches.len() >= 40 {
                    break;
                }
            }
        }
        if matches.len() >= 40 {
            break;
        }
    }
    if matches.is_empty() {
        format!("No matches for '{query}' in the embedded moco docs.")
    } else {
        format!("Matches for '{query}':\n{}", matches.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::Env;
    use super::*;

    #[test]
    fn index_lists_all_docs_and_sections() {
        let env = Env::new();
        let out = MocoDocs.run(&json!({}), &env.ctx()).unwrap();
        for d in DOCS {
            assert!(out.text.contains(d.id) && out.text.contains(d.path), "missing {}", d.id);
        }
    }

    #[test]
    fn reads_a_section_and_rejects_unknown_doc_or_section() {
        let env = Env::new();
        let out = MocoDocs.run(&json!({"doc": "usage", "section": "MCP servers"}), &env.ctx()).unwrap();
        assert!(out.text.contains("mcp.servers") || out.text.contains("Streamable HTTP"), "{}", out.text);
        assert!(MocoDocs.run(&json!({"doc": "nonexistent"}), &env.ctx()).is_err());
        assert!(MocoDocs.run(&json!({"doc": "usage", "section": "definitely-not-a-section-xyz"}), &env.ctx()).is_err());
    }

    #[test]
    fn searches_across_embedded_docs() {
        let env = Env::new();
        let out = MocoDocs.run(&json!({"query": "MOCO_HOME"}), &env.ctx()).unwrap();
        assert!(out.text.contains("`usage`") && out.text.contains("MOCO_HOME"), "{}", out.text);
    }

    #[test]
    fn runtime_returns_host_info() {
        let env = Env::new();
        let out = MocoDocs.run(&json!({"doc": "runtime"}), &env.ctx()).unwrap();
        assert!(!out.text.is_empty());
    }

    #[test]
    fn every_markdown_doc_in_docs_and_root_is_embedded() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut expected = vec!["README.md".to_string(), "USER-GUIDE.md".to_string()];
        for entry in std::fs::read_dir(root.join("docs")).unwrap() {
            let p = entry.unwrap().path();
            if p.extension().and_then(|e| e.to_str()) == Some("md") {
                expected.push(format!("docs/{}", p.file_name().unwrap().to_str().unwrap()));
            }
        }
        expected.sort();
        let mut actual: Vec<String> = DOCS.iter().map(|d| d.path.to_string()).collect();
        actual.sort();
        assert_eq!(actual, expected, "DOCS table must stay in sync with root and docs/*.md");
    }

    #[test]
    fn every_doc_has_extractable_top_level_sections() {
        for d in DOCS {
            let top: Vec<&str> = headings(d.content).into_iter().filter(|(_, _, lvl)| *lvl == 2).map(|(_, t, _)| t).collect();
            assert!(!top.is_empty(), "{} should have ## headings", d.path);
            for h in top {
                let sec = extract_section(d, h).unwrap_or_else(|e| panic!("{}: {h}: {}", d.path, e.message()));
                assert!(sec.contains(h));
            }
        }
    }
}
