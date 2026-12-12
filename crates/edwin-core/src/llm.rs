//! LLM access through any OpenAI-compatible Chat Completions API (OpenAI,
//! Azure OpenAI, company gateways, vLLM, Ollama, LM Studio...).

use crate::intent::{Intent, Interpretation};
use crate::period::Period;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::time::Duration;

/// Everything needed to call the API, resolved from settings and secrets.
#[derive(Clone)]
pub struct LlmConfig {
    /// e.g. "https://api.openai.com/v1" or "https://gw.corp/openai/v1?api-version=2024-10-21".
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    /// Header carrying the key: "Authorization" sends "Bearer <key>", any
    /// other name (e.g. "api-key") sends the key as is.
    pub key_header: String,
    /// Extra headers; values may contain ${ENV_VAR}.
    pub headers: Vec<(String, String)>,
    /// The model accepts images (screenshots in web tasks).
    pub vision: bool,
}

impl LlmConfig {
    pub fn endpoint(&self) -> Result<reqwest::Url, String> {
        let mut url = reqwest::Url::parse(self.base_url.trim())
            .map_err(|e| format!("LLM API 주소가 올바르지 않습니다: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("LLM API 주소는 http 또는 https여야 합니다".into());
        }
        // Append to the path and keep any query (Azure's api-version).
        let path = url.path().trim_end_matches('/').to_string();
        if !path.ends_with("/chat/completions") {
            url.set_path(&format!("{path}/chat/completions"));
        }
        Ok(url)
    }
}

static ENV_REF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap());

/// "${NAME}" → the environment variable's value (empty when unset).
pub fn expand_env(value: &str) -> String {
    ENV_REF
        .replace_all(value, |c: &regex::Captures| {
            std::env::var(&c[1]).unwrap_or_default()
        })
        .into_owned()
}

/// "Name: value" lines → header pairs. Blank lines and "#" comments are skipped.
pub fn parse_headers(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = vec![];
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("{}번째 줄: ‘이름: 값’ 형식이어야 합니다", i + 1))?;
        let name = name.trim();
        if name.is_empty() || reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(format!("{}번째 줄: 헤더 이름이 올바르지 않습니다", i + 1));
        }
        out.push((name.to_string(), value.trim().to_string()));
    }
    Ok(out)
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("LLM API가 인증을 거부했습니다 ({0}). API 키와 헤더 설정을 확인하세요.")]
    Unauthorized(u16),
    /// 408, 409, 429, 5xx and network errors: worth retrying.
    #[error("LLM API를 잠시 사용할 수 없습니다: {0}")]
    Transient(String, Option<Duration>),
    #[error("LLM API 오류: {0}")]
    Other(String),
}

/// POST /chat/completions with `body` (the model is filled in). Returns the
/// response JSON.
pub async fn chat(
    http: &reqwest::Client,
    cfg: &LlmConfig,
    mut body: Value,
    timeout: Duration,
) -> Result<Value, ApiError> {
    let url = cfg.endpoint().map_err(ApiError::Other)?;
    body["model"] = json!(cfg.model);
    let mut req = http
        .post(url)
        .timeout(timeout)
        .header("content-type", "application/json");
    if let Some(key) = cfg.api_key.as_deref().filter(|k| !k.is_empty()) {
        let header = if cfg.key_header.trim().is_empty() {
            "Authorization"
        } else {
            cfg.key_header.trim()
        };
        let value = if header.eq_ignore_ascii_case("authorization") {
            format!("Bearer {key}")
        } else {
            key.to_string()
        };
        req = req.header(header, value);
    }
    for (name, value) in &cfg.headers {
        req = req.header(name.as_str(), expand_env(value));
    }
    let resp = req.json(&body).send().await.map_err(|e| {
        let detail = if e.is_timeout() {
            "응답 시간 초과".to_string()
        } else {
            e.to_string()
        };
        ApiError::Transient(detail, None)
    })?;
    let status = resp.status();
    if status.is_success() {
        return resp
            .json()
            .await
            .map_err(|e| ApiError::Transient(format!("응답 해석 실패: {e}"), None));
    }
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_secs);
    let text = resp.text().await.unwrap_or_default();
    let message = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| {
            v["error"]["message"]
                .as_str()
                .or(v["error"].as_str())
                .or(v["message"].as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.chars().take(300).collect());
    Err(match status.as_u16() {
        401 | 403 => ApiError::Unauthorized(status.as_u16()),
        408 | 409 | 429 | 500..=599 => {
            ApiError::Transient(format!("{status} {message}"), retry_after)
        }
        _ => ApiError::Other(format!("{status} {message}")),
    })
}

static THINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<think>.*?</think>").unwrap());

/// The assistant text of a message, without <think> blocks some local models emit.
pub fn message_text(message: &Value) -> String {
    let raw = match &message["content"] {
        Value::String(s) => s.clone(),
        // Some servers return content parts.
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    THINK.replace_all(&raw, "").trim().to_string()
}

/// A short request to check the settings; returns the reply and latency.
pub async fn test(http: &reqwest::Client, cfg: &LlmConfig) -> Result<(String, Duration), ApiError> {
    let started = std::time::Instant::now();
    let v = chat(
        http,
        cfg,
        json!({"messages": [{"role": "user", "content": "Reply with exactly: OK"}]}),
        Duration::from_secs(60),
    )
    .await?;
    let reply = message_text(&v["choices"][0]["message"]);
    Ok((reply.chars().take(80).collect(), started.elapsed()))
}

// ---------------------------------------------------------------------------
// Request routing

const ROUTER: &str = "\
You route requests typed into Edwin, a Windows desktop assistant, to one of the tasks it supports. \
Requests are usually in Korean.

Tasks:
- dev_setup: prepare this PC to build a local repository (check and install required tools, then run the build). \
  Set repo_hint to the repository or project name exactly as the user wrote it, without Korean particles \
  (\"FolderAI를\" -> \"FolderAI\"). Use null when no name is given (\"이 저장소\", \"현재 프로젝트\").
- actions_failures: list failed GitHub Actions runs in the user's repositories. Set period from the request: \
  today, yesterday, this_week, last_week, this_month, or last_days with last_days set to the number of days. \
  When no period is named, use this_week.
- web_task: do something on websites in a web browser: open or sign in to a site, look things up and \
  summarize them, fill in forms, click through pages, post, book, order. Edwin drives a browser for these.
- unsupported: anything else.

For fields that do not apply to the chosen task, use null for repo_hint and last_days and this_week for period.

Reply with only a JSON object: {\"intent\": ..., \"repo_hint\": ..., \"period\": ..., \"last_days\": ...}";

#[derive(Deserialize)]
struct Routed {
    intent: String,
    #[serde(default)]
    repo_hint: Option<String>,
    #[serde(default)]
    period: Option<String>,
    #[serde(default)]
    last_days: Option<u32>,
}

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "intent": {"type": "string", "enum": ["dev_setup", "actions_failures", "web_task", "unsupported"]},
            "repo_hint": {"type": ["string", "null"]},
            "period": {"type": "string", "enum": ["today", "yesterday", "this_week", "last_week", "this_month", "last_days"]},
            "last_days": {"type": ["integer", "null"]}
        },
        "required": ["intent", "repo_hint", "period", "last_days"],
        "additionalProperties": false
    })
}

/// The first JSON object in a reply (tolerates ```json fences and prose).
fn extract_json(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| &text[start..=end])
}

pub async fn interpret(
    http: &reqwest::Client,
    cfg: &LlmConfig,
    text: &str,
) -> anyhow::Result<Interpretation> {
    let messages = json!([
        {"role": "system", "content": ROUTER},
        {"role": "user", "content": text}
    ]);
    let structured = json!({
        "messages": messages,
        "response_format": {
            "type": "json_schema",
            "json_schema": {"name": "route", "strict": true, "schema": schema()}
        }
    });
    let timeout = Duration::from_secs(60);
    // Not every compatible server supports json_schema: retry without it.
    let v = match chat(http, cfg, structured, timeout).await {
        Ok(v) => v,
        Err(ApiError::Other(_)) => chat(http, cfg, json!({"messages": messages}), timeout).await?,
        Err(e) => return Err(e.into()),
    };
    let reply = message_text(&v["choices"][0]["message"]);
    let json_text = extract_json(&reply).ok_or_else(|| {
        anyhow::anyhow!(
            "JSON 응답이 아닙니다: {}",
            reply.chars().take(80).collect::<String>()
        )
    })?;
    let routed: Routed =
        serde_json::from_str(json_text).map_err(|e| anyhow::anyhow!("응답 해석 실패: {e}"))?;
    Ok(Interpretation {
        intent: to_intent(routed),
        by: "llm",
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
            period: match r.period.as_deref() {
                Some("today") => Period::Today,
                Some("yesterday") => Period::Yesterday,
                Some("last_week") => Period::LastWeek,
                Some("this_month") => Period::ThisMonth,
                Some("last_days") => Period::LastDays(r.last_days.unwrap_or(7).clamp(1, 400)),
                _ => Period::ThisWeek,
            },
        },
        "web_task" => Intent::WebTask,
        _ => Intent::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(base: &str) -> LlmConfig {
        LlmConfig {
            base_url: base.into(),
            model: "m".into(),
            api_key: None,
            key_header: "Authorization".into(),
            headers: vec![],
            vision: true,
        }
    }

    #[test]
    fn endpoints() {
        assert_eq!(
            cfg("https://api.openai.com/v1")
                .endpoint()
                .unwrap()
                .as_str(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            cfg("http://localhost:11434/v1/")
                .endpoint()
                .unwrap()
                .as_str(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            cfg("https://x.openai.azure.com/openai/deployments/gpt?api-version=2024-10-21")
                .endpoint()
                .unwrap()
                .as_str(),
            "https://x.openai.azure.com/openai/deployments/gpt/chat/completions?api-version=2024-10-21"
        );
        assert_eq!(
            cfg("https://gw/v1/chat/completions")
                .endpoint()
                .unwrap()
                .as_str(),
            "https://gw/v1/chat/completions"
        );
        assert!(cfg("ftp://x").endpoint().is_err());
    }

    #[test]
    fn headers_and_env() {
        let h = parse_headers("X-Team: edwin\n# comment\n\nX-Token: ${EDWIN_TEST_TOKEN}").unwrap();
        assert_eq!(
            h,
            vec![
                ("X-Team".into(), "edwin".into()),
                ("X-Token".into(), "${EDWIN_TEST_TOKEN}".into())
            ]
        );
        assert!(parse_headers("no colon").is_err());
        assert!(parse_headers("bad name: x").is_err());
        assert_eq!(expand_env("a ${EDWIN_SURELY_UNSET_VAR} b"), "a  b");
        assert_eq!(expand_env("${PATH}"), std::env::var("PATH").unwrap());
    }

    #[test]
    fn parses_replies() {
        assert_eq!(
            message_text(&json!({"content": "<think>hmm</think>\n답"})),
            "답"
        );
        let r: Routed = serde_json::from_str(extract_json("```json\n{\"intent\":\"web_task\",\"repo_hint\":null,\"period\":\"this_week\",\"last_days\":null}\n```").unwrap()).unwrap();
        assert_eq!(to_intent(r), Intent::WebTask);
        let r: Routed = serde_json::from_str(
            r#"{"intent":"actions_failures","period":"last_days","last_days":3}"#,
        )
        .unwrap();
        assert_eq!(
            to_intent(r),
            Intent::ActionsFailures {
                period: Period::LastDays(3)
            }
        );
    }
}
