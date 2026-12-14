//! Data shared between the job engine and the UI. Everything here is serialized
//! to the front end as camelCase JSON.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobStatus {
    /// Interpreting the request and gathering facts (read-only).
    Planning,
    /// Waiting for the user to pick something (repository, folder, account).
    NeedsInput,
    /// Waiting for the user to approve listed changes.
    AwaitingApproval,
    /// Applying approved changes or running a build.
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
    Cancelled,
}

/// What a step does to the machine: read-only steps run without asking,
/// change steps only after approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepKind {
    Read,
    Change,
    Build,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub id: String,
    pub title: String,
    pub kind: StepKind,
    pub status: StepStatus,
    /// One-line outcome shown under the title.
    pub detail: Option<String>,
    /// Shell command the step ran, if any.
    pub command: Option<String>,
    /// Last lines of the command's output.
    pub output: Option<String>,
    /// Full log on disk.
    pub log_path: Option<String>,
}

impl Step {
    pub fn new(id: impl Into<String>, title: impl Into<String>, kind: StepKind) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            kind,
            status: StepStatus::Pending,
            detail: None,
            command: None,
            output: None,
            log_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoCandidate {
    pub name: String,
    pub path: String,
    pub remote: Option<String>,
    /// Why it matched, e.g. "이름 일치".
    pub reason: String,
}

/// A change Edwin wants to make, shown before approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedChange {
    pub id: String,
    /// "설치", "업그레이드", "설정", "빌드".
    pub action: String,
    /// What is changed: a tool, a folder.
    pub target: String,
    pub description: String,
    pub commands: Vec<String>,
    /// False when Edwin cannot do it automatically and only gives guidance.
    pub automatic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Prompt {
    #[serde(rename_all = "camelCase")]
    SelectRepo {
        message: String,
        candidates: Vec<RepoCandidate>,
    },
    #[serde(rename_all = "camelCase")]
    Approve {
        message: String,
        changes: Vec<PlannedChange>,
    },
    #[serde(rename_all = "camelCase")]
    ConnectGitHub { message: String },
    /// The LLM API is not configured or refused the settings (web tasks).
    #[serde(rename_all = "camelCase")]
    LlmSetup { message: String },
    /// A free-text question from the web agent. `login`: the user should
    /// sign in in Edwin's browser window, then answer.
    #[serde(rename_all = "camelCase")]
    Ask { question: String, login: bool },
    /// Confirm one consequential browser action before it runs.
    #[serde(rename_all = "camelCase")]
    ConfirmAction {
        message: String,
        /// "버튼 ‘보내기’ 클릭".
        action: String,
        /// Host name of the page, e.g. "mail.example.com".
        site: String,
        url: String,
        /// The user may allow later actions on this site without asking.
        remember: bool,
    },
}

/// The user's answer to a [`Prompt`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Response {
    #[serde(rename_all = "camelCase")]
    SelectRepo { path: String },
    /// `change_ids` lists the approved changes; an empty list with
    /// `approved: false` declines everything.
    #[serde(rename_all = "camelCase")]
    Approve {
        approved: bool,
        change_ids: Vec<String>,
    },
    /// The account was connected (or the user wants to try again).
    Retry,
    #[serde(rename_all = "camelCase")]
    Answer { text: String },
    /// `allow_site`: also allow later actions on the same site in this job.
    #[serde(rename_all = "camelCase")]
    ConfirmAction { approved: bool, allow_site: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedChange {
    pub target: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolState {
    Ok,
    Missing,
    Outdated,
    /// Found but the version could not be read or compared.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCheckRow {
    pub tool: String,
    pub name: String,
    pub required: Option<String>,
    pub sources: Vec<String>,
    pub found: Option<String>,
    pub state: ToolState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildOutcome {
    pub success: bool,
    pub commands: Vec<String>,
    pub failed_command: Option<String>,
    pub error_excerpt: Option<String>,
    pub log_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupReport {
    pub repo_name: String,
    pub repo_path: String,
    pub tools: Vec<ToolCheckRow>,
    pub build: Option<BuildOutcome>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedRun {
    pub repo: String,
    pub workflow: String,
    pub title: String,
    pub branch: Option<String>,
    pub event: String,
    pub conclusion: String,
    pub run_number: u64,
    pub created_at: DateTime<Local>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailuresReport {
    pub account: String,
    pub period_label: String,
    pub since: DateTime<Local>,
    pub until: Option<DateTime<Local>>,
    pub repos_checked: usize,
    /// Repositories that could not be read (Actions disabled, no permission).
    pub repos_skipped: Vec<String>,
    pub failures: Vec<FailedRun>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    /// Prompt tokens served from the provider's cache, when reported.
    pub cache_read: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserReport {
    pub goal: String,
    /// The model's final answer, plain text.
    pub answer: Option<String>,
    pub turns: u32,
    pub actions: u32,
    /// Hosts the browser visited.
    pub sites: Vec<String>,
    pub final_url: Option<String>,
    pub model: String,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideReport {
    pub guide_id: String,
    pub title: String,
    pub total: usize,
    /// Steps the user did (or confirmed).
    pub completed: usize,
    pub skipped: usize,
    /// Reached the last step.
    pub finished: bool,
}

/// A rectangle on the screen, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// What a desktop guide shows now: the bubble and the highlight drawn over
/// other apps. The app draws it; the user's buttons come back through
/// [`crate::JobManager::guide_event`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopGuideView {
    pub job_id: String,
    pub guide_title: String,
    /// The step shown, from 0.
    pub idx: usize,
    pub total: usize,
    pub title: String,
    /// Light markup: **bold**, `code`, line breaks, "- " lists.
    pub body: String,
    pub tip: Option<String>,
    /// Text to copy, shown with a copy button.
    pub code: Option<String>,
    /// Label of a button that opens the step's program ("터미널 열어 주기").
    pub open_label: Option<String>,
    /// The step has no condition: the user presses Next (Finish on the last).
    pub manual: bool,
    pub last: bool,
    /// Show "잘했어요!" for a moment before the next step.
    pub celebrate: bool,
    /// The element to point at.
    pub highlight: Option<ScreenRect>,
    /// Keep the bubble off this area (the highlight, or the window in use).
    pub avoid: Option<ScreenRect>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum JobResult {
    Setup(SetupReport),
    ActionsFailures(FailuresReport),
    Browser(BrowserReport),
    Guide(GuideReport),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub request: String,
    pub created_at: DateTime<Local>,
    pub finished_at: Option<DateTime<Local>>,
    /// What Edwin will do, in one Korean sentence.
    pub task: String,
    /// Where it runs: a repository path, "GitHub: user", "이 PC".
    pub target: Option<String>,
    /// How the task was chosen: "llm" or "rules" interpreted the request,
    /// "user" picked it in the launcher.
    pub interpreted_by: String,
    pub status: JobStatus,
    pub steps: Vec<Step>,
    pub prompt: Option<Prompt>,
    pub applied_changes: Vec<AppliedChange>,
    pub result: Option<JobResult>,
    /// Final one-line message (success, failure reason, cancellation).
    pub summary: Option<String>,
    /// Grows with every change, so the UI can drop events older than what it shows.
    #[serde(default)]
    pub revision: u64,
}
