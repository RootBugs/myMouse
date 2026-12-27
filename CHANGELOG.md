# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

There are **no releases yet** — the project is unreleased (`0.1.0`, main
development branch; see [`SECURITY.md`](SECURITY.md) "Supported versions"), so
only one section exists.

**Scope of this file:** entries below are taken from `git log --oneline -20`
(read 2026-12-15) and the commit ledger in
[`docs/PROJECT_STATUS.md`](docs/PROJECT_STATUS.md). History older than the
commits listed here predates the changelog and will be reconciled at the first
release **[TODO: reconcile older history before tagging a first release]**.
Entries reference commits by their short hash so every line can be verified with
`git show <hash>`.

## [Unreleased]

### Added

- Required status documentation set: architecture, roadmap, known
  limitations, project status (`d271c47`).
- Feature verification matrix (per-feature three-state evidence) and threat
  model (`ce433a6`).
- Apache-2.0 `LICENSE`, security policy `SECURITY.md`, and license-decision
  ADR-0001 (D-04) (`c4297eb`).
- Phase 0 initial audit with reproduced evidence and defect log D-01…D-18
  (`e5767a1`).
- GitHub Actions CI workflow (7 jobs) plus `cargo deny` supply-chain gates
  and `license` fields in all three Cargo manifests (D-04/D-19) (`1cf07ca`).

### Security

- Dev-toolchain major bumps cleared 14 of 22 `npm audit` findings (22 → 8
  moderate, **0 high, 0 critical**): electron-builder 24→26.18.1, vitest
  2→5.1.2, vite 5→8.4.3, @vitejs/plugin-react 4→6.3.1, plus scoped
  `overrides` (@electron/asar →4.3.4, tar →8, minimatch →11). The 8
  remaining share one root cause (`glob@7` in the never-executed
  Squirrel.Windows packaging path — documented acceptance in
  `docs/KNOWN_LIMITATIONS.md` §4); `npm audit --omit=dev` stays 0
  (`95e5e7f`).
- Cleared Rust advisory/yanked-dependency findings and one npm critical
  advisory; production npm dependencies remain at 0 known vulnerabilities
  (D-19) (`7090e21`).
- Emergency-stop load is fail-closed, device revocation persists the stop
  flag, `connectPeer` requires a verified 64-hex fingerprint, and trust-save
  errors are propagated instead of swallowed (`f1776c0`).
- Input replay protection (P2-16): protocol **v3** — `Message::InputEvent`
  carries a per-connection `seq` the receiver enforces as an anti-replay
  window (`network.rs::accept_input_sequence`): fresh sequences and gaps
  pass, replayed/stale frames are rejected with `inputRejected` before the
  rate limit and input ownership, key/button UP is always applied but never
  lowers the high-water mark, and the window dies with its exact connection
  (a reconnect or restarted peer starts clean). The sender assigns `next_seq`
  (first event = 1); Kotlin mirrors with a process-monotonic
  `SessionRegistry.nextInputSeq()` (activity recreation cannot reset it).
  Explicit version bump — a v2 peer is rejected with `VersionMismatch`.
  Loopback-tested only (backend 159+4, protocol 12, bridge 34, smoke over
  pinned TLS, `compileDebugKotlin` exit 0); no two-PC hardware replay run —
  TLS 1.3 already blocks on-wire MITM replay, this is app-layer
  defense-in-depth (`4948d54`).

### Fixed

- Build determinism: `rustls` without `aws-lc` (ring-only) and removal of a
  tracked machine-specific `.cargo/config.toml`; clean-clone build verified
  (D-01) (`4f8c59c`).
- Swallowed persistence and OS-write failures now surfaced to the UI
  (`persisted` / `applied` flags) on security-relevant paths (D-14)
  (`66be0a4`).
- macOS scaffold `approvePairing` no longer writes a fake trust entry into
  the real trust store (D-16, code change only — not compiled on this host)
  (`d8b9a00`).
- Android default pairing port aligned `45552` → `24800` across all paths
  (D-10) (`60fb013`).
- Bounded peer writes so a stalled socket cannot hang the writer (`b8fb6cf`).
- Backend input/liveness hardening: injected input serialized against
  `SendInput`, poison-safe hook callbacks, awaited peer disconnect, silent-
  peer read timeout (`7eaaabf`).
- Electron main process: prevent EPIPE crash, cap respawn loop, guard stale
  child events, graceful shutdown (`7c982fe`).
- Release-path `SendInput` short counts are logged instead of ignored, and
  every `unsafe` site carries a `// SAFETY:` comment (D-15) (`b709682`).
- Dead Settings toggles wired and silent no-ops removed (D-11, D-12, D-17)
  (`7d0e672`): `quick_drop_enabled` gates the Quick Drop zone, `launch_at_start`
  is applied through `app.setLoginItemSettings` only after the backend accepts
  the patch (OS read-back reported as `launch_at_start_applied`, re-synced on
  every backend start), the `auto_reconnect` checkbox was removed (reconnect
  policy is P2-17, field kept for schema compat), the orphan `TrayMenu.ts` was
  deleted, and cursor-scoped clipboard requests are normalized to global with a
  warning instead of persisting a no-op. Fresh-install settings defaults now
  match the serde field defaults (`AppSettings::default`).
- Copied images now sync from the clipboard: `CF_DIB` buffers (what Paint,
  Photos and browsers actually put on the clipboard) are converted to PNG by
  the new `dib_to_png()` — headers 40/108/124, 16/24/32 bpp, BI_RGB and
  BI_BITFIELDS, top-down/bottom-up, declared alpha — and unsupported variants
  are rejected by name instead of dropped silently (D-13) (`3e57f9b`).
  New dependency `png` (the backend had no encoder). Tested with synthetic DIB
  bytes only, not on a real clipboard. While verifying, a further gap was
  found and documented: **no clipboard watcher exists**, so local→remote sync
  still only fires from the manual Send button (D-20, open).
- `HOST_VISIBILITY_DESIGN.md` moved from `backend/tests/` to `docs/` and given
  a dated status block: its notification requirement is unreachable by design
  (the TLS pin gate rejects unknown certs pre-handshake) and the note now says
  so instead of reading like a pending task; the reachable gap
  (`inboundRejected` without fingerprint/device name) stays open (D-05).
- Transfer history now survives restarts and an in-flight outgoing transfer
  can be cancelled (D-18): history is written to `transfer_history.json` on
  every state transition (records still active at shutdown load as
  `Failed ("interrupted by restart")`, corrupt files are logged and reset);
  new `cancelTransfer` RPC (backend + test mode) → preload → Cancel button on
  active outgoing records, routing the `FileTransferCancel` to the transfer's
  own peer. The result keeps separate `ok` (local) and `peerNotified`/
  `sendError` (wire) flags, and the UI says "Cancelled locally — peer could
  not be notified" instead of implying delivery.

### Changed

- One mechanical `cargo fmt` pass; `cargo fmt --check` is green on all three
  crates (D-06) (`0560a3b`).
- Documentation consolidated into a single repo-root `docs/` tree and false
  build claims corrected (D-02, D-03, D-08, D-09) (`98587b0`).
- Gradle wrapper script marked executable in git (`b0cd16a`, `1a19d76`).
