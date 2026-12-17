# Feedback, GitHub issues and troubleshooting

Secrets (the GitHub token, release tokens) are typed once, stored encrypted (OS keychain or the CI secret store), and
never shown again; they are scrubbed from everything KOY posts.

## Feedback → the KOY products board

Users send feedback with **Help → Send feedback…** or `/feedback <text>`, signed in with KOY ID. KOY sends the text,
its kind (bug / feature / question / praise), the KOY IDE version, the OS and the app's language to KOY's feedback
service (the licence service's `POST /feedback`, afliz-payment-gateway) — never code, prompts or keys, and nothing
goes to a public repository:

- the service files an **issue in this repository** (private; labels `feedback` + `bug` / `enhancement`) and adds it to
  the org's **KOY products board** (project 9) with Status **New**, Product, Kind and Reporters. The issue names the
  sender only by a hashed reporter id;
- the user gets a **thank-you email** ("the team will take a look") with a reference like `IDE-123`;
- a copy is kept in the project's `.koy/feedback.md`, also when the service can't be reached.

Not signed in, KOY asks to sign in with KOY ID. (Until 2.6 feedback became public issues in koy-ide-releases; that and
the `sync-issues` pipeline are gone. koy-ide-releases is for downloads only.)

### Validated, then approved by a person

The **`feedback-triage`** pipeline in `koy.yaml` (every morning; `npm run afliz -- pipeline feedback-triage`) runs
`scripts/feedback-triage.mjs`: each item in **New** gets a **validation report** on its issue — clear enough to act
on, duplicate (and how many people asked), fit with `docs/PRD.md`, risk (new UI text in 19 languages, security and
privacy, the paused Linux build), a score and a recommendation — and moves to **Awaiting approval**, or **Needs info**.
`--dry-run` prints the reports without writing.

A person moves it on: **Backlog** (approved) or **Won't do**. Triage never does. With `docs: { review: true }` in
`koy.yaml` (set in this repository), the PRD, TRD and mockups that come from approved items also wait for review
like code — nothing reaches the PRD without a person.

It needs the pipeline secret **`FEEDBACK_GITHUB_TOKEN`**: Issues: read and write on afliz-ide and afliz-koy-agents,
and Projects: read and write on the org (the same token the feedback service uses).

### The desk: approvals and merges (Afliz only)

From there **KOY IDE 2's desk** takes over — the only place that works on the board. It needs the Afliz business
signature on this computer and KOY IDE 2 signed in to GitHub (Source Control) with Issues and Pull requests on both
repositories and Projects on the org. A KOY GitHub App made before the desk lacks Organization projects
and Pull requests (write): give them on the app's permissions page on GitHub, then accept them for the org — the desk
links there when GitHub refuses.

- **Tasks → Board** lists the items in *Awaiting approval* with their validation reports, and the pull requests into
  `develop` that Opus reviewed (label `koy-review`). Approve → *Backlog*, Decline → *Won't do*, each with a comment on
  the issue; *Recently* can undo an approval. Merge goes into `develop` only, only for the commit shown, only when GitHub
  says it merges cleanly — and only when you tap it.
- **Auto-approve** (off by default): every 15 minutes KOY IDE 2 approves the waiting items whose validation passed every
  check (no ❌, no ⚠️). Security items and anything with a warning still wait for you. Merges are never automatic.
- **KOY Agents** connects as an app connector (KOY Agents › Settings › Apps › KOY IDE 2 → Connect): KOY IDE 2 shows the
  request and a 4-digit code, you allow it, and KOY Agents gets a desk token that can only read the desk and decide —
  not settings, connections, tasks, terminals or secrets. KOY Agents mails the approvals from dev@afliz.com and asks
  about merges on Telegram; every answer comes back here. Disconnect it under Board → Connected.
  Connecting works only from this computer (a local address, no web page can ask), the token is handed once and only
  to the request that holds its secret, and before KOY Agents sends the token it checks that this KOY IDE 2 is the one
  it paired with (`/desk/hello` answers a fresh nonce with the pairing's key).
- From the command line: `afliz desk`, `afliz desk approve|decline|undo <item>`, `afliz desk merge <owner/repo#n>`,
  `afliz desk auto-approve on|off`, `afliz desk pairs|allow|deny|apps`.

## Jira

**Once — your Atlassian OAuth app** (Atlassian requires every app to have its own client ID and secret):

1. <https://developer.atlassian.com/console/myapps> → *Create* → **OAuth 2.0 integration**.
2. *Permissions*: **Jira API** → `read:jira-work`, `write:jira-work`, `read:jira-user`; **User identity API** → `read:me`.
3. *Authorization* → callback URL **`http://localhost:47517/oauth/jira/callback`** (KOY listens on that port only while
   you connect; set `KOY_JIRA_CALLBACK_PORT` and register the matching URL if 47517 is taken).
4. *Settings* → copy the **client ID** and **secret** into KOY: Connections → App connectors → Jira. The secret is stored encrypted
   and never shown again.

**Connect:** *Connect Jira* opens Atlassian's consent page in your browser; pick the site and approve. KOY keeps a
refresh token (encrypted, rotated by Atlassian) — never your password.

**Tickets → tasks:** the JQL in Connections → App connectors → Jira (default
`assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC`) is checked every 5 minutes, or on
*Pull tickets now* / `/jira pull`. Each ticket becomes one **draft task** in the open project (goal `KEY-1: summary`,
the description and link as context, the agent chosen from the text).

**Status sync, both ways:**

| Change | Follows |
|---|---|
| A task starts (queued, running, awaiting review) | its ticket moves to *In Progress* |
| A task is done | its ticket moves to *Done*, with a comment (agent, commit, summary) |
| A ticket moves to *In Progress* in Jira | its draft task is launched |
| A ticket is closed in Jira | its unfinished task is cancelled |

KOY uses whichever transition of the ticket's workflow leads to that status category; if none does, the task's activity
log says so.

## CI → GitHub issues

There are no GitHub Actions any more, so afliz-middleware's reusable *Report issues* workflow (`report-issues.yml@v1`)
isn't called from this repository. Checks run as KOY pipelines (`ci`, `release`, `release-platform`): a failed step
shows in KOY (Manage Agents → Pipelines) with its log, and KOY learns a lesson from it; `/troubleshoot` and the
troubleshooting agents below pick up from there.

## Troubleshooting agents

`/troubleshoot` on its own (chat, or Manage Agents → Loops → *Scan project*) scans the open project — its test, lint,
typecheck and build commands, merge-conflict markers, links that lead out of the project, secret files committed to
Git and very large files. A healthy project ends right there; otherwise the steps below run and the report lands in
chat. No GitHub needed.

`/troubleshoot <issue number>` (chat, or Manage Agents → Loops → troubleshoot → *Issue…*):

1. **Collect** — the issue, its comments and the log of every CI job it links to (with your GitHub sign-in).
2. **Locate** (Explore) → **Diagnose & fix** (Troubleshooter: reproduce, find the root cause, fix it and re-run the
   check — waits for your approval like any task) → **Check** (Quality; fix rounds up to `--max-fix-rounds`, default 3).
3. **Report** — a comment on the issue with what each step found and did (also when it couldn't fix it).

New `koy-troubleshoot` issues are announced every 10 minutes (app notifications) with the command to run;
`/issues` lists the open ones with a button each. Turn it off in Settings → GitHub issues.

**Closing and waiving:** the approved fix is committed with `Fixes #<n>`, so a PR that carries it closes the issue when it
merges; KOY also closes the issue itself once CI has passed on that commit (and comments if CI failed). When the
Troubleshooter finds the problem can't or needn't be fixed in code (infrastructure, no patched version, low risk), it
waives it: the issue is closed as *not planned* and labelled `koy-waived`, with the reason.

`/troubleshoot security` checks `npm audit` and the repository's open Dependabot alerts: fixable ones go through the same
steps (the agents upgrade the dependency); low-severity alerts and those with no patched version are dismissed as
*tolerable risk*, with the reason.

KOY's GitHub App needs **Issues: write**, **Actions: read** and **Dependabot alerts: read & write** for this. New installs ask for them; an existing
installation shows a "review new permissions" request on GitHub — accept it. A token sign-in needs the same access.
