# The agent team: who does what

One agent per job. Every agent works in its own Git worktree, and its change waits for your review. In a plan, each
step starts when the step before it is done. It builds on that step's change, even if you haven't reviewed it yet, and
it gets that step's results as context. The **Files** column is enforced: KOY refuses a write outside it.
Sub-agents are part of KOY Pro (the Business Analyst and the GitHub Agent are free with an account).

| Agent | Lead | Its job | Files it may change | Done means | Hands to |
|---|---|---|---|---|---|
| **Orchestrator** | — | Talks with you, plans the work, assigns each step to an agent, advises an agent whose task failed | none | a plan you can run with one click | the plan's first agent |
| **Explore** | — | Researches the project; owns the requirements: what the product does (PRD) and how it is built (TRD), with a task breakdown | `docs/PRD.md`, `docs/TRD.md` | both documents complete, with numbered, testable statements (BR-, US-, NFR-, SEC-…) | Implement |
| ↳ Business Analyst | Explore | User stories with acceptance criteria, workflow and success metric, plus an HTML mockup each | `docs/PRD.md`, `docs/mockups/**` | stories `US-n` you can approve | Explore |
| ↳ Product Owner | Explore | One ranked, scored backlog; picks the low-risk fixes and the features to specify | `docs/BACKLOG.md` | `FEATURES TO SPECIFY` and `LOW-RISK FIXES` lists | Business Analyst, Troubleshooter |
| ↳ UI/UX Designer | Explore | Reviews screens; proposes the improved design | `docs/mockups/**`, `docs/design/**`, `docs/UX.md` | mockups and UX notes | Frontend |
| ↳ Analytics, Researcher | Explore | Usage numbers (with your consent); the web: releases, advisories, what other tools do | none | findings with evidence | Product Owner |
| **Implement** | — | Builds exactly what was asked, and its unit tests; runs the tests | product code and unit tests | the unit tests pass | Quality |
| ↳ Frontend, Backend, Database | Implement | The same, for the UI, the services, the schema and migrations (reversible) | product code and unit tests | the unit tests pass | Quality |
| **Quality** | — | Proves the whole system: system tests per user story and business requirement, integration tests across modules; finds the root cause of what the error logs show and writes the test that catches it. Never changes product code | `test/system/**`, `test/integration/**`, `e2e/**`, `test/stub-data/**` (never committed) | `VERDICT: PASS`, or the failures for the Troubleshooter | Troubleshooter, AIOps |
| **Troubleshooter** | — | Reproduces a failure or a report, fixes the root cause with the smallest change, and proves it with the check. It never weakens a test, and waives what isn't worth fixing | product code and tests | `ROOT CAUSE · EVIDENCE · FIX · VERIFY`, or `WAIVE: <reason>` | Quality |
| **AIOps** | — | Gets the change ready to ship: the pull request, CI/CD, configuration, releases and monitoring. Never pushes, merges or deploys | none | `TITLE · SUMMARY · TESTING · RISKS · ROLLBACK` | you |
| ↳ CyberSecurity | AIOps | Source-first security review with the attack classes the project's stack calls for. It reads the code and runs none of it | none | records: **confirmed** (severity, and the smallest fix with a regression test), **needs validation** (the missing fact, no severity) or **rejected** | Troubleshooter (confirmed findings only) |
| ↳ GitHub Agent | AIOps | Open issues and pull requests, Dependabot alerts, code and secret scanning alerts for the other agents; the koy-improve report | none (GitHub issues only) | the collected signals, the report updated | Product Owner |
| ↳ Monitor, Incident Manager | AIOps | Watch KOY, the running app and CI; triage each incident, write its report and the post-mortem | none; `docs/incidents/**` | an incident handed to the Troubleshooter, then closed | Troubleshooter |

## CyberSecurity's review

- **A finding needs a boundary and a result**: who could do it (a lower-trust principal), with which input or action,
  which control it gets past, who or what is affected, and what happens. A missing best practice, a guess about the
  deployment or an effect on yourself is not a finding.
- **The attack classes fit the project**: KOY looks at the project's manifests and files (package.json, Cargo.toml,
  tauri.conf.json, Dockerfile, `.github/workflows`, …) and gives the agent the classes for its stack (AI and agents,
  web and sign-in, client side, desktop and local IPC, supply chain, cloud, data isolation, protocols, memory safety),
  on top of the core ones. Only those go into its context.
- **Read, never run**: KOY has no enforced sandbox (a worktree keeps files apart, nothing more), so CyberSecurity runs
  only `git`, `ls`, `cat` and `npm audit` — never the project's tests, builds or scripts — and never probes a live
  service. What only running the code (or the deployment) could prove is **needs validation**, with a safe plan.
- **Structured results**: it finishes with records in the report schema (`data/security/report-schema.json`). KOY
  checks them (the schema, and that every cited file and line exists) and sends the agent back what's wrong before it
  may finish. The task's **Evidence** tab shows confirmed findings with a severity badge and their fix, and what needs
  validation apart. The confirmed ones are the findings the Troubleshooter after it gets; a critical one stops the plan
  when no Troubleshooter step follows.

### Security audit (`/audit`)

`/audit [quick|standard] [path…]` (or **Quick audit** / **Standard audit** on CyberSecurity's card in Manage Agents)
runs the skill's full audit with KOY's own sub-agents. First it shows the cost: the number of agent runs and the
tokens, and what share of KOY Pro's daily Afliz AI Router allowance (200,000 tokens a day per person) that is. Nothing
runs until you confirm, and the estimate becomes the run's budget. The Orchestrator's audit engine is the only writer
of the run's files:

1. **Reconnaissance**: four CyberSecurity agents in parallel (product and stack; principals and controls; entry
   surfaces and sinks; execution and deployment visibility). KOY merges what they find into `architecture.md` and a
   deterministic `coverage-ledger.json`.
2. **Hunting waves**: isolated CyberSecurity hunters in parallel. Each gets only its own units and those units'
   attack-class blocks, copied verbatim. A coverage critic follows each wave: **quick** runs one wave and one final
   critic; **standard** repeats waves until a post-wave critic and a separate final-clean critic find nothing.
3. **Verification**: a fresh verifier per candidate tries to refute it (it never hunted it).
4. **`findings.json`**, checked by the Rust port of the findings validator, and the ledger by the ledger validator.
5. **Record verification**: quick merges this into step 3; standard gives every confirmed and needs-validation record
   another fresh verifier, and a material replacement a third.
6. **`REPORT.md`, `FINDINGS-DETAIL.md`, `NEEDS-VALIDATION.md`**, generated from the final records.

Output goes to KOY's data folder (`security-audits/<project>/run-<N>/`), outside the repository. With `--in-repo` it
also goes to `docs/security/run-<N>/`, but only when Git ignores that folder. A re-run reads the earlier runs. It
carries confirmed records whose source is unchanged and re-checks them, revalidates changed ones, and turns earlier
gaps into current work. Each agent is a read-only task with its own token limit. KOY reserves the critics and 30 % of
the balance for verification before every wave. Work the budget can't reach is marked `deferred` with the reason. A
run that can't validate every candidate ends **incomplete**, says why, and never goes over its budget.

## A feature, end to end

```
you ─▶ Orchestrator ─▶ Business Analyst ─▶ Explore ─▶ Backend ─▶ Quality ─▶ Troubleshooter ─▶ CyberSecurity ─▶ AIOps ─▶ you
          plan          stories (PRD)      TRD +      code +     system      the fix,        findings          pull
                                           breakdown  unit tests tests       proven                            request
```

Documents (the PRD, TRD, backlog, stories and mockups) are applied as soon as they are written. Code and tests wait for
your review, and you approve them in plan order.

How this is tested:
- `tests/api/test/team.test.ts` runs with the stub model, in CI. It checks the roster: each agent's job, files and lead.
  It also checks that a step builds on the earlier steps' unreviewed changes, and that each step's change contains only
  what that step did.
- `e2e/team.spec.ts` runs with a real model on an installed KOY IDE 2. It takes one feature and one bug report through
  the whole team, checks each agent kept to its job, approves everything, and checks the result from outside KOY.
- The Orchestrator's plan is corrected to these jobs after the model answers (`intent::correct_plan`): a reported bug
  goes to the Troubleshooter, unit tests to Implement, Quality after the code, AIOps last.
