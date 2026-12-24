//! Run one Edwin request from the terminal, answering prompts on stdin.
//!
//!   cargo run -p edwin-core --example cli -- "이번 주에 실패한 Actions를 모아줘"
//!
//! Secrets come from the environment only (GITHUB_TOKEN, ANTHROPIC_API_KEY)
//! or `gh auth token`; nothing is written to the credential store.

use edwin_core::model::*;
use edwin_core::settings::{MemoryStore, Secret, Settings};
use edwin_core::{Context, EventSink, JobManager};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

struct Printer {
    seen: Mutex<std::collections::HashMap<String, (StepStatus, Option<String>)>>,
    tx: mpsc::UnboundedSender<Job>,
}

impl EventSink for Printer {
    fn job_updated(&self, job: &Job, previous: JobStatus) {
        let mut seen = self.seen.lock().unwrap();
        for s in &job.steps {
            let now = (s.status, s.detail.clone());
            if seen.get(&s.id) != Some(&now) {
                println!(
                    "  [{:?}] {} {}",
                    s.status,
                    s.title,
                    s.detail.as_deref().unwrap_or("")
                );
                seen.insert(s.id.clone(), now);
            }
        }
        if job.status != previous || job.prompt.is_some() || job.status.is_finished() {
            let _ = self.tx.send(job.clone());
        }
    }
}

fn ask(q: &str) -> String {
    print!("{q} ");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok();
    line.trim().to_string()
}

#[tokio::main]
async fn main() {
    let request = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if request.is_empty() {
        eprintln!("사용법: cli <요청>");
        std::process::exit(2);
    }
    let mut settings = Settings::default();
    if let Ok(roots) = std::env::var("EDWIN_ROOTS") {
        settings.scan_roots = roots.split(':').map(str::to_string).collect();
    }
    let log_dir = std::env::temp_dir().join("edwin-cli-logs");
    // LLM: OPENAI_BASE_URL, EDWIN_LLM_MODEL and OPENAI_API_KEY are read by
    // Context; headers ("Name: value" lines) and vision come from here.
    if let Ok(h) = std::env::var("EDWIN_LLM_HEADERS") {
        settings.llm.headers = h.replace("\\n", "\n");
    }
    if let Ok(v) = std::env::var("EDWIN_LLM_KEY_HEADER") {
        settings.llm.api_key_header = v;
    }
    settings.llm.vision = std::env::var("EDWIN_LLM_VISION").map_or(true, |v| v != "0");
    settings.web_writes = std::env::var("EDWIN_WEB_WRITES").is_ok_and(|v| v == "1");
    if let Ok(b) = std::env::var("EDWIN_BROWSER") {
        settings.browser = b;
    }
    let mut ctx = Context::new(settings, None, Arc::new(MemoryStore::default()), log_dir);
    if let Ok(p) = std::env::var("EDWIN_BROWSER_PROFILE") {
        ctx = ctx.with_browser_profile(p.into());
    }
    let ctx = Arc::new(ctx);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let jobs = JobManager::new(
        ctx,
        Arc::new(Printer {
            seen: Mutex::default(),
            tx,
        }),
    );
    let id = jobs.submit(&request);

    let mut answered_prompt = false;
    while let Some(job) = rx.recv().await {
        if job.prompt.is_none() {
            answered_prompt = false;
        }
        if let (Some(p), false) = (&job.prompt, answered_prompt) {
            answered_prompt = true;
            println!(
                "\n작업: {}\n대상: {}",
                job.task,
                job.target.as_deref().unwrap_or("-")
            );
            let resp = match p {
                Prompt::SelectRepo {
                    message,
                    candidates,
                } => {
                    println!("{message}");
                    for (i, c) in candidates.iter().enumerate() {
                        println!("  {}) {} {} ({})", i + 1, c.name, c.path, c.reason);
                    }
                    let a = ask("번호 또는 경로 (빈 줄 = 취소):");
                    if a.is_empty() {
                        jobs.cancel(&id);
                        continue;
                    }
                    let path = a
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| candidates.get(n - 1))
                        .map(|c| c.path.clone())
                        .unwrap_or(a);
                    Response::SelectRepo { path }
                }
                Prompt::Approve { message, changes } => {
                    println!("{message}");
                    for c in changes {
                        println!(
                            "  - [{}] {} {} — {}",
                            c.id, c.action, c.target, c.description
                        );
                        for cmd in &c.commands {
                            println!("      $ {cmd}");
                        }
                    }
                    let a = ask("승인할 id (쉼표 구분, all = 전부, 빈 줄 = 거절):");
                    if a.is_empty() {
                        Response::Approve {
                            approved: false,
                            change_ids: vec![],
                        }
                    } else if a == "all" {
                        Response::Approve {
                            approved: true,
                            change_ids: changes.iter().map(|c| c.id.clone()).collect(),
                        }
                    } else {
                        Response::Approve {
                            approved: true,
                            change_ids: a.split(',').map(|s| s.trim().to_string()).collect(),
                        }
                    }
                }
                Prompt::LlmSetup { message } => {
                    println!("{message}");
                    println!("(OPENAI_BASE_URL, EDWIN_LLM_MODEL 환경 변수로 설정합니다)");
                    let k = ask("API 키 (빈 줄 = 취소):");
                    if k.is_empty() {
                        jobs.cancel(&id);
                        continue;
                    }
                    let _ = jobs.context().secrets.set(Secret::LlmApiKey, &k);
                    Response::Retry
                }
                Prompt::Ask { question, login } => {
                    println!(
                        "\n❓ {question}{}",
                        if *login {
                            "\n   (Edwin 브라우저 창에서 직접 로그인하세요)"
                        } else {
                            ""
                        }
                    );
                    Response::Answer { text: ask("답:") }
                }
                Prompt::ConfirmAction {
                    message,
                    action,
                    url,
                    ..
                } => {
                    println!("\n⚠ {message}\n   동작: {action}\n   페이지: {url}");
                    match ask("실행할까요? y = 예, a = 이 사이트는 계속 허용, n = 아니오:").as_str()
                    {
                        "y" => Response::ConfirmAction {
                            approved: true,
                            allow_site: false,
                        },
                        "a" => Response::ConfirmAction {
                            approved: true,
                            allow_site: true,
                        },
                        _ => Response::ConfirmAction {
                            approved: false,
                            allow_site: false,
                        },
                    }
                }
                Prompt::ConnectGitHub { message } => {
                    println!("{message}");
                    if !ask("GITHUB_TOKEN을 설정하거나 gh auth login 후 Enter (q = 취소):")
                        .is_empty()
                    {
                        jobs.cancel(&id);
                        continue;
                    }
                    Response::Retry
                }
            };
            if let Err(e) = jobs.respond(&id, resp) {
                eprintln!("응답 실패: {e}");
            }
        }
        if job.status.is_finished() {
            println!(
                "\n== {:?}: {}",
                job.status,
                job.summary.as_deref().unwrap_or("")
            );
            if !job.applied_changes.is_empty() {
                println!("적용된 변경:");
                for c in &job.applied_changes {
                    println!("  - {} ({})", c.description, c.target);
                }
            }
            match &job.result {
                Some(JobResult::ActionsFailures(r)) => {
                    println!(
                        "@{} · {} · 저장소 {}개 확인 · 읽기 불가 {}개",
                        r.account,
                        r.period_label,
                        r.repos_checked,
                        r.repos_skipped.len()
                    );
                    for f in &r.failures {
                        println!(
                            "  {} | {} #{} | {} | {}",
                            f.repo,
                            f.workflow,
                            f.run_number,
                            f.created_at.format("%m-%d %H:%M"),
                            f.url
                        );
                    }
                }
                Some(JobResult::Setup(r)) => {
                    for t in &r.tools {
                        println!(
                            "  {:<28} 필요 {:<20} 설치됨 {:<12} {:?}",
                            t.name,
                            t.required.as_deref().unwrap_or("-"),
                            t.found.as_deref().unwrap_or("-"),
                            t.state
                        );
                    }
                    if let Some(b) = &r.build {
                        println!(
                            "  빌드 성공: {} {}",
                            b.success,
                            b.failed_command.as_deref().unwrap_or("")
                        );
                        if let Some(x) = &b.error_excerpt {
                            println!("{x}");
                        }
                    }
                }
                Some(JobResult::Guide(r)) => {
                    println!(
                        "{} · {}/{} 단계 완료 · 건너뜀 {}",
                        r.title, r.completed, r.total, r.skipped
                    );
                }
                Some(JobResult::Browser(r)) => {
                    println!(
                        "{} · 요청 {}회 · 동작 {}회 · 사이트 {:?} · 토큰 입력 {} (캐시 {}) / 출력 {}",
                        r.model,
                        r.turns,
                        r.actions,
                        r.sites,
                        r.usage.input,
                        r.usage.cache_read,
                        r.usage.output
                    );
                    if let Some(a) = &r.answer {
                        println!("\n{a}");
                    }
                }
                None => {}
            }
            break;
        }
    }
}
