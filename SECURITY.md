# Security policy

## Reporting a vulnerability

Please **do not** open a public issue for security vulnerabilities.

- Prefer **GitHub private vulnerability reporting** on this repository
  (Security tab → "Report a vulnerability"), or a private GitHub security
  advisory if you have maintainer access.
- If neither is available to you, contact the maintainers privately through
  the repository's GitHub profiles and ask for a secure channel before
  sharing details.

Please include: affected component (`backend`, desktop/Electron, Android app,
protocol), version/commit, reproduction steps, and impact. We will
acknowledge receipt as soon as we can, keep the report confidential until a
fix or coordinated disclosure is agreed, and credit you unless you prefer
otherwise.

Good-faith security research on a local copy of this software is welcome.
We will not pursue legal action against researchers who: test only on
systems they own or have permission to use, avoid privacy violations, data
destruction, and service disruption, and give us reasonable time to fix an
issue before public disclosure.

## Scope

In scope: the myMouse sources in this repository (Rust backend, protocol
crates, Electron desktop app, Android app, macOS scaffold).

Out of scope: denial-of-service against the local machine, social
engineering, physical attacks, and vulnerabilities in third-party
dependencies (report those upstream; we track them via dependency scanning).

## Supported versions

No version has been released yet (`0.1.0`, unreleased). Security fixes land
on the main development branch (`bot/integrated` at the time of writing) and
will be included in the first release. Once releases exist, this table will
list supported versions:

| Version | Supported |
|---|---|
| unreleased (main branch) | yes |
| any tagged release | per-release policy to be defined |

## Current security posture (honest summary)

- Transport: TLS 1.3-only mutual auth with per-device certificate pinning;
  no unpinned fallback. See `docs/audit/INITIAL_AUDIT.md` §6 for verified
  strengths and gaps.
- Known gaps tracked in `docs/audit/INITIAL_AUDIT.md` include: no
  dependency-vulnerability scanning *in CI yet* (the `deny.toml` + npm audit
  gates exist and run locally since 2026-12-15; they have never run on
  GitHub), and no physical-adversary / live TLS-downgrade testing has been
  performed. Input replay protection landed 2026-12-27 (P2-16, protocol v3,
  loopback-tested only — see `docs/security/THREAT_MODEL.md` §4/§6).
- **Nothing in this repository has been hardware- or field-verified**; the
  evidence labels in `docs/audit/INITIAL_AUDIT.md` say exactly what has and
  has not been tested.
