//! Guided tours: Edwin opens its browser at the guide's first page and shows
//! one step at a time on the page itself. The user does every action; Edwin
//! only points, explains and notices when a step is done.

use crate::browser::Browser;
use crate::guide::Guide;
use crate::jobs::{JobCtx, JobError, JobResultT};
use crate::model::*;
use base64::Engine as _;
use serde_json::{Map, Value, json};
use std::time::Duration;

const OVERLAY_JS: &str = include_str!("guide/overlay.js");
const LOGO: &[u8] = include_bytes!("../../../ui/logo.png");
const TICK: Duration = Duration::from_millis(350);
/// How long the "잘했어요!" card stays before the next step.
const CELEBRATE: Duration = Duration::from_millis(1300);

fn step_id(i: usize) -> String {
    format!("guide-{i}")
}

/// Leave the sign-in form and identity provider to the user. The login
/// step needs the signed-in GitHub page, not the intermediate redirects.
fn github_sign_in(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    match url.host_str() {
        Some("accounts.google.com" | "appleid.apple.com" | "account.apple.com") => true,
        Some("github.com") => matches!(
            url.path_segments().and_then(|mut parts| parts.next()),
            Some("login" | "session" | "sessions" | "signup")
        ),
        _ => false,
    }
}

/// Replace `{name}` with captured values, percent-encoded; None while one
/// is missing.
fn fill(template: &str, vars: &Map<String, Value>) -> Option<String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        let key = &rest[start + 1..start + len];
        for b in vars.get(key)?.as_str()?.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// The page a step's `goto` leads to, only on the host the guide starts on.
fn goto_url(template: &str, vars: &Map<String, Value>, start: &str) -> Option<String> {
    let url = reqwest::Url::parse(&fill(template, vars)?).ok()?;
    let start = reqwest::Url::parse(start).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str() == start.host_str())
        .then(|| url.to_string())
}

pub async fn run(jc: &JobCtx, guide: Guide) -> JobResultT<String> {
    jc.update(|j| {
        j.task = format!(
            "Edwin 브라우저에서 ‘{}’ 가이드를 한 단계씩 안내합니다",
            guide.title
        );
        j.target = Some(format!("브라우저 · {}", guide.site));
    });
    jc.start_step("browser", "브라우저 준비", StepKind::Read);
    let manager = &jc.ctx().browser;
    let preference = jc.ctx().settings().browser;
    if manager.try_acquire().is_none() {
        jc.step("browser", |s| {
            s.detail = Some("다른 웹 작업이 끝나기를 기다리는 중".into())
        });
    }
    let mut guard = tokio::select! {
        g = manager.acquire(&preference) => g.map_err(|e| JobError::Failed(e.to_string()))?,
        _ = jc.cancel.cancelled() => return Err(JobError::Cancelled),
    };
    let browser = guard.as_mut().expect("browser launched");
    let nav = browser
        .execute("navigate", &json!({"url": guide.start}))
        .await;
    if nav.is_error {
        return Err(JobError::Failed(format!(
            "{}을(를) 열지 못했습니다: {}",
            guide.start, nav.summary
        )));
    }
    let _ = browser.bring_to_front().await;
    jc.end_step("browser", StepStatus::Done, guide.start.clone());
    for (i, s) in guide.steps.iter().enumerate() {
        jc.add_step(Step::new(step_id(i), s.title.clone(), StepKind::Read));
    }

    let mut state = vec![StepStatus::Pending; guide.steps.len()];
    let outcome = tour(jc, browser, &guide, &mut state).await;
    let _ = browser
        .eval_isolated("globalThis.__edwinGuide && __edwinGuide.remove()")
        .await;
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

async fn tour(
    jc: &JobCtx,
    browser: &mut Browser,
    guide: &Guide,
    state: &mut [StepStatus],
) -> JobResultT<String> {
    let key = uuid::Uuid::new_v4().to_string();
    let load = format!(
        "{OVERLAY_JS};__edwinGuide.load({});",
        json!({
            "key": key,
            "guide": guide,
            "logo": format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(LOGO)),
        })
    );
    let last = guide.steps.len() - 1;
    let mut idx = 0usize;
    let mut entered = true;
    let mut vars = Map::new();
    let mut celebrate_until: Option<tokio::time::Instant> = None;
    let mut first_look = true;
    // Back on a step whose condition already holds: wait for it to stop
    // holding before it counts again, so Previous doesn't bounce forward.
    let mut armed = true;

    loop {
        jc.check_cancel()?;
        if !browser.is_alive() || !or_cancel(jc, browser.has_pages()).await? {
            jc.update(|j| j.summary = Some("브라우저 창이 닫혀 가이드를 끝냈습니다".into()));
            return Err(JobError::Cancelled);
        }
        if entered {
            entered = false;
            first_look = true;
            jc.step(&step_id(idx), |s| {
                s.status = StepStatus::Running;
                s.detail = Some("진행 중".into());
            });
        }
        if let Ok(Some(previous)) = or_cancel(jc, browser.follow_visible_tab()).await? {
            let _ = or_cancel(
                jc,
                browser.eval_isolated_in(
                    &previous,
                    "globalThis.__edwinGuide && __edwinGuide.remove()",
                ),
            )
            .await?;
        }

        // follow_visible_tab refreshed the URL. Wait without putting a
        // bubble over the sign-in buttons or inspecting the form.
        if jc
            .ctx()
            .edition()
            .is_some_and(|e| !e.allows_url(&browser.current_url()))
        {
            return Err(JobError::Failed(
                "조직에서 허용하지 않은 사이트로 이동했습니다".into(),
            ));
        }
        if guide.site == "github.com" && github_sign_in(&browser.current_url()) {
            or_cancel(jc, tokio::time::sleep(TICK)).await?;
            continue;
        }

        let celebrating = celebrate_until.is_some();
        let tick = json!({"key": key, "idx": idx, "vars": vars, "celebrate": celebrating});
        let expr =
            format!("globalThis.__edwinGuide ? __edwinGuide.tick({tick}) : ({{needLoad: true}})");
        let mut r = or_cancel(jc, browser.eval_isolated(&expr))
            .await?
            .unwrap_or(Value::Null);
        if r["needLoad"] == true {
            r = or_cancel(
                jc,
                browser.eval_isolated(&format!("{load}__edwinGuide.tick({tick})")),
            )
            .await?
            .unwrap_or(Value::Null);
        }
        if let Some(v) = r["vars"].as_object() {
            for (k, val) in v {
                if val.as_str().is_some_and(|s| !s.is_empty()) {
                    vars.insert(k.clone(), val.clone());
                }
            }
        }

        // Finish the celebration, then move on.
        if let Some(until) = celebrate_until {
            if tokio::time::Instant::now() >= until {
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
            let mut advance: Option<(StepStatus, &str)> = None;
            // Skip only on a page that answered: the check needs the page.
            if first_look && !r.is_null() {
                first_look = false;
                if r["skip"] == true && idx != last && armed {
                    advance = Some((StepStatus::Skipped, "이미 되어 있어 건너뜀"));
                }
            }
            for ev in r["events"].as_array().into_iter().flatten() {
                match ev.as_str().unwrap_or_default() {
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
                    "finish" => {
                        state[idx] = StepStatus::Done;
                        jc.end_step(&step_id(idx), StepStatus::Done, "완료");
                        celebrate_until = Some(tokio::time::Instant::now() + CELEBRATE * 2);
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
                    "goto" => {
                        if let Some(url) = guide.steps[idx]
                            .goto
                            .as_deref()
                            .and_then(|u| goto_url(u, &vars, &guide.start))
                        {
                            or_cancel(jc, browser.execute("navigate", &json!({"url": url})))
                                .await?;
                        }
                    }
                    _ => {}
                }
            }
            if entered || celebrate_until.is_some() {
                continue;
            }
            if r["done"] == false {
                armed = true;
            }
            if advance.is_none() && r["done"] == true && armed {
                state[idx] = StepStatus::Done;
                jc.end_step(&step_id(idx), StepStatus::Done, "완료");
                celebrate_until = Some(tokio::time::Instant::now() + CELEBRATE);
                continue;
            }
            if let Some((status, detail)) = advance {
                state[idx] = status;
                jc.end_step(&step_id(idx), status, detail);
                idx += 1;
                entered = true;
                armed = true;
                continue;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(TICK) => {}
            _ = jc.cancel.cancelled() => return Err(JobError::Cancelled),
        }
    }

    Ok(format!("‘{}’ 가이드를 끝까지 마쳤습니다", guide.title))
}

async fn or_cancel<T>(jc: &JobCtx, f: impl Future<Output = T>) -> JobResultT<T> {
    tokio::select! {
        v = f => Ok(v),
        _ = jc.cancel.cancelled() => Err(JobError::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_github_sign_in_pages_alone_until_return() {
        for url in [
            "https://github.com/login?return_to=%2Fnew",
            "https://github.com/sessions/social/google/initiate",
            "https://accounts.google.com/v3/signin/identifier",
            "https://github.com/sessions/two-factor/app",
        ] {
            assert!(github_sign_in(url), "{url}");
        }
        for url in [
            "https://github.com/",
            "https://github.com/new",
            "https://github.com/octocat/login",
            "https://github.com/octocat/site/settings/pages",
            "https://octocat.github.io/login",
        ] {
            assert!(!github_sign_in(url), "{url}");
        }
    }

    #[test]
    fn fills_templates() {
        let mut v = Map::new();
        v.insert("owner".into(), json!("me"));
        v.insert("repo".into(), json!("site"));
        assert_eq!(
            fill("https://github.com/{owner}/{repo}/settings", &v).as_deref(),
            Some("https://github.com/me/site/settings")
        );
        assert_eq!(fill("https://x/{missing}", &v), None);
        assert_eq!(fill("no vars", &v).as_deref(), Some("no vars"));
    }

    #[test]
    fn goto_stays_on_the_guide_host() {
        let start = "https://github.com/";
        let mut v = Map::new();
        v.insert("owner".into(), json!("me"));
        v.insert("repo".into(), json!("../../x?y=1#z"));
        assert_eq!(
            goto_url("https://github.com/{owner}/{repo}/settings", &v, start).as_deref(),
            Some("https://github.com/me/..%2F..%2Fx%3Fy%3D1%23z/settings")
        );
        v.insert("owner".into(), json!("evil.example"));
        assert_eq!(goto_url("https://{owner}/x", &v, start), None);
        assert_eq!(goto_url("https://evil.example/", &v, start), None);
        assert_eq!(goto_url("javascript:alert(1)", &v, start), None);
    }
}
