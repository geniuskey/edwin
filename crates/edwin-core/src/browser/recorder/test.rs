//! Optional end-to-end test with an isolated headless Chromium profile.
use super::*;
use crate::browser::{cdp::Cdp, read_port_file};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
#[ignore = "set EDWIN_HEADLESS_SHELL to chrome-headless-shell.exe"]
async fn captures_before_navigation_and_omits_input_values() {
    let exe = std::env::var("EDWIN_HEADLESS_SHELL").unwrap();
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let manager = BrowserManager::new(root.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0; 2048];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<input id=q><input type=password><a id=go href='/next?private=x'>Next</a><button id=finish>OK</button>").await;
            });
        }
    });
    manager.warm(&exe).await.unwrap();
    let client = Cdp::connect(&read_port_file(&root).unwrap()).await.unwrap();
    let stop = CancellationToken::new();
    let driver = async {
        let wait = Duration::from_millis(700);
        let target = loop {
            let targets = client
                .call("Target.getTargets", json!({}), None)
                .await
                .unwrap();
            if let Some(info) = targets["targetInfos"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["url"] == url)
            {
                break info["targetId"].clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let attached = client
            .call(
                "Target.attachToTarget",
                json!({"targetId":target,"flatten":true}),
                None,
            )
            .await
            .unwrap();
        let sid = attached["sessionId"].as_str();
        tokio::time::sleep(wait).await;
        for (selector, text) in [
            ("#q", "sensitive"),
            ("[type=password]", "secret"),
            ("#go", ""),
            ("#finish", ""),
        ] {
            let expr = format!(
                "(()=>{{const r=document.querySelector('{selector}').getBoundingClientRect();return [r.x+3,r.y+3]}})()"
            );
            let pos = client
                .call(
                    "Runtime.evaluate",
                    json!({"expression":expr,"returnByValue":true}),
                    sid,
                )
                .await
                .unwrap();
            let xy = &pos["result"]["value"];
            for ty in ["mousePressed", "mouseReleased"] {
                client
                    .call(
                        "Input.dispatchMouseEvent",
                        json!({"type":ty,"x":xy[0],"y":xy[1],"button":"left","clickCount":1}),
                        sid,
                    )
                    .await
                    .unwrap();
            }
            for c in text.chars() {
                client
                    .call("Input.insertText", json!({"text":c.to_string()}), sid)
                    .await
                    .unwrap();
            }
            if text.is_empty() {
                tokio::time::sleep(wait).await;
            }
        }
        stop.cancel();
    };
    let result = tokio::time::timeout(Duration::from_secs(12), async {
        tokio::join!(manager.record_guide(&exe, &url, stop.clone()), driver)
    })
    .await;
    let replay = match &result {
        Ok((Ok(draft), _)) => replay_last_page(&manager, draft).await,
        _ => Err(anyhow!("recording failed")),
    };
    manager.shutdown().await;
    server.abort();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = std::fs::remove_dir_all(root);
    let draft = result.unwrap().0.unwrap();
    let data = serde_json::to_string(&draft).unwrap();
    assert_eq!(
        draft
            .steps
            .iter()
            .map(|s| s.selector.as_str())
            .collect::<Vec<_>>(),
        ["#q", "#go", "#finish"],
        "{data}"
    );
    assert_eq!(draft.steps[2].path, "/next");
    assert!(!data.contains("sensitive") && !data.contains("secret") && !data.contains("private"));
    let replay = replay.unwrap();
    assert_eq!(replay["removed"], true);
    assert_eq!(replay["link"]["done"], true);
    assert_eq!(replay["last"]["found"], true);
}

async fn replay_last_page(manager: &BrowserManager, draft: &Recording) -> Result<Value> {
    let dir = manager.profile.join("skills");
    let name = crate::skill::recording::save(&dir, "브라우저 테스트", &draft.start, &draft.steps)
        .map_err(anyhow::Error::msg)?;
    let guide = std::fs::read_to_string(dir.join(name).join("guide.json"))?;
    let overlay = include_str!("../../guide/overlay.js");
    let mut guard = manager.try_acquire().unwrap();
    let browser = guard.as_mut().unwrap();
    browser
        .eval_isolated(&format!(
            r#"
        {overlay}
        __edwinGuide.load({{ key: 'test', guide: {guide} }});
        ({{
            removed: !globalThis.__edwinRecorder,
            link: __edwinGuide.tick({{ key: 'test', idx: 1 }}),
            last: __edwinGuide.tick({{ key: 'test', idx: 2 }})
        }})
    "#
        ))
        .await
}
