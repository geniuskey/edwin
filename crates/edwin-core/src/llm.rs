//! LLM access through any OpenAI-compatible Chat Completions API (OpenAI,
//! Azure OpenAI, company gateways, vLLM, Ollama, LM Studio...).

use crate::intent::{Intent, Interpretation};
use crate::period::Period;
use crate::skill::Skill;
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
    /// Extra headers, sent as they are (see [`resolve_headers`]).
    pub headers: Vec<(String, String)>,
    /// The model accepts images (screenshots in web tasks).
    pub vision: bool,
}

impl LlmConfig {
    pub fn endpoint(&self) -> Result<reqwest::Url, String> {
        self.url("chat/completions")
    }

    /// GET here lists the server's models.
    pub fn models_url(&self) -> Result<reqwest::Url, String> {
        self.url("models")
    }

    /// The base URL with `suffix` appended to its path; any query (Azure's
    /// api-version) is kept. A base that already ends in /chat/completions
    /// is taken as the full chat URL.
    fn url(&self, suffix: &str) -> Result<reqwest::Url, String> {
        let mut url = reqwest::Url::parse(self.base_url.trim())
            .map_err(|e| format!("LLM API 주소가 올바르지 않습니다: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("LLM API 주소는 http 또는 https여야 합니다".into());
        }
        let path = url.path().trim_end_matches('/');
        let base = path.strip_suffix("/chat/completions").unwrap_or(path);
        url.set_path(&format!("{base}/{suffix}"));
        Ok(url)
    }

    /// Adds the API key and the extra headers.
    fn authorize(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(key) = self.api_key.as_deref().filter(|k| !k.is_empty()) {
            let header = if self.key_header.trim().is_empty() {
                "Authorization"
            } else {
                self.key_header.trim()
            };
            let value = if header.eq_ignore_ascii_case("authorization") {
                format!("Bearer {key}")
            } else {
                key.to_string()
            };
            req = req.header(header, value);
        }
        for (name, value) in &self.headers {
            req = req.header(name.as_str(), value.as_str());
        }
        req
    }
}

/// Follow redirects only within the same origin, so the API key and extra
/// headers never reach another server.
pub(crate) fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|a| {
        let same = a
            .previous()
            .last()
            .is_some_and(|p| p.origin() == a.url().origin());
        if same && a.previous().len() <= 10 {
            a.follow()
        } else {
            a.stop()
        }
    })
}

/// A key may go to `url`: https, or http to this machine or the local
/// network (private and link-local addresses, `.local` and single-label names).
pub(crate) fn may_carry_key(url: &reqwest::Url) -> bool {
    use std::net::IpAddr;
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    match url.scheme() {
        "https" => true,
        "http" => match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
            Ok(IpAddr::V6(ip)) => {
                ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
            }
            Err(_) => {
                let name = host.trim_end_matches('.').to_ascii_lowercase();
                !name.is_empty() && (!name.contains('.') || name.ends_with(".local"))
            }
        },
        _ => false,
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

/// Header values ready to send: `${NAME}` expanded when `trusted` (the
/// request goes where the API key may go), else headers that refer to an
/// environment variable are left out.
pub fn resolve_headers(headers: &[(String, String)], trusted: bool) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(_, v)| trusted || !ENV_REF.is_match(v))
        .map(|(n, v)| (n.clone(), expand_env(v)))
        .collect()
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
    let req = http
        .post(url)
        .timeout(timeout)
        .header("content-type", "application/json");
    let resp = cfg
        .authorize(req)
        .json(&body)
        .send()
        .await
        .map_err(send_error)?;
    if resp.status().is_success() {
        return resp.json().await.map_err(|e| {
            ApiError::Transient(format!("응답 해석 실패: {}", e.without_url()), None)
        });
    }
    Err(status_error(resp).await)
}

/// GET /models: the model ids the server offers, sorted.
pub async fn models(http: &reqwest::Client, cfg: &LlmConfig) -> Result<Vec<String>, ApiError> {
    let url = cfg.models_url().map_err(ApiError::Other)?;
    let req = http.get(url).timeout(Duration::from_secs(20));
    let resp = cfg.authorize(req).send().await.map_err(send_error)?;
    if !resp.status().is_success() {
        return Err(status_error(resp).await);
    }
    let v: Value = resp.json().await.map_err(|e| {
        ApiError::Other(format!(
            "모델 목록 응답을 해석할 수 없습니다: {}",
            e.without_url()
        ))
    })?;
    Ok(model_ids(&v))
}

/// `{"data": [{"id": ...}]}` (OpenAI and most servers) or `{"models": [{"name": ...}]}`.
fn model_ids(v: &Value) -> Vec<String> {
    let mut ids: Vec<String> = v["data"]
        .as_array()
        .or(v["models"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().or(m["name"].as_str()).or(m.as_str()))
        .map(str::to_string)
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn send_error(e: reqwest::Error) -> ApiError {
    let detail = if e.is_timeout() {
        "응답 시간 초과".to_string()
    } else {
        e.without_url().to_string()
    };
    ApiError::Transient(detail, None)
}

async fn status_error(resp: reqwest::Response) -> ApiError {
    let status = resp.status();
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
    match status.as_u16() {
        401 | 403 => ApiError::Unauthorized(status.as_u16()),
        408 | 409 | 429 | 500..=599 => {
            ApiError::Transient(format!("{status} {message}"), retry_after)
        }
        _ => ApiError::Other(format!("{status} {message}")),
    }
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
- skill: one of the skills listed below covers the request; set skill to its name. Prefer a skill over the \
  general tasks above when it fits. A skill of kind guide teaches the user to do something themselves, step by \
  step (\"…하는 법 알려줘\", \"가이드\", \"어떻게 해?\", \"튜토리얼\"): choose it only when they want to learn. When they \
  want Edwin to do it for them instead, use web_task.
- unsupported: anything else.

For fields that do not apply to the chosen task, use null for repo_hint, last_days and skill and this_week \
for period.

Reply with only a JSON object: {\"intent\": ..., \"repo_hint\": ..., \"period\": ..., \"last_days\": ..., \
\"skill\": ...}";

#[derive(Deserialize)]
struct Routed {
    intent: String,
    #[serde(default)]
    repo_hint: Option<String>,
    #[serde(default)]
    period: Option<String>,
    #[serde(default)]
    last_days: Option<u32>,
    #[serde(default)]
    skill: Option<String>,
}

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "intent": {"type": "string", "enum": ["dev_setup", "actions_failures", "web_task", "skill", "unsupported"]},
            "repo_hint": {"type": ["string", "null"]},
            "period": {"type": "string", "enum": ["today", "yesterday", "this_week", "last_week", "this_month", "last_days"]},
            "last_days": {"type": ["integer", "null"]},
            "skill": {"type": ["string", "null"]}
        },
        "required": ["intent", "repo_hint", "period", "last_days", "skill"],
        "additionalProperties": false
    })
}

/// "- name (kind): title — description Examples: …"
fn skill_line(s: &Skill) -> String {
    let kind = if s.is_guide() { "guide" } else { "agent" };
    let mut line = format!("- {} ({kind}): {} — {}", s.name, s.title(), s.description);
    if !s.meta.examples.is_empty() {
        line.push_str(&format!(" Examples: {}", s.meta.examples.join(" / ")));
    }
    line.push('\n');
    line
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
    skills: &[&Skill],
) -> anyhow::Result<Interpretation> {
    let mut system = ROUTER.to_string();
    if !skills.is_empty() {
        system.push_str("\n\nSkills:\n");
        for s in skills {
            system.push_str(&skill_line(s));
        }
    }
    let messages = json!([
        {"role": "system", "content": system},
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
        intent: to_intent(routed, skills),
        by: "llm",
    })
}

fn to_intent(r: Routed, skills: &[&Skill]) -> Intent {
    match r.intent.as_str() {
        "skill" | "guide" => match skills.iter().find(|s| Some(&s.name) == r.skill.as_ref()) {
            Some(s) => Intent::Skill {
                name: s.name.clone(),
                title: s.title().to_string(),
                guide: s.is_guide(),
            },
            None => Intent::Unsupported,
        },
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
        assert_eq!(
            cfg("http://localhost:11434/v1/")
                .models_url()
                .unwrap()
                .as_str(),
            "http://localhost:11434/v1/models"
        );
        assert_eq!(
            cfg("https://gw/v1/chat/completions?k=1")
                .models_url()
                .unwrap()
                .as_str(),
            "https://gw/v1/models?k=1"
        );
    }

    #[test]
    fn keys_only_over_https_or_local_network() {
        let ok = |u: &str| may_carry_key(&reqwest::Url::parse(u).unwrap());
        assert!(ok("https://gw.example/v1"));
        assert!(ok("http://localhost:11434/v1"));
        assert!(ok("http://127.0.0.1:1234/v1"));
        assert!(ok("http://[::1]:8000/v1"));
        assert!(ok("http://10.0.0.5/v1"));
        assert!(ok("http://172.16.3.4:8000/v1"));
        assert!(ok("http://169.254.1.1/v1"));
        assert!(ok("http://[fd00::1]/v1"));
        assert!(ok("http://gpu-srv:11434/v1"));
        assert!(ok("http://printer.local/v1"));
        assert!(!ok("http://8.8.8.8/v1"));
        assert!(!ok("http://172.32.0.1/v1"));
        assert!(!ok("http://llm.example.com/v1"));
        assert!(!ok("http://localhost.evil.io/v1"));
        assert!(!ok("ftp://gpu-srv/v1"));
    }

    #[tokio::test]
    async fn does_not_follow_redirects_to_other_origins() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: http://evil.invalid/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        });
        let http = reqwest::Client::builder()
            .redirect(redirect_policy())
            .build()
            .unwrap();
        let resp = http
            .get(format!("http://{addr}/v1/models"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 307);
    }

    #[test]
    fn lists_model_ids() {
        let openai =
            json!({"object": "list", "data": [{"id": "gpt-b"}, {"id": "gpt-a"}, {"id": "gpt-a"}]});
        assert_eq!(model_ids(&openai), vec!["gpt-a", "gpt-b"]);
        let ollama = json!({"models": [{"name": "llama3:8b"}]});
        assert_eq!(model_ids(&ollama), vec!["llama3:8b"]);
        assert!(model_ids(&json!({})).is_empty());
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
        assert_eq!(to_intent(r, &[]), Intent::WebTask);
        let r: Routed = serde_json::from_str(
            r#"{"intent":"actions_failures","period":"last_days","last_days":3}"#,
        )
        .unwrap();
        assert_eq!(
            to_intent(r, &[]),
            Intent::ActionsFailures {
                period: Period::LastDays(3)
            }
        );
        let (skills, _) = crate::skill::catalog(&Default::default());
        let refs: Vec<_> = skills.iter().collect();
        let route = |j: &str| to_intent(serde_json::from_str(j).unwrap(), &refs);
        assert_eq!(
            route(r#"{"intent":"skill","skill":"github-pages"}"#),
            Intent::Skill {
                name: "github-pages".into(),
                title: "GitHub Pages로 웹사이트 게시하기".into(),
                guide: true
            }
        );
        assert_eq!(
            route(r#"{"intent":"skill","skill":"nope"}"#),
            Intent::Unsupported
        );
        assert!(skill_line(&skills[0]).contains("(guide)"));
    }
}
