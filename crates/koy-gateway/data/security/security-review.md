<!-- KOY's built-in security-review skill. It replaces the AI Harness skill of the same key (agents::skills), so
     `npm run harness:sync` doesn't bring the old one back. Adapted from cloudflare/security-audit-skill (MIT),
     skills/security-audit/SKILL.md at commit c1c8a8c (its guidance mode); Copyright (c) 2025-2026 Cloudflare, Inc. The
     licence is in THIRD_PARTY_NOTICES.md. KOY strips this comment before the text is shown. -->
# Skill: security-review

**Trigger**: Use this skill for a security question or a focused review: a change before it merges (auth, API, data handling, dependencies), one subsystem, or a finding to triage. A whole-project audit with reports is `/audit` (it shows the cost and asks first).

## What to do

1. Read the change (`git diff`) or the code in scope, and the code it calls. Source first and read-only: never run the project's code, its tests or builds (KOY has no enforced sandbox), never probe a live endpoint, never use real credentials.
2. Pick the attack classes the stack calls for (KOY loads them: injection, access control, file handling, secrets, business logic, plus web/auth, client side, desktop IPC, AI and agents, supply chain, cloud, data isolation, protocols, memory safety).
3. **Require a boundary and a result.** Report a candidate only with the lower-trust principal, the input or action it controls, the intended control, the boundary crossed, the principal or resource affected, and an observed or owner-observable result.
4. **Respect source visibility.** Proxy, identity provider, deployment and browser behaviour that isn't in the repository is neither present nor absent: the candidate needs validation, with the exact missing fact.
5. Classify every candidate:
   - **confirmed**: the full source trace (entrypoint → sink, file and line) and the result, with a severity.
   - **needs_validation**: source-grounded but unproven. No severity; the blocker names the missing fact; a safe local or owner-side plan.
   - **rejected**: disproved, with the reason.
6. **Severity** (confirmed only, never above the demonstrated impact): critical — an unauthenticated actor gains code execution, full data-store access or takeover of arbitrary accounts; high — an explicit control is fully defeated with real consequences (authentication bypass, cross-tenant read or write, stored script execution affecting other users, authenticated code execution); medium — a real boundary violation with limited blast radius or uncommon preconditions; low — non-secret internals, or sustained effort for minimal gain; informational — minimal impact. High or medium: does the result fully defeat an explicit control for an action with real consequences, or only weaken it? If you can't state the damage, it is lower than it feels.
7. **Fix**: the invariant the code must enforce, and the smallest source change that enforces it at the last trusted decision point, with a regression test. The Troubleshooter makes the change.

## Anti-patterns

Checklist deviations presented as vulnerabilities · defence-in-depth advice with no reachable violation · live or shared-environment testing · guessing provider, proxy, browser, identity or deployment behaviour · treating a principal's own authority or self-impact as crossing a boundary · reporting an effect stronger than the one observed · prose-only results · a severity on a needs_validation record.

## What to return

Structured records (KOY checks them against the report schema): `confirmed`, `needs_validation` and `rejected`, each with a stable fingerprint, the trace and the evidence. Conclude with the tally: confirmed by severity, then how many need validation.
