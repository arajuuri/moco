# Project practices

How moco's issues are classified, prioritized, sized and tracked. Work lives in
[arajuuri/moco](https://github.com/arajuuri/moco) issues and the org project
[Moco](https://github.com/orgs/arajuuri/projects/1). Code conventions and commands are in
[AGENTS.md](AGENTS.md).

**Public repository.** This is a public repository. Only include information that can be public in issues, pull requests and comments—never post credentials, private hostnames, personal data or other confidential details.

**Issue references in the code and docs.** moco's tracker started over when the repository was made
public, and the earlier history lives in a private archive. A reference written `archive#113` is an
issue or pull request from that archive: it no longer links anywhere, but the comment around it says
what it was about. A plain `#12` is an issue in this repository.

**Principle: use GitHub's structured fields, not labels or title prefixes.** Type, priority,
status, size and estimate each have a field. Don't encode them in labels or in the title.

## Issue types

Set the issue **Type** (an organization-level field). Every issue has exactly one.

| Type | Use for | Examples |
|---|---|---|
| **Bug** | Existing code does the wrong thing: wrong results, crashes, hangs, data loss, security holes, silently swallowed errors. | archive#6 lost updates, archive#9 panic leaves session claimed, archive#1 credential redirect |
| **Feature** | A new capability that did not exist. | archive#25 spending limits, archive#26 check hooks, archive#28 shell classifier |
| **Enhancement** | An improvement to something that already works: performance, ergonomics, robustness that is not a defect. | archive#14 snapshot cost, archive#22 edit-tool robustness, archive#23 `sessions export` |
| **Task** | Work with no user-visible behavior change: cleanup, refactor, tooling, CI. | archive#20 duplicated transport code, archive#21 CI, archive#30 doc comment cleanup |

Rules of thumb:

- Ask "was it broken before?" Yes is a Bug, no and it is new is a Feature, and no and it is an
  improvement is an Enhancement.
- An unbounded-memory or resource-exhaustion failure is a Bug, not performance work.
- Types are defined for the whole `arajuuri` organization (Organization settings → Planning →
  Issue types). Add a type there if a genuinely new category appears. The Enhancement
  description is "Improvement to an existing feature or behavior."

## Priority

Set the **Priority** issue field: **Urgent**, **High**, **Medium** or **Low**.

- **High**: data loss or corruption, security problems, crashes or stuck sessions on common
  paths.
- **Medium**: real defects and valuable work with a workaround or limited blast radius.
- **Low**: polish, cleanup, rare edge cases, efficiency work that nobody feels yet.
- **Urgent**: reserved for drop-everything problems. Nothing has used it so far.

These definitions describe how the existing issues were triaged. They are guidance, not a
formula.

## Labels

Labels describe the **area**, not the type or priority. An issue can carry several.

| Label | Area |
|---|---|
| `security` | Vulnerabilities and hardening |
| `stability` | Crashes, races, resource handling |
| `performance` | Speed and memory efficiency |
| `error-handling` | Failure paths, ignored or mishandled errors |
| `code-quality` | Maintainability, duplication, lint |

GitHub's default labels (`documentation`, `accessibility`, `good first issue`, `help wanted`,
`question`, `duplicate`, `invalid`, `wontfix`) stay for their usual meaning.

Do not recreate `bug`, `enhancement` or `priority: *`. Type and Priority replaced them.

## Titles and bodies

- **Public content only:** issues and comments are public, so never include secrets, private infrastructure details or anything else that cannot be shared publicly.
- Titles are plain, descriptive sentences. **No `[High]`, `[Bug]`, `[Stability]` prefixes**;
  that information is in the fields.
- Bug reports should state where (files/functions), the problem, and a concrete failure
  scenario. Issues found while reviewing unmerged work say so ("Found in review of ... #N").
- Some older issue bodies still start with a `**Type:** ... **Priority:** ...` line. The fields
  are authoritative. Ignore or delete those lines.
- Link related issues with `#N` and say when one should land first.

## Status (project board)

The **Status** field on the Moco project:

| Status | Meaning |
|---|---|
| **Backlog** | Known, not yet triaged or scheduled. Default for new issues. |
| **Ready** | Triaged: type, priority, size and estimate are set, and nothing blocks starting. |
| **In progress** | Someone is actively working on it. |
| **In review** | A pull request is open and awaiting review. |
| **Done** | Merged or otherwise finished. Close the issue. |

Move an issue to In progress when work starts, not when it is merely planned.

## Pull requests

- One PR per issue. Put `Closes #N` in the description. If the work has no issue (a bug found
  while using moco, say), open the PR without one and say so in the description.
- Do not add pull requests to the project board, and do not set Status, Size, Estimate or
  Priority on them. The issue carries those fields: when the PR is open, move the issue to
  **In review**. A PR with no issue is not tracked on the board.
- Say in the PR description which checks were run and on which machine (Mojave and/or Linux),
  and which were not.

## Versions and releases

moco's version has two parts: a **release number** that changes rarely, and the **commit** of every other build, so
merges do not use up version numbers and any binary can still be traced to its source.

How to read a version (`moco --version`, the chat header, the first line of each log file):

| Version | Meaning |
|---|---|
| `0.1.0` | Built exactly at the release tag `v0.1.0`, from a clean tree. |
| `0.1.0-12-g1a2b3c4d5e` | Built 12 commits after `v0.1.0`, at commit `1a2b3c4d5e` (`git describe` style). |
| `0.1.0-12-g1a2b3c4d5e*` | The same, with uncommitted changes to tracked files. `moco --version` says so in words too. |
| `0.1.0-g1a2b3c4d5e` | At commit `1a2b3c4d5e`, before any release tag exists. |
| `0.1.0-unknown` | Built without git information: a copy with no `.git` and no `MOCO_GIT_DESCRIBE`. |

`moco --version` also prints the commit, whether there were uncommitted changes, the target and the minimum macOS.
To strict semver tools `0.1.0-12-g...` reads as a pre-release of 0.1.0; it is only a display string, and
`Cargo.toml` always holds the plain release number.

**What counts as a release:** a deliberate, named point on `main`, not every merge.

- Release when a build is installed on the test machines for ongoing use, or when a batch of merged issues changes
  how moco behaves for users (a new feature, a changed key, a changed default).
- Bump the minor number (`0.1.0` -> `0.2.0`) for major new features. Bump the patch number (`0.2.0` -> `0.2.1`)
  for everything else: fixes, smaller features, changed keys or defaults. A patch release can change what users
  see; it is not fix-only. Below 1.0 there is no compatibility promise.
- A fourth number for releases that only fix things (`0.2.1.1`) may be added later. It is not supported yet:
  `Cargo.toml` takes a three-part semver number, and the release workflow and `git describe` matching expect
  `vX.Y.Z` tags, so it needs changes there first.

**How to release:**

1. In a PR, set `version` in `[workspace.package]` (root `Cargo.toml`) to the new number and update `Cargo.lock`
   (`cargo build --locked` fails until you do). Merge it.
2. Run the release workflow on `main`:
   ```bash
   gh workflow run release.yml --ref main
   ```
   It tags the head of `main` `v0.2.0` (from the `Cargo.toml` number), builds the macOS binary at that tag (so it
   reports exactly `0.2.0`) with the classic linker that Lion needs (archive#113), runs the 10.7 checks
   (`scripts/check-macos-binary.sh`), and only then a separate `publish` job, the only one with write access, pushes
   the tag and publishes a GitHub release with `moco-0.2.0-macos-x86_64.tar.gz` and its SHA-256. A failed run leaves no tag. If
   `v0.2.0` already tags another commit, the run stops: bump the version. Running it again on the tagged commit
   rebuilds and replaces the release files. Download with `gh release download v0.2.0`.
3. Builds of that commit now report `0.2.0`. A build of a tagged commit whose `Cargo.toml` number differs prints a
   Cargo warning. Tagging by hand (`git tag -a v0.2.0 -m "moco 0.2.0" && git push origin v0.2.0` on a clean,
   up-to-date `main`) still works but publishes no binary.

Only tags of the form `vX.Y.Z` count (`git describe --match 'v[0-9]*'`); other tags are ignored.

**Builds without `.git`** (a copy synced to the Mojave machine, a tarball) cannot ask git. Pass the describe output
of the real checkout:

```bash
MOCO_GIT_DESCRIBE="$(git describe --tags --match 'v[0-9]*' --long --dirty --abbrev=10 --always)"
```

Otherwise they report `<release>-unknown`. The build never fails for lack of git. The rules are in
`crates/moco-core/build.rs` and `crates/moco-core/src/describe.rs`.

## Size and estimate

Two fields on the project, both set on every issue that still has work left.

**Size** is the relative effort, judged from the code touched, the design decisions involved
and the tests needed:

| Size | Meaning | Estimate (hours) |
|---|---|---|
| XS | One-spot change | 1 |
| S | A small, well-understood fix | 3 |
| M | Several files or a design decision | 8 |
| L | Cross-cutting, or starts with investigation | 20 |
| XL | Too big. Split it before starting. | none yet |

**Estimate** is a number of **hours of focused work, including tests and review**. Start from the
table, then adjust per issue: concurrency work gets a little more for careful tests (archive#7, archive#8,
archive#13 at 10), well-trodden fixes a little less (archive#1, archive#3, archive#17, archive#21 at 6), and an issue that begins
with an investigation more (archive#22 at 24).

- Estimates are guesses from reading the issue. For L items expect to be off by a factor of
  two.
- Estimate remaining work only. Leave it empty for Done and In progress items. Re-estimate when
  scope changes.
- The Backlog estimates currently add up to 232 hours.

## Working with the fields from the command line

Needs `gh auth refresh -s project` once for project access.

```bash
# Issue type (names: Bug, Feature, Enhancement, Task)
gh api -X PATCH repos/arajuuri/moco/issues/N -f type=Bug

# Priority issue field. The body must be JSON: the field id has to be an integer.
# Look ids up with: gh api orgs/arajuuri/issue-fields
# (`gh project field-list` shows Priority with no options: it is an issue field, not a
# project single-select field.)
echo '{"issue_field_values":[{"field_id":49312686,"value":"High"}]}' \
  | gh api -X POST repos/arajuuri/moco/issues/N/issue-field-values --input -

# Project fields (Status, Size, Estimate)
gh project field-list 1 --owner arajuuri --format json
gh project item-list 1 --owner arajuuri --limit 100 --format json
gh project item-edit --id ITEM_ID --project-id PROJECT_ID --field-id FIELD_ID \
  --single-select-option-id OPTION_ID        # Status and Size
gh project item-edit ... --number 8          # Estimate (hours)
```

Closed issues are not added to the project automatically. Add one with
`gh project item-add 1 --owner arajuuri --url ISSUE_URL --format json`; the `id` in the
output is the ITEM_ID for `item-edit`. The project id is `PVT_kwDOFOudCc4BpvtY`.

After a bulk change, read the values back before you trust them.
