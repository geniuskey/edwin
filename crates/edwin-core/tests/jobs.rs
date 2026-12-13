//! Job engine end to end on a throwaway repository: approval, background
//! running and cancellation. Needs Node.js and npm on PATH; skipped otherwise.

use edwin_core::model::*;
use edwin_core::settings::{MemoryStore, Settings};
use edwin_core::{Context, EventSink, JobManager};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

struct Chan(mpsc::UnboundedSender<Job>);
impl EventSink for Chan {
    fn job_updated(&self, job: &Job, _prev: JobStatus) {
        let _ = self.0.send(job.clone());
    }
}

fn has_npm() -> bool {
    std::process::Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" })
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn fixture(build_script: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("edwin-jobs-{}", uuid::Uuid::new_v4()));
    let repo = root.join("EdwinFixtureRepo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let pkg =
        serde_json::json!({"name": "fixture", "private": true, "scripts": {"build": build_script}});
    std::fs::write(repo.join("package.json"), pkg.to_string()).unwrap();
    root
}

fn manager(root: &std::path::Path) -> (JobManager, mpsc::UnboundedReceiver<Job>) {
    let settings = Settings {
        scan_roots: vec![root.display().to_string()],
        use_llm: false,
        ..Settings::default()
    };
    let ctx = Arc::new(Context::new(
        settings,
        None,
        Arc::new(MemoryStore::default()),
        root.join("logs"),
    ));
    let (tx, rx) = mpsc::unbounded_channel();
    (JobManager::new(ctx, Arc::new(Chan(tx))), rx)
}

async fn wait_for(rx: &mut mpsc::UnboundedReceiver<Job>, pred: impl Fn(&Job) -> bool) -> Job {
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let j = rx.recv().await.expect("job events");
            if pred(&j) {
                return j;
            }
        }
    })
    .await
    .expect("timed out waiting for job state")
}

#[tokio::test]
async fn approve_then_cancel_during_build() {
    if !has_npm() {
        eprintln!("npm not found: skipped");
        return;
    }
    let root = fixture("node -e \"setTimeout(() => {}, 60000)\"");
    let (jobs, mut rx) = manager(&root);
    let id = jobs.submit("EdwinFixtureRepo를 빌드할 수 있게 준비해줘");

    let j = wait_for(&mut rx, |j| j.status == JobStatus::AwaitingApproval).await;
    assert!(j.target.as_deref().unwrap().ends_with("EdwinFixtureRepo"));
    let Some(Prompt::Approve { changes, .. }) = &j.prompt else {
        panic!("no approval prompt")
    };
    let ids: Vec<String> = changes.iter().map(|c| c.id.clone()).collect();
    assert!(ids.contains(&"build".to_string()));
    jobs.respond(
        &id,
        Response::Approve {
            approved: true,
            change_ids: vec!["build".into()],
        },
    )
    .unwrap();

    // Cancel once the long build step is running.
    wait_for(&mut rx, |j| {
        j.steps
            .iter()
            .any(|s| s.id == "build-1" && s.status == StepStatus::Running)
    })
    .await;
    assert!(jobs.cancel(&id));
    let done = wait_for(&mut rx, |j| j.status.is_finished()).await;

    assert_eq!(done.status, JobStatus::Cancelled);
    let step = |sid: &str| done.steps.iter().find(|s| s.id == sid).unwrap().status;
    assert_eq!(step("build-0"), StepStatus::Done); // npm install
    assert_eq!(step("build-1"), StepStatus::Cancelled);
    // Both commands touched the repository folder.
    assert_eq!(done.applied_changes.len(), 2);
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test]
async fn decline_changes_nothing() {
    if !has_npm() {
        return;
    }
    let root = fixture("node -e \"process.exit(0)\"");
    let (jobs, mut rx) = manager(&root);
    let id = jobs.submit("EdwinFixtureRepo 개발환경 셋업해줘");
    wait_for(&mut rx, |j| j.status == JobStatus::AwaitingApproval).await;
    jobs.respond(
        &id,
        Response::Approve {
            approved: false,
            change_ids: vec![],
        },
    )
    .unwrap();
    let done = wait_for(&mut rx, |j| j.status.is_finished()).await;
    assert_eq!(done.status, JobStatus::Cancelled);
    assert!(done.applied_changes.is_empty());
    assert!(!root.join("EdwinFixtureRepo/node_modules").exists());
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test]
async fn picked_task_runs_without_interpretation() {
    let root = fixture("node -e \"process.exit(0)\"");
    let (jobs, mut rx) = manager(&root);
    // Nothing to run a request with, or to run at all.
    assert!(jobs.submit_with("  ", "dev-setup").is_err());
    assert!(jobs.submit_with("", "tech-terms").is_err());
    assert!(jobs.submit_with("해줘", "no-such-skill").is_err());
    if !has_npm() {
        return;
    }
    // No setup word: the rules alone would not see a build here.
    let id = jobs
        .submit_with("EdwinFixtureRepo를 봐줘", "dev-setup")
        .unwrap();
    let j = wait_for(&mut rx, |j| j.status == JobStatus::AwaitingApproval).await;
    assert_eq!(j.interpreted_by, "user");
    assert!(j.steps.iter().all(|s| s.id != "interpret"));
    assert!(j.target.as_deref().unwrap().ends_with("EdwinFixtureRepo"));
    jobs.respond(
        &id,
        Response::Approve {
            approved: false,
            change_ids: vec![],
        },
    )
    .unwrap();
    wait_for(&mut rx, |j| j.status.is_finished()).await;
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test]
async fn failed_build_reports_command_and_error() {
    if !has_npm() {
        return;
    }
    let root = fixture("node -e \"console.error('boom: missing symbol'); process.exit(3)\"");
    let (jobs, mut rx) = manager(&root);
    let id = jobs.submit("EdwinFixtureRepo 빌드 준비");
    let j = wait_for(&mut rx, |j| j.status == JobStatus::AwaitingApproval).await;
    let Some(Prompt::Approve { changes, .. }) = &j.prompt else {
        panic!()
    };
    assert!(changes.iter().any(|c| c.id == "build"));
    jobs.respond(
        &id,
        Response::Approve {
            approved: true,
            change_ids: vec!["build".into()],
        },
    )
    .unwrap();
    let done = wait_for(&mut rx, |j| j.status.is_finished()).await;
    assert_eq!(done.status, JobStatus::Failed);
    let Some(JobResult::Setup(report)) = &done.result else {
        panic!()
    };
    let build = report.build.as_ref().unwrap();
    assert!(!build.success);
    assert_eq!(build.failed_command.as_deref(), Some("npm run build"));
    assert!(
        build
            .error_excerpt
            .as_deref()
            .unwrap()
            .contains("boom: missing symbol")
    );
    assert!(std::path::Path::new(build.log_path.as_deref().unwrap()).exists());
    std::fs::remove_dir_all(root).ok();
}
