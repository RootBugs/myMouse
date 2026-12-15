# Contributing to myMouse

Thank you for considering a contribution. myMouse is a local-first, open-source
software KVM (see [`docs/PROJECT_STATUS.md`](docs/PROJECT_STATUS.md) for an
honest status summary). This project is run with an **evidence-first rule**:
claims in this repository must be backed by a command that actually ran, or
explicitly marked as unproven. Please help keep it that way.

## Prerequisites

- **Rust (stable).** The verification host runs Rust 1.100.0 (header of
  [`docs/testing/FEATURE_VERIFICATION_MATRIX.md`](docs/testing/FEATURE_VERIFICATION_MATRIX.md)).
- **Node.js 26+ and npm.** The verification host runs Node 26.12 (same matrix
  header).
- **Windows 10/11 x64** for the full suite: the two-instance smoke test and the
  installer build are PowerShell scripts.
- **JDK 21 + Android SDK** (platforms 34/35, build-tools 34.0.0) **only** if you
  touch Android code. Nobody else needs them.
- **cargo-deny** for supply-chain checks (the third-party inventory in
  [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md) was generated with
  cargo-deny 0.22.3).

## Running the verification suite

These are the project's build & verification entry points, copied verbatim from
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) §7 (run from `myMouse/` unless
noted):

| What | Command |
|---|---|
| Backend / protocol / bridge tests | `cargo test --manifest-path backend/Cargo.toml --locked` (+ `shared/protocol`, `shared/android-bridge`) |
| Frontend tests / build | `npm ci && npm run test:ci && npm run build` |
| Android | `.\gradlew.bat assembleDebug testDebugUnitTest` (in `apps/android`) |
| Two-instance loopback harness | `npm run smoke` |
| Installer | `npm run dist` |
| Supply chain | `cargo deny --config ../deny.toml --manifest-path … check` (repo root `deny.toml`), `npm audit --omit=dev` |

In addition, the lint row of the
[`docs/testing/FEATURE_VERIFICATION_MATRIX.md`](docs/testing/FEATURE_VERIFICATION_MATRIX.md)
defines formatting/lint verification as:

- `cargo fmt --check` ×3 — one per crate (`myMouse/backend`,
  `myMouse/shared/protocol`, `myMouse/shared/android-bridge`)
- `cargo clippy --all-targets` ×3 — one per crate

Paste your **actual command output** in the pull request (see the checklist
below). Do not report a suite as passing unless you ran it.

## Coding standards

- **Formatting:** `cargo fmt` is enforced in CI. Run `cargo fmt --check` across
  all three crates before opening a PR.
- **Clippy:** runs **warn-only** for now (a dead-code backlog exists; tracked in
  `docs/audit/INITIAL_AUDIT.md` §7). Do not introduce *new* warnings; `-D
  warnings` is a future gate, not the current one.
- **Tests are required for behavior changes.** A fix without a test that would
  have caught the bug is incomplete.
- **`unsafe` code** must carry a `// SAFETY:` comment stating its invariants
  (project rule since defect D-15).
- **No new dependencies** without license notes: every new Rust crate must pass
  `cargo deny check`, every new npm package must be checked for license and
  `npm audit --omit=dev` impact, and the PR must state the license.
- Keep changes scoped; follow the structure and naming of the surrounding code.

## The three-state evidence rule (most important)

This project labels every capability with exactly one of three states, and
**never mixes or inflates them** (full definitions:
[`docs/testing/FEATURE_VERIFICATION_MATRIX.md`](docs/testing/FEATURE_VERIFICATION_MATRIX.md)):

1. **Implemented** — the code exists and is reachable.
2. **Tested (controlled environment)** — a command was run **on one host** and
   passed (unit/integration test, build, or the loopback two-instance harness).
3. **Hardware-verified** — exercised on **separate physical devices** (two PCs,
   a phone, a Mac).

**Nothing in this repository is hardware-verified today.** No two physical PCs
were ever used. Never upgrade a claim to a higher state without new evidence in
the same commit, never write "tested on two machines", and never present
loopback-harness results as field results. When you change a status row, include
the command and its output that justifies it.

## Where the documentation lives

All repository-level docs are in [`docs/`](docs/) at the repo root:

| Document | Purpose |
|---|---|
| [`docs/PROJECT_STATUS.md`](docs/PROJECT_STATUS.md) | Honest status summary + commit ledger |
| [`docs/KNOWN_LIMITATIONS.md`](docs/KNOWN_LIMITATIONS.md) | What the product does NOT do |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | System design + verification entry points (§7) |
| [`docs/IMPLEMENTATION_ROADMAP.md`](docs/IMPLEMENTATION_ROADMAP.md) | Milestones M0–M4 |
| [`docs/testing/FEATURE_VERIFICATION_MATRIX.md`](docs/testing/FEATURE_VERIFICATION_MATRIX.md) | Per-feature three-state evidence |
| [`docs/security/THREAT_MODEL.md`](docs/security/THREAT_MODEL.md) | Security gaps and assumptions |
| [`docs/audit/INITIAL_AUDIT.md`](docs/audit/INITIAL_AUDIT.md) | Defect log + remediation plan (§12) |
| [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md) | Dependency license inventory |

Docs are updated **in the same commit** as the code change they describe (the
matrix/audit/roadmap rule). The product README is [`myMouse/README.md`](myMouse/README.md).

## How defects are tracked

- The defect log is [`docs/audit/INITIAL_AUDIT.md`](docs/audit/INITIAL_AUDIT.md):
  each defect has a stable ID (`D-01` … `D-19`) and a status, and the
  prioritized plan lives in its §12. Open defects as of 2026-12-15 are listed in
  [`docs/PROJECT_STATUS.md`](docs/PROJECT_STATUS.md).
- Bug fixes should reference the defect ID (e.g. `D-14`) in the commit message
  and PR.
- New findings found by inspection go into the audit log (or a new issue if you
  cannot edit it), with the evidence that proves them.
- Please search existing issues and the audit log before filing a duplicate.

## Continuous integration

A GitHub Actions workflow exists at
[`.github/workflows/ci.yml`](.github/workflows/ci.yml) and is configured to run
the same commands as the table above (fmt, clippy, three Rust test suites, typecheck +
vitest, Android build + JVM tests, cargo-deny + license gates, Windows artifact
validation, and an informational macOS job).

**Honest caveat:** as of **2026-12-15** the workflow file exists but **has not
executed on GitHub yet** — every command inside it was verified locally, but the
YAML itself is unproven until the first push. If you see CI fail on a change you
believe is correct, report it as a CI defect rather than working around it
silently.

## Security reports

Do **not** open a public issue for security vulnerabilities. Follow
[`SECURITY.md`](SECURITY.md): prefer GitHub private vulnerability reporting on
this repository.

## Before you open a PR

- [ ] I searched existing issues and `docs/audit/INITIAL_AUDIT.md` for duplicates.
- [ ] Behavior changes have tests, and I ran them (results pasted below).
- [ ] `cargo fmt --check` is green for all three crates; clippy shows no new warnings.
- [ ] I ran the relevant commands from the verification table above and pasted the **actual output**.
- [ ] Docs are updated in the same commit (matrix / audit / roadmap, as applicable).
- [ ] No new dependencies were added without license notes and passing supply-chain gates.
- [ ] Every status claim in my PR follows the three-state rule; I made **no** hardware-verification claim.
- [ ] User-visible changes are listed under `## [Unreleased]` in [`CHANGELOG.md`](CHANGELOG.md).
