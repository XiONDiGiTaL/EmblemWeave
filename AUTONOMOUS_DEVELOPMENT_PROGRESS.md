# EmblemWeave Autonomous Development Progress

Rolling development log for EmblemWeave, Trinity, and AETHER work. Canonical repository: <https://github.com/XiONDiGiTaL/EmblemWeave>. All commits below use author `xiondigital <53795273+XiONDiGiTaL@users.noreply.github.com>` and were pushed without force or history rewrite.

## 2026-12-20 — CI reliability, Windows unit-file safety, and native PRØTOCOL push analysis

- **Repository:** `XiONDiGiTaL/EmblemWeave`
- **Development areas:** Shared unit/cheat save locking, Windows engine units CI, Rust format/clippy gate, PRØTOCOL push analysis, mirror checks.
- **Problems identified:**
  - Cross-process shared cheat-save locking needed direct regression coverage and Windows CI coverage for the engine `units` test group.
  - Rust CI `Lint` failed on seven unformatted files, a Windows-only compile error in the `live_probe` test module (`unit_record_with` was private to the sibling `tests` module), and a `clippy::suspicious_open_options` error for an `OpenOptions::create(true)` lock-file open without explicit truncate behavior.
  - On Windows, three `units` tests failed when `shared_push()` read `units.txt` and then called `MoveFileExW` to replace it while the input `ifstream` was still open. Windows refuses to replace a file with an open handle; POSIX `rename` permits it. A fourth test held a config `ifstream` open across the engine's switch-off write for the same reason.
  - PRØTOCOL integration covered PR review, issue classification, and repository intelligence, but had no automatic push analysis for pushes to `main`; it was pinned to an older PRØTOCOL commit without push analysis.
- **Implementation completed:**
  - Added shared save locking validation coverage, including concurrent append/switch/lock tests and the Rust `shared_cheats_processes` integration test.
  - Formatted the Rust tree, exposed the Windows-only test fixture helper to `live_probe`, and made the shared lock-file open explicit with `.truncate(false)` so existing lock-file contents are preserved.
  - Scoped the shared-file reader in `engine/fefw-recomp/runtime/src/units.cpp` and the relocation-test config reader in `engine/fefw-recomp/runtime/tests/test_units.cpp` so handles close before atomic replacement.
  - Added `.github/workflows/protocol-push.yml` for pushes to `main`, configured `push_analysis` and `pull_requests.ai.operations.push` in `.github/protocol.yml`, updated all PRØTOCOL workflow pins to commit `383f148466e2b389c87db10a871931e30207ff24`, and updated `docs/PROTOCOL.md` and `tools/test_protocol_integration.py`.
  - Preserved unrelated local files and all upstream contributors' commits; integrated `origin/main` by merge, not rebase.
  - Audit follow-up: added bounded retries (20 × 5 ms) for transient Windows sharing-violation/access-denied errors around `MoveFileExW` and Rust `fs::rename`, logged shared-push replace failures, added the mandatory Linux `contention` CI job that runs the real launcher and stub `fefw` probe processes, removed unused `NVIDIA_API_KEY` references, and corrected the coverage statements below.
- **Commits:**

| Commit | Message | Summary |
| --- | --- | --- |
| `c7be1593f01114ca858c0490775c2dff44e8d7af` | `test(cheats): validate cross-process shared save locking` | Cross-process shared save probes, C++/Rust contention tests, Windows units CI job, report update. |
| `9eec83716827a5bb2502169e0096c2ae8468b88c` | `merge: integrate origin/main into main` | Clean merge preserving upstream #178/#179 and existing local history. |
| `994691ca3463888276747bb1ce338e9b0c33deb6` | `fix(ci): format Rust tree and fix Windows test helper scope` | Rustfmt baseline, `live_probe` helper visibility, Windows test compilation. |
| `5ba27224d60d11fb5952e448e9a405c20e0bb626` | `fix(runtime): close shared unit file before atomic replace on Windows` | Fixes Windows `MoveFileExW` failures in shared unit-file writes and relocation test. |
| `749fcfb69c1f3c0723ec62586a5acc61fbf3b765` | `ci(protocol): add native push analysis for main` | Standalone pinned push workflow, config, documentation, and integration tests. |
| `d5bbc813e7c84af70ccab3065c10bc1a123150ae` | `fix(cheats): make shared lock file truncate behavior explicit` | Explicit `.truncate(false)` for the shared IO lock file; clears final clippy error. |
| `77c884aed2e3fbb52ce9600015f4e1910f8a7a3b` | `fix(runtime): retry transient Windows replaces during shared writes` | Bounded retries and failure logging for C++ and Rust atomic shared-file writers. |
| `59b78b20df915e104c72c5c95b7a957eac758d51` | `ci(linux): enforce real launcher and engine contention test` | New `contention` job downloads the `linux-native-game` artifact and runs `shared_cheats_processes` with `EW_REQUIRE_FEFW=1`. |
| `db1def31c0085a265e7b0fbc0394161eef1d6c1b` | `ci(protocol): remove unused NVIDIA secret from push workflow` | Removes dead provider key from workflow, documentation, and test. |

- **Tests executed:**
  - Local native runtime: `cmake --build target/engine-build/nxrt-tests --target nxrt_tests -j$(nproc)` and `nxrt_tests units` — **12 passed, 0 failed, 0 skipped** after the Windows-compatible reader fix and again after adding replace retries.
  - Local Rust: `EW_REQUIRE_FEFW=1 cargo test -p emblemweave --test shared_cheats_processes --locked -- --nocapture` with the local `fefw` binary — **1 passed, 0 failed** (0.17 s) after the retry change; earlier `cargo test -p emblemweave --test shared_cheats_processes -- --nocapture` — **1 passed, 0 failed**; `cargo test -p emblemweave --bin EmblemWeave vk_layer_download::tests:: -- --test-threads=4` — **8 passed, 1 ignored, 0 failed**; `cargo fmt --all -- --check` and `cargo clippy -p emblemweave --bin EmblemWeave --tests --locked -- -D clippy::suspicious -D clippy::perf` — **exit 0**.
  - Other local checks: `nxrt_tests write_watch_linux` — **3/3**; manual Python contention harness — **all 202-row/switch/lock assertions passed**; `bash -n engine/fefw-recomp/recomp/scripts/build_game.sh` — passed; workflow YAML parse — passed.
  - PRØTOCOL integration: `python3 -m unittest tools.test_protocol_integration -v` — **11 tests OK**; the new `.github/protocol.yml` was accepted by PRØTOCOL's own `parseConfigText` from commit `383f148466e2b389c87db10a871931e30207ff24` (push analysis enabled for `XiONDiGiTaL/EmblemWeave` / `main`, push AI operation enabled).
- **Build and CI results:**
  - **Commit `749fcfb6`:** Actionlint, Gitleaks, OSV-Scanner, Launcher tests, Launcher Rust tests, Engine Windows (`Build fefw.exe with ASTC2BC7` and `Run Windows units tests`), Linux native build checks, Mirror, Mirror to Disroot, PRØTOCOL Push Analysis job, and Release Drafter succeeded. Rustfmt succeeded. `Lint` failed on the final `suspicious_open_options` error (fixed in `d5bbc813`). `Release validation` failed in `Packaged Windows release` while cloning the pinned Ryubing sources from `https://git.ryujinx.app/ryubing/ryujinx.git`: the host returned HTTP 500 (`fatal: unable to access ... error: 500`); the Python and PowerShell jobs passed. The host still returned HTTP 500 in a later local check, so this is an external outage, not a repository build failure.
  - **Commit `d5bbc813`:** `Lint` (rustfmt and Windows `clippy suspicious and perf`), `Launcher Rust tests` (Windows `cargo test -p emblemweave`), `Linux native build checks` (all six jobs), Gitleaks, OSV-Scanner, Mirror, Mirror to Disroot, Release Drafter, and PRØTOCOL Push Analysis succeeded. Engine Windows did not rerun on this commit because its path filter was not touched; its successful run on `749fcfb6` covered the engine C++ changes. The Windows `cargo test -p emblemweave` run compiled and ran the Rust suite, but `shared_cheats_processes` self-skips when no `fefw` binary is provided, so that run alone did not exercise the Rust↔C++ handoff; the mandatory Linux `contention` job below now does.
  - **Commit `db1def31`:** `Actionlint`, `Lint` (rustfmt and Windows clippy), `Launcher tests`, `Launcher Rust tests`, `Engine Windows` (`Build fefw.exe with ASTC2BC7` and `Run Windows units tests`), all seven `Linux native build checks` jobs including the new `Launcher and engine shared-cheats contention` job, `Gitleaks`, `OSV-Scanner`, `Mirror`, `Mirror to Disroot`, `Release Drafter`, and `PRØTOCOL Push Analysis` succeeded. `Release validation` failed again in `Packaged Windows release` because `https://git.ryujinx.app/ryubing/ryujinx.git` returned HTTP 502 while staging the pinned Ryubing sources; its Python and PowerShell jobs passed. The external host remained unavailable, so this is not a repository failure.
- **Live runtime results:** No interactive Linux gameplay or Windows gameplay validation was performed in this increment. Native C++ unit tests ran locally; Windows engine unit tests and the full launcher Rust suite ran on GitHub's Windows runner; the Linux `contention` CI job ran real `EmblemWeave` and stub `fefw` probe processes concurrently against one sandboxed folder. Compilation, probes, and unit tests are not gameplay validation.
- **Performance measurements:** None applicable; no performance claim is made for this increment.
- **Push verification:** Fast-forward pushes `9eec8371..749fcfb6`, `749fcfb6..d5bbc813`, `d5bbc813..ea801eca`, and `ea801eca..db1def31` succeeded; `git ls-remote origin refs/heads/main` matched `db1def31c0085a265e7b0fbc0394161eef1d6c1b` before the report update commit was added. No force-push or history rewrite occurred.
- **PRØTOCOL live push analysis:**
  - `749fcfb6`: check run `PRØTOCOL / Push Analysis` completed **neutral**, `0 open` (0 confirmed, 0 advisory), 3 commits, 14/14 files analyzed, range `9eec837..749fcfb`; marked incomplete because the 2,000,000-character retrieved-content limit was reached at `units.cpp` (3 files not content-scanned), Semgrep was not installed on the runner, and no free AI provider key was configured. The job succeeded and no checkout/execution of the pushed code occurred.
  - `d5bbc813`: check run completed **neutral**, `0 open`, 1 commit, 1/1 file analyzed, range `749fcfb..d5bbc81`; incomplete for missing Semgrep and AI provider keys. Findings remain associated with the analyzed commit range and incomplete analysis is explicitly reported as neutral, not clean.
  - `db1def31`: check run `156427213280` completed **neutral**, `0 open`, 3 commits, 6/6 files analyzed, range `ea801ec..db1def3`; incomplete for missing Semgrep and AI provider keys. The unused `NVIDIA_API_KEY` reference was removed from the push workflow and documentation after the audit.
- **Mirror synchronization status:**
  - **Disroot — Synchronized:** `Mirror to Disroot` succeeded; `git ls-remote https://git.disroot.org/XiONDiGiTaL/EmblemWeave.git refs/heads/main` returned `db1def31c0085a265e7b0fbc0394161eef1d6c1b`.
  - **GitLab — Blocked:** no pull mirror is available for the existing project and no write credential is configured in the mirror workflow.
  - **GitGud — Blocked:** the `gitgud` job skipped with a warning because `GITGUD_TOKEN` is missing; the workflow run exits successfully without pushing.
  - **GitFlic — Blocked:** the `gitflic` job skipped with a warning because `GITFLIC_SSH_KEY` is missing; existing extra branches are preserved.
  - **SourceCraft — Blocked:** the `sourcecraft` job skipped with a warning because `SOURCECRAFT_SSH_KEY` is missing; existing extra branches are preserved.
- **Remaining limitations and blockers:**
  - `Release validation` is red on `749fcfb6` only because the external Ryubing host returns HTTP 500; rerun the failed job when that host is available. `d5bbc813` did not trigger Release validation because it touched no release-tooling paths.
  - GitLab, GitGud, GitFlic, and SourceCraft mirrors remain stale until the authorized secrets/credentials are configured; no force-push or deletion of their extra branches is permitted.
  - PRØTOCOL push analysis is static analysis only and its check runs are neutral/incomplete while Semgrep and AI provider secrets are absent from the runner; the 2,000,000-character content budget was exhausted on the larger formatting push.
  - Issue #177 live obelisk gameplay validation remains blocked by the absence of a completed-route isolated save and unverified progression mapping; no gameplay validation was fabricated.
  - Interactive Windows runtime/gameplay validation is unavailable in this environment; CI covers Windows builds and unit/Rust tests only. On Windows, `shared_cheats_processes` still skips without an engine binary; Linux CI enforces it.
  - C++ shared-file readers still open the data files without the sidecar lock; bounded replace retries reduce transient Windows sharing conflicts, but unifying reader/writer ownership and moving probe scaffolding out of production binaries remain follow-up work.
- **Next development priorities:**
  1. Rerun the external `Packaged Windows release` validation job once `git.ryujinx.app` recovers and record the result.
  2. Configure the missing mirror credentials (`GITGUD_TOKEN`, `GITFLIC_SSH_KEY`, `SOURCECRAFT_SSH_KEY`, and a GitLab path) so mirrors can fast-forward `main` and tags without touching divergent branches; verify each remote HEAD before and after.
  3. Resume Issue #177 runtime validation when an isolated completed-route save and verified progression mapping are available; keep regression tests for any reproduced crash.
  4. Continue native Linux runtime inspection and open-issue triage, prioritizing crashes, save integrity, and regressions over cosmetic work; collect repeatable measurements before making any AETHER or performance claim.
  5. Consolidate shared-file read/write ownership across C++ and Rust, move contention probe scaffolding to test-support binaries, and deduplicate the LLVM setup block shared by the Windows engine jobs.

## 2026-12-21 — Shared cheat-file ownership consolidation and test-support probes

- **Repository:** `XiONDiGiTaL/EmblemWeave`
- **Development areas:** Shared unit/cheat file locking, Rust workspace ownership, native runtime file ownership, contention test support, Linux CI coverage, audit follow-up.
- **Problems identified:**
  - Shared cheat-file formats, locking, atomic replacement and read-merge-write logic were duplicated between the Rust launcher (`cheats.rs` modules) and the C++ runtime (`units.cpp`), and C++ readers opened the shared files without the sidecar lock.
  - Cross-process contention probes were compiled into the production `EmblemWeave` and `fefw` executables and selected by hidden CLI flags; the Linux contention job invoked those production binaries.
  - The lazy probe/ownership follow-up from the prior increment was still listed as future work, and the C++ lock/replace helpers and Rust wrappers could drift apart.
- **Implementation completed:**
  - Added workspace crate `crates/ew-cheats-shared` owning `units.txt`, `units-meta.txt`, `unit-config.txt`, `suspend.txt` and `units-scan.txt`: formats, per-path in-process mutexes (to avoid self-deadlock when a `units.txt` transaction reads `unit-config.txt`), sidecar `<file>.lock`, `<file>.tmp` atomic replacement with the 20 × 5 ms Windows sharing-violation retry, read/merge/write transactions, meta writes and scan requests. The launcher's `meta`, `shared`, `unit_config`, `suspend` and `scan_request` modules are thin wrappers retaining their existing unit tests; page, playtest and suspend/meta callers use the owners.
  - Added `engine/fefw-recomp/runtime/src/cheat_files.{h,cpp}` as the single C++ owner for shared cheat reads, writes, remove and read-merge-write transactions, sharing the lock/temp naming, per-path locking and Windows retry contract with Rust. `units.cpp` no longer defines `SharedFileLock`/`write_text_atomic` or opens shared files directly; `shared_pull`, `shared_push`, `poll_suspend`, `meta_refresh_locked`, `read_unit_config`, `config_set_switch_locked`, `poll_scan_request` and `set_suspended` route through `cheat_files`.
  - Removed contention probe code and CLI parsing from `apps/emblemweave/src/main.rs` and `engine/fefw-recomp/game-build/fefw/src/fefw_main.cpp`. Added separate test-support binaries `ew_shared_cheats_probe` (`--cheats-dir --engine-pid --rounds --gate`) and `fefw_shared_cheats_probe` (`--ini --rounds --gate`, CMake `EXCLUDE_FROM_ALL`), both using their language's production shared-file owner.
  - Updated `apps/emblemweave/tests/shared_cheats_processes.rs` to the probe binaries and `EW_FEFW_PROBE_BIN`/`EW_REQUIRE_FEFW_PROBE`, with diagnostics naming the probes; updated `.github/workflows/linux.yml` to build and upload `fefw_shared_cheats_probe` beside `fefw` and run the contention test against it. Updated `docs/CHEATS.md` and `EMBLEMWEEVE_CHEAT_SAVE_EDITOR_REPORT.md`.
  - Audit follow-up: marked the C++ probe `EXCLUDE_FROM_ALL`, removed the unused `exists` argument from `cheat_files::update`, trimmed test-only wrapper re-exports behind `#[cfg(test)]`, corrected stale integration-test diagnostics, and refreshed the progress/report/ownership documentation. Untracked local files (`EMBLEMWEAVE_CANONICAL_DOCS_CORRECTION.patch`, `EMBLEMWEAVE_MIRROR_SYNCHRONIZATION_REPORT.md`, `EmblemWeave_AppImage_Catalog_PR13993_Resolution_Report.txt`) were preserved and not committed.
- **Commits:**

| Commit | Message | Summary |
| --- | --- | --- |
| `190a547d4bad34baa98301b522b3c428ccd9450e` | `refactor(cheats): consolidate shared cheat-file ownership and test probes` | Adds `ew-cheats-shared` and C++ `cheat_files`, routes all shared-file access through them, moves probes to test-support binaries, updates contention test/CI/docs. |

- **Tests executed:**
  - Local native runtime: `cmake --build target/engine-build/game --target fefw fefw_shared_cheats_probe -j$(nproc)` and `cmake --build target/engine-build/nxrt-tests --target nxrt_tests -j$(nproc)` succeeded; `target/engine-build/nxrt-tests/nxrt_tests units` — **12 passed, 0 failed, 0 skipped**.
  - Local contention: `EW_FEFW_PROBE_BIN="$PWD/target/engine-build/game/fefw_shared_cheats_probe" EW_REQUIRE_FEFW_PROBE=1 cargo test -p emblemweave --test shared_cheats_processes --locked -- --nocapture` — **1 passed, 0 failed** (0.15 s after the final edits; 0.33 s before the audit cleanup).
  - Local Rust regression: `cargo test -p emblemweave --bin EmblemWeave cheats:: --locked -- --test-threads=4` — **77 passed, 0 failed, 3 ignored** (1390 filtered out); `cargo fmt --all -- --check`, `cargo check -p emblemweave -p ew-cheats-shared --locked --bins --tests`, and `cargo clippy -p emblemweave -p ew-cheats-shared --bins --tests --locked -- -D clippy::suspicious -D clippy::perf` — **exit 0**.
  - `git diff --check` — clean; commit author verified `XiONDiGiTaL <53795273+XiONDiGiTaL@users.noreply.github.com>`.
- **Remaining limitations and blockers:**
  - The Windows `fefw_shared_cheats_probe` executable and `cheat_files.cpp` Windows lock/replace branches were not built or run in this Linux environment; the existing Windows `nxrt_tests` CI job provides compile/runtime coverage for the runtime owner after push, and Linux CI now builds and exercises both probes.
  - The Rust probe stays a package binary target for the integration test's `CARGO_BIN_EXE_` handle; release packaging copies only `EmblemWeave`, and the probe is not linked into the product executable.
  - Prior external blockers remain: `Release validation` depends on the external Ryujinx host, and GitLab/GitGud/GitFlic/SourceCraft mirror credentials are still unavailable; Disroot mirror synchronization must be verified after pushing `main`.
- **Next development priorities:**
  1. Verify the pushed Linux and Windows CI runs for commit `190a547d`, including the contention job with the new probe artifact and the Windows `units` job.
  2. Synchronize Disroot to the new `main` and report the other mirrors as blocked until credentials are configured.
  3. Resume Issue #177 live validation when a completed-route isolated save and verified progression mapping are available.
