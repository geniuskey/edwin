//! "이 PC에서 X를 빌드할 수 있게 준비해줘": find the repository, read its
//! requirements, check tools, install what is missing after approval, build.

use crate::jobs::{JobCtx, JobError, JobResultT};
use crate::model::*;
use crate::requirements::{self, Profile, Requirement};
use crate::shell::{self, RunOptions};
use crate::tools::{self, Found, Tool};
use std::path::{Path, PathBuf};

pub async fn run(jc: &JobCtx, repo_hint: Option<String>) -> JobResultT<String> {
    let repo = find_repo(jc, repo_hint.as_deref()).await?;
    let repo_name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| repo.display().to_string());
    jc.update(|j| {
        j.target = Some(repo.display().to_string());
        j.task = format!(
            "{repo_name} 저장소를 이 PC에서 빌드할 수 있게 도구를 확인·설치하고 빌드합니다"
        );
    });

    // Requirements from the repository's files.
    jc.start_step("analyze", "저장소 요구 사항 분석", StepKind::Read);
    let root = repo.clone();
    let profile = tokio::task::spawn_blocking(move || requirements::analyze(&root))
        .await
        .map_err(|e| JobError::Failed(e.to_string()))?;
    let names: Vec<&str> = profile.requirements.iter().map(|r| r.tool.name()).collect();
    jc.end_step(
        "analyze",
        StepStatus::Done,
        format!(
            "필요한 도구 {}개 ({}) · 빌드 명령 {}개",
            names.len(),
            names.join(", "),
            profile.builds.len()
        ),
    );
    jc.check_cancel()?;

    // Installed tools.
    jc.start_step("check", "설치된 도구와 버전 확인", StepKind::Read);
    jc.ctx().shell.refresh().await;
    let rows = check_all(jc, &profile.requirements).await?;
    let missing = rows
        .iter()
        .filter(|r| matches!(r.state, ToolState::Missing | ToolState::Outdated))
        .count();
    let toolchain_missing = match &profile.rust_toolchain {
        Some(ch)
            if rows
                .iter()
                .any(|r| r.tool == Tool::Rust.id() && matches!(r.state, ToolState::Ok)) =>
        {
            !rust_toolchain_installed(jc, ch).await?
        }
        Some(_) => true,
        None => false,
    };
    jc.end_step(
        "check",
        StepStatus::Done,
        if missing == 0 {
            format!("{}개 모두 준비됨", rows.len())
        } else {
            format!("{}개 중 {}개 부족", rows.len(), missing)
        },
    );
    let mut report = SetupReport {
        repo_name: repo_name.clone(),
        repo_path: repo.display().to_string(),
        tools: rows.clone(),
        build: None,
        notes: profile.notes.clone(),
    };
    set_report(jc, &report);

    // What would change.
    let mut changes = install_changes(&profile, &rows);
    if toolchain_missing && let Some(ch) = &profile.rust_toolchain {
        changes.push(PlannedChange {
            id: "rust-toolchain".into(),
            action: "설치".into(),
            target: format!("Rust 툴체인 {ch}"),
            description: "저장소의 rust-toolchain 파일이 지정한 툴체인".into(),
            commands: vec![format!("rustup toolchain install {ch}")],
            automatic: true,
        });
    }
    if !profile.builds.is_empty() {
        changes.push(PlannedChange {
            id: "build".into(),
            action: "빌드".into(),
            target: repo.display().to_string(),
            description: "의존성을 내려받고 저장소 폴더 안에 빌드 산출물을 만듭니다".into(),
            commands: profile.builds.iter().map(|b| cmd_label(&repo, b)).collect(),
            automatic: true,
        });
    }
    if changes.is_empty() {
        return Ok("필요한 도구가 모두 있지만 빌드 방법을 찾지 못했습니다".into());
    }

    let message = if missing == 0 && !toolchain_missing {
        "필요한 도구가 모두 설치되어 있습니다. 빌드를 실행할까요?".to_string()
    } else {
        format!(
            "부족한 도구 {}개를 설치하고 빌드합니다. 적용할 항목을 확인하세요.",
            missing + toolchain_missing as usize
        )
    };
    let approved = match jc
        .ask(Prompt::Approve {
            message,
            changes: changes.clone(),
        })
        .await?
    {
        Response::Approve {
            approved: true,
            change_ids,
        } => change_ids,
        _ => {
            jc.update(|j| {
                j.summary = Some("변경을 승인하지 않아 아무것도 바꾸지 않고 중단했습니다".into())
            });
            return Err(JobError::Cancelled);
        }
    };

    // Installs, in the order shown.
    for change in changes.iter().filter(|c| c.id != "build") {
        let step_id = change.id.clone();
        let title = format!("{} {}", change.target, change.action);
        if !approved.contains(&change.id) {
            jc.add_step(Step::new(&step_id, &title, StepKind::Change));
            jc.end_step(&step_id, StepStatus::Skipped, "승인하지 않음");
            continue;
        }
        if !change.automatic {
            jc.add_step(Step::new(&step_id, &title, StepKind::Change));
            jc.end_step(&step_id, StepStatus::Skipped, change.description.clone());
            continue;
        }
        apply_change(jc, change, &profile, &mut report).await?;
    }

    // Build.
    if !approved.iter().any(|id| id == "build") {
        return Ok("도구 준비를 마쳤습니다 (빌드는 승인하지 않아 실행하지 않음)".into());
    }
    let absent: Vec<&str> = report
        .tools
        .iter()
        .filter(|t| matches!(t.state, ToolState::Missing))
        .map(|t| t.name.as_str())
        .collect();
    if !absent.is_empty() {
        let why = format!("{}이(가) 설치되지 않아 실행하지 않음", absent.join(", "));
        jc.add_step(Step::new("build", "빌드", StepKind::Build));
        jc.end_step("build", StepStatus::Skipped, why.clone());
        return Ok(format!("도구 준비를 마쳤습니다 (빌드는 {why})"));
    }
    let (outcome, result) = run_build(jc, &repo, &profile).await;
    report.build = Some(outcome);
    set_report(jc, &report);
    result.map(|()| format!("빌드 성공: 이 PC에서 {repo_name}를 빌드할 수 있습니다"))
}

fn set_report(jc: &JobCtx, report: &SetupReport) {
    let r = report.clone();
    jc.update(|j| j.result = Some(JobResult::Setup(r)));
}

fn cmd_label(repo: &Path, b: &requirements::BuildCommand) -> String {
    match b.cwd.strip_prefix(repo) {
        Ok(rel) if !rel.as_os_str().is_empty() => format!("({}) {}", rel.display(), b.command),
        _ => b.command.clone(),
    }
}

async fn find_repo(jc: &JobCtx, hint: Option<&str>) -> JobResultT<PathBuf> {
    jc.start_step("repo", "저장소 찾기", StepKind::Read);
    let roots = jc.ctx().settings().roots();
    let repos = tokio::task::spawn_blocking(move || crate::repos::scan(&roots))
        .await
        .map_err(|e| JobError::Failed(e.to_string()))?;
    let candidates = crate::repos::rank(&repos, hint);
    jc.check_cancel()?;

    if let Some(c) = crate::repos::unambiguous(&candidates) {
        let path = PathBuf::from(&c.path);
        jc.end_step(
            "repo",
            StepStatus::Done,
            format!("{} ({})", c.path, c.reason),
        );
        return Ok(path);
    }

    let message = match (hint, candidates.len()) {
        (Some(h), 0) => format!("‘{h}’ 저장소를 찾지 못했습니다. 폴더를 직접 선택하세요."),
        (Some(h), _) => format!("‘{h}’와 비슷한 저장소가 여러 개입니다. 대상을 선택하세요."),
        (None, 0) => "저장소를 찾지 못했습니다. 폴더를 직접 선택하세요.".into(),
        (None, _) => "어떤 저장소를 준비할까요?".into(),
    };
    jc.step("repo", |s| {
        s.detail = Some(format!("후보 {}개", candidates.len()))
    });
    loop {
        match jc
            .ask(Prompt::SelectRepo {
                message: message.clone(),
                candidates: candidates.clone(),
            })
            .await?
        {
            Response::SelectRepo { path } => {
                let p = PathBuf::from(path.trim());
                if p.is_dir() {
                    jc.end_step(
                        "repo",
                        StepStatus::Done,
                        format!("{} (사용자 선택)", p.display()),
                    );
                    return Ok(p);
                }
            }
            _ => continue,
        }
    }
}

async fn check_all(jc: &JobCtx, reqs: &[Requirement]) -> JobResultT<Vec<ToolCheckRow>> {
    let env = &jc.ctx().shell;
    // Futures built in a loop, not a closure: closures returning borrowing
    // futures trip the Send check of the spawned job.
    let mut checks = Vec::new();
    for r in reqs {
        checks.push(tools::check(r.tool, env, &jc.cancel));
    }
    let mut rows = Vec::new();
    for (r, found) in reqs.iter().zip(futures::future::join_all(checks).await) {
        rows.push(row(r, found?));
    }
    Ok(rows)
}

fn row(r: &Requirement, found: Found) -> ToolCheckRow {
    let (found_text, state) = match &found {
        Found::Missing => (None, ToolState::Missing),
        Found::Present {
            version: Some(v),
            raw,
        } => {
            let fit = r.constraint.as_ref().map_or(Some(v.clone()), |c| {
                tools::installed_versions(r.tool, raw)
                    .into_iter()
                    .filter(|x| c.matches(x))
                    .max()
            });
            let ok = fit.is_some();
            let v = fit.as_ref().unwrap_or(v);
            (
                Some(v.to_string()),
                if ok {
                    ToolState::Ok
                } else {
                    ToolState::Outdated
                },
            )
        }
        Found::Present { version: None, raw } => (
            Some(raw.lines().next().unwrap_or("").chars().take(60).collect()),
            if r.constraint.is_some() {
                ToolState::Unknown
            } else {
                ToolState::Ok
            },
        ),
    };
    ToolCheckRow {
        tool: r.tool.id().into(),
        name: r.tool.name().into(),
        required: r.constraint.as_ref().map(|c| c.raw.clone()),
        sources: r.sources.clone(),
        found: found_text,
        state,
    }
}

fn install_changes(profile: &Profile, rows: &[ToolCheckRow]) -> Vec<PlannedChange> {
    let mut reqs: Vec<&Requirement> = profile.requirements.iter().collect();
    reqs.sort_by_key(|r| r.tool);
    reqs.into_iter()
        .filter_map(|r| {
            let row = rows.iter().find(|x| x.tool == r.tool.id())?;
            let upgrade = matches!(row.state, ToolState::Outdated);
            if !upgrade && !matches!(row.state, ToolState::Missing) {
                return None;
            }
            // Installed but above the project's upper bound: upgrading cannot
            // help. SDKs and runtimes that install side by side get the
            // required version next to it, npm-installed package managers
            // switch to the pin, and the rest is left to a version manager.
            let too_new = upgrade
                && row
                    .found
                    .as_deref()
                    .and_then(crate::version::parse_loose)
                    .zip(r.constraint.as_ref())
                    .is_some_and(|(have, c)| c.excludes_newer(&have));
            let side_by_side = matches!(r.tool, Tool::DotNet | Tool::Python | Tool::Java);
            let switch = matches!(r.tool, Tool::Pnpm | Tool::Yarn) && r.pin.is_some();
            let mut plan = tools::install_plan(r.tool, r.constraint.as_ref(), upgrade && !too_new, r.pin.as_deref());
            let action = match (too_new, upgrade) {
                (true, _) if side_by_side => "추가 설치",
                (true, _) => "버전 변경",
                (false, true) => "업그레이드",
                _ => "설치",
            };
            if too_new && side_by_side && plan.automatic {
                let mut note = "설치된 버전은 그대로 두고 요구 버전을 함께 설치합니다.".to_string();
                if r.tool != Tool::DotNet {
                    note.push_str(&format!(
                        " 먼저 쓰일 버전은 {}로 정하세요.",
                        version_manager(r.tool)
                    ));
                }
                if let Some(n) = plan.note.take() {
                    note = format!("{note} {n}");
                }
                plan.note = Some(note);
            } else if too_new && !switch && !side_by_side {
                plan = tools::InstallPlan {
                    commands: vec![],
                    automatic: false,
                    note: Some(format!(
                        "설치된 버전이 요구보다 높아 자동으로 바꾸지 않습니다. 버전 관리자({})로 요구 버전을 함께 설치하세요.",
                        version_manager(r.tool)
                    )),
                };
            }
            let need = row.required.clone().unwrap_or_else(|| "아무 버전".into());
            let have = row.found.clone().unwrap_or_else(|| "없음".into());
            let mut description = format!("필요: {need} · 현재: {have} · 근거: {}", r.sources.join(", "));
            if let Some(n) = &plan.note {
                description.push_str(&format!(" · {n}"));
            }
            Some(PlannedChange {
                id: format!("install-{}", r.tool.id()),
                action: action.into(),
                target: r.tool.name().into(),
                description,
                commands: plan.commands,
                automatic: plan.automatic,
            })
        })
        .collect()
}

fn version_manager(tool: Tool) -> &'static str {
    match tool {
        Tool::Node => "nvm-windows, Volta, fnm",
        Tool::Python => "py 런처와 python.org 설치본, pyenv-win",
        Tool::Java => "JDK를 추가 설치하고 JAVA_HOME 지정",
        Tool::Go => "go install golang.org/dl/goX.Y",
        Tool::Rust => "rustup toolchain install",
        Tool::DotNet => "global.json의 rollForward 조정 또는 SDK 추가 설치",
        _ => "해당 도구의 버전 관리자",
    }
}

async fn rust_toolchain_installed(jc: &JobCtx, channel: &str) -> JobResultT<bool> {
    let out = shell::capture("rustup toolchain list", None, &jc.ctx().shell, &jc.cancel).await?;
    Ok(out.is_some_and(|o| o.lines().any(|l| toolchain_listed(l, channel))))
}

/// "1.80.0-x86_64-pc-windows-msvc (default)" lists channel "1.80.0", not "1.8".
fn toolchain_listed(line: &str, channel: &str) -> bool {
    let name = line.split_whitespace().next().unwrap_or("");
    name == channel
        || name
            .strip_prefix(channel)
            .is_some_and(|rest| rest.starts_with('-'))
}

fn log_path(jc: &JobCtx, name: &str) -> PathBuf {
    jc.ctx().log_dir.join(&jc.id).join(format!("{name}.log"))
}

async fn apply_change(
    jc: &JobCtx,
    change: &PlannedChange,
    profile: &Profile,
    report: &mut SetupReport,
) -> JobResultT<()> {
    let step_id = change.id.as_str();
    jc.start_step(
        step_id,
        &format!("{} {}", change.target, change.action),
        StepKind::Change,
    );
    let mut failures = Vec::new();
    for (i, cmd) in change.commands.iter().enumerate() {
        let log = log_path(jc, &format!("{step_id}-{i}"));
        jc.step(step_id, |s| {
            s.command = Some(cmd.clone());
            s.log_path = Some(log.display().to_string());
        });
        let mut sink = jc.output_sink(step_id);
        let res = shell::run(
            cmd,
            RunOptions {
                cwd: None,
                env: &jc.ctx().shell,
                cancel: &jc.cancel,
                log_path: Some(log),
                timeout: None,
            },
            |l| sink.push(l),
        )
        .await;
        sink.flush();
        // An installer may have finished its work before a cancel: re-read PATH either way.
        jc.ctx().shell.refresh().await;
        match res {
            Ok(o) if o.success() => {}
            Ok(o) => failures.push(format!(
                "{cmd} (종료 코드 {})",
                o.code.map(|c| c.to_string()).unwrap_or("?".into())
            )),
            Err(e) => {
                if matches!(e, shell::RunError::Cancelled) {
                    jc.applied(
                        &change.target,
                        format!("{} 중 취소됨 (일부 설치되었을 수 있음)", change.action),
                    );
                }
                return Err(e.into());
            }
        }
    }

    // Did it work? Check again rather than trusting exit codes (winget
    // returns non-zero for "already installed").
    let ok = if change.id == "rust-toolchain" {
        match &profile.rust_toolchain {
            Some(ch) => rust_toolchain_installed(jc, ch).await?,
            None => failures.is_empty(),
        }
    } else if let Some(req) = profile
        .requirements
        .iter()
        .find(|r| format!("install-{}", r.tool.id()) == change.id)
    {
        let found = tools::check(req.tool, &jc.ctx().shell, &jc.cancel).await?;
        let new_row = row(req, found);
        let ok = matches!(new_row.state, ToolState::Ok);
        if let Some(r) = report.tools.iter_mut().find(|r| r.tool == new_row.tool) {
            *r = new_row.clone();
        }
        set_report(jc, report);
        ok
    } else {
        failures.is_empty()
    };

    if ok {
        let version = report
            .tools
            .iter()
            .find(|r| format!("install-{}", r.tool) == change.id)
            .and_then(|r| r.found.clone());
        let what = match version {
            Some(v) => format!("{} {} 완료 (현재 {v})", change.target, change.action),
            None => format!("{} {} 완료", change.target, change.action),
        };
        jc.applied(&change.target, what.clone());
        jc.end_step(step_id, StepStatus::Done, what);
        Ok(())
    } else {
        let band = profile
            .requirements
            .iter()
            .find(|r| r.tool == Tool::DotNet && change.id == "install-dotnet")
            .and_then(|r| tools::dotnet_band(r.constraint.as_ref()));
        let mut why = if failures.is_empty() {
            "설치 후에도 요구 버전을 찾지 못했습니다. 새 터미널에서 다시 확인하거나 PC를 다시 시작해 보세요.".to_string()
        } else {
            format!("실패한 명령: {}", failures.join(", "))
        };
        if let Some(band) = band {
            why = format!("{} {why}", tools::dotnet_band_note(band));
        }
        jc.end_step(step_id, StepStatus::Failed, why.clone());
        Err(JobError::Failed(format!(
            "{} {} 실패: {why}",
            change.target, change.action
        )))
    }
}

async fn run_build(jc: &JobCtx, repo: &Path, profile: &Profile) -> (BuildOutcome, JobResultT<()>) {
    let mut outcome = BuildOutcome {
        success: false,
        commands: profile.builds.iter().map(|b| cmd_label(repo, b)).collect(),
        failed_command: None,
        error_excerpt: None,
        log_path: None,
    };
    for (i, b) in profile.builds.iter().enumerate() {
        let step_id = format!("build-{i}");
        let shown = cmd_label(repo, b);
        let log = log_path(jc, &step_id);
        jc.start_step(&step_id, &format!("{}: {shown}", b.label), StepKind::Build);
        jc.step(&step_id, |s| {
            s.command = Some(shown.clone());
            s.log_path = Some(log.display().to_string());
        });
        outcome.log_path = Some(log.display().to_string());
        let mut sink = jc.output_sink(&step_id);
        let res = shell::run(
            &b.command,
            RunOptions {
                cwd: Some(&b.cwd),
                env: &jc.ctx().shell,
                cancel: &jc.cancel,
                log_path: Some(log),
                timeout: None,
            },
            |l| sink.push(l),
        )
        .await;
        sink.flush();
        jc.applied(
            repo.display().to_string(),
            format!("{} 실행: {shown}", b.label),
        );
        match res {
            Ok(o) if o.success() => jc.end_step(&step_id, StepStatus::Done, "성공"),
            Ok(o) => {
                let code = o.code.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
                let excerpt: Vec<&str> = o
                    .tail
                    .lines()
                    .rev()
                    .take(40)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                outcome.failed_command = Some(shown.clone());
                outcome.error_excerpt = Some(excerpt.join("\n"));
                jc.end_step(&step_id, StepStatus::Failed, format!("종료 코드 {code}"));
                let err = JobError::Failed(format!("빌드 실패: {shown} (종료 코드 {code})"));
                return (outcome, Err(err));
            }
            Err(e) => {
                outcome.failed_command = Some(shown.clone());
                if !matches!(e, shell::RunError::Cancelled) {
                    outcome.error_excerpt = Some(e.to_string());
                }
                return (outcome, Err(e.into()));
            }
        }
    }
    outcome.success = true;
    (outcome, Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version::Constraint;

    #[test]
    fn toolchain_names() {
        let l = "1.80.0-x86_64-pc-windows-msvc (default)";
        assert!(toolchain_listed(l, "1.80.0"));
        assert!(!toolchain_listed(l, "1.8"));
        assert!(!toolchain_listed("1.80.1-x86_64-pc-windows-msvc", "1.80"));
        assert!(toolchain_listed("stable-x86_64-pc-windows-msvc", "stable"));
    }

    fn plan(
        tool: Tool,
        constraint: Option<Constraint>,
        pin: Option<&str>,
        have: &str,
    ) -> PlannedChange {
        let r = Requirement {
            tool,
            constraint,
            sources: vec!["test".into()],
            pin: pin.map(str::to_string),
        };
        let found = Found::Present {
            version: crate::version::parse_loose(have),
            raw: have.into(),
        };
        let rows = vec![row(&r, found)];
        let profile = Profile {
            requirements: vec![r],
            ..Default::default()
        };
        let mut changes = install_changes(&profile, &rows);
        assert_eq!(changes.len(), 1);
        changes.remove(0)
    }

    #[test]
    fn never_downgrades_a_global_install() {
        let node = plan(Tool::Node, Constraint::npm("^20"), None, "v22.1.0");
        assert_eq!(node.action, "버전 변경");
        assert!(!node.automatic && node.commands.is_empty());
        assert!(node.description.contains("nvm-windows"));
        let go = plan(
            Tool::Go,
            Constraint::npm("<1.22"),
            None,
            "go version go1.23.1",
        );
        assert!(!go.automatic && go.commands.is_empty());
    }

    #[test]
    fn pinned_package_managers_switch_versions() {
        for (tool, pkg) in [(Tool::Pnpm, "pnpm"), (Tool::Yarn, "yarn")] {
            let c = plan(
                tool,
                Constraint::pin("1.22.19", false),
                Some("1.22.19"),
                "2.4.0",
            );
            assert_eq!(c.action, "버전 변경");
            assert!(c.automatic);
            assert!(c.commands[0].starts_with(&format!("npm install -g {pkg}@1.22.19")));
        }
        let unpinned = plan(Tool::Pnpm, Constraint::npm("<9"), None, "9.1.0");
        assert!(!unpinned.automatic);
    }

    #[test]
    fn side_by_side_tools_install_the_required_version() {
        let sdk = plan(
            Tool::DotNet,
            Constraint::dotnet_sdk("8.0.100", None),
            None,
            "9.0.100 [C:\\sdk]",
        );
        assert_eq!(sdk.action, "추가 설치");
        assert!(sdk.automatic);
        assert!(sdk.description.contains("함께 설치"));
        let py = plan(
            Tool::Python,
            Constraint::pin("3.11", true),
            None,
            "Python 3.13.1",
        );
        assert_eq!(py.action, "추가 설치");
        assert!(py.automatic);
        if cfg!(windows) {
            assert!(sdk.commands[0].starts_with("winget install --id Microsoft.DotNet.SDK.8 "));
            assert!(!sdk.commands[0].contains("winget upgrade"));
            assert!(py.commands[0].contains("Python.Python.3.11 "));
        }
    }

    #[test]
    fn upper_bound_only_requirements() {
        let sdk = plan(
            Tool::DotNet,
            Constraint::npm("<9"),
            None,
            "9.0.100 [C:\\sdk]",
        );
        assert_eq!(sdk.action, "추가 설치");
        if cfg!(windows) {
            assert!(sdk.commands[0].contains("Microsoft.DotNet.SDK.8 "));
        }
        let old = plan(
            Tool::DotNet,
            Constraint::npm("<6"),
            None,
            "9.0.100 [C:\\sdk]",
        );
        assert!(!old.automatic && old.commands.is_empty());
        assert!(old.description.contains("설치 패키지가 없어"));
        let py = plan(
            Tool::Python,
            Constraint::pep440("<3.8"),
            None,
            "Python 3.12.0",
        );
        assert!(!py.automatic && py.description.contains("설치 패키지가 없어"));
    }

    #[test]
    fn any_installed_dotnet_sdk_satisfies() {
        let check = |version: &str| {
            let r = Requirement {
                tool: Tool::DotNet,
                constraint: crate::version::Constraint::dotnet_sdk(version, None),
                sources: vec!["global.json".into()],
                pin: None,
            };
            let found = Found::Present {
                version: Some(semver::Version::new(9, 0, 100)),
                raw: "8.0.204 [C:\\sdk]\n9.0.100 [C:\\sdk]".into(),
            };
            row(&r, found)
        };
        let ok = check("8.0.200");
        assert!(matches!(ok.state, ToolState::Ok));
        assert_eq!(ok.found.as_deref(), Some("8.0.204"));
        assert!(matches!(check("8.0.100").state, ToolState::Outdated));
    }
}
