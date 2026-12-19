//! "이번 주에 실패한 Actions를 모아줘": read-only, runs without approval.

use crate::github::{FailedRuns, GhError};
use crate::jobs::{JobCtx, JobError, JobResultT};
use crate::model::*;
use crate::period::Period;
use chrono::Local;

fn gh_err(e: GhError) -> JobError {
    JobError::Failed(e.to_string())
}

pub async fn run(jc: &JobCtx, period: Period) -> JobResultT<String> {
    // Account: ask to connect until a token works.
    jc.start_step("account", "GitHub 계정 확인", StepKind::Read);
    let api = jc.ctx().settings().github_api;
    if crate::github::token_origin(&api).is_none() {
        return Err(JobError::Failed(format!(
            "GitHub API 주소({})가 https가 아니어서 토큰을 보낼 수 없습니다. 설정에서 https 주소로 바꾸세요.",
            api.trim()
        )));
    }
    let mut message = None;
    let (client, login, source) = loop {
        if let Some(m) = message.take() {
            jc.step("account", |s| s.detail = Some("계정 연결 필요".into()));
            jc.ask(Prompt::ConnectGitHub { message: m }).await?;
            jc.start_step("account", "GitHub 계정 확인", StepKind::Read);
        }
        let Some((token, source)) = jc.ctx().github_token(&jc.cancel).await else {
            jc.check_cancel()?;
            message = Some("GitHub 계정이 연결되어 있지 않습니다. 토큰을 입력하거나 GitHub CLI로 로그인한 뒤 다시 시도하세요.".to_string());
            continue;
        };
        let client = jc.ctx().github(token);
        let res = tokio::select! {
            r = client.login() => r,
            _ = jc.cancel.cancelled() => return Err(JobError::Cancelled),
        };
        match res {
            Ok(login) => break (client, login, source),
            Err(GhError::Unauthorized) => {
                message = Some(format!(
                    "{}이(가) 거부되었습니다. 만료되었거나 권한이 없는 토큰입니다. 새 토큰을 입력하세요.",
                    source.label()
                ));
            }
            Err(e) => return Err(gh_err(e)),
        }
    };
    jc.end_step(
        "account",
        StepStatus::Done,
        format!("@{login} ({})", source.label()),
    );
    jc.update(|j| j.target = Some(format!("GitHub @{login}")));

    jc.start_step("repos", "접근 가능한 저장소 목록 조회", StepKind::Read);
    let repos = tokio::select! {
        r = client.repos() => r.map_err(gh_err)?,
        _ = jc.cancel.cancelled() => return Err(JobError::Cancelled),
    };
    let total = repos.len();
    let active: Vec<_> = repos
        .into_iter()
        .filter(|r| !r.archived && !r.disabled)
        .collect();
    let excluded = total - active.len();
    jc.end_step(
        "repos",
        StepStatus::Done,
        if excluded > 0 {
            format!("{}개 (보관된 저장소 {excluded}개 제외)", active.len())
        } else {
            format!("{}개", active.len())
        },
    );

    let (since, until) = period.range(Local::now());
    let label = period.label();
    jc.start_step("runs", &format!("{label} 실행 결과 조회"), StepKind::Read);
    let fetch = client.failed_runs_all(&active, since, until, |done, all| {
        jc.step("runs", |s| {
            s.detail = Some(format!("{done}/{all} 저장소 확인"))
        });
    });
    let FailedRuns {
        failures,
        mut skipped,
        unchecked,
        limited,
    } = tokio::select! {
        r = fetch => r.map_err(gh_err)?,
        _ = jc.cancel.cancelled() => return Err(JobError::Cancelled),
    };
    let repo_count = {
        let mut names: Vec<&str> = failures.iter().map(|f| f.repo.as_str()).collect();
        names.sort();
        names.dedup();
        names.len()
    };
    let checked = active.len() - skipped.len() - unchecked.len();
    let limit_note = limited.map(|at| {
        format!(
            "요청 한도에 걸려 {}개 저장소는 확인하지 못했습니다 ({at} 이후 다시 시도)",
            unchecked.len()
        )
    });
    let mut detail = format!("{checked}개 저장소 확인");
    if !skipped.is_empty() {
        detail.push_str(&format!(" · {}개는 Actions를 읽을 수 없음", skipped.len()));
    }
    if let Some(n) = &limit_note {
        detail.push_str(&format!(" · {n}"));
    }
    jc.end_step("runs", StepStatus::Done, detail);

    let mut summary = if failures.is_empty() {
        format!("{label} 실패한 Actions 실행이 없습니다 ({checked}개 저장소 확인)")
    } else {
        format!(
            "{label} 실패한 실행 {}건 (저장소 {repo_count}곳)",
            failures.len()
        )
    };
    if let Some(n) = limit_note {
        summary.push_str(&format!(" · {n}"));
    }
    skipped.extend(
        unchecked
            .into_iter()
            .map(|name| format!("{name} (요청 한도로 확인하지 못함)")),
    );
    let report = FailuresReport {
        account: login,
        period_label: label,
        since,
        until,
        repos_checked: checked,
        repos_skipped: skipped,
        failures,
    };
    jc.update(|j| j.result = Some(JobResult::ActionsFailures(report)));
    Ok(summary)
}
