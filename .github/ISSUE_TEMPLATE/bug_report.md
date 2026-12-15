---
name: Bug report
about: Report reproducible incorrect behaviour in myMouse
title: ""
labels: bug
# NOTE for maintainers: the `bug` label must exist in this GitHub repository;
# create it before relying on auto-labelling.
---

<!-- Thanks for a bug report! Please search existing issues first, and read
     CONTRIBUTING.md — especially the three-state evidence rule. -->

## Environment

- **OS / version:** (e.g. Windows 11 23H2 x64)
- **Install type:** (NSIS installer / `dist/win-unpacked` portable / built from source)
- **myMouse version or commit:** (`git rev-parse --short HEAD`, or the installer file name)
- **Other machine involved:** (same as above / different OS — describe)

## Steps to reproduce

1.
2.
3.

## Expected behaviour

## Actual behaviour

<!-- Include exact error messages, log lines, or screenshots. If a command or
     test is involved, paste its ACTUAL output — do not paraphrase results. -->

## Verification level of this report (required)

- [ ] I have searched existing issues (and `docs/audit/INITIAL_AUDIT.md` for known defects).
- [ ] I understand this project distinguishes **Implemented** / **Tested (controlled environment)** / **Hardware-verified**, and I am stating which level applies here.
- [ ] I have not described loopback/harness results as two-physical-PC results (nothing in this repo is hardware-verified unless a row in `docs/testing/FEATURE_VERIFICATION_MATRIX.md` says so).
