//! Request interpretation with the Claude API (raw HTTP: Rust has no official
//! Anthropic SDK). Used only when an API key is configured; any failure falls
//! back to the rule-based parser in [`crate::intent`].

use crate::intent::{Intent, Interpretation};
use crate::period::Period;
use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const MODEL: &str = "claude-opus-5-5";

const SYSTEM: &str = "\
You route requests typed into Edwin, a Windows desktop assistant, to one of the tasks it supports. \
Requests are usually in Korean.

Tasks:
- dev_setup: prepare this PC to build a local repository (check and install required tools, then run the build). \
  Set repo_hint to the repository or project name exactly as the user wrote it, without Korean particles \
  (\"FolderAI를\" -> \"FolderAI\"). Use null when no name is given (\"이 저장소\", \"현재 프로젝트\").
- actions_failures: list failed GitHub Actions runs in the user's repositories. Set period from the request: \
  today, yesterday, this_week, last_week, this_month, or last_days with last_days set to the number of days. \
  When no period is named, use this_week.
- unsupported: anything else.

For fields that do not apply to the chosen task, use null for repo_hint and last_days and this_week for period.";

#[derive(Deserialize)]
struct Routed {
    intent: String,
    repo_hint: Option<String>,
    period: String,
    last_days: Option<u32>,
}

#[derive(Deserialize)]
struct ApiResponse {
    stop_reason: Option<String>,
    content: Vec<ContentBlock>,
}

#[derive(Deserialize)]
struct ContentBlock {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
}

fn schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "intent": {"type": "string", "enum": ["dev_setup", "actions_failures", "unsupported"]},
            "repo_hint": {"type": ["string", "null"]},
            "period": {"type": "string", "enum": ["today", "yesterday", "this_week", "last_week", "this_month", "last_days"]},
            "last_days": {"type": ["integer", "null"]}
        },
        "required": ["intent", "repo_hint", "period", "last_days"],
        "additionalProperties": false
    })
}

pub async fn interpret(
    http: &reqwest::Client,
    api_key: &str,
    text: &str,
) -> Result<Interpretation> {
    let body = json!({
        "model": MODEL,
        "max_tokens": 4096,
        // Routing is simple: keep latency down for a hotkey launcher.
        "output_config": {
            "effort": "low",
            "format": {"type": "json_schema", "schema": schema()}
        },
        // On a safety decline, let the API retry on a fallback model.
        "fallbacks": "default",
        "system": SYSTEM,
        "messages": [{"role": "user", "content": text}]
    });
    let resp = http
        .post(API_URL)
        .timeout(Duration::from_secs(25))
        .header("x-api-key", api_key)
        .header("anthropic-version", "2026-10-21")
        .header("anthropic-beta", "server-side-fallback-2026-07-01")
        .json(&body)
        .send()
        .await
        .context("Claude API 호출 실패")?;
    let status = resp.status();
    if !status.is_success() {
        let detail = resp.text().await.unwrap_or_default();
        bail!(
            "Claude API 오류 {status}: {}",
            detail.chars().take(300).collect::<String>()
        );
    }
    let parsed: ApiResponse = resp.json().await.context("Claude API 응답 해석 실패")?;
    if parsed.stop_reason.as_deref() == Some("refusal") {
        bail!("Claude가 요청 해석을 거절했습니다");
    }
    let text: String = parsed
        .content
        .iter()
        .filter(|b| b.kind == "text")
        .filter_map(|b| b.text.as_deref())
        .collect();
    let routed: Routed =
        serde_json::from_str(text.trim()).map_err(|e| anyhow!("구조화 출력 해석 실패: {e}"))?;
    Ok(Interpretation {
        intent: to_intent(routed),
        by: "claude",
    })
}

fn to_intent(r: Routed) -> Intent {
    match r.intent.as_str() {
        "dev_setup" => Intent::DevSetup {
            repo_hint: r
                .repo_hint
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        },
        "actions_failures" => Intent::ActionsFailures {
            period: match r.period.as_str() {
                "today" => Period::Today,
                "yesterday" => Period::Yesterday,
                "last_week" => Period::LastWeek,
                "this_month" => Period::ThisMonth,
                "last_days" => Period::LastDays(r.last_days.unwrap_or(7).clamp(1, 400)),
                _ => Period::ThisWeek,
            },
        },
        _ => Intent::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_structured_output() {
        let r: Routed = serde_json::from_str(
            r#"{"intent":"actions_failures","repo_hint":null,"period":"last_days","last_days":3}"#,
        )
        .unwrap();
        assert_eq!(
            to_intent(r),
            Intent::ActionsFailures {
                period: Period::LastDays(3)
            }
        );
        let r: Routed = serde_json::from_str(
            r#"{"intent":"dev_setup","repo_hint":"FolderAI","period":"this_week","last_days":null}"#,
        )
        .unwrap();
        assert_eq!(
            to_intent(r),
            Intent::DevSetup {
                repo_hint: Some("FolderAI".into())
            }
        );
    }
}
