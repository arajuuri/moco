# macOS 10.7 (Lion) support

moco supports **macOS 10.7 (Lion) through 10.14 (Mojave), Intel x86_64**, with one binary built for a 10.7 deployment
target. This was built on the `macos-10.7` branch and merged into `main` (archive#82). This file records what supporting 10.7
changed and why, how to build, and what still needs checking on a real Lion machine.

## Why Rust 1.99 with a shim

Rust 1.74 raised the minimum macOS for `std` and the compiler to 10.12. Between 1.82 and 1.86, `rustc` also started
overriding `MACOSX_DEPLOYMENT_TARGET=10.7` with a 10.12 minimum. Initially moco pinned 1.73.0 (archive#82) and then
1.78.0 with a two-function shim (archive#100), which held back dependencies (`ratatui`, `rusqlite`, `ignore`) and
required `compat.rs` back-ports.

Since #1, moco uses **1.99.1** (current stable from rustup) on Linux and Mojave while still targeting macOS 10.7:

- `crates/moco/build.rs` passes `-mmacosx-version-min=10.7` to the linker for the `moco` binary on macOS, overriding
  `rustc`'s 10.12 minimum.
- `crates/moco/src/libc_shim.rs` defines the five 10.8+–10.12+ functions that Rust 1.99's `std`, `getrandom`, and
  dependencies import and Lion lacks: `getentropy` (10.12+), `clock_gettime` (10.12+), `CCRandomGenerateBytes` (10.10+),
  `fstatat$INODE64` (10.10+), and `dirfd` (10.8+). Defining them in the binary makes the linker bind calls there instead
  of importing them from `libSystem`. On 10.8+/10.12+ each forwards to the system's function; on Lion it falls back to
  `/dev/urandom`, `gettimeofday`/`mach_absolute_time`, `fcntl(F_GETPATH)` + `stat`/`lstat`, and `DIR.__dd_fd`.

## What changed

| Area | Change | Reason |
|---|---|---|
| Toolchain | `rust-toolchain.toml` and CI pin 1.99.1; `rust-version = "1.99"` in the workspace | Current stable Rust (#1); 1.78 before that |
| Linker flag | `crates/moco/build.rs` passes `-mmacosx-version-min=10.7` for `moco` on macOS | Overrides `rustc` 1.86+'s forced 10.12 minimum |
| libc shim | `crates/moco/src/libc_shim.rs`: `getentropy`, `clock_gettime`, `CCRandomGenerateBytes`, `fstatat$INODE64`, `dirfd` | Lion lacks these 10.8+–10.12+ functions |
| Dependencies | Uncapped `ratatui` (0.30), `crossterm` (0.29), `rusqlite` (0.39), `ignore`/`globset`, `lru` (0.18) | No longer held back to 1.78 MSRV |
| `scripts/install.sh` | Deployment target 10.7; minos check accepts 10.7 or older; on macOS with rustup, `target-cpu=core2` with std rebuilt | The oldest Core 2 Duos have no SSE4.1 ("CPU" under Building) |

## Building

The supported build is Rust 1.99.1 through rustup on a newer Intel Mac (Mojave with the Xcode 11 Command Line Tools
works), with the binary copied to Lion:

```
rustup toolchain install 1.99.1 --component rust-src   # rust-toolchain.toml selects it inside the repo
export MACOSX_DEPLOYMENT_TARGET=10.7 CARGO_TARGET_DIR=$HOME/moco-target-107
export RUSTFLAGS="-C target-cpu=core2" RUSTC_BOOTSTRAP=1      # see "CPU" below
cargo build --release --locked -Zbuild-std=std,panic_abort --target x86_64-apple-darwin
# In a copy without .git, also pass MOCO_GIT_DESCRIBE (CONTRIBUTING.md "Versions and releases"), or the
# version reads 0.1.0-unknown.
otool -l $HOME/moco-target-107/x86_64-apple-darwin/release/moco | grep -A3 -E 'LC_VERSION_MIN_MACOSX|LC_BUILD_VERSION'   # must say 10.7
```

**CPU.** rustc's `x86_64-apple-darwin` target assumes a Penryn CPU, and rustup's prebuilt std is compiled for it, so
both use SSE4.1. The first Core 2 Duo Macs (Merom, 2006-2007) run Lion but stop at SSSE3, and such a binary dies
there with "Illegal instruction: 4": moco 0.2.0 crashed that way on a 2007 MacBook (Core 2 Duo T7500) right after
printing its `--version` line (2026-11-12). `-C target-cpu=core2` covers moco and its dependencies, and
`-Zbuild-std` rebuilds std with it (rustc's own integer formatting used SSE4.1). `-Zbuild-std` is unstable;
`RUSTC_BOOTSTRAP=1` enables it on the pinned 1.78 compiler, and it needs the `rust-src` component and an explicit
`--target`, which puts the binary under `x86_64-apple-darwin/`. Build scripts and proc macros still use the prebuilt
std, which is fine: they only run on the build machine. `scripts/install.sh` and the release workflow build this way.
MacPorts' Rust (below) already targets `core2`, std included. `scripts/check-macos-binary.sh` fails on SSE4.1,
SSE4.2 or POPCNT instructions outside code that checks the CPU first.

Before copying the binary, also check that it links nothing newer than Lion has. `otool -L` should list only
`libSystem` and `libiconv`. `nm -u <binary> | grep -E 'getentropy|clock_gettime|CCRandomGenerateBytes|dirfd|fstatat|os_unfair_lock|ulock'` should print
nothing (all of those need 10.8+). `scripts/check-macos-binary.sh <binary>` runs all of these checks.

The entry point must be `LC_UNIXTHREAD` (`otool -l <binary> | grep -E 'cmd LC_(MAIN|UNIXTHREAD)'`). `LC_MAIN` exists
only from 10.8: Lion's kernel finds no entry point and the binary dies at launch with "Illegal instruction: 4" or
"Segmentation fault: 11" (archive#113). Xcode 11's linker and MacPorts `ld64` write `LC_UNIXTHREAD` for a 10.7 target. The
linker in Xcode 15 and later always writes `LC_MAIN`; its classic linker still writes `LC_UNIXTHREAD`, so builds with
a newer Xcode need `RUSTFLAGS="-C link-arg=-ld_classic"`. The release workflow does this on GitHub's
`macos-15-intel` runner (Xcode 16.4, SDK 15.5); a v0.1.0 build made that way ran on Lion 10.7.5 (2026-11-10).

### Building on Lion

rustup can't run on Lion (`rustup-init` needs 10.12+, and Lion's system curl can't negotiate TLS 1.2). MacPorts freezes
Rust at 1.78.0 for 10.11 and older, so Lion can no longer build current moco natively; build on Mojave (or CI) and copy
the binary over. The Lion test VM doesn't boot with 2 vCPUs (tried 2026-11-08), so it stays at 1.

## Verified, and not yet verified

Verified with Rust 1.78.0 and the libc shim (archive#100, 2026-11-08):
- Linux: clippy `-D warnings` passes and `cargo test` passes (604 tests).
- Mojave 10.14.6, official 1.78.0 from rustup: clippy passes, `cargo test` passes (607 tests, including the shim's
  fallback tests), and a clean release build takes 7m44s with 2 vCPUs. The binary has `LC_VERSION_MIN_MACOSX` 10.7,
  links only `libSystem` and `libiconv`, defines `getentropy` and `clock_gettime` itself, and every symbol it imports
  is exported by Lion's system libraries (checked against all 33,886 of them, extracted with `nm -gU`).
- Lion 10.7.5 with that binary: `--version`, `models --refresh` (HTTPS), `-p` against the Anthropic API (dummy key,
  `invalid x-api-key`) and `sessions` work. Those paths run the shim's fallbacks: std seeds `HashMap` keys with
  `getentropy` and reads its clocks with `clock_gettime`.
- Lion with MacPorts 1.78: the release build works (see "Building on Lion with MacPorts"). `cargo test` fails the same
  9 `moco-core` tests as before archive#100 (archive#97, archive#98) and passes the rest (603), including the shim tests, which on Lion run
  the fallbacks.

The rest of this section was verified with Rust 1.73.0, before archive#100.

Verified on Linux with Rust 1.73.0:
- The workspace builds.
- `cargo test` passes: 584 tests across both crates, including the TUI buffer and pty tests.
- clippy passes with `-D warnings`.
- The macOS-only code compiles there too, because it is gated with `cfg!` rather than `#[cfg]`, apart from one sandbox test.

Verified with a release build made on Mojave 10.14.6 (Apple clang 11.0.0, 10.14 SDK, `MACOSX_DEPLOYMENT_TARGET=10.7`):
- The 10.14 SDK links for 10.7 without problems; `crt1.10.6.o` is still in the SDK.
- `otool -l` reports `LC_VERSION_MIN_MACOSX` version 10.7. `otool -L` lists only `libSystem` and `libiconv`.
- Every one of the binary's 207 undefined symbols (`nm -u`) is exported by Lion's `/usr/lib/system/*.dylib`,
  `libSystem` or `libiconv`, so the bundled SQLite and ring use nothing newer than 10.7.

Verified on Lion 10.7.5 (11G63) with that binary:
- It starts: `--version`, `--help`, `models` and `sessions` work, and the SQLite store opens and migrates.
- HTTPS works: `moco models --refresh` downloads the catalog, and `-p` reaches the Anthropic API (checked with a dummy
  key, which gets `invalid x-api-key`). TLS is rustls/ring with the roots compiled in (`webpki-roots`), so Lion's old
  keychain and system TLS do not matter.
- moco's exact Seatbelt profile works under Lion's `sandbox-exec`, `(remote unix-socket)` included: writes outside the
  allowed subpaths are refused, `/tmp` is writable, and outbound network is blocked. The archive#123 profile (protected
  `.git/hooks`, `.git/config`, `.moco` and the like, credential reads denied) was checked there on 2026-11-10 with git
  1.7.12: commits, branches and checkout work inside it, and writes to the protected paths, renaming `.git` or the
  project, a hard link to `.git/config` and reading `auth.json` are refused. The same checks pass on Mojave.
  Lion's `sandbox-exec` refuses a `subpath` that ends in a slash ("subpaths must not end with a slash"). `$TMPDIR` ends
  in one on macOS, so for a while the profile failed outright and every sandboxed shell command exited 65 (found on
  2026-12-03, #36). Rule paths are now written without a trailing slash, and `no_rule_path_ends_in_a_slash` covers it.
- The TUI over an SSH pty (`TERM=xterm-256color`) draws the header, input box and spinner with Unicode box-drawing
  glyphs, sends a message, shows the error and exits cleanly.
- A real session with a valid Anthropic key (2026-11-08, TUI in auto mode): it read and edited a file, ran
  `python3 -m unittest` through the shell tool, and showed the suggested next message after each turn.

The same binary also runs on Mojave 10.14.6 (`--version`, `models --refresh`, `-p` against the API). macOS 10.8 to
10.13 should work for the same reasons (minimum OS 10.7, nothing newer linked, OS-independent TLS) but are untested.

**Not yet verified:**
- Lion's Terminal.app itself, as opposed to an SSH pty: true colour (`Color::Rgb`) themes and the glyphs (`MOCO_ASCII=1`
  is the fallback).
- A clean `cargo test` on Lion. With the MacPorts toolchain ("Building on Lion with MacPorts"), `cargo test
  --workspace` (2026-11-08, 11 min at 1 vCPU) passes 597 tests and fails 9, all in `moco-core`:
  - Seven snapshot, undo, diff and prune tests fail because Lion's disk is HFS+, which keeps mtimes to the whole
    second (APFS keeps nanoseconds). Six of them show a real gap (issue archive#97): snapshots reuse a file's hash when
    its size and mtime are unchanged, so an edit that keeps the size and lands in the same second as the previous
    snapshot is missed by undo and the session diff. This affects any HFS+ volume, not only Lion. The seventh
    assumed sub-second mtimes in its own timing.
  - Two background-job tests failed because they checked for the process with `pgrep`, which Lion lacks.

  Issue archive#98 fixed the last three (the job tests use `ps -A -o args=`, the prune test backdates mtimes and allows
  whole seconds). On 2026-11-09 they passed on Lion, and the full run (8 min at 1 vCPU) failed 5 of the 6 archive#97 tests
  (the count depends on timing) plus `a_hung_up_terminal_ends_moco_during_a_dialog`, which then passed three runs
  in a row on its own.
- macOS 10.7.0 to 10.7.4 and 10.8 to 10.13.
- `sw_vers` reports "Mac OS X 10.7.x", while `sysinfo` labels it "macOS 10.7.x". This is cosmetic.

Running this build and a `main` build against the same data directory is not safe: `Store::init` only applies
migrations newer than the recorded one and does not refuse a schema newer than it knows. Give each build its own
`MOCO_HOME` if both are installed on one machine.
