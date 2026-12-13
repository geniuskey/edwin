//! Minimal Chrome DevTools Protocol client over one WebSocket, with flattened
//! target sessions.

use anyhow::{Result, anyhow, bail};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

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
    /// JavaScript dialogs closed since last taken.
    dialogs: Arc<Mutex<Vec<Dialog>>>,
    /// An action the user approved is running: its confirm dialogs are accepted.
    approved: Arc<AtomicBool>,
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
        let dialogs: Arc<Mutex<Vec<Dialog>>> = Arc::default();
        let approved = Arc::new(AtomicBool::new(false));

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
                    // A dialog blocks the page and every call into it: close it
                    // right away. Leaving a page is allowed; a confirm only
                    // during an action the user approved.
                    if method == "Page.javascriptDialogOpening" {
                        let kind = v["params"]["type"].as_str().unwrap_or("dialog");
                        let accept = match kind {
                            "alert" | "beforeunload" => true,
                            "confirm" => ok.load(Ordering::SeqCst),
                            _ => false,
                        };
                        let mut m = json!({
                            "id": ids.fetch_add(1, Ordering::SeqCst),
                            "method": "Page.handleJavaScriptDialog",
                            "params": {"accept": accept},
                        });
                        if let Some(sid) = v.get("sessionId") {
                            m["sessionId"] = sid.clone();
                        }
                        let _ = out.send(Message::Text(m.to_string().into()));
                        let text: String = v["params"]["message"]
                            .as_str()
                            .unwrap_or_default()
                            .chars()
                            .take(500)
                            .collect();
                        dl.lock().unwrap().push(Dialog {
                            session_id: v["sessionId"].as_str().map(str::to_string),
                            kind: kind.to_string(),
                            text,
                            accepted: accept,
                        });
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
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn take_dialogs(&self) -> Vec<Dialog> {
        std::mem::take(&mut *self.dialogs.lock().unwrap())
    }

    pub fn set_approved(&self, on: bool) {
        self.approved.store(on, Ordering::SeqCst);
    }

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
