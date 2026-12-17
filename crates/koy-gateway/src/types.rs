//! The runtime data contracts (PRD §5) — the same JSON the TypeScript client types (`@koy/shared`) describe.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const TASK_STATUSES: &[&str] = &["drafted", "queued", "running", "awaiting-approval", "paused", "done", "failed", "cancelled", "recovery-required"];
/// Statuses that need a human decision (drives the Tasks rail badge, PRD-25).
pub const NEEDS_DECISION: &[&str] = &["awaiting-approval", "recovery-required", "paused", "failed"];
pub const PROFILE_KEYS: &[&str] = &["auto", "performance", "reliable", "fast", "balanced", "private-local", "review-only"];
pub const PROVIDER_TYPES: &[&str] = &["anthropic", "openai", "google", "azure", "bedrock", "deepseek", "groq", "ollama", "lmstudio", "mlx", "custom", "claude-code"];
pub const APPROVAL_POLICIES: &[&str] = &["every-change", "on-risk", "final-only"];
pub const RAIL_DESTINATIONS: &[&str] = &["explorer", "scm", "agents", "tasks", "robotics", "connections"];
pub const AUTO_MODEL: &str = "auto";

pub fn profile_label(k: &str) -> &'static str {
    match k {
        "auto" => "Auto",
        "performance" => "Performance",
        "reliable" => "Reliable",
        "fast" => "Fast",
        "balanced" => "Balanced",
        "private-local" => "Private / local",
        "review-only" => "Review-only",
        _ => "Auto",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub path: String,
    pub name: String,
    pub is_git_repo: bool,
    pub opened_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SecretFinding {
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspaceTrust {
    pub workspace_id: String,
    pub risk_level: String,
    pub allowed_paths: Vec<String>,
    pub network_policy: String,
    pub network_allowlist: Vec<String>,
    pub secret_findings: Vec<SecretFinding>,
    pub excluded_paths: Vec<String>,
    pub sandbox_mode: String,
    pub sandbox_available: bool,
    pub mode: Option<String>,
    pub elevated_risk_acknowledged: bool,
    pub accepted_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FileNode {
    pub name: String,
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub children: Option<Vec<FileNode>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Branch {
    pub name: String,
    pub current: bool,
    pub protected: bool,
    pub remote: bool,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GitFileChange {
    pub path: String,
    pub status: String,
    pub additions: i64,
    pub deletions: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct GitStatus {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub dirty: bool,
    pub files: Vec<GitFileChange>,
    pub github_connected: bool,
    pub upstream: Option<String>,
    pub ahead: i64,
    pub behind: i64,
    pub github_repo: Option<String>,
    pub remote_auth: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RoutingProfile {
    pub key: String,
    pub label: String,
    pub icon: String,
    pub summary: String,
    pub default_model_id: Option<String>,
    pub tool_boundary: String,
    pub data_boundary: String,
    pub latency: String,
    pub cost: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Candidate {
    pub model_id: String,
    pub name: String,
    pub score: f64,
    pub note: String,
    pub eligible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileResolution {
    pub requested: String,
    pub resolved: String,
    pub auto_reason: Option<String>,
    pub profile: RoutingProfile,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub provider_name: Option<String>,
    pub warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complexity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<Candidate>>,
    /// "router" when KOY AI Router picks the model (router mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// A provider as stored (keys are in the secret store).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ProviderRec {
    pub id: String,
    #[serde(rename = "type")]
    pub kind_type: String,
    pub name: String,
    pub kind: String,
    pub status: String,
    pub data_transfer_allowed: Option<bool>,
    pub endpoint: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub checked_at: Option<String>,
}

/// A provider as the API returns it (keys never).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    #[serde(rename = "type")]
    pub kind_type: String,
    pub name: String,
    pub kind: String,
    pub status: String,
    pub data_transfer_allowed: Option<bool>,
    pub endpoint: Option<String>,
    pub has_key: bool,
    pub last_error: Option<String>,
    pub checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelPolicy {
    pub id: String,
    pub model_id: String,
    pub text: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub provider_id: String,
    pub active: bool,
    pub policies: Vec<ModelPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_id: Option<String>,
}
impl Model {
    pub fn remote(&self) -> &str {
        self.remote_id.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelStats {
    pub calls: f64,
    pub failures: f64,
    pub total_ms: f64,
    pub out_tokens: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TaskBudget {
    pub token_limit: f64,
    pub cost_limit: f64,
    pub time_limit: f64,
    pub tokens_used: f64,
    pub cost_used: f64,
    pub time_used: f64,
    pub stop_condition: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TaskAccess {
    pub filesystem: String,
    pub shell: Vec<String>,
    pub network: String,
    pub mcp_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_commands: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct EvidenceBundle {
    pub task_id: String,
    pub tests: String,
    pub commands: Vec<String>,
    pub files_changed: Vec<String>,
    pub findings: Vec<String>,
    pub completion_state: String,
    pub required_evidence: Vec<String>,
    pub reviewer: Option<String>,
    /// CyberSecurity's records (report-schema.json: confirmed, needs_validation, rejected), as KOY validated them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub security_records: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct RecoveryInfo {
    pub last_checkpoint: String,
    pub completed_actions: Vec<String>,
    pub uncommitted_patch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TaskScope {
    pub paths: Vec<String>,
    pub base_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Worktree {
    pub path: String,
    pub branch: String,
    pub sandbox: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TaskResult {
    pub summary: String,
    pub findings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Task {
    /// MCP calls the agent proposed, with the user's decision on each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_calls: Vec<McpCall>,
    pub id: String,
    pub goal: String,
    pub role: String,
    pub profile: String,
    pub resolution: ProfileResolution,
    pub model_id: Option<String>,
    pub status: String,
    pub parent_id: Option<String>,
    pub depends_on: Vec<String>,
    pub acceptance_criteria: Option<String>,
    pub scope: TaskScope,
    pub access: TaskAccess,
    pub approval_policy: String,
    pub budget: TaskBudget,
    pub worktree: Option<Worktree>,
    pub file_path: String,
    pub notes: String,
    pub next_action: String,
    pub recovery: Option<RecoveryInfo>,
    pub evidence: EvidenceBundle,
    pub base_revision: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<TaskResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retried_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisor_for: Option<String>,
    /// The Orchestrator advising on a failed task reads that task's worktree (read-only, and it stays that task's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads_worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advised_by: Option<String>,
    #[serde(default)]
    pub archived_at: Option<String>,
    #[serde(default)]
    pub trashed_at: Option<String>,
    /// The agent's last step ran on Afliz AI Router (auto): the model the router chose and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<crate::afliz_auto::Route>,
    /// Paused because Afliz AI Router refused its next step (an allowance used up): what it did so far is kept, and it
    /// resumes from there (the daily one, at the reset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_limit: Option<crate::account::RouterRefusal>,
    /// Each time the runner moved this task to another model while it ran: shown on the task, not only in its events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_switches: Vec<ModelSwitch>,
}

/// The runner moved a task to another model: from which, to which, why, when, and whether the new one is billed per
/// token on a key of the user's.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelSwitch {
    pub from: String,
    pub to: String,
    pub reason: String,
    pub at: String,
    pub paid: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TaskEvent {
    pub id: String,
    pub task_id: String,
    pub kind: String,
    pub timestamp: String,
    pub actor: String,
    pub text: String,
    pub payload_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TaskRequestLogEntry {
    pub id: String,
    pub session_id: String,
    pub goal: String,
    pub requested_at: String,
    pub file_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_from_chat: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ChangeFile {
    pub path: String,
    pub additions: i64,
    pub deletions: i64,
    pub patch: String,
    pub reviewed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ChangeSet {
    pub id: String,
    pub task_id: String,
    pub base_revision: Option<String>,
    pub files: Vec<ChangeFile>,
    pub status: String,
    pub reviewer: Option<String>,
    pub reviewed_at: Option<String>,
    pub rejection_reason: Option<String>,
    pub blocked_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}
impl ChangeSet {
    pub fn is_open(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "partially-reviewed" | "policy-blocked")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ChatAction {
    pub command: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// "router" when KOY AI Router chose the model for this reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<ChatAction>>,
    /// Afliz AI Router (auto) answered: the model it chose and why (`X-Afliz-Route`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<crate::afliz_auto::Route>,
    /// Files the user attached to this message (names only: their contents aren't kept in the session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<ChatAttachment>>,
    /// An agent reply: milliseconds from the user's message to this reply being saved (shown as "· 14s").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// A user message Afliz AI Router refused because an allowance is used up: kept as "Not answered yet", to be tried
    /// again (the daily one, at the reset). Such a message stays out of what the model is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<crate::account::RouterRefusal>,
    /// An agent reply KOY AI Router picked the model for: why, in one line ("Picked …: simple task, local model ready").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// A file attached to a chat message — not copied into the project.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatAttachment {
    pub name: String,
    /// `text`, `image`, `pdf` or `file`.
    pub kind: String,
    pub size: u64,
    /// `truncated` (the model got the start and the end), `not-seen` (an image the model couldn't see), `not-read`
    /// (attached only: the model got its name, not its contents).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatSession {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub model_id: Option<String>,
    pub file_path: String,
    pub created_at: String,
    pub open: bool,
    pub messages: Vec<ChatMessage>,
    /// KOY AI Router: running summary of the older messages, and how many messages it covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub summarized: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationToggles {
    pub approval_needed: bool,
    pub change_rejected: bool,
    pub warning_raised: bool,
    pub task_failed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub theme: String,
    pub text_scale: String,
    pub telemetry_consent: Option<bool>,
    pub tier: String,
    pub rail_order: Vec<String>,
    pub selected_model_id: Option<String>,
    pub routing_profile: String,
    pub github_client_id: Option<String>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub jira_client_id: Option<Option<String>>,
    pub mail_notify_to: Option<String>,
    pub notifications: NotificationToggles,
    pub device_check_done: bool,
    pub max_local_runners: i64,
    /// "router" (KOY AI Router picks and rotates every model this account can use; the default when unset) or "manual"
    /// (Choose models myself: routing profiles and pinned models, as before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_mode: Option<String>,
    /// Afliz AI Router as the default AI: "on" or "off" (the user's choice in Connections). None: an install from before
    /// it was the default that hasn't chosen yet — on only while it has no model of its own (account.rs `router_chosen`).
    /// New installs start "on".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub afliz_router: Option<String>,
    /// The one-time "Afliz AI Router is now available on your plan" notice was answered or dismissed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_notice_done: Option<bool>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub issues_repo: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_watch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_memory: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_retry: Option<bool>,
    /// Agent tasks scale with this computer's load (autoscale.rs). Default on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoscale: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_advice: Option<bool>,
    /// A task may move from Afliz AI Router (or another free or plan model) to a key billed per token when the router
    /// can't answer. Default off: the task pauses instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_fallback: Option<bool>,
    /// Privacy mode: local models only. The gateway refuses every call to a cloud model (Afliz AI Router and Claude Code
    /// included) and routing never picks one. Default off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_mode: Option<bool>,
    /// Đồng (VND) per US dollar for the cost meter. Approximate, set by the user; None: `cost::DEFAULT_USD_VND`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd_vnd_rate: Option<f64>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub task_archive_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub task_trash_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub ga_measurement_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub projects_dir: Option<Option<String>>,
    /// Keys written by other builds (kept as they are).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl Default for Settings {
    fn default() -> Self {
        crate::seed::default_settings()
    }
}
impl Default for GlobalData {
    fn default() -> Self {
        crate::seed::default_global(false)
    }
}
impl Settings {
    pub fn issues_repo(&self) -> Option<String> {
        self.issues_repo.clone().flatten()
    }
    pub fn projects_dir(&self) -> Option<String> {
        self.projects_dir.clone().flatten()
    }
    pub fn jira_client_id(&self) -> Option<String> {
        self.jira_client_id.clone().flatten()
    }
    pub fn ga_measurement_id(&self) -> Option<String> {
        self.ga_measurement_id.clone().flatten()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Notification {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub project: String,
    pub at: String,
    pub read: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct LoopStepRun {
    pub id: String,
    pub label: String,
    pub agent: Option<String>,
    pub status: String,
    pub task_id: Option<String>,
    pub summary: Option<String>,
    pub round: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct LoopRun {
    pub id: String,
    #[serde(rename = "loop")]
    pub loop_key: String,
    pub command: String,
    pub goal: String,
    pub options: BTreeMap<String, String>,
    pub status: String,
    pub steps: Vec<LoopStepRun>,
    pub message: String,
    pub session_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PipelineRunStep {
    pub id: String,
    pub name: String,
    pub status: String,
    pub task_id: Option<String>,
    pub seconds: Option<i64>,
    pub tail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PipelineRun {
    pub id: String,
    pub pipeline: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub task_id: Option<String>,
    pub steps: Vec<PipelineRunStep>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Incident {
    pub id: String,
    pub source: String,
    pub title: String,
    pub detail: String,
    pub signature: String,
    pub first_seen: String,
    pub last_seen: String,
    pub count: i64,
    pub status: String,
    pub loop_run_id: Option<String>,
    pub fixed_at: Option<String>,
    pub attempts: i64,
    /// The commit of the Troubleshooter's fix, once its change set is committed.
    #[serde(default)]
    pub fix_commit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct JiraLink {
    pub key: String,
    pub url: String,
    pub category: Option<String>,
    pub task_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commented: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AflizConfig {
    pub llm: Option<String>,
    #[serde(default)]
    pub models: BTreeMap<String, String>,
}

/// Everything saved for one project (on this device, keyed by the project's real path).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectData {
    pub tasks: Vec<Task>,
    pub events: Vec<TaskEvent>,
    pub changesets: Vec<ChangeSet>,
    pub sessions: Vec<ChatSession>,
    pub requests: Vec<TaskRequestLogEntry>,
    pub agent_profiles: BTreeMap<String, String>,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_runs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_agents: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub koy_agents_added: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira_links: Option<BTreeMap<String, JiraLink>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_headless: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline_runs: Option<Vec<PipelineRun>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_pipelines: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline_schedules: Option<BTreeMap<String, Option<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline_scheduled_at: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_runs: Option<Vec<LoopRun>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_scheduled_at: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incidents: Option<Vec<Incident>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub afliz_config: Option<AflizConfig>,
    /// The weekly GitHub report: recipients and schedule (github_report.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_report: Option<crate::github_report::ReportConfig>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl Default for ProjectData {
    fn default() -> Self {
        Self {
            tasks: vec![], events: vec![], changesets: vec![], sessions: vec![], requests: vec![], agent_profiles: BTreeMap::new(), seq: 0,
            task_seq: None, allowed_runs: None, harness_agents: None, koy_agents_added: None, jira_links: None, imported_headless: None,
            pipeline_runs: None, approved_pipelines: None, pipeline_schedules: None, pipeline_scheduled_at: None, loop_runs: None,
            loop_scheduled_at: None, incidents: None, afliz_config: None, github_report: None, extra: Map::new(),
        }
    }
}
impl ProjectData {
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }
    pub fn task_mut(&mut self, id: &str) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }
    pub fn loop_runs(&self) -> &[LoopRun] {
        self.loop_runs.as_deref().unwrap_or(&[])
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AppState {
    pub connected: bool,
    pub granted_perms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<BTreeMap<String, String>>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub account: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub last_error: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option::deserialize", skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct GitHubUser {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct GitHubState {
    pub user: GitHubUser,
    pub scopes: Vec<String>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct GitHubAppRec {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub html_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_type: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct JiraSite {
    pub id: String,
    pub url: String,
    pub name: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct JiraData {
    pub site: Option<JiraSite>,
    pub sites: Vec<JiraSite>,
    pub account: Option<String>,
    pub jql: Option<String>,
    pub last_sync: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_agents: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub koy_agents_added: Option<Vec<String>>,
    #[serde(default)]
    pub agent_profiles: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AccountUser {
    pub uid: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub photo: Option<String>,
    /// The account's language from the sign-in page (vi or en).
    pub locale: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AccountData {
    pub user: Option<AccountUser>,
    pub checked_at: Option<String>,
    pub last_error: Option<String>,
    /// The portal offers Afliz AI Router on this account's plan (its entry in GET /me/models), whether or not it's used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_offer: Option<bool>,
    /// The organization whose own lease gives this account Afliz AI Router (a lease entry in GET /me/models), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_org: Option<String>,
    /// The latest time this computer's clock has shown (unix ms): a clock set back past it can't keep an old licence
    /// valid offline (account.rs `clock_back`). Reset by each licence fetched from the licence service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
    /// KOY Pro was on at the last hourly check (account.rs `check_plan`), to say once when it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub had_pro: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AccessToken {
    pub id: String,
    pub name: String,
    pub hash: String,
    pub created_at: String,
    pub last_used: Option<String>,
}

/// KOY's global state (`<data>/global.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GlobalData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira: Option<JiraData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_defaults: Option<AgentDefaults>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_folders: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announced: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_tokens: Option<Vec<AccessToken>>,
    pub providers: Vec<ProviderRec>,
    pub models: Vec<Model>,
    /// The user removed the Claude Code provider: it isn't added automatically again (until they add it themselves).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_code_removed: Option<bool>,
    pub apps: BTreeMap<String, AppState>,
    pub github: Option<GitHubState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_app: Option<GitHubAppRec>,
    pub settings: Settings,
    pub recent: Vec<String>,
    pub notifications: Vec<Notification>,
    pub trust: BTreeMap<String, WorkspaceTrust>,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_stats: Option<BTreeMap<String, ModelStats>>,
    /// KOY AI Router: each model's use — the last minute, today, pauses, what its provider last said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_usage: Option<BTreeMap<String, crate::router::ModelUsage>>,
    /// The cost meter: what agent tasks' model calls cost each month ("2026-12", Vietnam time), from their budgets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_months: Option<BTreeMap<String, crate::cost::CostTotal>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrations: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_watch: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<McpServerRec>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// An MCP server (Settings → MCP servers): a local program KOY starts (stdio) or a remote URL (streamable HTTP).
/// Secret environment variables / headers are named here; their values live in the keychain (`mcp:<id>:<NAME>`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct McpServerRec {
    pub id: String,
    pub name: String,
    /// "stdio" or "http".
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub secrets: Vec<String>,
    pub enabled: bool,
    /// Agents may call its tools (otherwise it is configured but unused).
    pub agents: bool,
    pub tools: Vec<McpTool>,
    /// What the user chose per tool: "read" (agents call it while they work), "ask" (each call waits for the user) or
    /// "off". A tool that isn't here follows the server's read-only hint (`mcp::access_of`).
    pub tool_access: BTreeMap<String, String>,
    /// KOY has listed this server's tools before: from then on a read-only hint alone never makes a tool Read
    /// (`mcp::take_tools`).
    pub listed: bool,
    /// Tools the server now says only read, kept at Ask until the user chooses (shown in Settings → MCP servers).
    pub newly_read_only: Vec<String>,
    pub server_info: Option<String>,
    pub last_error: Option<String>,
    pub verified_at: Option<String>,
    /// Where it came from: "koy", "claude-code" or "claude-desktop" (imported).
    pub source: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct McpTool {
    pub name: String,
    pub description: Option<String>,
    /// The server's `annotations.readOnlyHint`: its own claim that the tool changes nothing.
    pub read_only_hint: Option<bool>,
}

/// A call to an MCP tool that may change something: the agent proposed it, and it runs only when the user says so.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct McpCall {
    pub id: String,
    pub server: String,
    pub server_name: String,
    pub tool: String,
    /// Exactly what is sent.
    pub arguments: serde_json::Value,
    /// pending · running · done · failed · unknown (it was sent, but no answer came back) · declined · expired
    pub state: String,
    /// The server's connection and the tool's setting the call was shown with (`mcp::fingerprint`).
    pub fingerprint: String,
    pub proposed_at: String,
    pub decided_by: Option<String>,
    pub decided_at: Option<String>,
    /// What the server answered (secrets redacted), or what went wrong.
    pub result: Option<String>,
}

/// `Option<Option<T>>` that tells an explicit `null` (Some(None)) from a missing key (None).
pub mod double_option {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Ok(Some(Option::deserialize(d)?))
    }
}

/// `{ ok: true }`.
pub fn ok() -> Value {
    serde_json::json!({ "ok": true })
}
