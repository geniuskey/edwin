//! Desktop guides: the same step-by-step tour as in the browser, drawn by
//! the app over Windows itself. Edwin points at the taskbar, Start, a
//! terminal; the user does every action and Edwin notices when it is done.

use crate::guide::Guide;
use crate::guide::desktop::{self, Probe};
use crate::jobs::{JobCtx, JobError, JobResultT};
use crate::model::*;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

const TICK: Duration = Duration::from_millis(300);
const CELEBRATE: Duration = Duration::from_millis(1300);

fn step_id(i: usize) -> String {
    format!("guide-{i}")
}

pub async fn run(jc: &JobCtx, guide: Guide) -> JobResultT<String> {
    if !cfg!(windows) {
        return Err(JobError::Failed(
            "이 가이드는 Windows에서만 쓸 수 있습니다".into(),
        ));
    }
    jc.update(|j| {
        j.task = format!(
            "Windows 화면 위에서 ‘{}’ 가이드를 한 단계씩 안내합니다",
            guide.title
        );
        j.target = Some("이 PC · Windows".into());
    });
    for (i, s) in guide.steps.iter().enumerate() {
        jc.add_step(Step::new(step_id(i), s.title.clone(), StepKind::Read));
    }
    let mut events = jc.guide_events();
    let mut state = vec![StepStatus::Pending; guide.steps.len()];
    let outcome = tour(jc, &guide, &mut state, &mut events).await;
    jc.show_desktop_guide(None);
    let count = |x: StepStatus| state.iter().filter(|s| **s == x).count();
    let report = GuideReport {
        guide_id: guide.id.clone(),
        title: guide.title.clone(),
        total: guide.steps.len(),
        completed: count(StepStatus::Done),
        skipped: count(StepStatus::Skipped),
        finished: outcome.is_ok(),
    };
    jc.update(|j| j.result = Some(JobResult::Guide(report)));
    outcome
}

async fn probe(jc: &JobCtx, guide: &Guide, idx: usize, check_skip: bool) -> JobResultT<Probe> {
    let step = guide.steps[idx].clone();
    let task = tokio::task::spawn_blocking(move || desktop::probe(&step, check_skip));
    tokio::select! {
        p = task => Ok(p.unwrap_or_default()),
        _ = jc.cancel.cancelled() => Err(JobError::Cancelled),
    }
}

async fn tour(
    jc: &JobCtx,
    guide: &Guide,
    state: &mut [StepStatus],
    events: &mut mpsc::UnboundedReceiver<String>,
) -> JobResultT<String> {
    let last = guide.steps.len() - 1;
    let mut idx = 0usize;
    let mut entered = true;
    let mut celebrate_until: Option<Instant> = None;
    let mut pending: Vec<String> = vec![];
    let mut shown: Option<DesktopGuideView> = None;
    let mut seen = Probe::default();
    let mut avoid: Option<ScreenRect> = None;
    // Back on a step whose condition already holds: wait for it to stop
    // holding before it counts again, so Previous doesn't bounce forward.
    let mut armed = true;

    loop {
        jc.check_cancel()?;
        let first_look = entered;
        if entered {
            entered = false;
            jc.step(&step_id(idx), |s| {
                s.status = StepStatus::Running;
                s.detail = Some("진행 중".into());
            });
        }
        while let Ok(ev) = events.try_recv() {
            pending.push(ev);
        }

        if let Some(until) = celebrate_until {
            pending.clear();
            if Instant::now() >= until {
                celebrate_until = None;
                if idx == last {
                    break;
                }
                idx += 1;
                entered = true;
                armed = true;
                continue;
            }
        } else {
            seen = probe(jc, guide, idx, first_look).await?;
            let mut advance: Option<(StepStatus, &str)> = None;
            if seen.skip && idx != last && armed {
                advance = Some((StepStatus::Skipped, "이미 되어 있어 건너뜀"));
            }
            for ev in std::mem::take(&mut pending) {
                match ev.as_str() {
                    "close" => {
                        let done = state.iter().filter(|s| **s == StepStatus::Done).count();
                        jc.update(|j| {
                            j.summary = Some(format!(
                                "가이드를 중간에 끝냈습니다 ({}/{} 단계)",
                                done,
                                guide.steps.len()
                            ))
                        });
                        return Err(JobError::Cancelled);
                    }
                    "next" if idx < last => {
                        advance = Some(if guide.steps[idx].done.is_some() {
                            (StepStatus::Skipped, "건너뜀")
                        } else {
                            (StepStatus::Done, "확인함")
                        });
                    }
                    "finish" if idx == last => {
                        state[idx] = StepStatus::Done;
                        jc.end_step(&step_id(idx), StepStatus::Done, "완료");
                        celebrate_until = Some(Instant::now() + CELEBRATE * 2);
                    }
                    "prev" if idx > 0 => {
                        state[idx] = StepStatus::Pending;
                        jc.step(&step_id(idx), |s| {
                            s.status = StepStatus::Pending;
                            s.detail = None;
                        });
                        idx -= 1;
                        state[idx] = StepStatus::Pending;
                        entered = true;
                        armed = false;
                    }
                    "open" => {
                        if let Some(name) = guide.steps[idx].open.clone() {
                            let opened =
                                tokio::task::spawn_blocking(move || desktop::launch(&name)).await;
                            if let Ok(Err(e)) = opened {
                                jc.step(&step_id(idx), |s| s.detail = Some(e));
                            }
                        }
                    }
                    _ => {}
                }
            }
            if entered {
                continue;
            }
            if celebrate_until.is_none() {
                if !seen.done {
                    armed = true;
                }
                if advance.is_none() && seen.done && armed {
                    state[idx] = StepStatus::Done;
                    jc.end_step(&step_id(idx), StepStatus::Done, "완료");
                    celebrate_until = Some(Instant::now() + CELEBRATE);
                } else if let Some((status, detail)) = advance {
                    state[idx] = status;
                    jc.end_step(&step_id(idx), status, detail);
                    idx += 1;
                    entered = true;
                    armed = true;
                    continue;
                }
            }
        }

        // The window in use, so the bubble stays beside it; Edwin's own
        // bubble in front keeps the last one.
        avoid = seen.front.or(avoid);
        let step = &guide.steps[idx];
        let view = DesktopGuideView {
            job_id: jc.id.clone(),
            guide_title: guide.title.clone(),
            idx,
            total: guide.steps.len(),
            title: step.title.clone(),
            body: step.body.clone(),
            tip: step.tip.clone(),
            code: step.code.clone(),
            open_label: step
                .open
                .as_deref()
                .and_then(desktop::launcher)
                .map(|l| l.0.to_string()),
            manual: step.done.is_none(),
            last: idx == last,
            celebrate: celebrate_until.is_some(),
            highlight: seen.highlight,
            avoid: seen.highlight.or(avoid),
        };
        if shown.as_ref() != Some(&view) {
            jc.show_desktop_guide(Some(&view));
            shown = Some(view);
        }

        tokio::select! {
            _ = tokio::time::sleep(TICK) => {}
            ev = events.recv(), if !events.is_closed() => pending.extend(ev),
            _ = jc.cancel.cancelled() => return Err(JobError::Cancelled),
        }
    }

    Ok(format!("‘{}’ 가이드를 끝까지 마쳤습니다", guide.title))
}
