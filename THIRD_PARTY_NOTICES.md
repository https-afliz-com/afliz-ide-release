# Third-party notices

KOY IDE 2 is licensed under the Business Source License 1.1 (see `LICENSE`). It includes the third-party material
below, under the licences that follow.

## cloudflare/security-audit-skill

Adapted from cloudflare/security-audit-skill (MIT), https://github.com/cloudflare/security-audit-skill, commit c1c8a8c.

Used in CyberSecurity's security review: the brief (`crates/koy-gateway/data/agent-briefs.json`) and the built-in
security-review skill (`crates/koy-gateway/data/security/security-review.md`) adapt its guidance mode; the attack-class
guidance (`crates/koy-gateway/data/security/*.md`) and the findings schema (`crates/koy-gateway/data/security/report-schema.json`)
are its files with small adaptations noted at the top of each; the findings validator
(`crates/koy-gateway/src/security/findings.rs`) is a Rust port of its `validate-findings.cjs` and tests. The security
audit adapts its full-audit mode: the phase prompts and the planner (`crates/koy-gateway/src/security/audit.rs`) adapt
`RECONNAISSANCE.md`, `HUNTING.md` and `VALIDATION-AND-REPORTING.md`, and the coverage-ledger validator
(`crates/koy-gateway/src/security/ledger.rs`) is a Rust port of its `validate-coverage-ledger.cjs` and tests.

    MIT License

    Copyright (c) 2025-2026 Cloudflare, Inc.

    Permission is hereby granted, free of charge, to any person obtaining a copy
    of this software and associated documentation files (the "Software"), to deal
    in the Software without restriction, including without limitation the rights
    to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
    copies of the Software, and to permit persons to whom the Software is
    furnished to do so, subject to the following conditions:

    The above copyright notice and this permission notice shall be included in all
    copies or substantial portions of the Software.

    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
    IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
    FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
    AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
    LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
    OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
    SOFTWARE.

## Swagger UI

The gateway's API documentation page (`crates/koy-gateway/assets/swagger/`) is Swagger UI, under the Apache License 2.0;
its licence text is in `crates/koy-gateway/assets/swagger/LICENSE`.
