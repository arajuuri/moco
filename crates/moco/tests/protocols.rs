//! End to end: the real `moco` binary talking to a local server that speaks the OpenAI Responses and Gemini protocols
//! (`tests/fake_llm.py`). Covers config -> provider registry -> adapter -> engine -> tool loop -> replay of the
//! provider's private data. Needs `python3`; skipped without it.
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

fn python_ok() -> bool {
    Command::new("python3").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn run(protocol: &str, base_path: &str) {
    let dir = std::env::temp_dir().join(format!("moco-e2e-{protocol}-{}", std::process::id()));
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("a.txt"), "ONE-LINE-OF-TEXT\n").unwrap();
    let violations = dir.join("violations.txt");

    let mut server = Command::new("python3").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_llm.py")).arg(&violations).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    BufReader::new(server.stdout.as_mut().unwrap()).read_line(&mut port).unwrap();
    let port = port.trim();

    let config = dir.join("moco.jsonc");
    std::fs::write(
        &config,
        format!(
            r#"{{ "providers": {{ "fake": {{ "base_url": "http://127.0.0.1:{port}{base_path}", "protocol": "{protocol}",
                 "models": {{ "m": {{ "limit": {{ "context": 100000, "output": 4000 }} }} }} }} }},
               "snapshots": false }}"#
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_moco"))
        .args(["--model", "fake/m", "--dir"])
        .arg(&work)
        .args(["-p", "Read a.txt and tell me what it says."])
        .env("MOCO_HOME", dir.join("home"))
        .env("MOCO_CONFIG", &config)
        .env_remove("ANTHROPIC_API_KEY")
        .output()
        .unwrap();
    let _ = server.kill();
    let _ = server.wait();
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    assert!(out.status.success(), "{protocol}: moco failed\nstdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("> read a.txt"), "{protocol}: the tool call is shown\n{stdout}");
    assert!(stdout.contains("The file says: ONE-LINE-OF-TEXT"), "{protocol}: the final answer quotes the file\n{stdout}");
    let problems = std::fs::read_to_string(&violations).unwrap_or_default();
    assert!(problems.is_empty(), "{protocol}: the server saw a bad request:\n{problems}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `moco -p --max-cost 0.01` on a priced model: the first step (a tool call) costs more than that, so the run stops
/// before the second step, says why on stderr and exits with status 3 (not 0, 1 for a failure or 2 for bad usage).
#[test]
fn max_cost_stops_a_one_shot_run_with_exit_status_3() {
    if !python_ok() {
        return eprintln!("skipped: python3 not available");
    }
    let dir = std::env::temp_dir().join(format!("moco-e2e-limit-{}", std::process::id()));
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("a.txt"), "ONE-LINE-OF-TEXT\n").unwrap();
    let violations = dir.join("violations.txt");
    let mut server = Command::new("python3").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_llm.py")).arg(&violations).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    BufReader::new(server.stdout.as_mut().unwrap()).read_line(&mut port).unwrap();
    let config = dir.join("moco.jsonc");
    std::fs::write(
        &config,
        format!(
            r#"{{ "providers": {{ "fake": {{ "base_url": "http://127.0.0.1:{}/v1", "protocol": "openai-responses",
                 "models": {{ "m": {{ "limit": {{ "context": 100000, "output": 4000 }}, "cost": {{ "input": 1000, "output": 1000 }} }} }} }} }},
               "snapshots": false }}"#,
            port.trim()
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_moco"))
        .args(["--model", "fake/m", "--max-cost", "0.01", "--dir"])
        .arg(&work)
        .args(["-p", "Read a.txt and tell me what it says."])
        .env("MOCO_HOME", dir.join("home"))
        .env("MOCO_CONFIG", &config)
        .env_remove("ANTHROPIC_API_KEY")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let _ = server.kill();
    let _ = server.wait();
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    assert_eq!(out.status.code(), Some(3), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("stopped: This turn has cost $0.1") && stderr.contains("(limit $0.0100)") && stderr.contains("--max-cost"), "{stderr}");
    assert!(!stdout.contains("The file says"), "the run did not get to its second step\n{stdout}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn openai_responses_round_trip_with_reasoning_replay() {
    if !python_ok() {
        return eprintln!("skipped: python3 not available");
    }
    run("openai-responses", "/v1");
}

#[test]
fn gemini_round_trip_with_thought_signature_replay() {
    if !python_ok() {
        return eprintln!("skipped: python3 not available");
    }
    run("gemini", "/v1beta");
}

/// `moco models` labels only the protocols still unverified live: OpenAI (on Responses since archive#185) is not one of them.
#[test]
fn moco_models_shows_no_experimental_label() {
    let dir = std::env::temp_dir().join(format!("moco-models-label-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("moco.jsonc");
    std::fs::write(&config, "{}").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_moco"))
        .arg("models")
        .current_dir(&dir)
        .env("MOCO_HOME", dir.join("home"))
        .env("MOCO_CONFIG", &config)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{text}");
    let line = |id: &str| text.lines().find(|l| l.split_whitespace().next() == Some(id)).unwrap_or_else(|| panic!("no {id} line in:\n{text}")).to_string();
    // No protocol is experimental any more (OpenAI Responses archive#185, Gemini archive#181).
    assert!(!line("openai").contains("experimental") && !line("google").contains("experimental"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn moco_models_filters_and_sorts_newest_first() {
    let dir = std::env::temp_dir().join(format!("moco-models-filter-{}", std::process::id()));
    let home = dir.join("home");
    std::fs::create_dir_all(home.join("cache")).unwrap();
    let config = dir.join("moco.jsonc");
    std::fs::write(&config, "{}").unwrap();
    std::fs::write(
        home.join("cache/models.json"),
        r#"{"p":{"npm":"@ai-sdk/openai-compatible","api":"http://x/v1","models":{
            "newest":{"limit":{"context":100000},"status":"beta","release_date":"2026-10-01"},
            "recent":{"limit":{"context":100000},"release_date":"2026-01-01"},
            "old":{"limit":{"context":100000},"release_date":"2024-01-01"},
            "deprecated":{"limit":{"context":100000},"status":"deprecated","release_date":"2026-10-01"},
            "audio-only":{"limit":{"context":100000},"modalities":{"output":["audio"]},"release_date":"2026-10-01"}
        }}}"#,
    )
    .unwrap();
    let run = |extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_moco"))
            .arg("models")
            .arg("p/")
            .args(extra)
            .current_dir(&dir)
            .env("MOCO_HOME", &home)
            .env("MOCO_CONFIG", &config)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let text = run(&[]);
    let n_pos = text.find("p/newest").expect(&text);
    let r_pos = text.find("p/recent").expect(&text);
    assert!(n_pos < r_pos, "newest-first order:\n{text}");
    assert!(text.contains("[beta]"), "beta marker:\n{text}");
    assert!(!text.contains("p/old") && !text.contains("p/deprecated") && !text.contains("p/audio-only"), "filtered:\n{text}");

    let all_text = run(&["--all"]);
    assert!(all_text.contains("p/old") && !all_text.contains("p/deprecated") && !all_text.contains("p/audio-only"), "--all:\n{all_text}");
    let _ = std::fs::remove_dir_all(dir);
}
