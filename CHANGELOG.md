# Changelog

All notable changes to moco are documented in this file.

## [0.2.3] - 2026-12-05

### New features
- **Provider-agnostic startup (#41):** Removed the hardcoded default Anthropic provider. moco now auto-selects the newest model when one provider is configured, opens the model picker when multiple providers are connected, and shows a provider-neutral setup message when none are configured. `--continue` and `--session` resume non-Anthropic sessions without requiring `--model`.
- **Default model selection (#44):** Added `/model default [provider/model]` (TUI and `--plain`) and `Ctrl-S` in the `/model` picker to save the default model to user config while preserving JSONC comments and formatting.
- **Small model selection (#46):** Added `/model small [provider/model]`, `/model small default`, `/model small clear`, and `Ctrl-S` in the `/model small` picker to configure the small model per session or as a user default.
- **TypeSafe Jev command classifier & `/classifier` (#48):** Added an optional TypeSafe Jev backend (`POST https://api.typesafe.ai/v1/systemone`) with configurable risk threshold, pre-send secret/private-key blocking across all classifiers, and the `/classifier` command/picker (`typesafe-jev`, `llm`, `threshold`, `off`). Default behavior without TypeSafe configured is unchanged.
- **Model catalog improvements (#5, #10, #29, #30):** Stale model catalogs refresh in the background on startup (`MOCO_CATALOG_AUTO_REFRESH=0` disables), `moco models` filters deprecated/non-text models and sorts newest-first (`--all` shows older models), OpenAI `--refresh` intersects with `GET /v1/models`, and the embedded catalog snapshot was updated.

### Fixes
- **Snapshots & ignore handling (#23, #35):** Bounded snapshot captures so oversized trees fail fast before reading/writing blobs, skipped `node_modules` and `CACHEDIR.TAG`-tagged build directories, and stopped non-git directories from inheriting stray ancestor `.gitignore` files.
- **macOS Seatbelt sandbox (#36):** Fixed subpath rule formatting so sandbox paths are written without trailing slashes on Mojave.
- **OpenAI Responses & Gemini (#6, #12, #38):** Improved nested error detail reporting for OpenAI Responses events and added Gemini's dummy thought signature on unsigned function calls.
- **Web search throttling (#11):** Paced web searches and paused a provider after a 429 or captcha response.

### Documentation
- Added a user manual, step-by-step installation instructions (including OpenAI, Google, and macOS quarantine removal), `SECURITY.md`, and `LICENSE`.

## [0.2.2] - 2026-11-14

### Changes
- **OpenAI Responses default:** Made the OpenAI Responses protocol the default for the built-in `openai` provider (with `"protocol": "openai-chat"` available to opt back into Chat Completions).
- **Per-model OpenAI reasoning effort:** Offered reasoning effort levels tailored to each OpenAI model family.
- **Google Gemini:** Verified live Gemini 3.x/4 tool-call support.

### Fixes
- Stopped retrying OpenAI's "no credits remaining" HTTP 429 responses as transient rate limits.

## [0.2.1] - 2026-11-12

### Fixes
- **Core 2 Duo (Merom) compatibility:** Built the macOS release binary with `-C target-cpu=core2` and `-Zbuild-std` so it no longer crashes with `Illegal instruction: 4` (SSE4.1) on 2006–2007 Core 2 Duo Macs running OS X 10.7 Lion.

## [0.2.0] - 2026-11-12

### Security & permissions hardening
- **Project config isolation:** Blocked project configs from relaxing `permission_mode`, `permission_preset`, or `sandbox`, raising limits, setting `small_model`, or redirecting provider credentials; fingerprinted every field of project-defined commands before approval.
- **Shell, symlink & sandbox hardening:** Stripped provider API keys from MCP servers, formatters, and checks; hardened macOS Seatbelt sandbox profiles against credential reads and code planting; checked read permissions across `grep`, `edit`, `patch`, and `@` mentions; prevented symlink-swap races in file tools; kept inline interpreter payloads, `osascript`, `truncate`, and `rsync --delete` out of the auto-mode classifier.
- **Network & storage hardening:** Created the data directory with `0700` permissions, restricted `{file:}` config values to regular files, hardened OAuth randomness, redirects, and SSE caps, and hardened the release workflow with pinned actions and a read-only build job.

### Fixes & improvements
- **Lion entry point:** Built macOS release binaries with `-ld_classic` (`LC_UNIXTHREAD`) so they start cleanly on OS X 10.7 Lion.
- **Idle CPU reduction:** Replaced polling with `kqueue` exit waiting for shell commands and eliminated idle TUI redraws.
- **Model & TUI behavior:** Sized output token budgets per model with automatic continuation on truncation, displayed model refusals instead of ending turns silently, surfaced background job results when the TUI is idle, updated context/cost counters after compaction, and handled whole-second HFS+ snapshot mtimes reliably.
- Upgraded `rusqlite` to `0.32.1`.

## [0.1.0] - 2026-11-09

### Initial release
- Native Rust coding agent for **macOS 10.7 (Lion) through 10.14 (Mojave)** on Intel x86_64 (single binary built with Rust 1.78 and `MACOSX_DEPLOYMENT_TARGET=10.7`).
- **Interfaces:** Full-screen ratatui TUI (streaming Markdown, inline diffs, themes, keybindings, sidebar, steering/queuing, next-message ghost suggestions), line chat (`--plain`), and one-shot (`-p`) modes.
- **Providers:** Anthropic (with prompt caching and thinking-block replay), OpenAI-compatible, OpenAI Responses, and Google Gemini, backed by the models.dev catalog and cost/usage tracking.
- **Tools & extensions:** `read`, `write`, `edit`, `patch`, `glob`, `grep`, `shell` (foreground & background `/jobs`), `webfetch`, `websearch`, `todowrite`, `question`, `subagent`, `@` mentions (files, directories, images, PDFs), skills, custom slash commands, `AGENTS.md` instructions, formatter/check hooks, and MCP (stdio & Streamable HTTP with OAuth).
- **Safety & sessions:** Manual and auto permission modes with the `careful` preset, LLM shell command classifier, macOS Seatbelt sandboxing, spending guardrails (`--max-cost`, `--max-steps`), SQLite session persistence, working-tree snapshots (`/undo`, `/redo`, `/diff`), compaction (`/compact`), and session export (`/export`).
