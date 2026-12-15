<!-- Thanks for contributing! Fill in every section. Read CONTRIBUTING.md first,
     especially the three-state evidence rule. -->

## Description of change

<!-- What does this PR do, and why? -->

## Related issue

<!-- e.g. "Fixes D-14" (docs/audit/INITIAL_AUDIT.md) or "Fixes #12". If none,
     write "none — trivial/docs-only" and say why no issue is needed. -->

## Verification (paste ACTUAL results — required for behavior changes)

<!-- Run the commands from CONTRIBUTING.md / docs/ARCHITECTURE.md §7 that are
     relevant to your change and paste the real terminal output below. Do not
     paraphrase, do not claim a suite passed if you did not run it. -->

`cargo fmt --check` ×3 (backend, shared/protocol, shared/android-bridge):

```
(paste output / exit codes)
```

Tests run (which suites + output):

```
(paste output)
```

Other commands run (smoke / build / deny / audit — as applicable):

```
(paste output)
```

## Documentation

- [ ] Docs updated **in the same commit** as the code change (the
      matrix/audit/roadmap rule): `docs/testing/FEATURE_VERIFICATION_MATRIX.md`
      and/or `docs/audit/INITIAL_AUDIT.md` and/or
      `docs/IMPLEMENTATION_ROADMAP.md`, plus `docs/PROJECT_STATUS.md` /
      `docs/KNOWN_LIMITATIONS.md` if status or limitations changed.
- [ ] User-visible changes listed under `## [Unreleased]` in `CHANGELOG.md`.

## Dependencies

- [ ] No new dependencies added. (If any were added: license stated in the PR
      description, `cargo deny check` green for Rust crates, `npm audit --omit=dev`
      checked for npm, and `THIRD-PARTY-NOTICES.md` updated.)

## Claims and evidence

- [ ] Every status claim follows the three-state rule: **Implemented** /
      **Tested (controlled environment)** / **Hardware-verified** — and I am
      **not** claiming hardware verification (nothing in this repo is
      hardware-verified today; no two physical PCs have ever been used).
- [ ] I did not upgrade any evidence label without a command that actually ran
      and its output included here.
