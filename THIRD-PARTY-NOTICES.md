# Third-party notices

myMouse's own source code is licensed under the **Apache License, Version 2.0**
(see [`LICENSE`](LICENSE) at the repository root).

This file is a third-party dependency license inventory **generated on
2026-12-15** from actual command output (the two commands are given verbatim
below and under each section, so the whole inventory is regenerable). Nothing
here is hand-written guesswork: every count comes from tool output captured in
the session that produced this file, or from license text read out of the
installed artifacts as noted.

## 1. Rust dependencies (three crates, one virtual Cargo workspace)

Since commit `079ffcc` the three crates are members of a virtual Cargo
workspace rooted at [`myMouse/Cargo.toml`](myMouse/Cargo.toml) with a single
[`myMouse/Cargo.lock`](myMouse/Cargo.lock); the per-manifest commands below
still produce each member's own dependency graph.

Generated with **cargo-deny 0.22.3**, run **from the repository root** (so that
`--config deny.toml` resolves; running it from elsewhere falls back to default
config and produces a different, wrong inventory):

```text
cargo deny --config deny.toml --manifest-path myMouse/backend/Cargo.toml list
cargo deny --config deny.toml --manifest-path myMouse/shared/protocol/Cargo.toml list
cargo deny --config deny.toml --manifest-path myMouse/shared/android-bridge/Cargo.toml list
```

Aggregate by license (a dual-licensed crate appears under both of its licenses,
e.g. `serde`, `cc`, `rand` are MIT OR Apache-2.0, so columns are not additive):

| License | `backend` | `shared/protocol` | `shared/android-bridge` |
|---|---|---|---|
| MIT | 97 | 8 | 28 |
| Apache-2.0 | 88 | 8 | 26 |
| BSD-2-Clause | 1 (`zerocopy`) | 0 | 1 (`zerocopy`) |
| BSD-3-Clause | 2 (`if-addrs`, `subtle`) | 0 | 0 |
| ISC | 4 (`ring`, `rustls`, `rustls-webpki`, `untrusted`) | 0 | 0 |
| Unicode-3.0 | 1 (`unicode-ident`) | 1 (`unicode-ident`) | 1 (`unicode-ident`) |
| Unlicense | 1 (`memchr`) | 0 | 1 (`memchr`) |

Notes:

- The vast majority of crates are **MIT OR Apache-2.0 dual-licensed** (the
  Rust ecosystem norm), which is fully compatible with this project's
  Apache-2.0 license.
- Our own crates — `mymouse-backend`, `mymouse-protocol`,
  `mymouse-android-bridge` — are Apache-2.0 (the `license` field was added in
  commit `1cf07ca`; they appear under Apache-2.0 in the command output).
- `bincode@1.3.3` (MIT) is flagged unmaintained (RUSTSEC-2025-0141). It is the
  frozen bincode wire format (protocol v3 since P2-16), so its use is a documented ignore in
  [`deny.toml`](deny.toml) (see `docs/KNOWN_LIMITATIONS.md` §4).
- The full per-crate lists are 80–100+ lines per manifest; regenerate them
  with the three commands above rather than trusting a copy-paste here.

## 2. npm production dependencies (desktop app)

Generated with **license-checker 25.0.1**, run from `myMouse/`
(production dependencies only):

```text
npx --yes license-checker@25.0.1 --production --summary --out <tempfile>
```

Summary output on 2026-12-15 (`MIT: 5`, `ISC: 1`, `UNLICENSED: 1`; re-run the
same day after the `license` field was added to `package.json` — counts
unchanged, see the note below), broken
down per package from the same tool's JSON output:

| License | Count | Packages |
|---|---|---|
| MIT | 5 | `js-tokens@4.0.0`, `loose-envify@1.4.0`, `react@18.3.1`, `react-dom@18.3.1`, `scheduler@0.23.2` |
| ISC | 1 | `qrcode.react@4.2.0` |
| UNLICENSED | 1 | `mymouse@0.1.0` — **our own root package**, not a third-party dependency |

Note on the `UNLICENSED` entry: it is **our own root package**, not a
third-party dependency, and the repository's actual license is Apache-2.0
([`LICENSE`](LICENSE)). `myMouse/package.json` now carries
`"license": "Apache-2.0"` (added 2026-12-15), but `license-checker@25.0.1`
still reports any package with `"private": true` as `UNLICENSED` regardless of
its `license` field — verified the same day with four minimal repro packages
(`private`+`MIT` → UNLICENSED, `private`+`Apache-2.0` → UNLICENSED, no
`private`+`MIT` → MIT, no `private`+`Apache-2.0` → Apache-2.0). The field is
kept for tooling that reads it correctly; the `UNLICENSED` line here is a
known quirk of this one tool, not a licensing gap. **[TODO: re-check whether a
newer license-checker release fixes the `private` handling before the first
release]**.

All production npm dependencies are permissively licensed (MIT/ISC); none
impose copyleft obligations on our Apache-2.0 code.

## 3. Android toolchain

Versions verified by reading the Gradle files in `myMouse/apps/android/`;
licenses verified by reading the license text shipped inside the installed
artifacts (Gradle distribution in the local wrapper cache, plugin JARs in the
local Gradle module cache):

| Component | Version (source) | License (evidence) | Scope |
|---|---|---|---|
| Android Gradle Plugin | 8.5.2 (`build.gradle.kts`, root) | Apache-2.0 (`NOTICE` inside `gradle-8.5.2.jar`) | build |
| Kotlin Android plugin | 1.9.24 (`build.gradle.kts`, root) | Apache-2.0 (`LICENSE.txt` inside `kotlin-gradle-plugin-1.9.24-*.jar`) | build |
| Gradle wrapper | 8.7 (`gradle/wrapper/gradle-wrapper.properties`) | Apache-2.0 (`LICENSE` + `NOTICE` in the local Gradle 8.7 distribution) | build |
| JUnit | 4.13.2 (`app/build.gradle.kts`, `testImplementation`) | Eclipse Public License 1.0 (`LICENSE-junit.txt` inside `junit-4.13.2.jar`) | **test scope only** — not shipped in the APK |

Not covered by this inventory (no license scan tool has been run against the
Gradle dependency graph): the app's runtime libraries declared in
`app/build.gradle.kts` (androidx.*, Material, Conscrypt, ZXing,
kotlinx-coroutines, org.json) and the androidTest libraries —
**[TODO: unverified — run a Gradle license plugin (e.g. `com.github.hierynomus.license-report`)
and replace this marker with its output]**.

## 4. Electron

- **Electron 45.6.1** (declared in `myMouse/package.json` `devDependencies`;
  it is the app runtime bundled into shipped builds) — **MIT**, verified by
  reading `myMouse/node_modules/electron/LICENSE` (standard MIT permission
  grant, "Copyright (c) Electron contributors / Copyright (c) 2013-2020 GitHub
  Inc.").

## 5. Regenerating this inventory

The complete per-crate and per-package lists are intentionally **not** pasted
here; they change with every dependency bump. To regenerate:

1. **Rust:** the three `cargo deny … list` commands in §1 (run from the
   repository root).
2. **npm:** the `npx --yes license-checker@25.0.1 --production --summary`
   command in §2 (run from `myMouse/`).

If a license in a future regeneration cannot be verified from command output,
mark it `[TODO: unverified]` here instead of guessing.
