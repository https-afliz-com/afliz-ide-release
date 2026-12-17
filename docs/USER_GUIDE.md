# KOY IDE 2 — user guide

KOY IDE 2 is an agent-native IDE: you describe what you want in chat, the **Orchestrator** plans it and hands the work to
five agents, every change waits for your review, and nothing touches your files until you approve it.

| Agent | Its job |
|---|---|
| **Orchestrator** | Talks with you, plans the work and assigns it (it is also the planner) |
| **Explore** | Researches the project and owns its **PRD** (`docs/PRD.md`: goals, users, features, user stories and acceptance criteria, workflow, business requirements, metrics) and **TRD** (`docs/TRD.md`: architecture, tech stack, specs, integrations, non-functional and security requirements, testing, operations); breaks big goals into tasks |
| **Implement** | Writes the code and its **unit tests** |
| **Troubleshooter** | Fixes failing checks, errors, issues and review findings at the root cause |
| **Quality** | Writes **system tests** (`test/system/`: the product used from the outside, per requirement) and **system integration tests** (`test/integration/`: modules and real interfaces together), with git-ignored stub data in `test/stub-data/`; runs them, reviews the code and checks performance — PASS / FAIL |
| **AIOps** | Releases (scheduled pipelines, develop → main), watches GitHub after a push (`/aiops`), pull requests, CI/CD, deployments, configuration and operations (changes no files) | You can use it in the desktop app, from the command line
(`afliz`), or from code (the SDK).

## 1. Start

- **A new project:** open Chat with no folder open, describe it ("A CLI todo list: 1. a TodoStore saved to todos.json
  2. add / list / done commands 3. tests") and click **Start new project**. KOY creates the folder (in `~/KOY Projects`
  unless you choose another place), starts Git, asks for Workspace Trust and hands your request to the Orchestrator.
- **An existing project:** Explorer → **Open folder…** (or **Clone from GitHub…**). The first time, answer **Workspace
  Trust** — agents only ever work in trusted folders.

## 2. Work with the Orchestrator (Chat)

- Ask anything about the project — it reads the files itself before answering ("Looked at …").
- Ask for a change. It may ask up to three short questions first, then writes a short plan and offers **Run plan** (one
  click runs Explore → Implement → Quality, each step building on the one before and getting the plan) or **Assign to …**
  for one agent.
- A quick change to one file: the Orchestrator offers **Change <file>** (or type `/task change <path> <what>`); the diff
  comes back in chat to apply or reject.
- **Numbered requirements** (1. 2. 3.) become one small task each, in the best order: foundations first (setup, data
  model, shared code), then logic, interface, tests, docs, release. The reply says the order it chose.
- `/git` is the whole Git command line: `status`, `log`, `diff`, `show`, `blame` … run at once; `commit`, `push`, `pull`,
  `fetch`, `checkout`, `create`, `rename`, `delete` have their own safe flow; anything else that changes the repository
  (`merge`, `rebase`, `reset`, `stash`, `add`, `tag` …) asks you first. Push and pull use your GitHub sign-in in KOY, or —
  without it — this computer's own Git setup (SSH key, credential helper such as osxkeychain, Git Credential Manager or
  `gh auth setup-git`), exactly like `git push` in a terminal.
- `/` opens the command menu: `/task`, `/git`, `/run`, `/troubleshoot`, `/improve`, `/perf`, `/issues`, `/jira`, `/loop`, `/mail`,
  `/llmprovider`, `/policy`, `/plugin`, `/feedback`, `/help`. `@` mentions a file.
- Tell it how you work — "always use pnpm", "never add comments", "remember that the API is in services/api" — and the
  agents remember it (encrypted, on this device; Settings → Agent memory). "Forget …" removes it.

## 3. Review and approve

When an agent has a change, chat shows the diff with **Apply & commit**; Source Control and the task's **Changes** tab show
the same change set with **Apply & commit** / **Reject**. In the Changes tab you can also **Edit** a staged file or add a
**File change** of your own to the task — it is reviewed and committed the same way.

**The PRD and TRD** (`docs/PRD.md`, `docs/TRD.md`) stay current by themselves: Explore's updates are applied at once, and
every approved change adds a change-log entry (date, task, agent, goal, files) to the TRD and refreshes its detected tech
stack, in the same commit. Code-writing agents run the project's tests and check their work against each
requirement before they finish; if the tests failed, approving asks you to confirm. A task that fails is retried (up to
twice) unless a retry can't help — duplicates, finished or already-applied work are never retried.

**Calls to MCP servers** (Settings → MCP servers) can change things outside the project, so agents only read while they work:

| A tool set to | What happens |
|---|---|
| **Read** | Agents call it while they work. The start for a tool its server marks read-only |
| **Ask** | The agent proposes the call. When it has finished, the task shows it with its exact arguments: **Run** or **Decline**. The start for every other tool |
| **Off** | Agents can't use it |

Change a tool under **Show tools** on its server. Servers added before this version need one **Check**, so KOY learns which
tools are read-only. Approving a task's code never runs its calls, and neither does `--approve`. A call is sent at most
once: one whose answer never came shows **result unknown** — check on the server whether it happened. An agent can't use a
proposed call's result in the same task; the plan's later steps can. "Read-only" is the server's own claim, and a read can
still send data to the server: set tools of a server you don't fully trust to **Ask** or **Off**.

## 4. Keep track

- **Tasks:** every agent run, saved on this device — tasks, the Orchestrator's planning replies and project / security
  scans, each with its activity log; filter by status (Active, Review, Done, Failed, Drafts), agent or text.
- **Manage Agents:** the Orchestrator's introduction, each agent's routing profile (Auto, Performance, Reliable) and
  model, and the map of how the agents work together — live. With no folder open it shows the **defaults**: new projects
  start with that roster, and every project uses those routing profiles unless it chooses its own.
- **Jira:** Connections → App connectors → **Jira** → *Connect Jira* opens the Atlassian sign-in page. Tickets (by default the open
  ones assigned to you; any JQL) become draft tasks, and status stays in step both ways: starting a task moves its ticket
  to In Progress, finishing it moves it to Done with a comment; moving a ticket to In Progress in Jira starts its task,
  closing it there cancels the task. `/jira pull`, `/jira sync`. Setup: [INTEGRATIONS.md](INTEGRATIONS.md#jira).
- **Troubleshooting:** `/troubleshoot` scans the project (tests, lint, typecheck, build, risks) and fixes what it finds;
  `/troubleshoot <issue>` works on a GitHub issue and closes it once CI passes on the fix; `/troubleshoot security`
  upgrades vulnerable dependencies and waives low or unfixable alerts.
- **Self-improvement** (KOY Pro): `/improve` (or `afliz improve`) runs KOY's product team.
  - **Signals:** **AIOps › GitHub Agent** collects open issues and known vulnerabilities.
  - **Explore's sub-agents:** the **Product Owner** keeps a ranked backlog in `docs/BACKLOG.md`. The **Business Analyst**
    specifies the top features as PRD user stories with HTML mockups in `docs/mockups/`, and those wait for your
    approval. Explore reviews what they found and makes the call.
  - **Fixes:** the Troubleshooter fixes the low-risk items. Such a fix is committed without waiting for you only when it
    is small (≤ 3 files, ≤ 60 lines), adds no dependency, passes its tests and stays out of release, signing, CI,
    secrets, trust, sandbox, auth and the desktop main process. Quality checks it next. `--auto-merge off` makes every
    fix wait for you.
  - **Report:** the GitHub Agent reports in chat and on one `koy-improve` issue (`--github off` to skip).
  - **Schedule:** none by default. Add `loops: { improve: { schedule: '<cron>' } }` to `koy.yaml` to run it
    automatically.
- **Manage Agents:** the map shows every agent, with sub-agents under the agent they report to:
  - **Explore:** Product Owner, Business Analyst, UI/UX Designer.
  - **Implement:** Frontend, Backend, Database.
  - **AIOps:** GitHub Agent, Monitor, Incident Manager, CyberSecurity.

  Sub-agents are part of KOY Pro.

  Click an agent for its card: how it is doing, suggested skills, its tasks, and its loops or pipelines. In chat, `/report`
  gives the whole team's report.
- **Monitor** (AIOps card → Monitor): watches KOY itself, your running app (a health URL and/or a log file in the project)
  and CI. Each problem becomes an incident. The Incident Manager triages it, and with "Fix by itself" on the
  Troubleshooter takes it: low-risk fixes are committed, anything else waits for you. A fix is watched for a day, and
  the incident reopens if the problem returns. The Incident Manager writes the post-mortem in `docs/incidents/`.
- **Tasks:** finished tasks are archived after 14 days and moved to the Trash 30 days later (Settings → Tasks). Restore
  them from the Archived or Trash filter. Empty Trash deletes them for good.
- **File System** (Settings → Connections): lets agents work with files in your home folder; you grant read, write and delete
  separately. Hidden files, ~/Library and key files are never touched. Replaced and deleted files go to the Trash.
- **Terminals:** the terminal button in the top bar opens terminals at the bottom of the main area. You can open as
  many as you like.
- **Full scan:** `afliz scan` runs the project's checks, a security scan and timings in one go.
- **Performance:** `/perf` — Quality times tests, build and benchmarks and reports hotspots.
- **Commit, push and pull requests in plain words:** say "commit", "push", "create a PR" or "commit and open a PR". KOY
  lists what it will do (finished work waiting for review, a new branch if you're on `main` or `develop`, a commit of the
  project folder, the push or the PR), and does it when you reply OK. It never merges. Agents themselves can't commit or push.
- **Agent commands:** each task works in its own Git worktree and runs commands in your login shell, with the tools'
  environment but not the tokens and keys you exported. This keeps its files apart; it isn't a sandbox, and network
  limits aren't enforced yet. In `koy.yaml`, `limits.commandMinutes` (up to 240, default 15) sets how long one command may
  run, and `dependencies.allowScripts` names the packages whose install scripts may run (`npm rebuild`), such as a
  database driver.
- **Pipelines:** your project's own multi-step jobs (release, deploy, checks) in `koy.yaml` → `pipelines:`. Run one
  with `/pipeline <name>` in chat or `afliz pipeline <name>` (`--only <step>`, `--from <step>`): each step is a task,
  it stops at the first failure, and KOY learns from every step. You approve a pipeline's commands once (`--yes` in
  the CLI), and again whenever they change.
- **Local model downloads** (Connections → Local LLM) can be paused, resumed and cancelled; cancelling deletes what was
  downloaded so far.

## 5. Models

Connections → Model keys: add a cloud provider (Anthropic, OpenAI, DeepSeek, Groq, Gemini, Bedrock, Azure …) or run local
models with Ollama / LM Studio (KOY can install and manage Ollama). Local models suit small, focused tasks; for a
multi-part build KOY suggests adding a cloud model.

## 6. Command line: `afliz`

`afliz` runs the same Orchestrator and agents without the window — in its own process (default) or against a running
gateway (`--url`/`KOY_URL` + `KOY_TOKEN`). Get `afliz-<version>.cjs` from the releases page and run it with Node 20+.

```bash
afliz new "Build a counter library: 1. a Counter class in src/counter.js 2. tests" --trust --do "Run plan" --wait
afliz chat "What does this project do?"
afliz task "add input validation to src/api.ts" --agent implement --wait --approve
afliz tasks --status review
afliz show t-12          # status, result, evidence
afliz approve t-12       # apply & commit its change
afliz troubleshoot --wait            # or: troubleshoot 42 · troubleshoot security
afliz perf --wait
afliz status
afliz serve              # headless gateway for the SDK, CI or a remote app (see docs/DEPLOYMENT.md)
```

Common options: `--project <dir>` (default: the current folder), `--trust` (grant Workspace Trust to a new folder),
`--wait`, `--approve` (apply changes as they're ready — use with care), `--json`, `--data <dir>`. The release file is a
production build (your models only); `--sandbox` (stub model and demo data) exists only in the development build in the
source repository. Full reference: [CLI.md](CLI.md).

## 7. SDK

Install `koy-sdk-<version>.tgz` from the releases page (`npm install <url>`); full reference: [SDK.md](SDK.md).

```ts
import { KoyClient } from '@koy/sdk';
import { startHeadless } from '@koy/sdk/headless';

const { client: koy, close } = await startHeadless();          // or new KoyClient({ url, token })
await koy.openProject('/path/to/project', { trust: true });
const r = await koy.chat('Add a multiply(a, b) function to src/math.js with tests');
const ids = await koy.runAction(r.actions, 'Run plan');
const tasks = await koy.waitForTasks(ids, { approve: true, onStatus: (t) => console.log(t.id, t.status) });
await close();
```

Also: `createProject`, `tasks(filter)`, `task(id)`, `approve(id)`, `cancel(id)`, `troubleshoot(target)`,
`waitForLoop(id)`, `memory()`, `settings()`, and `request(method, path, body)` for any API call
(`/api/v1/docs` lists them all).

## 8. Privacy and security

Keys and tokens are typed once, stored encrypted and never shown again; they are scrubbed from chat, logs, issues and
command output. Cloud providers only receive workspace data when you allow it (Connections → data transfer). Agents
can't read outside the project (links leading out are refused), can't run destructive or network commands, and never
push. Help → Send feedback… goes to the KOY team (text, version and OS only — never shown publicly) when you are signed in
with KOY ID, and you get a thank-you email with a reference to quote if you write to us.

## Robotics (KOY Pro)

The **Robotics** view (the cube in the side rail) builds robots from parts and tries them as virtual robots. Nothing in it
moves real hardware. Free plans see the view with a **Pro** badge and an upgrade offer.

- **Robot builder:** describe what the robot is for, then **Build for this goal** (tries every combination of frame,
  motors, wheels, driver and battery) or **Fill the gaps**; or drag parts onto the 3D model. Marked spots show where missing
  parts go. Click a part to open its card: swap it, snap it to a suggested spot, or set its height; drag it to put it
  anywhere on the deck (dragging never opens the card). The frame's card sets the deck size. **Fix next** shows the most
  important check; the rest, frame materials and saved variants are folded below. **Focus** gives the 3D model the whole
  window (Esc returns).
- **3D world and 2D check:** the same virtual robots in a sample warehouse bay. Pick a base and click open floor to place
  it; click a robot to add and aim sensors with live readings; drag it to move it; **Drive with arrow keys**.
- **Saving:** **Save to robot.yaml** merges the robot into `robot.yaml` by id and writes its bill of materials to
  `bom/<id>.csv`. They are ordinary project files: review and commit them in Source Control. The **robot.yaml** tab lists
  the robots and any problems in the file, with line numbers.
- **Chat:** `/robot` lists the robots; `/robot build <what it is for>` opens the robot builder and builds for that goal;
  `/robot world` and `/robot check` open the virtual robots.

Prices and estimates are samples and first-order physics for comparing designs; see `docs/robotics/PRD.md`.

## Focus mode

View → **Focus Mode** (Cmd/Ctrl+Shift+F) turns the app monochrome and leaves only your work on screen: the editor, chat
and the search bar (Cmd/Ctrl+K to open a file). The rail, side panel, status bar and the account, terminal and
notification buttons are hidden, and only errors show as pop-ups. **Exit focus** or the same shortcut brings everything
back; KOY remembers the mode on this computer.
