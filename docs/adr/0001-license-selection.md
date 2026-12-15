# ADR-0001 — License selection

- **Status:** Accepted (2026-12-15, Phase 0 of the master execution plan)
- **Context:** the repository shipped with **no license at all** (audit finding
  D-04), which means no one — including future contributors — has permission
  to use, study, or redistribute the code. The plan requires the license to be
  checked for **dependency compatibility before** selection.

## Decision

**Apache License 2.0**, with the canonical text in `/LICENSE`.

## Options considered

| Option | Pros | Cons |
|---|---|---|
| **MIT** | shortest text, maximal familiarity/adoption | no express patent grant; patent retaliation clause absent |
| **Apache-2.0** *(chosen)* | express **patent grant** from contributors + patent-termination protection; well understood by companies; trademark clause | longer; requires retaining notices & (for binaries) attribution hygiene |
| GPL-3.0 | strong copyleft keeps derivatives open | incompatible with the project's permissive dependencies' spirit; blocks commercial/enterprise adoption of a local-first infra tool |
| MPL-2.0 | file-level copyleft middle ground | more friction than needed for a young project; unusual in the Rust/Electron ecosystem |

Why Apache-2.0 over MIT here: myMouse injects OS input (hooks/`SendInput`),
which is exactly the kind of surface where an explicit patent grant and
patent-termination clause from contributors has real value; the ecosystem
cost over MIT is small.

## Dependency compatibility (verified 2026-12-15 on this host)

Direct dependencies were checked against their actual license files in the
local Cargo registry and `node_modules`:

| Dependency | License files found |
|---|---|
| tokio, rcgen | `LICENSE` (MIT / MIT-or-Apache text) |
| mdns-sd, rand, serde, serde_json, sha2, tempfile, tokio-rustls, uuid, base64 | `LICENSE-APACHE` + `LICENSE-MIT` |
| rustls | `LICENSE-APACHE` + `LICENSE-ISC` + `LICENSE-MIT` |
| ring | `LICENSE` (MIT) + `LICENSE-BoringSSL` (Apache-2.0) + `LICENSE-other-bits` |
| bincode | `LICENSE.md` (MIT/Apache) |
| windows | `license-apache-2.0` + `license-mit` |
| react, react-dom, electron, vite, vitest, qrcode.react, @testing-library/react | MIT (`LICENSE`/`LICENSE.md`) |
| typescript | Apache-2.0 (`LICENSE.txt`) |

All are MIT / ISC / Apache-2.0 (permissive) — **all compatible with
Apache-2.0**. No copyleft (GPL/AGPL/LGPL/MPL) appears in the direct
dependency graph. Android-side tooling (AGP, Kotlin, Gradle) is
Apache-2.0; JUnit (EPL-1.0) is **test-scope only** and does not affect
distribution.

**Scope note:** this inventory covers *direct* dependencies only, verified
from files present on this host. A full **transitive** scan has since been
run (2026-12-15): `cargo-deny` 0.22.3 with the root `deny.toml` passes
advisories / bans / licenses / sources on all three crates (the allowlist
above is what it enforces), and `npm audit --omit=dev` reports **0
production vulnerabilities**. Remaining known items are recorded as audit
finding D-19: bincode is unmaintained (documented ignore — it is the
frozen v2 wire format) and 22 *dev*-dependency npm advisories await major
version bumps.

## Consequences

- `/LICENSE` (Apache-2.0, canonical text) added at the repository root;
  `SECURITY.md` added alongside it.
- Binary distributions (NSIS installer, APK) must retain license/attribution
  notices — a `THIRD-PARTY-NOTICES` file is a follow-up before the first
  public release.
- Source files do not carry per-file license headers today; adding them is
  optional under Apache-2.0 but recommended for new files (appendix
  boilerplate in `/LICENSE`).
- Any future dependency whose license is not MIT/ISC/Apache-2.0 (or
  commercial) requires updating this ADR *before* it is added.
