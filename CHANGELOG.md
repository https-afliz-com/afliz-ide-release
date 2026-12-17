# Changelog

All notable changes to KOY IDE are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and versions follow [Semantic Versioning](https://semver.org/).

Write new entries under **Unreleased** as you work. The release pipeline (twice a month) turns them into the next version's
section — minor for Added / Changed / Removed, patch for Fixed / Security — or `npm run bump -- <patch|minor|major>` by hand. The packaged app shows
the section for its version in **Help → What's New**, and the update notification shows the notes of the new version.

## [Unreleased]

## [2.9.0] - 2026-12-09

### Added
- **Privacy mode** (Settings → Privacy, or the lock in the status bar): local models only. KOY refuses every call to a
  cloud model — your keys, Claude Code, Afliz AI Router — before anything is sent, says so naming the switch, and routing
  never picks one. Next to the switch: the calls to Afliz that still happen (sign-in, licence check, your model list,
  the update check; usage events and feedback only when you allow or send them).
- **MLX on Macs with Apple silicon**: Connections → Model keys → Local LLM → *Add MLX* runs models with Apple's
  `mlx-lm` server (`http://127.0.0.1:8080/v1`). Not offered on other computers.
- **llama.cpp**: its `llama-server` works as a Custom OpenAI-compatible provider (`http://127.0.0.1:8080/v1`). A custom
  provider on this computer counts as local, so it keeps working in Privacy mode.
- **Cost meter** in the status bar: what agent tasks' model calls cost this session and this month, in US dollars and
  approximately in đồng. Set the rate in Settings → Tasks (default 26,000 ₫ per dollar).
- **Why this model**: when KOY AI Router picks a model, the reply, the chat's status line and the task log say why in
  one line ("Picked qwen2.5-coder:7b: simple task, best fit of your models, local model ready, privacy mode on").
- **Bigger models on free GPU notebooks**: a guide to running models on Kaggle and Google Colab (which sizes fit, the
  kinds of limits, how to connect KOY), from Settings → This computer, the hardware check and Connections → Local LLM.
- **Weekly GitHub report** (`/report github`). Charts of last week on GitHub: issues opened and closed, pull requests
  merged and how old the open ones are, Dependabot alerts by severity, commits per person, and where the week's new
  issues and alerts went, with what needs you. Every chart links to the details on GitHub. Send it every week with
  `/report github weekly <email>` (Monday 08:00 by default) through your mail app, after you confirm. Uses only what
  GitHub Free offers.
- **The GitHub Agent reads more**: open and stale pull requests, and code scanning and secret scanning alerts (never
  the secret itself). On GitHub Free a private repository has no scanning; the agent says so instead of failing.
- **Read, Ask or Off for every MCP tool** (Settings → MCP servers → Show tools). A tool its server marks read-only starts
  at Read; every other tool starts at Ask. Press **Check** once on servers you already had, so KOY learns which is which.

### Fixed
- **The desk with KOY's GitHub App**: a new KOY GitHub App asks for Organization projects and Pull requests (read
  and write), so the desk can read and move the board's items and merge or close reviewed pull requests. An app made
  before asks GitHub for less; the desk now says which permissions to give it and links to its page on GitHub, instead
  of GitHub's "Resource not accessible by integration".
- **When KOY Pro ends, you keep the Free plan.** A licence that ran out offline used to count as signed out, so even the
  Business Analyst, the GitHub Agent and the extra project folder stopped. Signed in with KOY ID, you now keep them.
- **You're told once, and why, when KOY Pro ends**: on the licence's date while offline (checked each hour), or when you
  cancel. The message says what stops: the other sub-agents, access tokens, more project folders and Robotics. Nothing
  is deleted, and everything works again with KOY Pro.
- **Sub-agents you switched on with KOY Pro show as locked once it ends**, instead of looking ready and refusing tasks.
- **A clock set back doesn't keep an old licence valid**: KOY Pro then waits until KOY can check your plan online.
- Your account counts this computer once on **Devices & licences**, however often you sign in, update or reinstall, and
  together with KOY Agents on it: signing in again no longer uses up a place of your plan's 3 computers. Only a hash of the
  computer's id is sent, never the id itself.
- An MCP call over HTTP that the server refused (a 4xx answer such as 404) now says **failed**, not **result unknown**: it
  didn't happen. A 5xx answer still says result unknown, since the server may have failed after the tool ran.
- Settings → MCP servers: a tool can go back to **As the server says**, which also shows what the server says (Read or
  Ask). Before, once you picked Read, Ask or Off there was no way back.

### Security
- **Agents no longer change things through MCP servers without you**: before, an agent could call any tool of a server it
  was allowed to use, at once. Now it only reads while it works. A call to any other tool waits on the task with its exact
  arguments, and is sent only when you press **Run**. Approving the code doesn't run it, and neither does `--approve`. A
  call is sent at most once; one whose answer never came says **result unknown**.
- A task's `access.mcpTools` list is enforced (it was saved but not checked), and a retry keeps it.
- **An MCP server can't make a tool run unasked by its own word**: a server's read-only label decides a tool's setting
  only the first time KOY lists it. If an update later labels a tool read-only, or adds one that says so, the tool stays
  at **Ask** and Settings → MCP servers flags it until you choose. After a server's address or command changes, none of
  its tools stays at Read until you choose again.

## [2.8.2] - 2026-12-02

### Fixed
- **A task no longer moves to a model key you pay for when Afliz AI Router can't answer**: before, when the router's
  allowance ran out, KOY carried a task on with the next model it could use, a paid DeepSeek or OpenAI key too, even a
  task you had chosen the router model for. Now a task you chose a model for stays on it: it pauses with "today's
  allowance is used up — back at <time>" and picks up from there. Any other task moves only to another free, plan or
  local model, and stops (paused, for the router's allowance) when only a paid key is left. To let it use a paid key, turn on **Settings → Tasks → Use a
  paid key when Afliz AI Router can't answer** (off by default).
- **When a task moves to another model, the task says so**: from which model to which and why, marked when the new one
  is billed per token on your key, on the task and in its activity log.
- **A new task starts on Afliz AI Router, not on a model key you pay for**: while Afliz AI Router is your AI
  (Connections), a task you didn't choose a model for starts on the router, your organization's models or a local model,
  even when a key billed per token (DeepSeek, OpenAI…) would score higher. The task's model note says which paid key it
  was chosen over. Turn Afliz AI Router off in Connections to have tasks start on your own keys as before.

## [2.8.1] - 2026-11-18

### Added
- **A message Afliz AI Router can't answer today is kept, and tried again at reset**: when your daily Afliz AI Router
  allowance is used up, the message you sent stays in the conversation marked **Not answered yet**, instead of an error
  reply. A note above the message box says the allowance is used up, when it comes back (the router's day ends at
  midnight GMT+7) and how long that is ("in 5 h 12 min"), with **Try again at reset**. You can keep typing; sending is
  off until then. At the reset KOY checks again by itself (also when the window comes back after sleep), the button
  turns into **Try again**, and it sends that same message again in that conversation, its files too. When it's the
  monthly allowance or your organization's that is used up, the note says so — with the date it comes back when the
  router gives one, or to ask your organization's admin.
- **An agent's task stopped by the Afliz AI Router allowance is paused, not failed**: what it did so far is kept, and
  the task shows the same **Try again at reset**, which resumes it from there.
- **A note at 80% and at 90% of today's Afliz AI Router allowance**, next to the message box: how much is left and when
  it resets. Closed, it stays away until the next reset; closing the 80% note doesn't hide the 90% one.

## [2.8.0] - 2026-11-16

### Changed
- **Long chats are summarized with "Choose models myself" too**: once a conversation reaches 60% of the context
  window of the model the chat uses, the older turns are folded into a running summary and the latest turns stay word
  for word, as KOY AI Router already did. The summary is written by that same model, never another one. Before, this
  mode sent the last 21 messages whatever their size, so a few long messages could overflow a small model, and
  anything older was dropped without a summary.
- **Connections › Model keys no longer lists every model under KOY AI Router** with what's left of each: the router
  picks, and there was nothing to do with the list. The line with the model the next reply will use stays.
- **A seat from your organization shows as KOY Pro**: Account and the top bar called it "Enterprise", the licence's
  internal name. Every paid plan now reads **KOY Pro**, as in KOY Agents; "Seat from …" still names the organization.

### Fixed
- **Afliz AI Router from your organization shows as Active**: with a seat from an organization that gives its people
  Afliz AI Router, the card in Connections said "Inactive — Not turned on for your account", because it only looked
  at a personal plan's allowance. It now says **Active** and "From <organization>, within its allowance and working
  hours."
- **No "Upgrade to Pro" at the Afliz AI Router limit when your organization already gives you KOY Pro.**

### Added
- **A timer on every chat reply**: while a reply is on its way, a counter next to "Thinking…" (and under the text as it
  streams) shows how long it has been working, so you can tell the model is still busy. When the reply is in, its line
  shows how long it took (`· 14s`, `· 1m 05s`), also for a stopped reply and after reopening the conversation.
- **Files in chat**: drop files anywhere on the chat, paste them (a screenshot from the clipboard, copied files) or pick
  them with the new paperclip. They wait as chips above the message box — click ✕ to take one off — and go with your
  question as its attachments; they are **not** copied into the project, and `@file` mentions work as before. Logs,
  text, Markdown, JSON, CSV and code go to the model as text (a long file: its start and its end); images go to a model
  that can see them, and when the model that answers can't, the chat says so under your message. PDFs and other files
  are attached by name only for now. Up to 10 files per message, 10 MB each, 25 MB in all. The message keeps showing
  its files when you come back to the conversation.

### Changed
- **Afliz AI Router chooses its own model**: KOY AI Router still picks among the models on your computer and your own
  keys, and treats Afliz AI Router as one choice, **Afliz AI Router (auto)**. When that choice wins, KOY tells Afliz AI
  Router how hard the task is, the agent's routing profile and whether the workspace is private, and Afliz AI Router
  picks the right model and how much it thinks. Each reply's model line shows what it chose, for example
  "Afliz AI Router · normal · Afliz Fast · ~8 s" (the thinking level is in its tooltip), and so does an agent's task
  under **Model**. A model you pin (for example Afliz Pro) is still used as that model.

## [2.7.0] - 2026-11-08

### Added
- **Security audit**: `/audit` (or **Quick audit** / **Standard audit** on CyberSecurity's card) audits the whole
  project, or the paths you name. Before anything runs it shows what it will cost: the number of agent runs and
  tokens, and how much of your daily Afliz AI Router allowance that is. It starts only when you confirm and never goes
  over that amount. CyberSecurity agents map the project, look at each entry point and protection in parallel, and
  have a fresh agent try to disprove every finding. You get a report, the findings in detail, and the leads that need
  validation. It reads your code without running it and keeps its reports outside your repository. Running it again
  builds on the earlier runs. **Quick** is the default; **standard** keeps looking until nothing new turns up.
- **Robotics (KOY Pro)**: a new **Robotics** view in the side rail. Build a robot from parts by dragging them onto a 3D model or by
  describing what it's for ("carry 20 kg between racks for 6 hours at 0.5 m/s"); KOY suggests where each part goes, checks
  voltage, current, pins, I2C addresses, balance and cost, and compares frame materials and saved variants. Try robots as
  virtual robots in a 3D world and a 2D check, with live sensor readings and arrow-key driving. Robots are saved to
  `robot.yaml` (and a bill of materials to `bom/<id>.csv`) for review in Source Control. `/robot` in the chat lists the
  robots and opens the robot builder for a goal. On the Free plan the view is shown with a Pro badge and an upgrade offer.

### Changed
- **CyberSecurity reviews are stricter and clearer**: every finding now says who could do what, which protection it
  gets past and what happens as a result. A confirmed finding has a severity (critical, high, medium, low or
  informational) and the smallest fix with a test that proves it, which the Troubleshooter can take straight on. What
  the code alone can't prove is listed apart under **Needs validation**, with what is missing and how to check it, and
  gets no severity. The review looks for the risks that fit your project (for example AI agents, sign-in, desktop apps
  or cloud setup) and reads your code without running it. See the results in the task's **Evidence** tab.
- **Afliz AI Router is the default AI**: once you sign in, chat and agents use Afliz AI Router with nothing to set up,
  within your plan's allowance. Without an account, Connections and the chat ask you to sign in to use it, and your own
  AI providers and models on this computer keep working as before. If you already use your own
  AI providers or models on this computer, nothing changes: KOY tells you once that Afliz AI Router is now available on
  your plan, and you can turn it on or off at any time in Connections → Model keys. Turned off, nothing is sent to it.
- **When Afliz AI Router's allowance is used up**, the chat shows Afliz AI Router's own message and when it's back, with
  the choice to upgrade or use your own AI provider. KOY doesn't ask it again before then and never moves your work to an
  AI service you didn't add.
- Afliz AI Router's models appear under their Afliz names.
- **Afliz AI Router is turned on client by client**: Connections now shows it as Active or Inactive. When it's inactive, it says it isn't turned on
  for your account and links to Contact sales. Your own providers and local models work as before.

### Added
- **KOY AI Router** (the new default, Connections → Model keys → Model choice): before every call KOY picks the best
  of your models for the task: your own keys, your Claude plan, models on this computer, and Afliz AI Router when your
  account has it. It spreads the work between equally good ones and switches before one reaches its rate or context
  limits. When a model is busy or limited it moves on at once, and the next model gets a summary of the conversation and
  the work in progress. Replies say "via KOY AI Router · <model>", every model in rotation shows how much of its limit is
  left, and an agent keeps its own model while that model has room. "Choose models myself" keeps routing profiles and
  pinned models as before.
- **Agent and chat status says what's really happening**, in three colours: green "KOY AI Router · <model>" when it
  runs; amber with a clock when a model is resting or near its limit and KOY AI Router already uses another ("… is
  resting until 14:05 — KOY AI Router uses …"), or when all your models are busy for now; grey and dashed, with a link,
  only when nothing can run it ("Not connected: add an AI key", sign in for your organization's model, Claude Code not
  ready). A model at its limit is never shown as a missing key. In Connections the bars turn amber under 50 % and show
  when a resting model is back.

- **Groq as a model provider**: add a Groq key in Connections → Model keys to use GPT-OSS 120B and 20B, with the task
  budget counting their published prices.

- **Getting a Gemini or Groq key**: Connections → Model keys now says where to get a free key and how.

### Changed
- **Current Gemini models**: Google Gemini now offers Gemini 3.8 Flash, 3.5 Flash-Lite and 4 Argon. Tasks saved with
  Gemini 2.5 Pro or 2.5 Flash, which Google has deprecated, move to 3.8 Flash. The task budget counts Google's
  published Flash prices.

### Fixed

- Saying "commit", "push" or "create a PR" in chat now shows exactly what will happen and does it on your OK, including work waiting for review and a new branch when you're on a protected one. Asking for a PR no longer ends with only AIOps' write-up.
- A plan for a new web project no longer trips over its own goals: a step isn't refused `public/`, `migrations/`, `db/` or `.gitignore`, a sentence's full stop or "Node.js" no longer becomes a file in its scope, and a database or log named in the goal isn't a file the agent must write.
- A task that stopped at the step limit is retried instead of being treated as a failure a retry can't help.
- Tests count even when the plan was made before the project had any: a step can no longer finish saying they pass while they fail.
- When a plan's step fails for good or you cancel it, the steps waiting on it are cancelled with the reason, instead of staying queued forever.
- The Orchestrator's advice on a failed task now looks at what that task left in its worktree, so it no longer reports the task's files as missing.
- Agents that build and test have room to finish: 40 steps and a larger token budget, with output kept when a command hits its time limit.
- A new project installs its packages by itself: KOY writes the lockfile and runs `npm ci` before a check needs them. Install scripts stay off except for packages named in `koy.yaml` (`dependencies.allowScripts`), such as a database driver.
- Security: agents' commands no longer get the tokens and keys in KOY's environment, and KOY no longer says tasks run in a container or that network access is denied: neither is enforced yet.
- Quality is offered the project's e2e suite, can wire it into the scripts in `package.json` and a Playwright config, and `koy.yaml` (`limits.commandMinutes`, up to 240) sets how long one command may run.
- **CI that never ran is no longer called a failure**: when GitHub doesn't start a job (a billing block, for one), or a
  project has no workflows, AIOps says "CI didn't run" and why. The Monitor raises no incident and starts no fix.
- **A health incident stays open until the app is back**: a committed fix no longer marks it resolved while the app still
  fails its health check.
- `/troubleshoot security` can now fix a real project: a task with no installed packages gets them from the lockfile, the scan names the version that is locked and the patched version to move to (never a downgrade of another package), and `npm audit` must back up the result before the Troubleshooter can finish or waive
- Locate, and other steps told to change nothing, can no longer leave a change to approve
- An agent that reaches the same "waive" conclusion twice stops, instead of using up its budget on a third attempt
- When `npm audit` can't run, the security scan says so instead of reporting no vulnerabilities

### Security
- **Safer code editor and data checks**: updated DOMPurify, used by the code editor, to 3.4.17 and Zod to 4.6.7 to close known
  vulnerabilities.

## [2.6.1] - 2026-11-03

### Changed
- **Maintenance release**: no changes you'd notice.

## [2.6.0] - 2026-11-02

### Changed
- **After signing in to KOY ID, the browser shows Afliz's "You're signed in" page and KOY comes to the front**: the
  browser tab no longer stays on a 127.0.0.1 page — it goes on to afliz.com/account/signed-in.html — and the KOY IDE
  window is shown, restored and focused. A sign-in that fails still shows the reason in the browser tab.
- **Send feedback goes to the KOY team, privately — and they thank you**: Help → Send feedback… and `/feedback` now
  need a KOY ID sign-in and go straight to the KOY team instead of becoming a public GitHub issue. Only your text, the
  KOY IDE version and your OS are sent — never code, prompts or keys — and you get a thank-you email with a reference
  to quote if you write to us. A copy stays in `.koy/feedback.md`.
- **`docs: { review: true }` in koy.yaml**: the PRD, TRD and mockups the agents write wait for your review like code,
  for teams that approve every requirement. Off by default — documents still apply as soon as they are written.

## [2.5.1] - 2026-10-23

### Fixed
- **Sign in to KOY ID without two-step verification**: two-step verification (2FA) is optional for KOY ID accounts —
  you turn it on or off in the Afliz portal (Profile & sign-in). KOY no longer refuses a sign-in without it ("KOY ID
  didn't confirm your second step — sign in again"): it signs in and renews the sign-in either way, and your plan and
  Afliz's shared models work the same. If your account has 2FA on, KOY ID still asks for your code. Only P2P on the KOY
  network needs the second step, and KOY IDE doesn't use P2P.

## [2.5.0] - 2026-10-22

### Added
- **Afliz's shared models (Afliz employees only)**: signed in with an @afliz.com account, KOY picks up the shared models
  Afliz switches on in the account portal, through Afliz AI Router: it adds it as an OpenAI-compatible provider when you sign in, keeps it
  current with the daily licence check, and removes it when you sign out or the organization stops sharing it. Its key
  stays in the keychain.
- **19 languages** (Settings → Appearance → Language): English, Tiếng Việt, 日本語, 한국어, 简体中文, ไทย, Bahasa Indonesia,
  Bahasa Melayu, Français, Deutsch, Español, Português, Italiano, Nederlands, Polski, Русский, Українська, Türkçe and
  العربية. Click the language to open the list; choosing one reloads the window in that language and keeps it (with files not saved yet, it asks first). **Automatic** follows the
  system's languages and region; English stays the default and fills in anything not translated. Arabic lays the
  window out right to left; the editor, terminal and diffs stay left to right. Agent names, chat replies, messages
  from the agents and the gateway, and the native menus are still in English.

### Fixed
- **A task paused because the computer was busy could wait forever**: on a computer that stays busy (for example a Mac
  with little free memory), a task paused at the moment another one finished was never picked up again — the queue only
  moved when the limit rose, which needs the computer to have room. It now goes on as soon as there is room under the
  limit (Settings → This computer, autoscale).

### Security
- **KOY ID sign-ins must include the second step**: KOY now refuses a KOY ID ID token that doesn't say two-step
  verification was done (`acr` = `mfa`), when you sign in and when it renews the sign-in, and asks you to sign in again
  ("KOY ID didn't confirm your second step — sign in again").

## [2.4.0] - 2026-10-17

### Added
- **Reply OK to go ahead** (chat): when the Orchestrator offers something — a plan, an "Assign to …", a command it
  asks to run, a skill for an agent — reply **OK** (or *yes*, *go ahead*, *được*, *làm đi*) and it runs, without
  clicking or typing the command again; *no* or *thôi* drops it.
- **`/skill <agent> <what it should do from now on>`**: teach one of your agents a skill for this project, from chat.
  The Orchestrator offers it when you want an agent to work differently. Your team is fixed: chat never creates or
  enables agents.

### Changed
- **Sign in with KOY ID**: KOY IDE now signs in with KOY ID, Afliz's own account sign-in (id.afliz.com, with two-step
  verification), in your browser — no more Google / GitHub / email-link sign-in through Firebase. Your account, plan and
  devices stay the same. If you were signed in before this update, KOY asks you once to **Sign in again (KOY ID)**;
  your plan keeps working until then. **Open your account** now opens portal.afliz.com directly, already signed in
  through KOY ID.
- **App connector icons** (Connections → Apps): each connector shows its own icon instead of the same plug for all.
  On a Mac, Mail, File System and Terminal (and GitHub, when GitHub Desktop is installed) show the app's real icon,
  drawn by macOS from the app on your computer; the others keep a line icon of their own (Jira now has one).
- **"Share usage events"**: the privacy switch (Settings → Privacy), the welcome tour and the "Help improve KOY?"
  prompt now say exactly what is shared — usage events such as which views open and which buttons are clicked — and
  that KOY doesn't collect your data: code, file contents, prompts, keys and anything you type are never included.
  It was called "Share anonymous usage data". Nothing changes in what is sent; it's still off until you say yes.

## [2.3.0] - 2026-10-14

### Changed
- **Signing in and upgrading happen on afliz.com** (afliz.com/account/) instead of the earlier address, which is now
  only for development builds.

- **No emoji**: chat replies, notifications and the CLI use plain marks (✓ ✖ ⚠ ▶) instead of colour emoji, and agents,
  routing profiles, harness templates and apps carry icon names (`search`, `shield`, …) instead of emoji. Branch lists
  say "(protected)"; GitHub signals say "n reactions · n comments".

### Fixed
- **Images open in the Explorer**: PNG, JPEG, GIF, WebP, SVG, BMP, ICO, AVIF, TIFF and HEIC now open in an image viewer
  (fit or actual size, with its dimensions and file size) instead of as unreadable text. SVGs can switch to their
  source. Other binary files show a short note, and KOY never saves text over a binary file.

### Added
- **Usage sharing now reaches Google Analytics**: when you choose to share anonymous usage (the welcome tour, or
  Settings → Privacy), KOY sends the app opening, the views you open and the names of the buttons you click — never
  code, file names, chat, prompts or anything you type — to Google Analytics through Afliz's Firebase project. Before,
  release builds asked but sent nothing. Turn it off any time in Settings → Privacy.

## [2.2.0] - 2026-10-13

### Fixed
- **You can move the window on a Mac again.** Drag it by the top bar (anywhere that isn't a button or the search
  box); a double click zooms it, as with any Mac window.
- **`afliz` works through the open KOY IDE 2 again**: it looked for the running app only in KOY IDE 1.x's folders, so
  since 2.0 every command started a separate headless gateway with its own data — tasks, pipelines and the skills they
  teach didn't show in the app. It now finds KOY IDE 2 (and side-by-side editions) like the app's built-in `afliz`.
- **`afliz` finds the installed KOY IDE 2's gateway** when the app isn't open, so a copy of the CLI outside this
  repository (e.g. in another project's `tools/`) no longer needs `koy-gateway` on the PATH or `KOY_GATEWAY_BIN`.
- **One KOY IDE 2 at a time**: opening it again brings the open window forward instead of starting a second copy —
  which ran its own gateway on the same data folder and took over the link `afliz` uses to find the app. Test runs and
  the sandbox (their own data folder) still run side by side.
- **`koy-gateway --version` and `--help` answer and stop** instead of starting a gateway on your data folder; an
  unknown option is refused.

## [2.1.1] - 2026-10-13

### Fixed
- **KOY IDE 2 for Windows updates itself**, like the Mac app: it checks at launch and every 4 hours, downloads a new
  version in the background and installs it on **Restart now** or the next quit (Settings → About & updates). Windows
  builds now come with their signed update and their entry in the update feed.

## [2.1.0] - 2026-10-13

### Added
- **Focus mode** (View → Focus Mode, Cmd/Ctrl+Shift+F): the app turns monochrome and shows only your work — the
  editor, chat and the search bar (Cmd/Ctrl+K opens files). The rail, side panel, status bar, account, terminal and
  notification buttons step away, and only errors interrupt. *Exit focus* (or the same shortcut) brings everything back;
  KOY remembers it on this computer.
- **Agent tasks scale with your computer's load** (Settings → This computer, on by default). When the computer stays
  busy — the CPU nearly full or little memory left — fewer agent tasks run at once: new ones wait in the queue, and the
  one that started last is paused back to it ("Paused: the computer is busy …"). Once there is room again the queue
  moves, and a paused task picks up where it left off. Settings shows the load and how many tasks it has room for.
- **MCP servers** (Settings → MCP servers): give agents extra tools from any Model Context Protocol server — one KOY
  starts on this computer (a command such as `npx …`) or a remote one (a URL). KOY checks each server when you add it
  and lists its tools; agents only see servers that are on, checked and allowed for them, and treat what a tool returns
  as data. Tokens and keys are typed in the terminal (`afliz secret set mcp:<server>:<NAME>`), never in KOY. Servers
  you already set up in Claude Code or Claude Desktop can be imported in one click. MCP servers are separate from
  Connections → **App connectors** (the Apps tab's new name), which are the services KOY itself works with.
- **Use your Claude plan through Claude Code** (Connections → Model keys → Your Claude plan): agents and chat can run
  on Claude Pro, Max, Team or Enterprise through the `claude` CLI, with no API key. KOY checks by itself that Claude
  Code is installed, signed in and on a paid plan — at start, every 30 minutes and on Re-check — and says what to do
  when it isn't. Calls never use an API key from your environment, so they always count against your plan.

### Changed
- **The Orchestrator runs on your Claude plan while Claude Code is ready**: when Claude Code is installed and signed in on
  a paid plan, KOY adds it by itself (no click, no key) and chat uses it — Opus first, then Sonnet, then Haiku, skipping
  any you switched off or blocked — and Manage Agents shows it. It falls back to normal routing when Claude Code isn't
  ready, and never applies when the Orchestrator is set to Private (local). Remove it in Connections → Model keys and it
  stays removed until you click *Use my Claude plan* again.
- **Manage Agents** no longer shows the AI Harness version and sync date under the library.

### Fixed
- **The Apple silicon (arm64) Mac app opens again.** Without a Developer ID it shipped with only the compiler's
  signature, which macOS rejects on Apple silicon, so the Intel build was the one that ran (through Rosetta). Mac builds
  are now signed ad-hoc as a whole, and a build with an invalid signature never ships. If your Mac runs the Intel build,
  install the arm64 one once: updates then stay native.
- **The local model suggestion checks what you already have.** If a coding model that fits your computer is already
  installed, setup no longer ticks a download (a bigger one is offered as optional); an installed model too big for
  your memory gets a warning.
- **Windows: approving a change no longer fails with a conflict that isn't there.** Git for Windows keeps files with
  Windows line endings; KOY now compares and merges the text itself, so a change made against an older version merges,
  a change that is already in the project counts as landed, and merged files keep their line endings.
- **Windows: keys and secrets can be typed in KOY's terminal.** `afliz secret set` waited for ever after Enter, so API
  keys (Connections → Model keys → *Add & set key in terminal*) couldn't be added.
- **Windows: Claude Code installed with npm answers.** Every call with instructions failed to start (`claude.cmd`
  can't take them on its command line); they now go with the prompt.
- **Windows: tasks run with the KOY CLI show in the app.** The app and the CLI now find a project's data under the same
  folder path and home folder.
- **Windows: koy.yaml pipelines run in Git Bash** when Git for Windows is installed, so the same steps (`a && b`,
  `$SECRET`) work on every OS — KOY IDE's own pipelines included. Without it they run in PowerShell, as before.
- **An MCP server that stops while starting shows its exit code** with its error output.
- Messages and hints point to **Connections → App connectors** (they still said *Apps*).

## [2.0.0] - 2026-10-12

### Removed
- **The Electron app is no longer supported.** KOY IDE 1.x (Electron) gets no further updates or fixes: 1.1.0 is its
  last version. Install KOY IDE 2 (Tauri) from
  [the v2.0.0 release](https://github.com/https-afliz-com/koy-ide-releases/releases/tag/v2.0.0) — your projects,
  settings, sign-in and keys carry over. 2.0.0 is out for macOS first; the Windows and Linux installers follow in the
  same release — until then, keep using 1.1.0 there.

### Changed
- **The app is now called KOY IDE 2** — every 2.x version — so it is never mistaken for KOY IDE 1.x: a separate app
  (KOY IDE 2.app, its own bundle id) with its own data folder. Both can be installed side by side. The first time KOY
  IDE 2 starts it copies your projects, settings, sign-in and keys from 1.x; 1.x is left as it was. Keys saved by 1.x
  move into your system keychain.
- **A smaller, faster KOY IDE 2**: the desktop app is now built on Tauri, using your system's web view instead of a
  bundled browser, and its engine (the gateway behind every screen, the CLI and the SDK) is rewritten in Rust. On macOS
  the download is about 19 MB instead of 133 MB, the app starts faster and uses less memory.
- **`afliz` in KOY's terminals works without Node.js**: the commands the app asks you to run (`afliz secret set …`)
  and the everyday ones (`status`, `chat`, `task`, `tasks`, `show`, `approve`, `scan`, `pipelines`, `pipeline`) are
  built into the app.
- **The agent team works as one.** Each agent has one job and its own files. In a plan, every step
  builds on the earlier steps' work — even before you've reviewed it — so Quality tests the code Implement just wrote,
  and reviewers (CyberSecurity, AIOps) see the change they review. Quality writes tests, never product code: what fails
  goes to the Troubleshooter step after it, with Quality's tests and stub data. Each step does only its own part of
  your request, and the Orchestrator's plans give a reported bug to the Troubleshooter.

### Fixed
- A task created without file limits may write its unit tests (code and tests, as from chat), not just `src/`.
- AIOps' pull request always has its title, summary, testing, risks and rollback; long ones are no longer cut off.
- `afliz secret set` built into the app takes the first line when there is no pseudo-terminal (Windows PowerShell),
  as the Node CLI does since 1.1.0.

## [1.1.0] - 2026-10-11

### Added
- **Monitor: commit low-risk fixes** (Manage Agents → AIOps → Monitor, or `autoMerge` in koy.yaml). Turn it off and
  every fix for an incident waits for your approval in Source Control.

### Fixed
- **Incidents close once they are fixed.** When the fix's change is committed and Quality's re-check passes, the
  incident is resolved and shows the fix commit. A fix is never started again for the same problem: retries of work
  that failed before the fix only raise its count. Incidents left "fixing" by a run that already ended catch up.
- The Incident Manager's triage report and post-mortem (`docs/incidents/`) go in by themselves, so they no longer
  hold up the fix.
- **Implement can't finish without the files its goal names.** Before anything is staged, KOY checks that each file
  named in the goal was written (or already exists) and that something changed. If not, the agent is told what is
  missing. If it still finishes without them, the task fails with a clear note, and the retry (after the Orchestrator's
  advice) knows what to create.
- The Monitor and the Incident Manager are always on AIOps' team (and the Orchestrator's) when a project's koy.yaml
  turns the Monitor on, even before the first incident.
- The agent runner's notes to the model about repeated actions no longer show up in task results, activity, chat or
  incident titles. Listing files no longer resets the repeat count.
- **Windows terminals:** `afliz secret set` no longer waits forever in PowerShell. It prompts and takes the first
  line, and the terminal stops echoing after an "(input hidden…)" prompt.
- Creating a task is quicker on a busy machine: KOY looks up the base branch and commit at the same time.

## [1.0.0] - 2026-10-11

KOY IDE 1.0 — a whole product team of agents, KOY Pro, and a reworked workspace.

### Added
- **Sub-agents**: specialists under each lead agent. Explore gets the Product Owner, Business Analyst and UI/UX
  Designer. Implement gets Frontend, Backend and Database. AIOps gets the GitHub Agent, Monitor, Incident Manager and
  CyberSecurity. Sub-agents report their results to their lead, and Explore makes the final call.
- **Self-improvement (`/improve`, `afliz improve`)**: the Product Owner keeps a ranked backlog (`docs/BACKLOG.md`), and
  the Business Analyst proposes the top features as PRD stories with HTML mockups for you to approve. Low-risk fixes
  (small, outside release, signing, CI, secrets and auth, no new dependencies, checks passing) are committed by
  themselves and checked by Quality. Each run is reported in chat and on one `koy-improve` GitHub issue.
- **Monitor and incidents** (AIOps): watches KOY, your running app (health URL, log file) and CI. The Incident Manager
  triages each problem; the Troubleshooter fixes it; the fix is watched for a day; a post-mortem goes to
  `docs/incidents/`.
- **Team report** (`/report`, `afliz report`, the Orchestrator's card): each agent's strengths and weaknesses, with
  suggested skills you add in one click.
- **Accounts — your first month free**: sign in with Google, GitHub or email and every feature is unlocked for your
  first month: every sub-agent, any number of project folders and access tokens (named tokens for the CLI, SDK and CI).
  After that, signing in keeps the Business Analyst, the GitHub Agent and one extra folder for free; KOY Pro, for
  everything, is coming soon. Settings → Billing & payment shows your plan and when the free month ends.
- **Welcome tour** for newcomers: the agent team, how work flows, connecting a model, the optional account, and the
  choice about sharing anonymous usage (Help → Welcome tour to see it again).
- **Tasks in several project folders** (Pro): Tasks → Add folder. Each folder gets its own section, and agents run in
  that folder's worktrees.
- **Tasks without a folder open**: every recent project's tasks, and "New task" with a project picker.
- **Archive and Trash**: finished tasks are archived after 14 days and moved to the Trash 30 days later (Settings → Tasks).
  Restore them any time; emptying the Trash deletes for good. Every task shows when it was created and updated.
- **Terminals in the app**: as many as you like at the bottom of the main area (the terminal button in the top bar).
  Terminal on macOS and Linux, PowerShell on Windows.
- **Pipelines per project**: create, edit and delete them on the AIOps card, with suggestions from the project's own
  scripts.
- **File System connector**: agents create, read, update and delete files in your home folder. Hidden files,
  ~/Library and key files are never touched. Replaced and deleted files go to the Trash.
- **`afliz scan`**: scans the whole project — tests, lint, typecheck and build; npm audit (and Dependabot); timings and
  perf scripts.
- New CLI commands and SDK calls for all of the above (`afliz monitor`, `account`, `tokens`, `archive`, `trash`,
  `restore`, `tasks --everywhere`, `skill` …).
- **Scheduled pipelines**: Manage Agents → AIOps runs a project's pipelines by themselves — twice a month, weekly, daily
  or any cron schedule — while the project is open in KOY. A run missed while KOY was closed runs once when it opens.
  Each run's steps show in Tasks.
- **Pipeline secrets**: tokens a pipeline's steps need are typed once, stored encrypted, never shown again, and given
  only to the steps that ask for them (scrubbed from their output).

- **Secrets only in the terminal**: API keys, tokens and client secrets are never typed into KOY. "Set in terminal" opens
  KOY's terminal with `afliz secret set …`, which asks for the value without showing it; it's kept in your system
  keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service). In chat: `/secret <name>`.
- **The Orchestrator looks after every agent**: when a task fails, it works out why and the root cause (reading the
  project and, with the Browser connector, the web) and tells the agent another way to try before it runs again.
- **Quality reads the error logs**: errors and warnings from your app's and project's log files, failed tasks, open
  incidents and CI — it finds each root cause, fixes it and adds a test that proves it.
- **Windows and Linux for Intel and ARM**: installers for x64 (Intel/AMD) and arm64 on Windows and Linux, as on macOS.

### Changed
- **Closing a folder doesn't stop its agents**: Explorer lets go of it at once; tasks that are still running finish,
  and they keep showing in Tasks.
- **Approving a task's change finishes the task**: one approval ("Approve & commit"), and the next step of a plan starts.
- **Chat plans always have a button**: a plan the model writes as a list, or a one-step plan, gets "Assign to …" or
  "Run plan"; answering the Orchestrator's questions no longer brings more questions — after two rounds it decides.
- **Settings → Privacy** has one switch: share anonymous usage data (never code or prompts).
- **Manage Agents**: the agent map stays on top, with sub-agents under the agent they report to. Hover an agent for what
  it does; click it for its card (outcomes, strengths and weaknesses, skills, sub-agents, recent tasks, "See its
  tasks"). Roster cards collapse to one line, with routing details on hover. Loops start from their agent.
- **Connections are in Settings** (Settings → Connections).
- **Chat** follows the routing profiles (no model picker) and collapses to a thin bar on the right.
- **New task** is one page, with the less common options one click away.
- Line icons instead of emoji throughout.

### Fixed
- Tooltips near the window's edge are no longer cut off.
- A task whose description mentions "private" or "local" code no longer runs on the small local model.
- After signing in or paying in the browser, KOY updates by itself (and says so); signing out and in again asks which
  account to use.
- Manage Agents no longer crashes on an account without a plan's details; Settings → Connections' "+" works again.

### Security
- Access tokens (CI, scripts) can't open a terminal or set secrets in KOY; the gateway checks its token in constant time.

### Removed
- **The Beta update channel**: KOY IDE updates to stable releases only; an app on a beta moves to the next release.

## [0.25.0] - 2026-10-09

### Changed
- **What's New shows only this version's changes** (after an update: only the versions since the one you had); earlier
  versions are one click away.
- **The KOY CLI works through the open app**: with KOY IDE running, `afliz` uses it — its tasks, pipelines and AIOps
  watches show in the app live and use its GitHub sign-in (`--headless` runs separately). Tasks the CLI ran on its own
  appear in the app the next time it opens the project.
## [0.24.0] - 2026-10-09

### Added
- **AIOps watches GitHub**: after every push the release pipeline makes, AIOps follows that commit's GitHub Actions as a
  task until they finish; `/aiops` shows the status, `/aiops watch [ref]` watches any commit.
- **Explore owns the PRD and TRD**: `docs/PRD.md` (product) and `docs/TRD.md` (technical) replace `docs/REQUIREMENTS.md`;
  every approved change updates the TRD's change log and tech stack.
- **Tooltips**: icon buttons and short labels with the explanation on hover (ⓘ), so panels and Settings take less space.

### Changed
- **No reinstall of the same build**: an app running a beta doesn't download the stable release made from that same
  commit.
## [0.23.0] - 2026-10-09

### Added
- **Pipelines**: a project's own multi-step jobs in `koy.yaml`, run with `/pipeline <name>` or `afliz pipeline <name>`;
  every step is a task with its log, it stops at the first failure, and KOY learns a skill from each step that works
  and a lesson from each failure. Commands are approved once per project (and again when they change).
- **Pause, resume and cancel local model downloads** in Connections → Local LLM.
- **Settings, redesigned**: a large window with a section list and cards that expand and collapse (Appearance, This
  computer, Agents & memory, Notifications, GitHub & issues, Mail, Privacy, About & updates), each showing its current
  values at a glance; Expand all / Collapse all; remembered per viewer.
- **Pull requests from KOY**: `/git pr [base]` (or Source Control → PR, or the button after AIOps writes a PR) pushes
  the branch and opens the pull request with your GitHub sign-in — titled and described by AIOps' write-up — or opens
  GitHub's prefilled compare page when you're not signed in. KOY never merges.
- **Jira**: connect through the Atlassian sign-in page; tickets (your JQL) become draft tasks, and statuses stay in step
  both ways — starting / finishing a task moves its ticket to In Progress / Done (with a comment), moving a ticket to In
  Progress starts its task, closing it cancels the task. `/jira`, `/jira pull`, `/jira sync`.
- **`/git` is the whole Git command line**: log, diff, show, blame … run at once; commit, push, pull, fetch, checkout,
  rename have safe flows; merge, rebase, reset, stash, add, tag … ask first. Force-push and credential access never run.
- **Manage Agents without a folder**: shows and edits the default roster and routing profiles that projects start from.
- **Requirements document**: Explore keeps `docs/REQUIREMENTS.md` (business requirements, workflow logic, architecture,
  tech stack, technical specs, non-functional and security requirements). Every approved change updates its change log
  and tech stack in the same commit.
- **Quality writes test cases for the requirements**, with stub data in `test/stub-data/` that stays out of Git.
- **Every agent run is a task**: the Orchestrator's planning replies and project / security scans appear in Tasks with
  their activity log.
- **File changes in chat and Tasks**: "Change <file>" (or `/task change <path> <what>`) returns a diff in chat to
  apply; a task's Changes tab can add a file change, edit a staged file, and apply or reject.

### Changed
- **Who writes which tests**: Implement writes the unit tests with the code; Quality writes the system tests
  (`test/system/`) and system integration tests (`test/integration/`).
- **Chat model picker**: "Auto (KOY decides for you)".
- **Push, pull and fetch without signing in to GitHub**: when KOY isn't signed in, this computer's own Git setup is used
  (SSH key, credential helper — osxkeychain, Git Credential Manager, `gh auth setup-git`), like `git push` in a terminal.
- **Configure is part of AIOps** (project configuration checks); `--agent configure` still works.
- **Five agents, clear jobs**: the Orchestrator plans (no separate Plan agent); **Explore** also writes the requirements
  and task breakdowns; **Troubleshooter** also fixes review findings; **Quality** replaces Verify, Review and Performance
  tester; **AIOps** (new) handles pull requests, CI/CD and operations. Notify is gone. Old agent names in tasks, plans
  and `--agent` still work.
- **Feedback goes to GitHub**: Help → Send feedback… becomes an issue in koy-ide-releases — created for you when signed
  in to GitHub, otherwise opened prefilled in your browser. Google sign-in, the feedback sheet and the form are removed.
- **Start a new project** has a cleaner screen: a large prompt box, example ideas and where the folder goes.

### Fixed
- macOS: reopening KOY no longer shows What's New again after it was seen once.
- Windows: starting a new project works without Git or a Git identity (it starts without Git and says so), with Git
  versions that don't know `init -b`, and reports clearly when the projects folder can't be created.
## [0.22.0] - 2026-10-08

### Added
- **SDK release**: each release attaches `koy-sdk-<version>.tgz` — `npm install` it for `KoyClient` (ESM, CommonJS,
  TypeScript types) and `startHeadless()`. Guides for the CLI, the SDK and headless deployment are published with every
  release (CLI.md, SDK.md, DEPLOYMENT.md in the releases repository).
- **afliz — KOY IDE without the window**: a command line (`afliz new | chat | task | tasks | show | approve |
  troubleshoot | perf | status`) that runs the same Orchestrator and agents headless, or `afliz serve` as a gateway for
  other tools. Each release attaches a self-contained `afliz-<version>.cjs` (Node 20+). Guides: CLI.md and DEPLOYMENT.md
  (service, Docker, CI, security) in the releases repository.
- **SDK** (`@koy/sdk`): a typed client for the gateway and a headless gateway you start from code.
- **Start a project from Chat**: with no folder open, describe what to build — KOY creates the folder (Git + README, in
  ~/KOY Projects or a place you choose), opens it and hands the request to the Orchestrator.
- **The Orchestrator orders requirements** for the best result — foundations first (setup, data model), then logic,
  interface, tests, docs and release; anything that uses what another creates goes after it — and says the order it chose.
- **Automatic retries**: a failed task runs again (up to two more attempts) as a new task that is told why the last one
  failed; plan steps and loops follow the retry. Not retried when it can't help: a duplicate is already queued or running,
  the same work is already done, the task is overdue (over a day old), its change was already applied (it would be
  applied twice), or the cause won't change (no API key, policy or data-transfer block, budget, read-only, out of scope).
  The task and the chat say which. Settings → `autoRetry` turns it off.
- **Numbered requirements** ("1. … 2. … 3. …"): `/task` and chat split them into one small task per requirement, run one
  after another; each knows which requirement it owns and sees the whole request.
- **Self-check**: before a code-writing agent finishes, it checks its work against each requirement (✓ with evidence /
  ✗ with why); an unmet requirement fails the task, so the retry starts from it.
- **Troubleshooting closes and waives**: a fix for a GitHub issue is committed with `Fixes #n` (a merged PR closes the
  issue), and KOY closes the issue itself once CI passes on the fix commit (or comments when CI fails). The Troubleshooter
  can waive what can't or needn't be fixed in code (`WAIVE: …`): the issue is closed as not planned, labelled `koy-waived`.
- **`/troubleshoot security`**: `npm audit` and the repository's Dependabot alerts — fixable ones (a patched version,
  moderate or worse) go to the agents to upgrade; low-severity ones and those with no fix yet are waived (alerts
  dismissed with the reason on record).
- Manage Agents → **Orchestrator** introduction: what it does for you, its skills, and what to try.

### Changed
- Agents answer faster: read-only agents get a smaller answer budget, every agent is told to act rather than deliberate,
  and detailed `/task` descriptions skip the extra model call that used to turn them into a spec (capped at 20 s otherwise).
- Task worktrees link the project's `node_modules`, so an agent's `npm test` finds the project's own test tools.

### Security
- Released builds — the installers, `afliz-<version>.cjs` and the SDK — contain no sandbox mode, stub model or demo data
  (the build fails if any is left in), and refuse to start in sandbox mode. The sandbox stays in development builds.

### Fixed
- On a machine where Git has no name and email (a fresh Mac, a server, CI), approving an agent's change failed: a project
  started from Chat now gets its own Git identity ("KOY IDE"), and elsewhere KOY says how to set yours.
- Manage Agents: the agent map no longer runs names over each other with more agents (it widens and fits each name), the
  Troubleshooter's icon renders, KOY's own agents say "KOY IDE", and the troubleshoot loop's buttons fit on one line.
## [0.21.0] - 2026-10-08

### Added
- **Orchestrator** — the first agent in Manage Agents: it's the one you talk to in chat, works out what you need, and
  hands work to Explore, Plan, Implement, Verify and Review with "Assign to …" buttons (`/task --agent <agent> …`).
  Its routing profile picks the chat's model.
- **Run plan**: when the Orchestrator splits work into steps (e.g. Implement → Verify → Review), one button runs them as
  a chain — each step starts when the one before is done and gets its results. Also `/task plan <agent>: <goal> || …`.
- **Requirements skill (Orchestrator)**: when a request is too vague to build, the Orchestrator asks up to three short
  questions first, with quick-answer buttons. Every task from chat then gets a **refined spec** — the files to create,
  the functions with their parameters, the behaviour to check, the tests, the project's rules and what's out of scope —
  ahead of your own words, so small models build the right thing. The task card shows "Spec: 3 deliverables, 2 functions …".
- **Troubleshooter** agent and **`/troubleshoot` with no issue**: scans the open project — its test, lint, typecheck and
  build commands, merge-conflict markers, links that lead out of the project, secret files committed to Git, very
  large files — and, if anything is wrong, Explore locates it, the Troubleshooter finds the root cause (reproduce → read →
  classify → fix steps), Implement fixes it and Verify checks it; the report lands in chat. No GitHub needed
  (Manage Agents → Loops → *Scan project*). `/troubleshoot <issue>` uses the Troubleshooter too.
- **Performance tester** agent and **`/perf [what]`**: times the project's tests, build and bench / perf scripts (three runs,
  median), reads the slow paths and reports hotspots and fixes ordered by impact, with "VERDICT: OK / SLOW". Agents'
  commands now report how long they took, and a project's own `bench` / `perf` scripts are on the safe list.
- **Agent memory and skills**: every agent (and the Orchestrator) learns while you work — your preferences from chat
  ("always …", "never …", "remember …"; "forget …" removes them), the project's conventions each time it opens, and per
  agent the commands and patterns that worked and why tasks failed or were rejected. It goes into their instructions
  automatically. Stored encrypted (AES-256-GCM, key in the OS keychain) on this device, never shown in the app or
  returned by the API; nothing that looks like a credential is kept. Settings → Agent memory: on/off, counts, and
  *Forget everything*.
- **Task filter**: All / Active / Review / Done / Failed / Drafts with counts, by agent, and by text; newest first; the
  last filter is remembered. The API takes `status` (a status or group, comma-separated), `agent` and `q`.
- **Agent map** in Manage Agents: the Orchestrator and its agents, how many tasks each got, who hands results to whom
  (plan and loop steps), and who is working right now. Click an agent to open it, a hand-off to open its task.
- A tip when you plan a multi-part build with only local models: add a cloud model key (one-click buttons) or split the
  work into steps.
- `/run` confirmations offer **Always allow this exact command in this project**; `/run allowed` lists them and
  `/run forget <command>` asks again. The deny-list still applies.
- Source Control: click a changed file to see its diff against the last commit (new files show as added), with Open file.
- Explorer and Source Control color changed files like VS Code — modified (M, amber), new / untracked (U / A, green),
  deleted (D, red), renamed (R), conflicts (!) — and folders that contain changes.

### Changed
- Routing profiles are now **Auto** (KOY decides for you), **Performance** (the best results) and **Reliable** (the
  lowest cost — free local models first). Older profiles keep working and show as the closest of the three.
- Manage Agents shows each agent's introduction only (no skills or raw instructions), written for KOY — no more
  "coder-1 / tester-2" from the AI Harness.
- Chat replies appear smoothly: KOY waits for the first words ("… is thinking"), then the text flows in at a steady
  pace instead of in bursts.
- Agents that write code run the project's own tests (and lint / typecheck / build when the project has them) — also
  outside a worktree for Verify — and a code task only finishes once the tests pass.
- Agents get the project's conventions in their brief: ESM or CommonJS, TypeScript, the test framework and where tests
  go, the test command and the dependencies — so they stop writing `require()` and Jest in an ESM + node:test project.
- A test run that exits 0 but finds no tests (`# tests 0`, "No tests found") no longer counts as passing.
- Every agent the Orchestrator assigns gets **your whole message** as its spec, so short goals no longer lose the file
  names, functions and behaviour you asked for. A goal the model rewrites must keep the files you named.
- On Auto, the Orchestrator plans with the Performance profile when a cloud model is usable.
- Tasks use their agent's routing profile from Manage Agents unless you pick one (they used Balanced before).
- Agents get instructions written for KOY's tools instead of the AI Harness templates (which mention `gh`, ticket
  placeholders and other agents by name).
- Tests an agent writes must import the project's code; self-contained tests don't count.
- Approving a change whose tests failed asks for confirmation first (Source Control and `/task apply` show why).
- `/troubleshoot` asks you to sign in to GitHub before it starts.
- Task numbers count up without gaps (t-1, t-2 …).
- The Tasks list and the agent map load compact task items (`GET /tasks?view=compact`): 9× less data (1.3 MB → 140 KB
  for 500 tasks) and ~7× faster; project state is saved as compact JSON (−30 %).
- A request that builds something and mentions tests ("… add test/x.test.ts") goes to Implement, not to the read-only
  Verify agent, which couldn't write the tests.
- Tasks, chat sessions and change sets are saved in KOY's data folder on this device instead of `<project>/.koy/` —
  `git clean`, deleting `.koy/` or re-cloning no longer loses them. Older state moves over on first open.
- Tasks may also write tests, `lib/`, `bin/`, `package.json` and `README.md`, not only the files they name. A JSON
  file an agent writes must be valid (a broken `package.json` stopped every command).
- Completion checks: an Implement / Fix task that changed nothing fails, Verify must end with `VERDICT: PASS` or
  `VERDICT: FAIL` (taken from the test run when the model forgets), and Review must have read files.
- Local models: 10 minutes per call instead of 2, two retries with backoff on timeouts and busy providers, then the next
  suitable model. Each local model is loaded before an agent's first call, and parallel local runners are limited to
  what fits in 70 % of the machine's RAM (and the Settings limit).

### Removed
- **Slack** — sign-in, notifications, `koy …` channel commands and the Slack app connection. Saved Slack tokens and
  settings are deleted on the next start.
- `/editfile` — describe the change with `/task …` instead; the agent makes it and you review it.
- The AFLIZ loops and `/afliz` (pm, build, review, aiops, configure). `/troubleshoot` stays.

### Fixed
- **Security:** a symlink inside a project that pointed outside it (e.g. `keys -> ~/.ssh`) let the Explorer, chat and
  agents read or write there; every path check now follows links. The built app also has a Content-Security-Policy
  (only KOY's own scripts run; the page talks only to the local gateway).
- A stray rejected promise can no longer take the gateway down, and unexpected errors are logged with secrets scrubbed.
- macOS updates on unsigned builds: "Restart now" failed with "Could not get code signature for running application".
  KOY now downloads the update for your Mac, checks its SHA-512, swaps the app after it quits and reopens it
  (signed builds keep using macOS's updater). The app must be in a folder you can write to, such as Applications.
- **New chat** (+) switches to the new conversation right away (it used to stay on the current one until a reload).
- Chat formatting: list items with `code` or **bold** no longer break into columns; `_italic_` and `> quote` blocks render.
- A finished Explore / Plan / Verify / Review task no longer says it "changed no files — describe the task again".
- Tasks created at the same time could start before their worktree existed, so their agent couldn't run commands.
- Pressing ⌘S / Ctrl+S right after typing could skip the save, and the first keys typed into a rename / new-file box
  that had just opened could be lost.

### Security
- **Electron 44** (from 33): fixes the published Electron advisories — sandbox and context-isolation bypasses,
  cross-origin reads through custom protocols, use-after-free crashes, ASAR integrity bypass, and the AppleScript
  injection in "Move to Applications" on macOS.
- **electron-builder 26**: the bundled `electron-updater` runtime no longer leaks credentials on cross-origin redirects,
  Linux AppImages no longer search untrusted library paths, and `tar` (archive path traversal and DoS) is patched.
## [0.20.0] - 2026-10-08

### Added
- **Slack**: Sign in with Slack (OAuth screen in the browser), notifications to your channel, and commands — post
  `koy <command>` in the channel (`koy run the tests`, `koy /afliz build …`) and the answer is threaded under it. Only
  your own messages are obeyed. An optional bot token makes messages come from a KOY bot.
- **Feedback → Google Sheet**: Help → Send feedback… (or `/feedback`) sends the text with an anonymous client id,
  timestamp, version and OS to one feedback sheet for every install (via a Google Apps Script collector). Sign in with
  Google to create the sheet; KOY triages new rows: bugs become a GitHub issue and a drafted task, feature requests an issue.
  Installed builds send to the KOY IDE Feedback form (https://forms.gle/ZzwsAQcqPXp2CErSA) — anonymous, one-way, nothing
  runs on the owner's account; another form or an Apps Script collector can be set in Settings.
- **CI → GitHub issues**: failed jobs and warnings in CI, Release and Nightly runs open (or update) GitHub issues, and
  close them when the job passes again.
- **Troubleshooting agents**: `/troubleshoot <issue>` collects the issue and its CI logs, then Explore → Plan →
  Implement → Verify fix it (with your approval) and comment the result on the issue. New `koy-troubleshoot` issues
  are announced with the command to run; `/issues` lists them.

### Security
- Secrets are never shown: the gateway token no longer appears on the command line, DevTools are off in installed
  builds, `/run` refuses to print credential files, environment dumps or keychain entries, and command output, Slack
  messages and GitHub issues are scrubbed of tokens.

### Changed
- GitHub Actions use `actions/checkout@v5` and `actions/setup-node@v5` (Node 24); builds use Node 22.

## [0.19.0] - 2026-10-08

### Added
- AI Harness agents, **one per job**: Explore, Plan, Implement, Verify and Review form the roster; Fix, Create PR,
  Requirements, Task breakdown, Configure and Notify can be added. Each uses the harness template (the AFLIZ version
  where both teams had one); duplicate templates and skills are merged. The old Planner / Coder / Tester / Security
  reviewer roles, saved profiles and "Allowed for" policies carry over to their new agents.
- **AFLIZ loops in KOY** — the harness's `afliz` CLI as chat commands: `/afliz build` (explore → plan → implement →
  verify, with fix rounds), `/afliz pm` (requirements → task list → your review), `/afliz review` (review → fix →
  review again → sign-off), `/afliz aiops` (observe → analyze → act → notify) and `/afliz configure` (model tiers),
  with the CLI's options. Every step is a normal KOY task that gets the earlier steps' results; the loop pauses at
  checkpoints and open questions (`/loop continue <id> [answers]`), posts progress to the chat, and can also be started
  from Manage Agents → Loops.
- `npm run harness:sync` pulls the latest https-afliz-com/ai-harness from GitHub (a clone next to this repository)
  before regenerating the agent library; Manage Agents shows the commit it came from.
- License: the Business Source License 1.1 from Anh Luu Services Co. Ltd. is back in the repository (it was removed
  in 0.16.0), names KOY IDE as the Licensed Work, ships inside every installer, and shows in the About panel;
  packages declare `BUSL-1.1`. `npm run github:setup` also publishes it to the koy-ide-releases repository.
- The public koy-ide-releases repository has its own CHANGELOG.md (released versions, links to their release pages),
  refreshed automatically after every release; release notes link to it and explain that GitHub's automatic
  “Source code” archives contain no KOY IDE source.

### Changed
- Chat `/run` runs in the open project instead of requiring a task: safe commands (tests, lint, build, typecheck,
  git status/diff/log, the project's own test/lint/build scripts) run at once, anything else after you confirm, and
  the deny-list (rm -rf, sudo, network tools, secrets, chaining) never runs. "Run the tests" just runs them.
  `/run @<task> <command>` still runs inside a task's worktree.

## [0.18.1] - 2026-10-08

### Added
- Update channels: **Stable** (tagged releases) and **Beta** (nightly builds of the latest code), in Settings → About & updates.
- Nightly builds: every night, if the code changed, GitHub Actions builds macOS, Windows and Linux and publishes a
  beta pre-release; old nightlies are pruned.
- Releases and the update feed are published to the public `https-afliz-com/koy-ide-releases` repository, so
  installed apps can update while the source stays private. `npm run github:setup` creates it and fills in both
  repositories' About information.

## [0.18.0] - 2026-10-08

### Added
- Code signing and notarization setup: hardened runtime and entitlements for macOS, Windows Authenticode through
  environment variables, and `npm run signing:check`. Builds stay unsigned until certificates exist.
- Release automation: pushing a version tag builds, signs and uploads macOS (Apple silicon and Intel), Windows and
  Linux installers plus the update feed to GitHub Releases, then publishes the release.

### Fixed
- Chat now knows the open project: every message carries its files, stack (package.json scripts and dependencies, other
  manifests), Git branch, changes and recent commits, README, project instructions and the file open in the editor.
- The chat model can read, list and search project files and check Git status on its own before answering
  (shown as “Looked at: …”); secret files and dependencies stay out. Changes it proposes become one-click buttons.
- “Run the tests / build / lint” runs this project's own command (e.g. `npm test`) instead of the literal words.
- Local models no longer invent file contents after asking to read a file, and get a context window large enough
  for the project overview.

## [0.17.0] - 2026-10-07

### Added
- Versioned releases with this changelog: `npm run bump` sets the version in every package and dates the release notes.
- Software updates: KOY IDE checks for a new version at launch and every 4 hours, checks free space before
  downloading, notifies you when the update is ready, and installs it on **Restart now** (or the next time you quit).
- **Help → Check for Updates…** and **Help → What's New**; Settings → About shows the version, update status and
  where updates are downloaded on this computer.

## [0.16.0] - 2026-10-07

### Added
- Cross-platform installers: macOS (dmg, zip), Windows (NSIS), Linux (AppImage, deb).
- First-launch device check that recommends a local model size, parallel local runners and a routing profile.
- DeepSeek provider; parallel agent runners for cloud and local models.
- Chat sessions in Auto routing, `/` commands and `@` file mentions; mail through the OS mail app.
- GitHub sign-in in the default browser, organization repositories, clone and connect existing repositories.

[Unreleased]: https://github.com/https-afliz-com/afliz-ide/compare/v2.9.0...HEAD
[2.9.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.8.2...v2.9.0
[2.8.2]: https://github.com/https-afliz-com/afliz-ide/compare/v2.8.1...v2.8.2
[2.8.1]: https://github.com/https-afliz-com/afliz-ide/compare/v2.8.0...v2.8.1
[2.8.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.7.0...v2.8.0
[2.7.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.6.1...v2.7.0
[2.6.1]: https://github.com/https-afliz-com/afliz-ide/compare/v2.6.0...v2.6.1
[2.6.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.5.1...v2.6.0
[2.5.1]: https://github.com/https-afliz-com/afliz-ide/compare/v2.5.0...v2.5.1
[2.5.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.4.0...v2.5.0
[2.4.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.3.0...v2.4.0
[2.3.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.2.0...v2.3.0
[2.2.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.1.1...v2.2.0
[2.1.1]: https://github.com/https-afliz-com/afliz-ide/compare/v2.1.0...v2.1.1
[2.1.0]: https://github.com/https-afliz-com/afliz-ide/compare/v2.0.0...v2.1.0
[2.0.0]: https://github.com/https-afliz-com/afliz-ide/compare/v1.1.0...v2.0.0
[1.1.0]: https://github.com/https-afliz-com/afliz-ide/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.25.0...v1.0.0
[0.25.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.24.0...v0.25.0
[0.24.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.23.0...v0.24.0
[0.23.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.18.1...v0.19.0
[0.18.1]: https://github.com/https-afliz-com/afliz-ide/compare/v0.18.0...v0.18.1
[0.18.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/https-afliz-com/afliz-ide/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/https-afliz-com/afliz-ide/releases/tag/v0.16.0
