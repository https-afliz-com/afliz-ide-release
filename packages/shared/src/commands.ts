/**
 * Chat commands — the single catalog behind the `/` menu in the chat box, the gateway's help text and usage hints.
 * `/name …` runs a command; `@path` anywhere in a message refers to a project file.
 */
export interface ChatCommandUsage { syntax: string; description: string }
export interface ChatCommand { name: string; summary: string; usage: ChatCommandUsage[] }

export const CHAT_COMMANDS: ChatCommand[] = [
  { name: 'task', summary: 'Create and manage agent tasks', usage: [
    { syntax: '/task <describe the task>', description: 'Create a task now from a description (mention files with @ to set its scope)' },
    { syntax: '/task compose <goal>', description: 'Open the step-by-step Task Composer' },
    { syntax: '/task change <path> <what>', description: 'A quick change to one file: the diff comes back here to apply or reject' },
    { syntax: '/task list', description: 'List tasks and their status' },
    { syntax: '/task diff <id>', description: "Show a task's staged changes" },
    { syntax: '/task apply <id>', description: 'Approve, apply and commit the staged changes' },
    { syntax: '/task reject <id> <reason>', description: 'Reject the staged changes with a reason' },
    { syntax: '/task edit <id>', description: 'Open a task in Tasks' },
    { syntax: '/task remove <id>', description: 'Delete a task (asks first)' },
  ] },
  { name: 'git', summary: 'Source control — the whole Git command line', usage: [
    { syntax: '/git status', description: 'Branch, upstream and changed files' },
    { syntax: '/git log [n]', description: 'Recent commits (any read-only command — diff, show, blame, branch -a … — runs at once)' },
    { syntax: '/git branch', description: 'List branches' },
    { syntax: '/git checkout <branch>', description: 'Switch branch (asks about uncommitted changes); also switch, checkout -c' },
    { syntax: '/git create <branch>', description: 'Create and switch to a branch' },
    { syntax: '/git rename <branch> <new name>', description: 'Rename a branch (not protected ones)' },
    { syntax: '/git delete <branch>', description: 'Delete a branch (asks first)' },
    { syntax: '/git commit [message]', description: 'Commit all changes' },
    { syntax: '/git push · /git pull · /git fetch', description: "With your GitHub sign-in, or this computer's Git credentials (SSH key, credential helper)" },
    { syntax: '/git pr [base] [-- title]', description: 'Push this branch and open a pull request (AIOps writes title and summary)' },
    { syntax: '/git <any command>', description: 'merge, rebase, reset, stash, add, tag, cherry-pick … — asks you first' },
  ] },
  { name: 'run', summary: 'Run a command in the project (tests, lint, build…)', usage: [
    { syntax: '/run <command>', description: 'Safe commands run at once; others ask first; dangerous ones never run' },
    { syntax: '/run the tests', description: "This project's own test / lint / build / typecheck command" },
    { syntax: '/run @<task> <command>', description: "Inside a running task's isolated worktree" },
  ] },
  { name: 'troubleshoot', summary: 'Find and fix problems with the Troubleshooter', usage: [
    { syntax: '/troubleshoot', description: 'Scan this project (tests, lint, typecheck, build, risks) → diagnose → fix → verify → report here' },
    { syntax: '/troubleshoot security', description: 'Known vulnerabilities (npm audit, Dependabot): fix the fixable, waive low / unfixable ones' },
    { syntax: '/troubleshoot <issue number>', description: 'A GitHub issue (from CI or feedback): collect the issue and CI logs → … → comment on the issue' },
  ] },
  { name: 'audit', summary: 'Security audit by CyberSecurity: the cost first, then it runs', usage: [
    { syntax: '/audit [quick|standard] [path…]', description: 'Map the project, hunt each trust boundary in parallel, verify every candidate, report — read-only. Shows the agent runs and tokens first; starts when you confirm (quick by default)' },
    { syntax: '/audit list', description: 'Earlier audits, their status and where their reports are' },
    { syntax: '/audit cancel <id>', description: 'Stop a running audit; what it finished is reported as incomplete' },
  ] },
  { name: 'improve', summary: 'KOY improves itself: backlog, proposals and low-risk fixes', usage: [
    { syntax: '/improve', description: 'Usage (only with consent) and GitHub issues and vulnerabilities (GitHub Agent) → Explore\'s Analytics → Researcher (the web) → Product Owner (docs/BACKLOG.md) → Business Analyst (PRD stories with mockups) → low-risk fixes → Quality → report' },
    { syntax: '/improve --auto-merge off', description: 'The same, but every fix waits for your approval' },
  ] },
  { name: 'report', summary: "The Orchestrator's team report: each agent's strengths, weaknesses and suggested skills", usage: [
    { syntax: '/report', description: 'Tasks, outcomes and speed per agent, why they fail, and skills that would help (add them in Manage Agents)' },
    { syntax: '/report github', description: "The weekly GitHub report for last week: charts and links, saved in KOY's data folder" },
    { syntax: "/report github weekly <email> ['<cron>']", description: 'Email it every week through your mail app (default Monday 08:00); sent only after you confirm' },
    { syntax: '/report github send [email] · off · status', description: 'Send it now, stop the weekly email, or see who gets it' },
  ] },
  { name: 'skill', summary: 'Teach one of your agents a skill for this project', usage: [
    { syntax: '/skill <agent> <what it should do from now on>', description: "Kept in the agent's memory for this project and used on its next tasks — e.g. /skill quality always run the e2e tests too. Only agents you have: chat never makes new agents" },
  ] },
  { name: 'perf', summary: 'Measure performance with the Quality agent', usage: [
    { syntax: '/perf [what to measure]', description: 'Time the tests, build and benchmarks; report hotspots and fixes by impact' },
  ] },
  { name: 'aiops', summary: 'AIOps: GitHub Actions status, and watching pushes', usage: [
    { syntax: '/aiops', description: "GitHub Actions for this branch's commit, and what AIOps is watching" },
    { syntax: '/aiops watch [ref]', description: 'Watch a commit\'s workflows as a task until they finish (default: HEAD)' },
  ] },
  { name: 'pipeline', summary: "Run the project's pipelines (koy.yaml)", usage: [
    { syntax: '/pipeline', description: 'The pipelines in koy.yaml and their steps' },
    { syntax: '/pipeline <name> [--only <step>] [--from <step>]', description: 'Run one; each step is a task (asks once to approve its commands)' },
  ] },
  { name: 'robot', summary: 'Robotics (KOY Pro): your robots, the robot builder and virtual robots', usage: [
    { syntax: '/robot', description: 'The robots in robot.yaml, and any problems in it' },
    { syntax: '/robot build <what it is for>', description: 'Build a robot for a goal in the robot builder (e.g. carry 20 kg for 6 hours at 0.5 m/s)' },
    { syntax: '/robot world', description: 'Open the 3D world to add and drive virtual robots' },
    { syntax: '/robot check', description: 'Open the 2D check of the same world' },
  ] },
  { name: 'jira', summary: 'Jira tickets as tasks, statuses in sync', usage: [
    { syntax: '/jira', description: 'Connection and linked tickets' },
    { syntax: '/jira pull', description: 'Tickets matching your JQL → draft tasks (then sync)' },
    { syntax: '/jira sync', description: 'Sync statuses both ways now (also automatic)' },
  ] },
  { name: 'issues', summary: 'Open issues KOY can troubleshoot', usage: [{ syntax: '/issues [owner/repo]', description: 'Open koy-troubleshoot issues, with a Troubleshoot button each' }] },
  { name: 'loop', summary: 'Follow and steer loop runs', usage: [
    { syntax: '/loop list', description: 'Recent loop runs and their steps' },
    { syntax: '/loop continue <id> [notes]', description: 'Continue past a checkpoint (answers / notes go to the next steps)' },
    { syntax: '/loop cancel <id>', description: 'Stop a loop and its running task' },
  ] },
  { name: 'mail', summary: 'Your mail app', usage: [
    { syntax: '/mail inbox [n]', description: 'Latest messages' },
    { syntax: '/mail read <n>', description: 'Open message n from the last inbox list' },
    { syntax: '/mail send <to> | <subject> | <body>', description: 'Prepare an email (sent only after you confirm)' },
    { syntax: '/mail status', description: 'Which mail app KOY uses' },
  ] },
  { name: 'llmprovider', summary: 'Model providers', usage: [
    { syntax: '/llmprovider status', description: 'Providers and their state' },
    { syntax: '/llmprovider add <type>', description: 'Open the add-provider form' },
    { syntax: '/llmprovider remove <name>', description: 'Remove a provider (asks first)' },
  ] },
  { name: 'secret', summary: 'Enter a secret (API key, token) in the terminal — never in chat', usage: [
    { syntax: '/secret <slot>', description: 'Opens the terminal with `afliz secret set <slot>` (hidden, kept in the system keychain). Slots: provider:<id>, github:token, github:oauth-secret, jira:client-secret, app:<app>:<field>' },
  ] },
  { name: 'policy', summary: 'Data-transfer policy for cloud providers', usage: [
    { syntax: '/policy status', description: 'Which providers may receive workspace data' },
    { syntax: '/policy allow <provider>', description: 'Allow workspace data (asks first)' },
    { syntax: '/policy block <provider>', description: 'Block workspace data' },
  ] },
  { name: 'plugin', summary: 'Connected apps', usage: [
    { syntax: '/plugin list', description: 'Connected apps' },
    { syntax: '/plugin create <need>', description: 'Draft an integration manifest' },
    { syntax: '/plugin edit <name>', description: "Open an app's connection settings" },
    { syntax: '/plugin remove <name>', description: 'Disconnect an app (asks first)' },
  ] },
  { name: 'feedback', summary: 'Send feedback to the KOY IDE 2 team', usage: [{ syntax: '/feedback <text>', description: 'Text, anonymous client id, version and OS only — never code or prompts' }, { syntax: '/feedback triage', description: 'Owner: new feedback → GitHub issues and tasks' }] },
  { name: 'help', summary: 'List commands', usage: [{ syntax: '/help', description: 'Show every command' }] },
];

export const COMMAND_NAMES = CHAT_COMMANDS.map((c) => c.name);
export const commandHelp = () => CHAT_COMMANDS.map((c) => `- \`/${c.name}\` — ${c.summary}`).join('\n') + '\n\nMention files with `@path` (e.g. `@src/math.js`).';
