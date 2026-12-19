//! Record trusted interactions in one new tab. Only reviewed drafts are saved.
use super::{Browser, BrowserManager, cdp::Event};
use crate::skill::recording::{DraftStep, MAX_STEPS, start_url};
use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio_util::sync::CancellationToken;

const SCRIPT: &str = include_str!("recorder.js");
#[cfg(test)]
mod test;

#[derive(Default, Serialize)]
pub struct Recording {
    start: String,
    steps: Vec<DraftStep>,
    notice: String,
}

impl BrowserManager {
    pub async fn record_guide(
        &self,
        preference: &str,
        raw: &str,
        stop: CancellationToken,
    ) -> Result<Recording> {
        let start = start_url(raw).map_err(anyhow::Error::msg)?;
        let mut guard = self
            .try_acquire()
            .ok_or_else(|| anyhow!("다른 웹 작업이 끝나면 다시 시도하세요"))?;
        Self::ensure(&mut guard, preference, &self.profile).await?;
        let browser = guard.as_mut().unwrap();
        let mut draft = Recording {
            start: start.to_string(),
            ..Default::default()
        };
        if stop.is_cancelled() {
            return Ok(draft);
        }
        let tab = browser.execute("new_tab", &json!({})).await;
        if tab.is_error {
            bail!("{}", tab.summary);
        }
        let session = browser.session(None).await?;
        let _ = browser.bring_to_front().await;
        let binding = format!("edwinRecord{}", uuid::Uuid::new_v4().simple());
        let mut events = browser.cdp.subscribe();
        browser
            .cdp
            .call(
                "Runtime.addBinding",
                json!({"name":binding,"executionContextName":"edwin"}),
                Some(&session),
            )
            .await?;
        let origin = start.origin().ascii_serialization();
        let result = tokio::select! {
            _ = stop.cancelled() => Ok(()),
            r = draft.capture(browser,&session,&binding,&origin,&mut events) => r,
        };
        // Stop listening before returning the browser to the next job. A
        // short heartbeat in the page also removes stale controls on disconnect.
        let _ = browser
            .cdp
            .call_timeout(
                "Runtime.removeBinding",
                json!({"name":binding}),
                Some(&session),
                Duration::from_secs(1),
            )
            .await;
        let _ = browser
            .cdp
            .call_timeout(
                "Runtime.disable",
                json!({}),
                Some(&session),
                Duration::from_secs(1),
            )
            .await;
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            browser.eval_isolated("globalThis.__edwinRecorder?.remove()"),
        )
        .await;
        if let Err(e) = result {
            if draft.steps.is_empty() {
                return Err(e);
            }
            draft.notice = e.to_string();
        }
        Ok(draft)
    }
}

impl Recording {
    async fn capture(
        &mut self,
        browser: &mut Browser,
        session: &str,
        binding: &str,
        origin: &str,
        events: &mut broadcast::Receiver<Event>,
    ) -> Result<()> {
        browser
            .cdp
            .call("Runtime.enable", json!({}), Some(session))
            .await?;
        let nav = browser
            .cdp
            .call("Page.navigate", json!({"url":self.start}), Some(session))
            .await?;
        if let Some(err) = nav["errorText"].as_str() {
            bail!("시작 페이지를 열지 못했습니다. {err}");
        }
        let mut paused = false;
        let mut tick = tokio::time::interval(Duration::from_millis(300));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut failures = 0;
        loop {
            let event = tokio::select! {
                event = events.recv() => match event {
                    Ok(e) => e,
                    Err(RecvError::Lagged(_)) => {
                        self.notice = "일부 동작이 녹화되지 않았을 수 있습니다. 단계를 확인하세요".into();
                        continue;
                    }
                    Err(RecvError::Closed) => bail!("브라우저 이벤트 연결이 끊겨 녹화를 끝냈습니다"),
                },
                _ = tick.tick() => {
                    if !browser.is_alive() { bail!("브라우저 연결이 끊겼습니다"); }
                    if self.update_controls(browser, binding, origin, paused).await.is_ok() {
                        failures = 0;
                    } else {
                        failures += 1;
                        if failures >= 20 { bail!("페이지에 녹화 도구를 표시하지 못했습니다"); }
                    }
                    continue;
                }
            };
            if event.method == "Target.detachedFromTarget" && event.params["sessionId"] == session {
                bail!("녹화 탭이 닫혔습니다");
            }
            if event.session_id.as_deref() != Some(session)
                || event.method != "Runtime.bindingCalled"
                || event.params["name"] != binding
            {
                continue;
            }
            let Some(payload) = event.params["payload"].as_str() else {
                continue;
            };
            match payload {
                "\"stop\"" => break,
                "\"pause\"" => paused = true,
                "\"resume\"" => paused = false,
                _ if !paused => {
                    let Ok(step) = serde_json::from_str::<DraftStep>(payload) else {
                        continue;
                    };
                    self.steps.push(step);
                    if self.steps.len() == MAX_STEPS {
                        self.notice = format!("{MAX_STEPS}단계에 도달해 녹화를 마쳤습니다");
                        break;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    // A full navigation recreates the isolated world. On a document swap
    // evaluation can briefly fail, so the caller retries on the next tick.
    async fn update_controls(
        &self,
        browser: &mut Browser,
        binding: &str,
        origin: &str,
        paused: bool,
    ) -> Result<()> {
        let count = self.steps.len();
        let probe = format!(
            "globalThis.__edwinRecorder?.binding === '{binding}' && __edwinRecorder.tick({count},{paused})"
        );
        if browser.eval_isolated(&probe).await? != Value::Bool(true) {
            let args = json!({"binding":binding,"origin":origin,"count":count,"paused":paused});
            browser
                .eval_isolated(&format!("({SCRIPT})({args})"))
                .await?;
        }
        Ok(())
    }
}
