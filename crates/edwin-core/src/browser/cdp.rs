//! Minimal Chrome DevTools Protocol client over one WebSocket, with flattened
//! target sessions.

use anyhow::{Result, anyhow, bail};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;
/// Dialogs kept for the next tool result; older ones are only counted.
const KEEP_DIALOGS: usize = 5;

#[derive(Debug, Clone)]
pub struct Event {
    pub method: String,
    pub params: Value,
    pub session_id: Option<String>,
}

/// A JavaScript dialog Edwin closed.
#[derive(Debug, Clone)]
pub struct Dialog {
    pub session_id: Option<String>,
    pub kind: String,
    pub text: String,
    pub accepted: bool,
}

pub struct Cdp {
    tx: mpsc::UnboundedSender<Message>,
    pending: Pending,
    next_id: Arc<AtomicU64>,
    events: broadcast::Sender<Event>,
    closed: Arc<AtomicBool>,
    /// JavaScript dialogs closed since last taken, and how many more were.
    dialogs: Arc<Mutex<(Vec<Dialog>, usize)>>,
    /// An action the user approved is running: its confirm dialogs are accepted.
    approved: Arc<AtomicBool>,
    /// A web task drives the browser: Edwin closes dialogs. Otherwise they
    /// are the user's to answer.
    handling: Arc<AtomicBool>,
    /// Sessions with a dialog left open for the user.
    open: Arc<Mutex<HashSet<String>>>,
}

/// A page can open dialogs in a loop: keep the latest few, count the rest.
fn keep_dialog(kept: &mut (Vec<Dialog>, usize), d: Dialog) {
    if kept.0.len() == KEEP_DIALOGS {
        kept.0.remove(0);
        kept.1 += 1;
    }
    kept.0.push(d);
}

fn answer_dialog(id: u64, session: &str, accept: bool) -> Message {
    let mut m = json!({
        "id": id,
        "method": "Page.handleJavaScriptDialog",
        "params": {"accept": accept},
    });
    if !session.is_empty() {
        m["sessionId"] = json!(session);
    }
    Message::Text(m.to_string().into())
}

impl Cdp {
    pub async fn connect(ws_url: &str) -> Result<Self> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| anyhow!("브라우저 디버깅 포트에 연결할 수 없습니다: {e}"))?;
        let (mut sink, mut stream) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let pending: Pending = Arc::default();
        let (events, _) = broadcast::channel(512);
        let closed = Arc::new(AtomicBool::new(false));
        let next_id = Arc::new(AtomicU64::new(1));
        let dialogs: Arc<Mutex<(Vec<Dialog>, usize)>> = Arc::default();
        let approved = Arc::new(AtomicBool::new(false));
        let handling = Arc::new(AtomicBool::new(false));
        let open: Arc<Mutex<HashSet<String>>> = Arc::default();

        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if sink.send(m).await.is_err() {
                    break;
                }
            }
        });
        let (p, ev, cl) = (pending.clone(), events.clone(), closed.clone());
        let (out, ids, dl, ok) = (
            tx.clone(),
            next_id.clone(),
            dialogs.clone(),
            approved.clone(),
        );
        let (on, left) = (handling.clone(), open.clone());
        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                let Message::Text(text) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    if let Some(tx) = p.lock().unwrap().remove(&id) {
                        let r = match v.get("error") {
                            Some(e) => Err(e
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("CDP error")
                                .to_string()),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = tx.send(r);
                    }
                } else if let Some(method) = v.get("method").and_then(Value::as_str) {
                    let session = v["sessionId"].as_str().unwrap_or_default();
                    // A dialog blocks the page and every call into it: during
                    // a web task close it right away. Leaving a page is
                    // allowed; a confirm only during an action the user approved.
                    if method == "Page.javascriptDialogOpening" {
                        let mut waiting = left.lock().unwrap();
                        if on.load(Ordering::SeqCst) {
                            drop(waiting);
                            let kind = v["params"]["type"].as_str().unwrap_or("dialog");
                            let accept = match kind {
                                "alert" | "beforeunload" => true,
                                "confirm" => ok.load(Ordering::SeqCst),
                                _ => false,
                            };
                            let id = ids.fetch_add(1, Ordering::SeqCst);
                            let _ = out.send(answer_dialog(id, session, accept));
                            let text: String = v["params"]["message"]
                                .as_str()
                                .unwrap_or_default()
                                .chars()
                                .take(500)
                                .collect();
                            keep_dialog(
                                &mut dl.lock().unwrap(),
                                Dialog {
                                    session_id: (!session.is_empty()).then(|| session.to_string()),
                                    kind: kind.to_string(),
                                    text,
                                    accepted: accept,
                                },
                            );
                        } else {
                            waiting.insert(session.to_string());
                        }
                    } else if method == "Page.javascriptDialogClosed" {
                        left.lock().unwrap().remove(session);
                    }
                    if !matches!(
                        method,
                        "Runtime.bindingCalled" | "Target.detachedFromTarget"
                    ) {
                        continue;
                    }
                    let _ = ev.send(Event {
                        method: method.to_string(),
                        params: v.get("params").cloned().unwrap_or(Value::Null),
                        session_id: v
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    });
                }
            }
            cl.store(true, Ordering::SeqCst);
            // Fail everything still waiting.
            for (_, tx) in p.lock().unwrap().drain() {
                let _ = tx.send(Err("브라우저 연결이 끊어졌습니다".into()));
            }
        });
        Ok(Self {
            tx,
            pending,
            next_id,
            events,
            closed,
            dialogs,
            approved,
            handling,
            open,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Dialogs closed since last taken, and how many more were not kept.
    pub fn take_dialogs(&self) -> (Vec<Dialog>, usize) {
        std::mem::take(&mut *self.dialogs.lock().unwrap())
    }

    /// While on, Edwin closes the pages' dialogs; turning it on also closes
    /// the ones left open for the user, which would block every call.
    pub fn set_handling(&self, on: bool) {
        let mut waiting = self.open.lock().unwrap();
        self.handling.store(on, Ordering::SeqCst);
        if on {
            *self.dialogs.lock().unwrap() = Default::default();
            for session in waiting.drain() {
                let id = self.next_id.fetch_add(1, Ordering::SeqCst);
                let _ = self.tx.send(answer_dialog(id, &session, false));
            }
        }
    }

    pub fn set_approved(&self, on: bool) {
        self.approved.store(on, Ordering::SeqCst);
    }

    /// Binding calls and detached sessions.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub async fn call(&self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        self.call_timeout(method, params, session, Duration::from_secs(30))
            .await
    }

    pub async fn call_timeout(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Value> {
        if self.is_closed() {
            bail!("브라우저 연결이 끊어졌습니다");
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        // The reader may have failed the waiting calls just before the insert.
        if self.is_closed() {
            self.pending.lock().unwrap().remove(&id);
            bail!("브라우저 연결이 끊어졌습니다");
        }
        self.tx
            .send(Message::Text(msg.to_string().into()))
            .map_err(|_| anyhow!("브라우저 연결이 끊어졌습니다"))?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(anyhow!("{method}: {e}")),
            Ok(Err(_)) => Err(anyhow!("브라우저 연결이 끊어졌습니다")),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(anyhow!("{method}: 응답 시간 초과"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_latest_dialogs() {
        let mut kept = (vec![], 0);
        for i in 0..12 {
            keep_dialog(
                &mut kept,
                Dialog {
                    session_id: None,
                    kind: "alert".into(),
                    text: i.to_string(),
                    accepted: true,
                },
            );
        }
        assert_eq!(kept.0.len(), KEEP_DIALOGS);
        assert_eq!(kept.1, 12 - KEEP_DIALOGS);
        assert_eq!(kept.0[0].text, "7");
        let m = answer_dialog(3, "s1", false).into_text().unwrap();
        let v: Value = serde_json::from_str(m.as_str()).unwrap();
        assert_eq!(v["sessionId"], "s1");
        assert_eq!(v["params"]["accept"], false);
    }
}
