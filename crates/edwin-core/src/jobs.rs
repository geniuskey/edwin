//! The job engine: every request becomes a job that runs in the background,
//! asks the user when it needs a choice or an approval, and can be cancelled.

use crate::context::Context;
use crate::intent::{self, Intent};
use crate::model::*;
use crate::shell::RunError;
use crate::skill::Skill;
use chrono::Local;
use futures::FutureExt;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Receives every job change; the app forwards them to the UI.
pub trait EventSink: Send + Sync + 'static {
    fn job_updated(&self, job: &Job, previous: JobStatus);
    /// Finished jobs were dropped from the list (the oldest, past the limit).
    fn jobs_removed(&self, _ids: &[String]) {}
    /// Show (Some) or remove (None) a desktop guide's overlay.
    fn desktop_guide(&self, _view: Option<&DesktopGuideView>) {}
}

const MAX_KEPT_JOBS: usize = 30;

struct Entry {
    job: Job,
    cancel: CancellationToken,
    reply: Option<oneshot::Sender<Response>>,
    /// Buttons pressed in a desktop guide's overlay.
    guide_events: Option<mpsc::UnboundedSender<String>>,
}

struct Inner {
    ctx: Arc<Context>,
    sink: Arc<dyn EventSink>,
    jobs: Mutex<Vec<Entry>>,
}

/// How a job decides what to do.
enum Start {
    /// Interpret the request with rules and the LLM.
    Interpret,
    /// The user picked this skill.
    Skill(Box<Skill>),
    /// The user picked this built-in task.
    Task(Intent),
}

#[derive(Clone)]
pub struct JobManager {
    inner: Arc<Inner>,
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("취소됨")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

impl From<RunError> for JobError {
    fn from(e: RunError) -> Self {
        match e {
            RunError::Cancelled => Self::Cancelled,
            other => Self::Failed(other.to_string()),
        }
    }
}

pub type JobResultT<T> = Result<T, JobError>;

impl JobManager {
    pub fn new(ctx: Arc<Context>, sink: Arc<dyn EventSink>) -> Self {
        Self {
            inner: Arc::new(Inner {
                ctx,
                sink,
                jobs: Mutex::new(Vec::new()),
            }),
        }
    }

    pub fn context(&self) -> &Arc<Context> {
        &self.inner.ctx
    }

    /// Start a job for `request`. Must be called inside a Tokio runtime.
    pub fn submit(&self, request: &str) -> String {
        self.spawn(request, Start::Interpret)
    }

    /// Start `request` with the skill or built-in task the user picked in the
    /// launcher, without interpreting it. A guide needs no request.
    pub fn submit_with(&self, request: &str, name: &str) -> Result<String, String> {
        let request = request.trim();
        if let Some(skill) = self.inner.ctx.skill(name) {
            if skill.is_guide() && request.is_empty() {
                let title = format!("가이드: {}", skill.title());
                return Ok(self.spawn(&title, Start::Skill(Box::new(skill))));
            }
            if request.is_empty() {
                return Err("요청을 입력하세요".into());
            }
            return Ok(self.spawn(request, Start::Skill(Box::new(skill))));
        }
        let intent = intent::for_task(name, request)
            .ok_or_else(|| format!("스킬 {name}을 찾을 수 없습니다"))?;
        if request.is_empty() {
            return Err("요청을 입력하세요".into());
        }
        if self
            .inner
            .ctx
            .edition()
            .is_some_and(|e| !e.allows_intent(&intent))
        {
            return Err("이 배포판에서 사용할 수 없는 기능입니다".into());
        }
        Ok(self.spawn(request, Start::Task(intent)))
    }

    /// Start a guide skill directly, without interpreting a request.
    pub fn submit_guide(&self, name: &str) -> Result<String, String> {
        let skill = self
            .inner
            .ctx
            .skill(name)
            .ok_or("가이드를 찾을 수 없습니다")?;
        if !skill.is_guide() {
            return Err("요청과 함께 실행하는 스킬입니다".into());
        }
        let title = format!("가이드: {}", skill.title());
        Ok(self.spawn(&title, Start::Skill(Box::new(skill))))
    }

    fn spawn(&self, request: &str, start: Start) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let job = Job {
            id: id.clone(),
            request: request.trim().to_string(),
            created_at: Local::now(),
            finished_at: None,
            task: "요청을 해석하는 중".into(),
            target: None,
            interpreted_by: "rules".into(),
            status: JobStatus::Planning,
            steps: vec![],
            prompt: None,
            applied_changes: vec![],
            result: None,
            summary: None,
            revision: 0,
        };
        let cancel = CancellationToken::new();
        let mut removed = vec![];
        {
            let mut jobs = self
                .inner
                .jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            jobs.insert(
                0,
                Entry {
                    job: job.clone(),
                    cancel: cancel.clone(),
                    reply: None,
                    guide_events: None,
                },
            );
            // Forget the oldest finished jobs.
            while jobs.len() > MAX_KEPT_JOBS {
                match jobs.iter().rposition(|e| e.job.status.is_finished()) {
                    Some(i) => removed.push(jobs.remove(i).job.id),
                    None => break,
                }
            }
        }
        if !removed.is_empty() {
            self.inner.sink.jobs_removed(&removed);
        }
        self.inner.sink.job_updated(&job, JobStatus::Planning);
        let jc = JobCtx {
            id: id.clone(),
            inner: self.inner.clone(),
            cancel,
        };
        let request = job.request.clone();
        tokio::spawn(async move {
            let work = async {
                match start {
                    Start::Interpret => run(&jc, &request).await,
                    Start::Skill(s) => {
                        picked(&jc, &skill_intent(&s));
                        run_skill(&jc, &request, *s).await
                    }
                    Start::Task(intent) => {
                        picked(&jc, &intent);
                        dispatch(&jc, &request, intent, vec![]).await
                    }
                }
            };
            let outcome = AssertUnwindSafe(work)
                .catch_unwind()
                .await
                .unwrap_or_else(|panic| {
                    let why = panic
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_default();
                    Err(JobError::Failed(format!(
                        "내부 오류로 작업이 중단되었습니다: {why}"
                    )))
                });
            jc.finish(outcome);
        });
        id
    }

    pub fn list(&self) -> Vec<Job> {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|e| e.job.clone())
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<Job> {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|e| e.job.id == id)
            .map(|e| e.job.clone())
    }

    pub fn respond(&self, id: &str, response: Response) -> Result<(), String> {
        let mut jobs = self
            .inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = jobs
            .iter_mut()
            .find(|e| e.job.id == id)
            .ok_or("작업을 찾을 수 없습니다")?;
        let tx = entry
            .reply
            .take()
            .ok_or("이 작업은 지금 응답을 기다리지 않습니다")?;
        tx.send(response)
            .map_err(|_| "작업이 이미 끝났습니다".to_string())
    }

    /// A button pressed in a desktop guide's overlay: next, prev, open,
    /// finish or close.
    pub fn guide_event(&self, id: &str, event: &str) -> Result<(), String> {
        let jobs = self
            .inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let tx = jobs
            .iter()
            .find(|e| e.job.id == id)
            .and_then(|e| e.guide_events.as_ref())
            .ok_or("진행 중인 가이드가 아닙니다")?;
        tx.send(event.to_string())
            .map_err(|_| "가이드가 이미 끝났습니다".to_string())
    }

    pub fn cancel(&self, id: &str) -> bool {
        let jobs = self
            .inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match jobs.iter().find(|e| e.job.id == id) {
            Some(e) if !e.job.status.is_finished() => {
                e.cancel.cancel();
                true
            }
            _ => false,
        }
    }

    pub fn active_count(&self) -> usize {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|e| !e.job.status.is_finished())
            .count()
    }

    /// Remove finished jobs from the list.
    pub fn clear_finished(&self) {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|e| !e.job.status.is_finished());
    }
}

/// A running job's handle on its own state.
pub struct JobCtx {
    pub id: String,
    inner: Arc<Inner>,
    pub cancel: CancellationToken,
}

impl JobCtx {
    pub fn ctx(&self) -> &Context {
        &self.inner.ctx
    }

    pub fn update(&self, f: impl FnOnce(&mut Job)) {
        let (snapshot, prev) = {
            let mut jobs = self
                .inner
                .jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let Some(e) = jobs.iter_mut().find(|e| e.job.id == self.id) else {
                return;
            };
            let prev = e.job.status;
            f(&mut e.job);
            e.job.revision += 1;
            (e.job.clone(), prev)
        };
        self.inner.sink.job_updated(&snapshot, prev);
    }

    pub fn snapshot(&self) -> Option<Job> {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|e| e.job.id == self.id)
            .map(|e| e.job.clone())
    }

    pub fn add_step(&self, step: Step) {
        self.update(|j| j.steps.push(step));
    }

    pub fn step(&self, id: &str, f: impl FnOnce(&mut Step)) {
        self.update(|j| {
            if let Some(s) = j.steps.iter_mut().find(|s| s.id == id) {
                f(s)
            }
        });
    }

    pub fn start_step(&self, id: &str, title: &str, kind: StepKind) {
        let mut s = Step::new(id, title, kind);
        s.status = StepStatus::Running;
        self.update(|j| {
            j.status = match (kind, j.status) {
                (StepKind::Read, JobStatus::Planning) => JobStatus::Planning,
                (StepKind::Read, s @ JobStatus::Running) => s,
                (StepKind::Read, _) => JobStatus::Planning,
                _ => JobStatus::Running,
            };
            match j.steps.iter_mut().find(|x| x.id == id) {
                Some(existing) => *existing = s,
                None => j.steps.push(s),
            }
        });
    }

    pub fn end_step(&self, id: &str, status: StepStatus, detail: impl Into<String>) {
        let detail = detail.into();
        self.step(id, |s| {
            s.status = status;
            if !detail.is_empty() {
                s.detail = Some(detail);
            }
        });
    }

    pub fn applied(&self, target: impl Into<String>, description: impl Into<String>) {
        let c = AppliedChange {
            target: target.into(),
            description: description.into(),
        };
        self.update(|j| j.applied_changes.push(c));
    }

    /// Show `prompt` and wait for the user's answer.
    pub async fn ask(&self, prompt: Prompt) -> JobResultT<Response> {
        let (tx, rx) = oneshot::channel();
        let status = match prompt {
            Prompt::Approve { .. } | Prompt::ConfirmAction { .. } => JobStatus::AwaitingApproval,
            _ => JobStatus::NeedsInput,
        };
        let resume = {
            let mut jobs = self
                .inner
                .jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let e = jobs
                .iter_mut()
                .find(|e| e.job.id == self.id)
                .ok_or(JobError::Cancelled)?;
            e.reply = Some(tx);
            e.job.status
        };
        self.update(|j| {
            j.prompt = Some(prompt);
            j.status = status;
        });
        let answer = tokio::select! {
            r = rx => r.map_err(|_| JobError::Cancelled),
            _ = self.cancel.cancelled() => Err(JobError::Cancelled),
        };
        self.update(|j| {
            j.prompt = None;
            j.status = if resume == JobStatus::Running {
                JobStatus::Running
            } else {
                JobStatus::Planning
            };
        });
        answer
    }

    /// Start receiving the overlay's button presses.
    pub(crate) fn guide_events(&self) -> mpsc::UnboundedReceiver<String> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut jobs = self
            .inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(e) = jobs.iter_mut().find(|e| e.job.id == self.id) {
            e.guide_events = Some(tx);
        }
        rx
    }

    pub(crate) fn show_desktop_guide(&self, view: Option<&DesktopGuideView>) {
        self.inner.sink.desktop_guide(view);
    }

    /// Fail early when the user cancelled.
    pub fn check_cancel(&self) -> JobResultT<()> {
        if self.cancel.is_cancelled() {
            Err(JobError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// A per-step output sink that refreshes the UI at most a few times a second.
    pub fn output_sink<'a>(&'a self, step_id: &'a str) -> OutputSink<'a> {
        OutputSink {
            jc: self,
            step_id,
            lines: Vec::new(),
            last: Instant::now(),
        }
    }

    fn finish(&self, outcome: JobResultT<String>) {
        self.update(|j| {
            let (status, step_end) = match &outcome {
                Ok(_) => (JobStatus::Succeeded, StepStatus::Done),
                Err(JobError::Cancelled) => (JobStatus::Cancelled, StepStatus::Cancelled),
                Err(JobError::Failed(_)) => (JobStatus::Failed, StepStatus::Failed),
            };
            for s in &mut j.steps {
                match s.status {
                    StepStatus::Running => s.status = step_end,
                    StepStatus::Pending => s.status = StepStatus::Skipped,
                    _ => {}
                }
            }
            j.status = status;
            j.prompt = None;
            j.finished_at = Some(Local::now());
            j.summary = Some(match &outcome {
                Ok(s) => s.clone(),
                Err(JobError::Cancelled) => {
                    if j.summary.is_none() {
                        "사용자가 작업을 취소했습니다".into()
                    } else {
                        j.summary.clone().unwrap()
                    }
                }
                Err(JobError::Failed(m)) => m.clone(),
            });
        });
        // Drop any reply channel left behind.
        if let Some(e) = self
            .inner
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter_mut()
            .find(|e| e.job.id == self.id)
        {
            e.reply = None;
        }
    }
}

pub struct OutputSink<'a> {
    jc: &'a JobCtx,
    step_id: &'a str,
    lines: Vec<String>,
    last: Instant,
}

impl OutputSink<'_> {
    const KEEP: usize = 60;

    pub fn push(&mut self, line: &str) {
        self.lines.push(line.to_string());
        if self.lines.len() > Self::KEEP * 2 {
            self.lines.drain(..self.lines.len() - Self::KEEP);
        }
        if self.last.elapsed() > Duration::from_millis(300) {
            self.flush();
        }
    }

    pub fn flush(&mut self) {
        self.last = Instant::now();
        let start = self.lines.len().saturating_sub(Self::KEEP);
        let text = self.lines[start..].join("\n");
        self.jc.step(self.step_id, |s| s.output = Some(text));
    }
}

async fn interpret(jc: &JobCtx, request: &str) -> (intent::Interpretation, Vec<Skill>) {
    jc.start_step("interpret", "요청 해석", StepKind::Read);
    let ctx = jc.inner.ctx.clone();
    let skills = tokio::task::spawn_blocking(move || ctx.skills())
        .await
        .unwrap_or_default();
    // A skill's own rules match: no need to ask the LLM.
    if let Some(s) = skill_for_request(request, &skills) {
        let i = intent::Interpretation {
            intent: skill_intent(s),
            by: "rules",
        };
        return (finish_interpret(jc, i, ""), skills);
    }
    let mut note = String::new();
    if jc.ctx().settings().use_llm
        && let Ok(cfg) = jc.ctx().llm()
    {
        let list: Vec<_> = skills.iter().collect();
        let r = tokio::select! {
            r = crate::llm::interpret(&jc.ctx().http, &cfg, request, &list) => Some(r),
            _ = jc.cancel.cancelled() => None,
        };
        match r {
            Some(Ok(i)) if i.intent != Intent::Unsupported => {
                let i = finish_interpret(jc, i, &format!(" ({})", cfg.model));
                return (i, skills);
            }
            Some(Ok(_)) => note = " (LLM이 처리할 업무를 찾지 못함)".into(),
            Some(Err(e)) => note = format!(" (LLM 해석 실패: {e})"),
            None => {}
        }
    }
    let i = finish_interpret(jc, intent::interpret_with_rules(request), &note);
    (i, skills)
}

/// The skill whose rules pick `request`. Agent skills yield to a built-in
/// task the rules clearly see; guides only match requests to learn.
pub fn skill_for_request<'a>(request: &str, skills: &'a [Skill]) -> Option<&'a Skill> {
    crate::skill::find_for_request(request, skills)
        .filter(|s| s.is_guide() || !intent::is_builtin_task(request))
}

fn skill_intent(s: &Skill) -> Intent {
    Intent::Skill {
        name: s.name.clone(),
        title: s.title().to_string(),
        guide: s.is_guide(),
    }
}

fn finish_interpret(jc: &JobCtx, i: intent::Interpretation, note: &str) -> intent::Interpretation {
    let task = i.intent.task();
    let by = if i.by == "llm" {
        "LLM으로 해석"
    } else {
        "규칙으로 해석"
    };
    jc.update(|j| {
        j.task = task.clone();
        j.interpreted_by = i.by.into();
    });
    jc.end_step("interpret", StepStatus::Done, format!("{by}{note}"));
    i
}

/// Show what the user picked in the launcher as the job's task.
fn picked(jc: &JobCtx, intent: &Intent) {
    let task = intent.task();
    jc.update(|j| {
        j.task = task;
        j.interpreted_by = "user".into();
    });
}

async fn run(jc: &JobCtx, request: &str) -> JobResultT<String> {
    let (interpretation, skills) = interpret(jc, request).await;
    jc.check_cancel()?;
    dispatch(jc, request, interpretation.intent, skills).await
}

/// `skills`: the catalog the intent was chosen from.
async fn dispatch(
    jc: &JobCtx,
    request: &str,
    intent: Intent,
    skills: Vec<Skill>,
) -> JobResultT<String> {
    if jc
        .ctx()
        .edition()
        .is_some_and(|e| !e.allows_intent(&intent))
    {
        return Err(JobError::Failed(
            "이 배포판에서 사용할 수 없는 기능입니다".into(),
        ));
    }
    match intent {
        Intent::Unsupported if jc.ctx().edition().is_some() => Err(JobError::Failed(
            "이 배포판에서 지원하는 업무를 / 목록에서 확인하세요.".into(),
        )),
        Intent::DevSetup { repo_hint } => crate::setup_job::run(jc, repo_hint).await,
        Intent::ActionsFailures { period } => crate::actions_job::run(jc, period).await,
        Intent::WebTask => crate::browser_job::run(jc, request, None).await,
        Intent::Skill { name, .. } => {
            let skill = skills
                .into_iter()
                .find(|s| s.name == name)
                .ok_or_else(|| JobError::Failed(format!("스킬 {name}을 찾을 수 없습니다")))?;
            run_skill(jc, request, skill).await
        }
        Intent::Unsupported => Err(JobError::Failed(
            "아직 처리할 수 없는 요청입니다. 지금은 ‘개발환경 셋업·빌드’, ‘GitHub Actions 실패 조회’, ‘웹 작업(브라우저)’, ‘단계별 가이드’와 설치된 스킬을 할 수 있습니다.".into(),
        )),
    }
}

async fn run_skill(jc: &JobCtx, request: &str, skill: Skill) -> JobResultT<String> {
    match skill.guide {
        Some(g) if skill.meta.kind == crate::skill::Kind::Guide => match g.surface {
            crate::guide::Surface::Web => crate::guide_job::run(jc, g).await,
            crate::guide::Surface::Desktop => crate::desktop_guide_job::run(jc, g).await,
        },
        _ => crate::browser_job::run(jc, request, Some(&skill)).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{MemoryStore, Settings};

    #[derive(Default)]
    struct Sink {
        removed: Mutex<Vec<String>>,
        revisions: Mutex<Vec<u64>>,
    }

    impl EventSink for Sink {
        fn job_updated(&self, job: &Job, _previous: JobStatus) {
            self.revisions.lock().unwrap().push(job.revision);
        }
        fn jobs_removed(&self, ids: &[String]) {
            self.removed.lock().unwrap().extend_from_slice(ids);
        }
    }

    #[test]
    fn built_in_tasks_beat_agent_skills() {
        let (skills, _) = crate::skill::catalog(&crate::skill::Dirs::default());
        let pick = |t: &str| skill_for_request(t, &skills).map(|s| s.name.as_str());
        assert_eq!(pick("이번 주 실패한 Actions 뭐 있어?"), None);
        assert_eq!(pick("어제 CI 실패한 거 뭐야?"), None);
        assert_eq!(
            pick("이 에러 무슨 뜻이야? npm ERR! code ENOENT"),
            Some("error-explainer")
        );
        assert_eq!(
            pick("빌드가 실패했는데 왜 그런지 설명해줘"),
            Some("error-explainer")
        );
        assert_eq!(pick("API가 뭐야?"), Some("tech-terms"));
        assert_eq!(
            pick("GitHub Actions 워크플로 처음 만드는 방법 알려줘"),
            Some("github-actions")
        );
    }

    #[tokio::test]
    async fn disabled_tasks_are_rejected_in_both_dispatch_paths() {
        let ctx = Context::new(
            Settings::default(),
            None,
            Arc::new(MemoryStore::default()),
            std::env::temp_dir(),
        )
        .with_bundle(crate::edition::Bundle {
            edition: Default::default(),
            skills: vec![],
        })
        .unwrap();
        let jobs = JobManager::new(Arc::new(ctx), Arc::new(Sink::default()));
        for name in [
            intent::DEV_SETUP,
            intent::ACTIONS_FAILURES,
            intent::WEB_TASK,
        ] {
            assert!(jobs.submit_with("실행", name).is_err());
        }
        assert!(jobs.submit_guide("github-pages").is_err());
        let id = jobs.submit("이번 주 실패한 Actions 뭐 있어?");
        tokio::time::timeout(Duration::from_secs(3), async {
            while !jobs.get(&id).unwrap().status.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let job = jobs.get(&id).unwrap();
        assert_eq!(job.status, JobStatus::Failed);
        assert!(job.summary.unwrap().contains("배포판"));
        assert!(job.applied_changes.is_empty());
    }

    #[tokio::test]
    async fn prunes_with_an_event_and_counts_revisions() {
        let settings = Settings {
            use_llm: false,
            ..Settings::default()
        };
        let ctx = Arc::new(Context::new(
            settings,
            None,
            Arc::new(MemoryStore::default()),
            std::env::temp_dir(),
        ));
        let sink = Arc::new(Sink::default());
        let m = JobManager::new(ctx, sink.clone());
        let first = m.submit("아무 뜻 없는 요청");
        for _ in 0..200 {
            if m.get(&first).is_some_and(|j| j.status.is_finished()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(m.get(&first).unwrap().status.is_finished());
        let revisions = sink.revisions.lock().unwrap().clone();
        assert!(revisions.windows(2).all(|w| w[0] < w[1]), "{revisions:?}");
        assert_eq!(m.get(&first).unwrap().revision, *revisions.last().unwrap());
        {
            let mut jobs = m.inner.jobs.lock().unwrap();
            let template = jobs[0].job.clone();
            for i in 0..MAX_KEPT_JOBS {
                let mut job = template.clone();
                job.id = format!("old-{i}");
                jobs.push(Entry {
                    job,
                    cancel: CancellationToken::new(),
                    reply: None,
                    guide_events: None,
                });
            }
        }
        m.submit("아무 뜻 없는 요청");
        assert_eq!(
            *sink.removed.lock().unwrap(),
            ["old-29".to_string(), "old-28".to_string()]
        );
    }

    #[tokio::test]
    async fn survives_a_poisoned_lock() {
        let ctx = Arc::new(Context::new(
            Settings::default(),
            None,
            Arc::new(MemoryStore::default()),
            std::env::temp_dir(),
        ));
        let m = JobManager::new(ctx, Arc::new(Sink::default()));
        let inner = m.inner.clone();
        let _ = std::thread::spawn(move || {
            let _guard = inner.jobs.lock().unwrap();
            panic!("poison");
        })
        .join();
        assert!(m.inner.jobs.is_poisoned());
        assert!(m.list().is_empty());
        m.submit("아무 뜻 없는 요청");
        assert_eq!(m.list().len(), 1);
    }
}
