/**
 * KOY shared contracts — single source of truth.
 * These zod schemas validate requests in the backend, generate the OpenAPI/Swagger
 * document, and provide the TypeScript types used by the React frontend.
 * Spec refs: PRD/TRD §4 (PRD-xx) and §5 "Runtime data contracts".
 */
import { z } from 'zod';

/* ───────── Enumerations ───────── */

/** PRD-01: the nine task states. */
export const TaskStatusSchema = z.enum([
  'drafted', 'queued', 'running', 'awaiting-approval', 'paused',
  'done', 'failed', 'cancelled', 'recovery-required',
]);
export type TaskStatus = z.infer<typeof TaskStatusSchema>;

/** Statuses that need a human decision (drives the Tasks rail badge, PRD-25). */
export const NEEDS_DECISION: TaskStatus[] = ['awaiting-approval', 'recovery-required', 'paused', 'failed'];

/** PRD-17 routing profiles. */
/** What people choose: auto · performance · reliable. The others remain for saved settings and KOY's own use (private / independent review). */
export const RoutingProfileKeySchema = z.enum(['auto', 'performance', 'reliable', 'fast', 'balanced', 'private-local', 'review-only']);
export type RoutingProfileKey = z.infer<typeof RoutingProfileKeySchema>;

export const ProviderTypeSchema = z.enum(['anthropic', 'openai', 'google', 'azure', 'bedrock', 'deepseek', 'groq', 'ollama', 'lmstudio', 'mlx', 'custom', 'claude-code']);
export type ProviderType = z.infer<typeof ProviderTypeSchema>;

export const ApprovalPolicySchema = z.enum(['every-change', 'on-risk', 'final-only']);

/* ───────── Common ───────── */

export const ErrorSchema = z.object({
  error: z.object({ code: z.string().meta({ example: 'CONFIRMATION_REQUIRED' }), message: z.string(), details: z.unknown().optional() }),
}).meta({ id: 'Error' });

export const OkSchema = z.object({ ok: z.literal(true) }).meta({ id: 'Ok' });

/* ───────── Projects & workspace trust (PRD-12, PRD-27) ───────── */

export const ProjectSchema = z.object({
  id: z.string(), path: z.string(), name: z.string(), isGitRepo: z.boolean(), openedAt: z.string(),
}).meta({ id: 'Project' });
export type Project = z.infer<typeof ProjectSchema>;

export const OpenProjectRequestSchema = z.object({
  path: z.string().min(1),
  /** True when the user picked a brand-new (not Recent) folder: Workspace Trust is required. */
  isNew: z.boolean().default(false),
  /** Added to Tasks as another folder of the workspace (Pro), not this window's project. */
  workspace: z.boolean().optional(),
}).meta({ id: 'OpenProjectRequest' });

export const OpenProjectResponseSchema = z.object({ project: ProjectSchema, trustRequired: z.boolean() }).meta({ id: 'OpenProjectResponse' });

export const TrustModeSchema = z.enum(['trust-defaults', 'configure-limits', 'no-agent-access']);
export const WorkspaceTrustSchema = z.object({
  workspaceId: z.string(),
  riskLevel: z.enum(['low', 'medium', 'high']),
  allowedPaths: z.array(z.string()),
  networkPolicy: z.enum(['denied', 'allowlist']),
  networkAllowlist: z.array(z.string()),
  secretFindings: z.array(z.object({ path: z.string(), kind: z.string() })),
  excludedPaths: z.array(z.string()),
  sandboxMode: z.enum(['none', 'worktree', 'container']),
  sandboxAvailable: z.boolean(),
  mode: TrustModeSchema.nullable(),
  elevatedRiskAcknowledged: z.boolean(),
  acceptedAt: z.string().nullable(),
}).meta({ id: 'WorkspaceTrust' });
export type WorkspaceTrust = z.infer<typeof WorkspaceTrustSchema>;

export const AcceptTrustRequestSchema = z.object({
  mode: TrustModeSchema,
  allowedPaths: z.array(z.string()).optional(),
  excludedPaths: z.array(z.string()).optional(),
  networkAllowlist: z.array(z.string()).optional(),
  acknowledgeElevatedRisk: z.boolean().default(false),
}).meta({ id: 'AcceptTrustRequest' });

/* ───────── File system / Explorer ───────── */

export type FileNode = { name: string; path: string; type: 'file' | 'folder'; children?: FileNode[] };
export const FileNodeSchema: z.ZodType<FileNode> = z.lazy(() => z.object({
  name: z.string(), path: z.string(), type: z.enum(['file', 'folder']), children: z.array(FileNodeSchema).optional(),
})).meta({ id: 'FileNode' });

export const FsEntryCreateSchema = z.object({ path: z.string().min(1), type: z.enum(['file', 'folder']) }).meta({ id: 'FsEntryCreate' });
export const FsEntryRenameSchema = z.object({ path: z.string().min(1), newPath: z.string().min(1) }).meta({ id: 'FsEntryRename' });
export const FsContentSchema = z
  .object({
    path: z.string(),
    content: z.string(),
    /** Read only: not text — `content` is empty; never write text over it. */
    binary: z.boolean().optional(),
    size: z.number().int().optional(),
    /** Read only, images: the MIME type and (up to 25 MB) the bytes, base64. */
    mime: z.string().optional(),
    data: z.string().optional(),
  })
  .meta({ id: 'FsContent' });

/* ───────── Git / Source control (PRD-07, PRD-19) ───────── */

export const BranchSchema = z.object({
  name: z.string(), current: z.boolean(), protected: z.boolean(), remote: z.boolean(), taskId: z.string().nullable(),
}).meta({ id: 'Branch' });
export type Branch = z.infer<typeof BranchSchema>;

export const GitFileChangeSchema = z.object({ path: z.string(), status: z.string(), additions: z.number(), deletions: z.number() }).meta({ id: 'GitFileChange' });

export const GitStatusSchema = z.object({
  isRepo: z.boolean(), branch: z.string().nullable(), dirty: z.boolean(), files: z.array(GitFileChangeSchema), githubConnected: z.boolean(),
  /** Upstream tracking info; null when the branch has no upstream. */
  upstream: z.string().nullable(), ahead: z.number(), behind: z.number(),
  /** `owner/repo` when `origin` points at GitHub. */
  githubRepo: z.string().nullable(),
  /** How push / pull / fetch authenticate: the GitHub sign-in in KOY, this computer's own Git credentials (credential
   *  helper, SSH key, gh), or nothing usable for a GitHub remote. */
  remoteAuth: z.enum(['github', 'git']).nullable().optional(),
}).meta({ id: 'GitStatus' });
export type GitStatus = z.infer<typeof GitStatusSchema>;

export const CheckoutRequestSchema = z.object({
  name: z.string().min(1),
  dirtyResolution: z.enum(['stash', 'discard']).optional(),
  confirmDiscard: z.boolean().optional(),
}).meta({ id: 'CheckoutRequest' });

export const CheckoutResponseSchema = z.object({
  branch: z.string(), stashed: z.boolean(),
  /** PRD-19: informational note if an agent task still owns the previous branch's worktree. */
  notice: z.string().nullable(),
}).meta({ id: 'CheckoutResponse' });

export const CreateBranchRequestSchema = z.object({ name: z.string().min(1), from: z.string().optional() }).meta({ id: 'CreateBranchRequest' });
export const RenameBranchRequestSchema = z.object({ newName: z.string().min(1) }).meta({ id: 'RenameBranchRequest' });
export const RemoteSyncResponseSchema = z.object({ action: z.enum(['fetch', 'pull', 'push']), output: z.string() }).meta({ id: 'RemoteSyncResponse' });

/* ───────── GitHub sign-in (OAuth device flow) ───────── */

export const GitHubUserSchema = z.object({ login: z.string(), name: z.string().nullable(), avatarUrl: z.string() }).meta({ id: 'GitHubUser' });
export const GitHubAuthSchema = z.object({
  state: z.enum(['signed-out', 'pending', 'signed-in', 'error']),
  user: GitHubUserSchema.nullable(), scopes: z.array(z.string()),
  /** Device flow: the code the user enters at `verificationUri`. */
  userCode: z.string().nullable(), verificationUri: z.string().nullable(), expiresAt: z.string().nullable(),
  error: z.string().nullable(),
  /** False until a GitHub OAuth App client ID is configured (KOY_GITHUB_CLIENT_ID or Settings). */
  clientIdConfigured: z.boolean(),
  /** Client ID + secret configured: "Sign in with GitHub" uses the browser login window (authorization code + PKCE). */
  webFlowAvailable: z.boolean(),
  /** What "Sign in with GitHub" will do: browser sign-in, device code, or first-run GitHub App setup. */
  signInMode: z.enum(['web', 'device', 'setup']),
  /** The private GitHub App KOY created for this user, if any. */
  app: z.object({ name: z.string(), slug: z.string(), htmlUrl: z.string(), owner: z.string().nullable(), ownerType: z.enum(['User', 'Organization']),
    /** Where to add or remove repositories / organizations the app may access. */
    installUrl: z.string() }).nullable(),
  method: z.enum(['oauth', 'token']).nullable(),
}).meta({ id: 'GitHubAuth' });
export type GitHubAuth = z.infer<typeof GitHubAuthSchema>;
export const GitHubOAuthAppSchema = z.object({ clientId: z.string().optional(), clientSecret: z.string().optional() }).meta({ id: 'GitHubOAuthApp' });
export const GitHubRepoSchema = z.object({
  fullName: z.string(), owner: z.string(), ownerType: z.enum(['User', 'Organization']), private: z.boolean(), defaultBranch: z.string(),
  htmlUrl: z.string(), description: z.string().nullable(), pushable: z.boolean(),
}).meta({ id: 'GitHubRepo' });
export type GitHubRepo = z.infer<typeof GitHubRepoSchema>;
export const BeginSignInRequestSchema = z.object({
  /** Create KOY's GitHub App owned by this organization (needed for its repositories). */
  org: z.string().optional(),
  /** Create a new app for your personal account even if one exists. */
  newApp: z.boolean().optional(),
}).meta({ id: 'BeginSignInRequest' });
export const CloneRequestSchema = z.object({ fullName: z.string().min(3), parentDir: z.string().min(1) }).meta({ id: 'CloneRequest' });
export const SetRemoteRequestSchema = z.object({ fullName: z.string().min(3) }).meta({ id: 'SetRemoteRequest' });
export const GitHubTokenRequestSchema = z.object({ token: z.string().min(10) }).meta({ id: 'GitHubTokenRequest' });

export const CommitRequestSchema = z.object({ message: z.string().min(1), changesetId: z.string().optional() }).meta({ id: 'CommitRequest' });

/* ───────── Routing profiles, providers, models (PRD-17, 20–23, 26) ───────── */

export const RoutingProfileSchema = z.object({
  key: RoutingProfileKeySchema, label: z.string(), icon: z.string(), summary: z.string(),
  defaultModelId: z.string().nullable(), toolBoundary: z.string(), dataBoundary: z.string(), latency: z.string(), cost: z.string(),
}).meta({ id: 'RoutingProfile' });
export type RoutingProfile = z.infer<typeof RoutingProfileSchema>;

export const ProfileResolutionSchema = z.object({
  requested: RoutingProfileKeySchema,
  /** PRD-17: Auto is never opaque — this is the profile it actually resolved to. */
  resolved: RoutingProfileKeySchema,
  autoReason: z.string().nullable(),
  profile: RoutingProfileSchema,
  modelId: z.string().nullable(), modelName: z.string().nullable(), providerName: z.string().nullable(), warning: z.string().nullable(),
  /** Why this model won for this task (quality / speed / cost, measured where KOY has data). */
  reason: z.string().nullable().optional(),
  /** How hard KOY judged the task (from the goal and scope). */
  complexity: z.enum(['simple', 'normal', 'complex']).optional(),
  /** Ranked candidates, then the models that were ruled out and why. */
  candidates: z.array(z.object({ modelId: z.string(), name: z.string(), score: z.number(), note: z.string(), eligible: z.boolean() })).optional(),
  /** "router" when KOY AI Router picks the model (router mode): no missing-key warning while any model can run. */
  via: z.string().optional(),
}).meta({ id: 'ProfileResolution' });
export type ProfileResolution = z.infer<typeof ProfileResolutionSchema>;

export const ProviderSchema = z.object({
  id: z.string(), type: ProviderTypeSchema, name: z.string(), kind: z.enum(['cloud', 'local']),
  status: z.enum(['connected', 'failed', 'not-configured', 'no-key-needed']),
  /** PRD-21: cloud only; fail-closed in the router. */
  dataTransferAllowed: z.boolean().nullable(), endpoint: z.string().nullable(), hasKey: z.boolean(),
  /** Result of the last connection test / model refresh. */
  lastError: z.string().nullable(), checkedAt: z.string().nullable(),
}).meta({ id: 'Provider' });
export type Provider = z.infer<typeof ProviderSchema>;

/** GET /providers/types: what this computer can add (MLX only on macOS on Apple silicon). */
export const ProviderTypeInfoSchema = z.object({
  type: ProviderTypeSchema, name: z.string(), kind: z.enum(['cloud', 'local']), needsKey: z.boolean(), defaultEndpoint: z.string().nullable(),
}).meta({ id: 'ProviderTypeInfo' });
export type ProviderTypeInfo = z.infer<typeof ProviderTypeInfoSchema>;

export const AddProviderRequestSchema = z.object({
  type: ProviderTypeSchema, name: z.string().optional(), apiKey: z.string().optional(), endpoint: z.string().optional(),
  dataTransferAllowed: z.boolean().optional(),
}).meta({ id: 'AddProviderRequest' });

export const UpdateProviderRequestSchema = z.object({
  apiKey: z.string().optional(), endpoint: z.string().optional(), name: z.string().optional(),
}).meta({ id: 'UpdateProviderRequest' });
export const ProviderTestResultSchema = z.object({
  ok: z.boolean(), message: z.string(),
  /** Model IDs the provider reports. */
  models: z.array(z.string()), added: z.array(z.string()),
}).meta({ id: 'ProviderTestResult' });
export type ProviderTestResult = z.infer<typeof ProviderTestResultSchema>;

/* ───────── Ollama model manager ───────── */

export const OllamaModelSchema = z.object({
  name: z.string(), size: z.number(), modifiedAt: z.string().nullable(), family: z.string().nullable(),
  parameterSize: z.string().nullable(), quantization: z.string().nullable(), running: z.boolean(),
  /** Whether KOY has it as an active model. */
  active: z.boolean(),
}).meta({ id: 'OllamaModel' });
export type OllamaModel = z.infer<typeof OllamaModelSchema>;
export const OllamaPullSchema = z.object({
  name: z.string(), status: z.string(), completed: z.number(), total: z.number(), done: z.boolean(), error: z.string().nullable(),
  /** Paused by you: the downloaded part is kept, Resume continues from there. */
  paused: z.boolean().optional(),
}).meta({ id: 'OllamaPull' });
export type OllamaPull = z.infer<typeof OllamaPullSchema>;
export const OllamaStatusSchema = z.object({
  reachable: z.boolean(), endpoint: z.string(), version: z.string().nullable(), error: z.string().nullable(),
  models: z.array(OllamaModelSchema), pulls: z.array(OllamaPullSchema),
  /** KOY has its light runner installed and can start it. */
  canStart: z.boolean(),
  /** The server answering is the runner KOY started (it stops when KOY quits). */
  managed: z.boolean(),
}).meta({ id: 'OllamaStatus' });
export type OllamaStatus = z.infer<typeof OllamaStatusSchema>;
export const OllamaPullRequestSchema = z.object({ name: z.string().min(1).regex(/^[\w./:-]+$/, 'Invalid model name') }).meta({ id: 'OllamaPullRequest' });

export const SetDataTransferRequestSchema = z.object({
  allowed: z.boolean(),
  /** Turning transfer ON is the more permissive direction and requires confirmation. */
  confirm: z.boolean().optional(),
}).meta({ id: 'SetDataTransferRequest' });

export const ModelPolicySchema = z.object({ id: z.string(), modelId: z.string(), text: z.string(), enabled: z.boolean() }).meta({ id: 'ModelPolicy' });
export type ModelPolicy = z.infer<typeof ModelPolicySchema>;

export const ModelSchema = z.object({
  id: z.string(), name: z.string(), kind: z.enum(['cloud', 'local']), providerId: z.string(), active: z.boolean(), policies: z.array(ModelPolicySchema),
  /** The provider's own model name when it differs from the KOY id (e.g. LM Studio models are namespaced). */
  remoteId: z.string().optional(),
}).meta({ id: 'Model' });
export type Model = z.infer<typeof ModelSchema>;

export const ModelDetailSchema = ModelSchema.extend({
  providerName: z.string(), dataTransferAllowed: z.boolean().nullable(), assignedAgents: z.array(z.string()),
}).meta({ id: 'ModelDetail' });
export type ModelDetail = z.infer<typeof ModelDetailSchema>;

export const SetModelActiveRequestSchema = z.object({ active: z.boolean(), confirm: z.boolean().optional() }).meta({ id: 'SetModelActiveRequest' });
export const PolicyTextSchema = z.object({ text: z.string().min(1) }).meta({ id: 'PolicyText' });
export const PolicyPatchSchema = z.object({ text: z.string().min(1).optional(), enabled: z.boolean().optional() }).meta({ id: 'PolicyPatch' });

/** Returned with HTTP 409 CONFIRMATION_REQUIRED (PRD-22). */
export const DeactivationWarningSchema = z.object({
  models: z.array(z.string()), agents: z.array(z.string()), selectedInChat: z.boolean(), message: z.string(),
}).meta({ id: 'DeactivationWarning' });
export type DeactivationWarning = z.infer<typeof DeactivationWarningSchema>;

/* ───────── Agents (PRD-04) ───────── */

/** Where a roster agent comes from: KOY's built-in roster, the project's koy.yaml, or the AI Harness library. */
export const AgentSourceSchema = z.enum(['core', 'koy.yaml', 'harness']);
/** What an agent's next run will use (KOY AI Router's status line): green active/manual, amber switched/resting, grey disconnected. */
/** Afliz AI Router (auto) answered: the model it chose and why (its `X-Afliz-Route` header). Afliz's model names only. */
/** Afliz AI Router refused a model call because an allowance is used up (crates/koy-gateway/src/account.rs RouterRefusal):
 *  `day` — the member's daily amount, back at the router's midnight (GMT+7), so it can be tried again then; `month` — the
 *  member's monthly amount; `org` — the organization's allowance. */
/** The runner moved a task to another model: from which, to which, why, when, and whether the new one is billed per
 *  token on a key of the user's. */
export const ModelSwitchSchema = z.object({
  from: z.string(),
  to: z.string(),
  reason: z.string(),
  at: z.string(),
  paid: z.boolean(),
}).meta({ id: 'ModelSwitch' });
export type ModelSwitch = z.infer<typeof ModelSwitchSchema>;
export const RouterRefusalSchema = z.object({
  kind: z.enum(['day', 'month', 'org']),
  /** The router's code: member_day_exceeded, member_quota_exceeded or quota_exceeded. */
  code: z.string().optional(),
  /** The router's own words. */
  message: z.string(),
  /** When KOY asks the router again (ms since the epoch). */
  until: z.number(),
}).meta({ id: 'RouterRefusal' });
export type RouterRefusal = z.infer<typeof RouterRefusalSchema>;

export const AflizRouteSchema = z.object({
  task: z.string().describe('simple | normal | complex'), model: z.string(), thinking: z.string().describe('none | low | medium | high, or empty'),
  seconds: z.number().int().optional(),
}).meta({ id: 'AflizRoute' });
export type AflizRoute = z.infer<typeof AflizRouteSchema>;

export const AgentRouteSchema = z.discriminatedUnion('state', [
  /** `why`: why KOY AI Router picks it, in one line ("Picked …: simple task, local model ready, privacy mode on"). */
  z.object({ state: z.literal('active'), modelId: z.string(), label: z.string(), why: z.string().optional() }),
  z.object({ state: z.literal('manual'), modelId: z.string(), label: z.string() }),
  z.object({ state: z.literal('switched'), from: z.string(), to: z.string(), why: z.string(), until: z.number().nullable() }),
  z.object({ state: z.literal('resting'), until: z.number().nullable(), model: z.string().nullable() }),
  z.object({ state: z.literal('noModel') }),
  z.object({ state: z.literal('orgOnly') }),
  z.object({ state: z.literal('claudeCode'), message: z.string() }),
]);
export type AgentRoute = z.infer<typeof AgentRouteSchema>;
export const AgentSchema = z.object({
  key: z.string(), name: z.string(), role: z.string(), icon: z.string(), toolPermissions: z.array(z.string()),
  profile: RoutingProfileKeySchema, resolution: ProfileResolutionSchema, route: AgentRouteSchema.optional(),
  currentAction: z.string().nullable(), state: z.enum(['idle', 'working', 'blocked']),
  source: AgentSourceSchema.default('core'),
  /** AI Harness team id (h1, h2…) for harness agents. */
  team: z.string().nullable().default(null),
  /** Harness agents that may not write files run read-only, whatever the task asks for. */
  readOnly: z.boolean().default(false),
  /** Tools the agent's instructions expect that KOY's runner doesn't provide (shown as a warning; never granted). */
  requires: z.array(z.string()).default([]),
  /** The only files this agent may write (Explore: the requirements document; Quality: tests and their stub data). */
  writeScope: z.array(z.string()).optional(),
  /** A sub-agent works for this agent (Analytics, Researcher, Product Owner, Business Analyst → Explore; GitHub → AIOps). */
  parent: z.string().nullable().optional(),
}).meta({ id: 'Agent' });
export type Agent = z.infer<typeof AgentSchema>;

/** The Orchestrator's team report for one agent (GET /agents/report). */
export const AgentReportSchema = z.object({
  key: z.string(), tasks: z.number(), running: z.number(), done: z.number(), failed: z.number(), declined: z.number(), retried: z.number(),
  successRate: z.number().nullable(), p50Ms: z.number().nullable(), p90Ms: z.number().nullable(), lastAt: z.string().nullable(),
  failures: z.array(z.object({ reason: z.string(), count: z.number() })),
  strengths: z.array(z.string()), weaknesses: z.array(z.string()), suggestedSkills: z.array(z.string()), skills: z.number(),
}).meta({ id: 'AgentReport' });
export type AgentReport = z.infer<typeof AgentReportSchema>;
export const TerminalInfoSchema = z.object({ id: z.string(), title: z.string(), cwd: z.string(), shell: z.string(), pty: z.boolean(), alive: z.boolean(), exitCode: z.number().nullable(), createdAt: z.string() }).meta({ id: 'TerminalInfo' });
export type TerminalInfo = z.infer<typeof TerminalInfoSchema>;
export const AccountStatusSchema = z.object({
  signedIn: z.boolean(), user: z.object({ uid: z.string(), email: z.string().nullable(), name: z.string().nullable(), photo: z.string().nullable(), locale: z.string().nullable().optional() }).nullable(),
  plan: z.string(), features: z.array(z.enum(['subagents', 'access-tokens', 'multi-folder', 'robotics'])), licenseExpires: z.string().nullable(),
  developer: z.boolean(), checkedAt: z.string().nullable(), lastError: z.string().nullable(),
  /** What this computer may use: every sub-agent or a few (signed in: the Business Analyst and the GitHub Agent), and how many extra folders (null = no limit). */
  allowance: z.object({ subagents: z.union([z.literal('all'), z.array(z.string())]), extraFolders: z.number().nullable() }),
  workspaceFolders: z.array(z.string()),
  /** Waiting for the browser to hand back a sign-in. */
  signingIn: z.boolean().optional(),
  /** From the account portal: where the plan comes from (org, partner, personal, trial, free), the organization behind the seat, its app policy, the account's language, and why a paid seat shows as Free here. */
  source: z.string().nullable().optional(),
  org: z.object({ id: z.string(), name: z.string(), role: z.string().optional(), partner: z.string().optional() }).passthrough().nullable().optional(),
  policy: z.record(z.string(), z.unknown()).nullable().optional(),
  locale: z.string().nullable().optional(),
  notice: z.object({ code: z.string(), text: z.string() }).nullable().optional(),
  /** 'community': the community edition (afliz-ide-release) — no sign-in, every feature unlocked. Absent in KOY IDE. */
  edition: z.string().optional(),
}).meta({ id: 'AccountStatus' });
export type AccountStatus = z.infer<typeof AccountStatusSchema>;
export const InsightSchema = z.object({ id: z.string(), text: z.string(), at: z.string(), source: z.enum(['analytics-agent', 'you']) }).meta({ id: 'Insight' });
export type Insight = z.infer<typeof InsightSchema>;

/** AIOps › Monitor (koy.yaml → monitor) and its incidents. */
export const MonitorConfigSchema = z.object({
  enabled: z.boolean(), koy: z.boolean(), ci: z.boolean(), autoFix: z.boolean(), maxFixesPerDay: z.number().int().min(0).max(20),
  /** Commit a low-risk fix by itself (Quality checks it next); off: every fix waits for your approval. */
  autoMerge: z.boolean().optional(),
  app: z.object({ healthUrl: z.string().nullable(), logFile: z.string().nullable(), everySeconds: z.number() }),
}).meta({ id: 'MonitorConfig' });
export const IncidentSchema = z.object({
  id: z.string(), source: z.enum(['koy', 'app', 'ci']), title: z.string(), detail: z.string(), signature: z.string(),
  firstSeen: z.string(), lastSeen: z.string(), count: z.number(), status: z.enum(['open', 'fixing', 'watching', 'resolved', 'dismissed']),
  loopRunId: z.string().nullable(), fixedAt: z.string().nullable(), attempts: z.number(),
  /** The commit of the fix the Troubleshooter made for it (once its change set is committed). */
  fixCommit: z.string().nullable().optional(),
}).meta({ id: 'Incident' });
export const MonitorStatusSchema = z.object({ config: MonitorConfigSchema, incidents: z.array(IncidentSchema) }).meta({ id: 'MonitorStatus' });
export type MonitorConfig = z.infer<typeof MonitorConfigSchema>; export type Incident = z.infer<typeof IncidentSchema>; export type MonitorStatus = z.infer<typeof MonitorStatusSchema>;

/** The AI Harness agent library (synced from github.com/https-afliz-com/ai-harness with `npm run harness:sync`). */
const HarnessTemplateShape = { description: z.string(), template: z.string(), rules: z.array(z.string()), whenToUse: z.array(z.string()) };
export const HarnessAgentSchema = z.object({
  key: z.string(), name: z.string(), icon: z.string(), team: z.string(), ...HarnessTemplateShape,
  readOnly: z.boolean(), tools: z.array(z.string()), profile: RoutingProfileKeySchema, requires: z.array(z.string()), source: z.string(),
  core: z.boolean(), legacy: z.array(z.string()),
  variants: z.array(z.object({ team: z.string(), source: z.string(), ...HarnessTemplateShape })), duplicates: z.array(z.string()),
  enabled: z.boolean(),
  parent: z.string().nullable().optional(),
}).meta({ id: 'HarnessAgent' });
export const HarnessLoopSchema = z.object({
  key: z.string(), name: z.string(), command: z.string(), description: z.string(), outcome: z.string().nullable(),
  chain: z.array(z.string()), whenToRun: z.array(z.string()),
  options: z.array(z.object({ flag: z.string(), value: z.string().nullable(), description: z.string() })), source: z.string(),
  /** The agents this loop runs (KOY's plan for it). */
  agents: z.array(z.string()),
}).meta({ id: 'HarnessLoop' });
export const AgentLibrarySchema = z.object({
  version: z.string(), commit: z.string().nullable(), branch: z.string().nullable(), repo: z.string().nullable(), syncedAt: z.string(), license: z.string(),
  teams: z.array(z.object({ id: z.string(), name: z.string() })),
  agents: z.array(HarnessAgentSchema), loops: z.array(HarnessLoopSchema),
  skills: z.array(z.object({ key: z.string(), team: z.string(), name: z.string(), body: z.string(), source: z.string(), variants: z.array(z.object({ source: z.string(), body: z.string() })), duplicates: z.array(z.string()) })),
  notes: z.array(z.string()),
}).meta({ id: 'AgentLibrary' });
export type HarnessAgent = z.infer<typeof HarnessAgentSchema>;
export type HarnessLoop = z.infer<typeof HarnessLoopSchema>;
export type AgentLibrary = z.infer<typeof AgentLibrarySchema>;

/* ───────── Loops (AFLIZ orchestrators run by KOY: /afliz pm|build|review|aiops|configure) ───────── */

export const LoopStepStatusSchema = z.enum(['pending', 'running', 'waiting', 'done', 'failed', 'skipped']);
export const LoopStepRunSchema = z.object({
  id: z.string(), label: z.string(), agent: z.string().nullable(), status: LoopStepStatusSchema,
  taskId: z.string().nullable(), summary: z.string().nullable(), round: z.number().int(),
}).meta({ id: 'LoopStepRun' });
export const LoopRunStatusSchema = z.enum(['running', 'awaiting-input', 'done', 'failed', 'cancelled']);
export const LoopRunSchema = z.object({
  id: z.string(), loop: z.string(), command: z.string(), goal: z.string(), options: z.record(z.string(), z.string()),
  status: LoopRunStatusSchema, steps: z.array(LoopStepRunSchema), message: z.string(),
  sessionId: z.string().nullable(), createdAt: z.string(), updatedAt: z.string(),
}).meta({ id: 'LoopRun' });
export type LoopRun = z.infer<typeof LoopRunSchema>;
export type LoopStepRun = z.infer<typeof LoopStepRunSchema>;
export const StartLoopRequestSchema = z.object({
  loop: z.string(), goal: z.string().default(''), options: z.record(z.string(), z.string()).default({}), sessionId: z.string().nullable().optional(),
}).meta({ id: 'StartLoopRequest' });

export const SetAgentEnabledRequestSchema = z.object({ enabled: z.boolean() }).meta({ id: 'SetAgentEnabledRequest' });
export const SetAgentProfileRequestSchema = z.object({ profile: RoutingProfileKeySchema }).meta({ id: 'SetAgentProfileRequest' });

/* ───────── Tasks (PRD-01, 02, 11, 13, 14, 15, 25) ───────── */

export const TaskBudgetSchema = z.object({
  tokenLimit: z.number(), costLimit: z.number(), timeLimit: z.number(),
  tokensUsed: z.number(), costUsed: z.number(), timeUsed: z.number(), stopCondition: z.string().nullable(),
}).meta({ id: 'TaskBudget' });
export type TaskBudget = z.infer<typeof TaskBudgetSchema>;

export const TaskAccessSchema = z.object({
  filesystem: z.enum(['none', 'read', 'read-write']),
  shell: z.array(z.string()),
  network: z.enum(['denied', 'allowlist']),
  /** MCP tools the task may use: `server/tool`, or `server` for all of its tools. Empty: every tool agents may use. */
  mcpTools: z.array(z.string()),
  /** The project's own safe commands (test, lint, build, typecheck — see /run's safe list) are allowed too. */
  projectCommands: z.boolean().optional(),
}).meta({ id: 'TaskAccess' });
export type TaskAccess = z.infer<typeof TaskAccessSchema>;

/** Severity of a confirmed security finding (report-schema.json). */
export const SecuritySeveritySchema = z.enum(['critical', 'high', 'medium', 'low', 'informational']);
export type SecuritySeverity = z.infer<typeof SecuritySeveritySchema>;
const SecurityPlaceSchema = z.object({ kind: z.enum(['entrypoint', 'propagation', 'sink']).optional(), file: z.string(), line: z.number().int(), scope: z.string().optional(), description: z.string() });
const SecurityScoreSchema = z.object({ score: z.string(), reason: z.string() });
/**
 * One record of a CyberSecurity review, in the report-schema shape (crates/koy-gateway/data/security/report-schema.json;
 * the gateway validates it): confirmed (severity and fix), needs_validation (no severity: what is missing, and how to
 * check it) or rejected (why it doesn't hold). The fields the app shows; the gateway keeps the rest as validated.
 */
export const SecurityRecordSchema = z.object({
  verdict: z.enum(['confirmed', 'needs_validation', 'rejected']), fingerprint: z.string(), title: z.string(), description: z.string(),
  root_cause: z.string().optional(), claimed_root_cause: z.string().optional(), intended_behavior: z.string().optional(),
  trace: z.array(SecurityPlaceSchema), evidence: z.array(SecurityPlaceSchema),
  remediation: z.object({ strategy: z.string(), code_changes: z.array(z.object({ file_name: z.string(), fixed_code: z.string() })).optional() }).optional(),
  severity: z.object({ likelihood: SecurityScoreSchema, impact: SecurityScoreSchema, overall_severity: SecuritySeveritySchema }).optional(),
  confidence: SecurityScoreSchema.optional(),
  blockers: z.array(z.string()).optional(), validation_plan: z.object({ local: z.string().optional(), deployment: z.string().optional() }).optional(),
  reason: z.string().optional(),
}).passthrough().meta({ id: 'SecurityRecord' });
export type SecurityRecord = z.infer<typeof SecurityRecordSchema>;

/** A security audit's cost before it runs (`GET /security/audits/estimate`): its budget once confirmed. */
export const SecurityAuditEstimateSchema = z.object({
  profile: z.enum(['quick', 'standard']), scopePaths: z.array(z.string()), files: z.number().int(), subsystems: z.number().int(), companions: z.array(z.string()),
  units: z.number().int(), hunters: z.number().int(), waves: z.number().int(), candidates: z.number().int(), recon: z.number().int(), critics: z.number().int(), verifiers: z.number().int(),
  agents: z.number().int(), tokens: z.number().int(), plan: z.string(), dailyLimit: z.number().int().nullable(), days: z.number().nullable(), routerOn: z.boolean(), text: z.string(),
}).meta({ id: 'SecurityAuditEstimate' });
export type SecurityAuditEstimate = z.infer<typeof SecurityAuditEstimateSchema>;
/** A security audit run (`GET /security/audits`): its status, budget and spend, what it found, where its files are. */
export const SecurityAuditSchema = z.object({
  id: z.string(), run: z.number().int(), profile: z.enum(['quick', 'standard']), scopePaths: z.array(z.string()), status: z.enum(['in_progress', 'complete', 'incomplete', 'cancelled']),
  phase: z.string(), incompleteReason: z.string().nullable(), budget: z.object({ agents: z.number().int(), tokens: z.number().int() }), spent: z.object({ agents: z.number().int(), tokens: z.number().int() }),
  usedTokens: z.number().int(), tally: z.string(), outputDir: z.string(), inRepoDir: z.string().nullable(), units: z.number().int(), findings: z.number().int(),
  counts: z.object({ critical: z.number().int(), high: z.number().int(), medium: z.number().int(), low: z.number().int(), informational: z.number().int(), needsValidation: z.number().int(), unvalidated: z.number().int() }),
  agents: z.array(z.object({ id: z.string(), role: z.string(), state: z.string(), taskId: z.string().nullable() })),
  report: z.string().nullable().optional(),
}).meta({ id: 'SecurityAudit' });
export type SecurityAudit = z.infer<typeof SecurityAuditSchema>;

export const EvidenceBundleSchema = z.object({
  taskId: z.string(), tests: z.string(), commands: z.array(z.string()), filesChanged: z.array(z.string()), findings: z.array(z.string()),
  completionState: z.enum(['incomplete', 'complete', 'blocked']), requiredEvidence: z.array(z.enum(['tests', 'build'])), reviewer: z.string().nullable(),
  /** CyberSecurity's records, sorted by fingerprint (only on its tasks). */
  securityRecords: z.array(SecurityRecordSchema).optional(),
}).meta({ id: 'EvidenceBundle' });
export type EvidenceBundle = z.infer<typeof EvidenceBundleSchema>;

export const RecoveryInfoSchema = z.object({
  lastCheckpoint: z.string(), completedActions: z.array(z.string()), uncommittedPatch: z.string().nullable(),
}).meta({ id: 'RecoveryInfo' });

/** `unknown`: it was sent and no answer came back, so it may have happened. `expired`: the task ended before anyone decided. */
export const McpCallStateSchema = z.enum(['pending', 'running', 'done', 'failed', 'unknown', 'declined', 'expired']);
export const McpCallSchema = z.object({
  id: z.string(), server: z.string(), serverName: z.string(), tool: z.string(), arguments: z.record(z.string(), z.unknown()),
  state: McpCallStateSchema, fingerprint: z.string(), proposedAt: z.string(),
  decidedBy: z.string().nullable(), decidedAt: z.string().nullable(), result: z.string().nullable(),
}).meta({ id: 'McpCall' });
export type McpCall = z.infer<typeof McpCallSchema>;

export const TaskSchema = z.object({
  id: z.string(), goal: z.string(), role: z.string(), profile: RoutingProfileKeySchema, resolution: ProfileResolutionSchema,
  modelId: z.string().nullable(), status: TaskStatusSchema, parentId: z.string().nullable(), dependsOn: z.array(z.string()),
  acceptanceCriteria: z.string().nullable(),
  scope: z.object({ paths: z.array(z.string()), baseBranch: z.string() }),
  access: TaskAccessSchema, approvalPolicy: ApprovalPolicySchema, budget: TaskBudgetSchema,
  worktree: z.object({ path: z.string(), branch: z.string(), sandbox: z.string() }).nullable(),
  filePath: z.string(), notes: z.string(), nextAction: z.string(), recovery: RecoveryInfoSchema.nullable(),
  evidence: EvidenceBundleSchema, baseRevision: z.string().nullable(),
  createdAt: z.string(), updatedAt: z.string(), startedAt: z.string().nullable(),
  /** Results of earlier loop steps the agent builds on (loop runs only). */
  context: z.string().nullable().optional(),
  /** What the agent reported when it finished. */
  result: z.object({ summary: z.string(), findings: z.array(z.string()) }).nullable().optional(),
  /** The loop run this task is a step of. */
  loopRunId: z.string().nullable().optional(),
  /** Retries: which run this is (1 = first), the failed task it retries, the task that retried it, and why a failure wasn't retried. */
  attempt: z.number().int().optional(), retryOf: z.string().nullable().optional(), retriedBy: z.string().nullable().optional(), retryNote: z.string().nullable().optional(),
  /** The Orchestrator advising on a failed task before it's retried (this task's id is set on both). */
  advisorFor: z.string().nullable().optional(), advisedBy: z.string().nullable().optional(),
  /** Archived (by you, or by itself once finished for Settings → Tasks days), then moved to the Trash; emptying the Trash deletes it. */
  archivedAt: z.string().nullable().optional(), trashedAt: z.string().nullable().optional(),
  /** The last step ran on Afliz AI Router (auto): the model the router chose. */
  route: AflizRouteSchema.optional(),
  /** Paused because Afliz AI Router refused the next step (an allowance used up): Resume carries on from what was done. */
  routerLimit: RouterRefusalSchema.optional(),
  /** Each time the runner moved this task to another model while it ran. */
  modelSwitches: z.array(ModelSwitchSchema).optional(),
  /** MCP calls that may change something, as the agent proposed them: each is sent only when the user runs it. */
  mcpCalls: z.array(McpCallSchema).optional(),
}).meta({ id: 'Task' });
export type Task = z.infer<typeof TaskSchema>;
/** A task as the Tasks list shows it (`GET /tasks?view=compact`): ~10× smaller than the full task. */
export const TaskListItemSchema = TaskSchema.pick({ id: true, goal: true, role: true, status: true, nextAction: true, createdAt: true, updatedAt: true, dependsOn: true, parentId: true, archivedAt: true, trashedAt: true })
  .extend({ modelName: z.string().nullable() }).meta({ id: 'TaskListItem' });
export type TaskListItem = z.infer<typeof TaskListItemSchema>;

export const CreateTaskRequestSchema = z.object({
  goal: z.string().min(3),
  role: z.string().default('implement'),
  /** Omitted: the agent's own routing profile (Manage Agents). */
  profile: RoutingProfileKeySchema.optional(),
  /** Results of earlier steps for the agent to build on (loop runs). */
  context: z.string().max(20_000).optional(),
  loopRunId: z.string().optional(),
  /** Internal: the failed task this one retries. */
  retryOf: z.string().optional(),
  /** Pin a model instead of letting the profile pick. It must still pass the profile's checks (key, policy, data transfer, memory). */
  modelId: z.string().optional(),
  acceptanceCriteria: z.string().optional(),
  scopePaths: z.array(z.string()).default(['src/**']),
  baseBranch: z.string().optional(),
  access: TaskAccessSchema.partial().optional(),
  approvalPolicy: ApprovalPolicySchema.default('on-risk'),
  budget: z.object({ tokenLimit: z.number().positive(), costLimit: z.number().positive(), timeLimit: z.number().positive() }).partial().optional(),
  dependsOn: z.array(z.string()).default([]),
  parentId: z.string().optional(),
  /** Save as 'drafted' without queuing. */
  draft: z.boolean().default(false),
  /** Acknowledge elevated access (shell / network) — Task Composer "Controls" step. */
  confirmElevatedAccess: z.boolean().default(false),
  requestId: z.string().optional(),
}).meta({ id: 'CreateTaskRequest' });
export type CreateTaskRequest = z.input<typeof CreateTaskRequestSchema>;

export const TaskEventSchema = z.object({
  id: z.string(), taskId: z.string(), kind: z.string(), timestamp: z.string(), actor: z.string(), text: z.string(), payloadRef: z.string().nullable(),
}).meta({ id: 'TaskEvent' });
export type TaskEvent = z.infer<typeof TaskEventSchema>;

export const TaskSummarySchema = z.object({ total: z.number(), needsDecision: z.number(), byStatus: z.record(z.string(), z.number()) }).meta({ id: 'TaskSummary' });
export type TaskSummary = z.infer<typeof TaskSummarySchema>;

export const NotesRequestSchema = z.object({ notes: z.string() }).meta({ id: 'NotesRequest' });
export const ReasonRequestSchema = z.object({ reason: z.string().trim().min(1, 'A one-line reason is required') }).meta({ id: 'ReasonRequest' });
export const RecoveryRequestSchema = z.object({ action: z.enum(['resume', 'retry-from-checkpoint', 'review-changes', 'discard-worktree']) }).meta({ id: 'RecoveryRequest' });
export const UsageRequestSchema = z.object({ tokens: z.number().default(0), cost: z.number().default(0), minutes: z.number().default(0) }).meta({ id: 'UsageRequest' });

export const TaskRequestLogEntrySchema = z.object({
  id: z.string(), sessionId: z.string(), goal: z.string(), requestedAt: z.string(), filePath: z.string(),
  /** Task created from this request — its progress is reported back into the chat session. */
  taskId: z.string().optional(),
  /** Applied from chat: the "done" follow-up would only repeat what the apply reply said. */
  appliedFromChat: z.boolean().optional(),
}).meta({ id: 'TaskRequestLogEntry' });
export type TaskRequestLogEntry = z.infer<typeof TaskRequestLogEntrySchema>;

/* ───────── Change sets / review loop (PRD-02) ───────── */

export const ChangeFileSchema = z.object({
  path: z.string(), additions: z.number(), deletions: z.number(), patch: z.string(), reviewed: z.boolean(),
}).meta({ id: 'ChangeFile' });
export type ChangeFile = z.infer<typeof ChangeFileSchema>;

export const ChangeSetSchema = z.object({
  id: z.string(), taskId: z.string(), baseRevision: z.string().nullable(), files: z.array(ChangeFileSchema),
  status: z.enum(['pending', 'partially-reviewed', 'approved', 'rejected', 'policy-blocked', 'committed']),
  reviewer: z.string().nullable(), reviewedAt: z.string().nullable(), rejectionReason: z.string().nullable(), blockedReason: z.string().nullable(),
  /** Set when the task's tests hadn't passed when the change was staged: approving needs an explicit confirmation. */
  testWarning: z.string().nullable().optional(),
  /** The commit made when it was approved. */
  commit: z.string().nullable().optional(),
}).meta({ id: 'ChangeSet' });
export type ChangeSet = z.infer<typeof ChangeSetSchema>;

export const EditChangeFileRequestSchema = z.object({ path: z.string(), patch: z.string() }).meta({ id: 'EditChangeFileRequest' });
/** A pipeline from the project's koy.yaml: named steps (shell commands) KOY runs in order, each as a task. */
export const PipelineStepSchema = z.object({ id: z.string(), name: z.string(), run: z.string(), agent: z.string(), timeoutMin: z.number(),
  /** Pipeline secrets (Manage Agents → Pipelines) this step gets as environment variables. */
  secrets: z.array(z.string()).default([]) });
export const PipelineSchema = z.object({ name: z.string(), description: z.string(), steps: z.array(PipelineStepSchema),
  /** You approved these exact steps for this project (needed once, and again whenever they change). */
  approved: z.boolean(),
  /** When it runs by itself (cron, local time): set in the app, else koy.yaml's `schedule`; null = only when you run it. */
  schedule: z.string().nullable(), scheduleText: z.string().nullable(), nextRun: z.string().nullable(), lastScheduled: z.string().nullable(),
  /** The secrets its steps need, and whether each is set (values are never returned). */
  secrets: z.array(z.object({ name: z.string(), set: z.boolean() })) }).meta({ id: 'Pipeline' });
export type Pipeline = z.infer<typeof PipelineSchema>;
export const PipelineRunSchema = z.object({
  id: z.string(), pipeline: z.string(), status: z.enum(['running', 'done', 'failed', 'cancelled']), startedAt: z.string(), finishedAt: z.string().nullable(),
  /** The task that tracks the whole run; each step is a task under it. */
  taskId: z.string().nullable(),
  steps: z.array(z.object({ id: z.string(), name: z.string(), status: z.enum(['pending', 'running', 'done', 'failed', 'skipped']), taskId: z.string().nullable(),
    seconds: z.number().nullable(), tail: z.string().nullable() })),
  message: z.string().nullable(),
}).meta({ id: 'PipelineRun' });
export type PipelineRun = z.infer<typeof PipelineRunSchema>;

export const ChangeFileContentRequestSchema = z.object({ path: z.string().min(1), content: z.string().max(2_000_000) }).meta({ id: 'ChangeFileContentRequest' });
export const ReviewFileRequestSchema = z.object({ path: z.string() }).meta({ id: 'ReviewFileRequest' });

/* ───────── Connections / Apps Connectivity (PRD-09, PRD-16) ───────── */

export const AppPermSchema = z.object({ key: z.string(), label: z.string(), required: z.boolean() });
export const AppFieldSchema = z.object({
  key: z.string(), label: z.string(), type: z.enum(['text', 'url', 'password']), required: z.boolean(), placeholder: z.string().nullable(),
  /** Secret fields are stored encrypted and never returned. */
  secret: z.boolean(),
});
export const AppSchema = z.object({
  key: z.string(), name: z.string(), icon: z.string(), usedIn: z.string(), perms: z.array(AppPermSchema),
  /** How the app authenticates: GitHub sign-in, credential fields verified against the service API, or a local shell. */
  auth: z.enum(['github', 'credentials', 'local']), fields: z.array(AppFieldSchema),
  /** Non-secret field values the user saved (e.g. server URL); secret fields only report whether they are set. */
  config: z.record(z.string(), z.string()), secretsSet: z.array(z.string()),
  connected: z.boolean(), grantedPerms: z.array(z.string()), attachments: z.array(z.string()),
  /** Who/what KOY is connected as, as reported by the service (e.g. "@octocat", "Jenkins 2.4"). */
  account: z.string().nullable(), lastError: z.string().nullable(), verifiedAt: z.string().nullable(),
  /** Terminal / PowerShell are OS-scoped shell integrations. */
  osScope: z.enum(['darwin-linux', 'win32']).nullable(), recommendedForThisOS: z.boolean(),
}).meta({ id: 'App' });
export type App = z.infer<typeof AppSchema>;
export const ConnectAppRequestSchema = z.object({
  grantedPerms: z.array(z.string()),
  /** Values for the app's `fields`. Omitted secret fields keep the stored value. */
  credentials: z.record(z.string(), z.string()).default({}),
}).meta({ id: 'ConnectAppRequest' });
export const AppTestResultSchema = z.object({ ok: z.boolean(), account: z.string().nullable(), message: z.string() }).meta({ id: 'AppTestResult' });
export type AppTestResult = z.infer<typeof AppTestResultSchema>;

/* ───────── Mail (the OS mail app: Apple Mail / Outlook / default client) ───────── */

export const MailSummarySchema = z.object({
  id: z.string(), from: z.string(), subject: z.string(), date: z.string().nullable(), unread: z.boolean(), snippet: z.string(),
}).meta({ id: 'MailSummary' });
export type MailSummary = z.infer<typeof MailSummarySchema>;
export const MailMessageSchema = MailSummarySchema.extend({ to: z.string(), body: z.string() }).meta({ id: 'MailMessage' });
export type MailMessage = z.infer<typeof MailMessageSchema>;
export const SendMailRequestSchema = z.object({
  to: z.string().min(3).regex(/^[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+(\s*[,;]\s*[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+)*$/, 'Use email addresses separated by commas'),
  subject: z.string().min(1).max(300), body: z.string().max(100_000),
  /** Must be true: sending is always an explicit user decision. */
  confirm: z.literal(true),
}).meta({ id: 'SendMailRequest' });
export const SendMailResultSchema = z.object({
  /** false when the OS client can only open a compose window (Linux): the user presses Send there. */
  sent: z.boolean(), via: z.string(), message: z.string(),
}).meta({ id: 'SendMailResult' });
export const MailStatusSchema = z.object({
  platform: z.string(), client: z.string(), canRead: z.boolean(), canSendDirectly: z.boolean(), connected: z.boolean(),
}).meta({ id: 'MailStatus' });

/* ───────── Chat (PRD-05, 16, 18, 23, 24) ───────── */

/** A file attached to a chat message (dropped, pasted or picked) — not copied into the project; the session keeps its name. */
export const ChatAttachmentSchema = z.object({
  name: z.string(), kind: z.enum(['text', 'image', 'pdf', 'file']), size: z.number().int().min(0),
  /** truncated: the model got the start and the end · not-seen: the model that answered can't see images · not-read: attached only (its name, not its contents). */
  note: z.enum(['truncated', 'not-seen', 'not-read']).optional(),
}).meta({ id: 'ChatAttachment' });
export type ChatAttachment = z.infer<typeof ChatAttachmentSchema>;

export const ChatMessageSchema = z.object({
  id: z.string(), role: z.enum(['user', 'agent', 'system']), text: z.string(), at: z.string(),
  /** Model that produced an agent reply (Auto mode shows which one answered). */
  modelId: z.string().optional(),
  /** "router" when KOY AI Router chose the model for this reply. */
  via: z.string().optional(),
  /** One-click follow-ups shown under the message (each runs a chat command). */
  actions: z.array(z.object({ command: z.string(), label: z.string() })).optional(),
  /** Afliz AI Router (auto) answered: the model it chose. */
  route: AflizRouteSchema.optional(),
  /** Files the user attached to this message. */
  attachments: z.array(ChatAttachmentSchema).optional(),
  /** An agent reply: milliseconds from the user's message to this reply being saved (the chat shows "· 14s"). */
  durationMs: z.number().int().nonnegative().optional(),
  /** A user message Afliz AI Router refused (an allowance used up): "Not answered yet", to try again (the daily one at the reset). */
  unanswered: RouterRefusalSchema.optional(),
  /** KOY AI Router picked the model for this reply: why, in one line ("Picked …: simple task, local model ready"). */
  hint: z.string().optional(),
}).meta({ id: 'ChatMessage' });
export type ChatMessage = z.infer<typeof ChatMessageSchema>;

export const ChatSessionSchema = z.object({
  id: z.string(), projectId: z.string(), title: z.string(),
  /** A model id, or `auto` (default): each message goes to the lightest usable model, rotating to the next on failure. */
  modelId: z.string().nullable(), filePath: z.string(),
  createdAt: z.string(), open: z.boolean(), messages: z.array(ChatMessageSchema),
}).meta({ id: 'ChatSession' });
export type ChatSession = z.infer<typeof ChatSessionSchema>;

export const AUTO_MODEL = 'auto';
export const UpdateSessionRequestSchema = z.object({ modelId: z.string().min(1) }).meta({ id: 'UpdateSessionRequest' });
export const CreateSessionRequestSchema = z.object({ modelId: z.string().optional() }).meta({ id: 'CreateSessionRequest' });
/** A file attached to a chat message as it's sent: at most 10 per message, 10 MB each, 25 MB in all
 *  (crates/koy-gateway/src/chat_files.rs; the chat's own copy of the limits: apps/frontend/src/components/chatFiles.ts). */
export const ChatAttachmentUploadSchema = z.object({
  name: z.string().min(1).max(255), kind: z.enum(['text', 'image', 'pdf', 'file']), size: z.number().int().min(0),
  mime: z.string().optional(),
  /** Text files: their text (at most 60,000 characters — a quarter from the start, the rest from the end). */
  text: z.string().optional(),
  /** Images (PNG, JPEG, GIF, WebP): base64 bytes. PDFs and other files go by name only. */
  data: z.string().optional(),
  /** The text was cut to fit. */
  truncated: z.boolean().optional(),
}).meta({ id: 'ChatAttachmentUpload' });
export type ChatAttachmentUpload = z.infer<typeof ChatAttachmentUploadSchema>;
export const SendMessageRequestSchema = z.object({
  /** May be empty when files are attached. */
  text: z.string(),
  /** The file focused in the editor and the open tabs — the model sees them as context. */
  activeFile: z.string().nullable().optional(), openFiles: z.array(z.string()).max(50).optional(),
  /** Files attached to this message: they go to the model with it, never into the project. Not with /commands. */
  attachments: z.array(ChatAttachmentUploadSchema).max(10).optional(),
  /** "Try again": the id of a message Afliz AI Router didn't answer — it goes to the model again, as it was (text and files are ignored). */
  retry: z.string().max(200).optional(),
}).meta({ id: 'SendMessageRequest' });

/** Client-side side-effects requested by a chat command (the client owns navigation/dialogs). */
export const ChatEffectSchema = z.discriminatedUnion('type', [
  z.object({ type: z.literal('open-task-composer'), goal: z.string(), requestId: z.string().nullable() }),
  z.object({ type: z.literal('navigate'), to: z.enum(['explorer', 'scm', 'agents', 'tasks', 'robotics', 'connections']), id: z.string().optional() }),
  /** Robotics (KOY Pro): open a view, the robot builder with a goal to build for. */
  z.object({ type: z.literal('open-robotics'), view: z.enum(['status', 'builder', 'world', 'check']), goal: z.string().optional() }),
  /** A Pro feature the plan doesn't include: open the upgrade dialog on it. */
  z.object({ type: z.literal('open-upgrade'), feature: z.enum(['subagents', 'access-tokens', 'multi-folder', 'robotics']) }),
  z.object({ type: z.literal('open-branch-switch'), target: z.string() }),
  z.object({ type: z.literal('open-add-provider'), providerType: ProviderTypeSchema }),
  z.object({ type: z.literal('open-app-connect'), appKey: z.string() }),
  /** Run a command in KOY's terminal (e.g. `afliz secret set provider:deepseek` — secrets are only entered there). */
  z.object({ type: z.literal('run-in-terminal'), command: z.string() }),
  z.object({ type: z.literal('confirm'), message: z.string(), method: z.enum(['DELETE', 'PUT', 'POST']), url: z.string(), body: z.unknown().optional(),
    /** A checkbox in the dialog (e.g. "Always allow in this project"); when ticked, `{ [remember.field]: true }` joins the body. */
    remember: z.object({ label: z.string(), field: z.string() }).optional() }),
  z.object({ type: z.literal('select-file'), path: z.string() }),
  z.object({ type: z.literal('refresh'), what: z.array(z.string()) }),
  /** A command KOY understood from plain language but won't run on its own: the client shows a one-click button. */
  z.object({ type: z.literal('suggest-command'), command: z.string(), label: z.string() }),
]).meta({ id: 'ChatEffect' });
export type ChatEffect = z.infer<typeof ChatEffectSchema>;

export const SendMessageResponseSchema = z.object({ session: ChatSessionSchema, effects: z.array(ChatEffectSchema) }).meta({ id: 'SendMessageResponse' });

export const ChatHistoryItemSchema = z.object({
  id: z.string(), title: z.string(), filePath: z.string(), savedAt: z.string(), preview: z.string(),
}).meta({ id: 'ChatHistoryItem' });
export type ChatHistoryItem = z.infer<typeof ChatHistoryItemSchema>;

/* ───────── Settings, notifications, search ───────── */

export const SettingsSchema = z.object({
  theme: z.enum(['dark', 'light']),
  textScale: z.enum(['small', 'medium', 'large']),
  /** null = first run, not yet asked (PRD-10). */
  telemetryConsent: z.boolean().nullable(),
  tier: z.enum(['community', 'startup', 'enterprise']),
  railOrder: z.array(z.string()),
  selectedModelId: z.string().nullable(),
  routingProfile: RoutingProfileKeySchema,
  /** KOY AI Router picks and rotates every model this account can use ("router", the default when unset), or the user chooses ("manual"). */
  modelMode: z.enum(['router', 'manual']).optional(),
  /** Afliz AI Router as the default AI: "on" or "off" (POST /router/choice). Unset: an install from before it was the default that hasn't chosen yet. */
  aflizRouter: z.enum(['on', 'off']).optional(),
  /** The one-time "Afliz AI Router is now available on your plan" notice was answered or closed. */
  routerNoticeDone: z.boolean().optional(),
  /** GitHub OAuth App client ID for "Sign in with GitHub" (device flow). KOY_GITHUB_CLIENT_ID overrides it. */
  githubClientId: z.string().nullable(),
  /** Atlassian OAuth 2.0 (3LO) app client ID for "Connect Jira" (not secret; the client secret is stored encrypted). */
  jiraClientId: z.string().nullable().optional(),
  /** Address that gets KOY notifications by email through the Mail app (null = off). */
  mailNotifyTo: z.string().nullable(),
  notifications: z.object({ approvalNeeded: z.boolean(), changeRejected: z.boolean(), warningRaised: z.boolean(), taskFailed: z.boolean() }),
  /** False until the first-launch device check was applied or skipped. */
  deviceCheckDone: z.boolean(),
  /** Agent tasks that may run on local models at the same time (cloud tasks always run in parallel). Also Ollama's OLLAMA_NUM_PARALLEL. */
  maxLocalRunners: z.number().int().min(1).max(8),
  /** GitHub repository for feedback issues when the project has no GitHub remote ("owner/repo"; default KOY IDE 2's own). */
  issuesRepo: z.string().regex(/^[\w.-]+\/[\w.-]+$/).nullable().optional(),
  /** Offer to troubleshoot new `koy-troubleshoot` issues (from CI and feedback). Default on. */
  issueWatch: z.boolean().optional(),
  /** Agents learn from your work (encrypted memory on this device). Default on. */
  agentMemory: z.boolean().optional(),
  /** Retry failed tasks automatically (up to 2 more attempts; duplicates, finished or applied work are never retried). Default on. */
  autoRetry: z.boolean().optional(),
  /** Agent tasks scale with this computer's load: busy → fewer run, the newest is paused back to the queue. Default on. */
  autoscale: z.boolean().optional(),
  /** Before a failed task is retried, the Orchestrator works out why and advises the agent (default on). */
  orchestratorAdvice: z.boolean().optional(),
  /** A task may move from Afliz AI Router (or another free or plan model) to a key billed per token when the router can't
   *  answer. Default off: the task pauses instead. */
  paidFallback: z.boolean().optional(),
  /** Privacy mode: local models only — the gateway refuses every cloud model call (409 PRIVACY_MODE). Default off. */
  privacyMode: z.boolean().optional(),
  /** Đồng per US dollar for the cost meter (approximate; unset or null = the default, GET /usage/cost). */
  usdVndRate: z.number().min(1).max(1_000_000).nullable().optional(),
  /** Finished tasks (done, failed, cancelled) are archived after this many days (null = never; default 14). */
  taskArchiveDays: z.number().int().min(1).max(365).nullable().optional(),
  /** Archived tasks move to the Trash after this many more days (null = never; default 30). Emptying the Trash deletes them. */
  taskTrashDays: z.number().int().min(1).max(365).nullable().optional(),
  /** Google Analytics 4 measurement ID for click analytics — this device only (its API secret is kept encrypted). */
  gaMeasurementId: z.string().regex(/^G-[A-Z0-9]{4,20}$/).nullable().optional(),
  /** Where Chat creates new projects (default ~/KOY Projects). */
  projectsDir: z.string().nullable().optional(),
}).meta({ id: 'Settings' });
export type Settings = z.infer<typeof SettingsSchema>;

const CostTotalSchema = z.object({ usd: z.number(), vnd: z.number(), tokens: z.number(), calls: z.number().int() });
/** GET /usage/cost: agent tasks' model calls (their budgets' metering) this session and this month (Vietnam time). */
export const CostSummarySchema = z.object({
  session: CostTotalSchema.extend({ since: z.string() }),
  month: CostTotalSchema.extend({ month: z.string() }),
  usdVndRate: z.number(), rateIsDefault: z.boolean(), defaultUsdVndRate: z.number(),
  /** VND is USD × the rate: always approximate. */
  approximate: z.literal(true),
}).meta({ id: 'CostSummary' });
export type CostSummary = z.infer<typeof CostSummarySchema>;
export const GpuSchema = z.object({
  name: z.string(), vramGb: z.number().nullable(), unified: z.boolean().describe('Shares system RAM (Apple silicon)'),
  acceleration: z.enum(['metal', 'cuda', 'rocm', 'none']),
}).meta({ id: 'Gpu' });
export type Gpu = z.infer<typeof GpuSchema>;
export const DeviceInfoSchema = z.object({
  platform: z.string(), arch: z.string(), osVersion: z.string(),
  cpu: z.object({ model: z.string(), cores: z.number() }), memoryGb: z.number(), gpus: z.array(GpuSchema),
  storage: z.object({ path: z.string(), freeGb: z.number(), totalGb: z.number() }).nullable(),
}).meta({ id: 'DeviceInfo' });
export type DeviceInfo = z.infer<typeof DeviceInfoSchema>;
export const DeviceRecommendationSchema = z.object({
  tier: z.enum(['cloud', 'light', 'standard', 'performance']),
  localModel: z.string().nullable(), localModelInstalled: z.boolean(), downloadGb: z.number(),
  /** Suggest (pre-tick) the download: only when no installed coding model fits this machine. */
  downloadSuggested: z.boolean(),
  /** Installed coding models that fit (largest first), and ones installed but too big for this machine's memory. */
  installedFits: z.array(z.string()), installedTooBig: z.array(z.string()),
  maxLocalRunners: z.number(), routingProfile: RoutingProfileKeySchema, acceleration: z.enum(['gpu', 'cpu']),
  reasons: z.array(z.string()), warnings: z.array(z.string()),
}).meta({ id: 'DeviceRecommendation' });
export type DeviceRecommendation = z.infer<typeof DeviceRecommendationSchema>;
export const DeviceReportSchema = z.object({ device: DeviceInfoSchema, recommendation: DeviceRecommendationSchema }).meta({ id: 'DeviceReport' });
export type DeviceReport = z.infer<typeof DeviceReportSchema>;
export const SettingsPatchSchema = SettingsSchema.partial().meta({ id: 'SettingsPatch' });

export const NotificationSchema = z.object({
  id: z.string(), kind: z.enum(['approval-needed', 'change-rejected', 'warning', 'task-failed', 'info']),
  text: z.string(), project: z.string(), at: z.string(), read: z.boolean(),
}).meta({ id: 'Notification' });
export type Notification = z.infer<typeof NotificationSchema>;

export const SearchResultSchema = z.object({
  type: z.enum(['file', 'branch', 'task', 'destination', 'command']), label: z.string(), detail: z.string().nullable(), ref: z.string(),
}).meta({ id: 'SearchResult' });
export type SearchResult = z.infer<typeof SearchResultSchema>;

/* ───────── Event stream (PRD §6) ───────── */

export const EVENT_TYPES = [
  'task.created', 'task.statusChanged', 'task.cancelled', 'task.checkpointed', 'task.recoveryRequired',
  'task.budgetWarning', 'task.paused', 'task.fileModified', 'task.removed', 'task.updated', 'tasks.housekept', 'task.approved', 'task.declined', 'task.retried', 'task.retrySkipped',
  'tool.requested', 'tool.completed', 'tool.denied', 'tool.shellRequested', 'tool.shellCompleted',
  'changeset.created', 'changeset.updated', 'changeset.reviewed',
  'model.resolve', 'model.retry', 'model.warmed', 'model.policyDenied', 'model.policyChanged', 'model.deactivationWarned', 'model.deactivated',
  'connection.connected', 'connection.disconnected', 'connection.verified', 'connection.failed', 'connection.changed', 'feedback.submitted', 'feedback.triaged', 'pipeline.step', 'pipeline.finished',
  'github.signInStarted', 'github.signedIn', 'github.signedOut', 'git.remoteSynced',
  'provider.updated', 'provider.tested', 'ollama.pullProgress', 'ollama.modelDeleted', 'ollama.started', 'mail.sent', 'chat.modelRotated',
  'provider.added', 'provider.removed', 'provider.dataPolicyChanged',
  'workspace.trustAssessed', 'evidence.recorded', 'task.completionValidated',
  'chat.command.received', 'chat.taskRequestLogged', 'chat.updated', 'chat.toolsUsed', 'agents.rosterChanged', 'loop.started', 'loop.updated', 'loop.finished', 'chat.commandRun',
  'project.opened', 'project.closed', 'account.changed', 'secret.changed', 'task.advising', 'window.opened', 'notification.created',
] as const;
export type KoyEventType = typeof EVENT_TYPES[number];

export const KoyEventSchema = z.object({
  id: z.string(), type: z.enum(EVENT_TYPES), schemaVersion: z.literal(1),
  requestId: z.string().nullable(), projectId: z.string().nullable(), actorId: z.string().nullable(),
  timestamp: z.string(), payload: z.record(z.string(), z.unknown()),
}).meta({ id: 'KoyEvent' });
export type KoyEvent = z.infer<typeof KoyEventSchema>;

/** GET /system/load — autoscale: the computer's load and how many agent tasks it has room for. */
export interface SystemLoad { enabled: boolean; running: number; limit: number; max: number; waiting: number; cpu: number | null; freeMemory: number | null }
