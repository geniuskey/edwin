//! Turn a reviewed web demonstration into a portable personal guide.
use super::{MAX_FILE, Source, parse};
use crate::browser::with_scheme;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::Path;

pub const MAX_STEPS: usize = 60;

#[derive(Debug, Serialize, Deserialize)]
pub struct DraftStep {
    pub title: String,
    pub body: String,
    pub selector: String,
    pub path: String,
}

pub fn start_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(&with_scheme(raw.trim())).map_err(|_| "시작 주소를 확인하세요")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("http 또는 https 주소를 입력하세요".into());
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str().len() > 2048
    {
        return Err("계정 정보, ?와 # 뒷부분을 뺀 짧은 시작 주소를 입력하세요".into());
    }
    Ok(url)
}

pub fn save(root: &Path, title: &str, start: &str, steps: &[DraftStep]) -> Result<String, String> {
    let start = start_url(start)?;
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 100 || title.contains(char::is_control) {
        return Err("가이드 이름을 한 줄로 1~100자 입력하세요".into());
    }
    if !(1..=MAX_STEPS).contains(&steps.len()) {
        return Err(format!("단계는 1~{MAX_STEPS}개까지 저장할 수 있습니다"));
    }
    let name = format!("recorded-{}", uuid::Uuid::new_v4().simple());
    let front = serde_yaml_ng::to_string(&json!({
        "name": name,
        "description": format!("{}에서 따라 하는 {}단계 가이드", start.host_str().unwrap(), steps.len()),
        "edwin": {"title": title, "kind":"guide", "category":"내 가이드"}
    })).map_err(|e| e.to_string())?;
    let md = format!("---\n{front}---\n");
    let origin = regex::escape(&start.origin().ascii_serialization());
    let page = format!("^{origin}/");
    let mut output = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        if s.title.trim().is_empty()
            || s.title.chars().count() > 120
            || s.body.trim().is_empty()
            || s.body.chars().count() > 1500
            || s.selector.len() > 512
            || (!s.path.is_empty()
                && (!s.path.starts_with('/') || s.path.contains(['?', '#']) || s.path.len() > 512))
        {
            return Err(format!(
                "{}번째 단계의 제목, 설명, 선택자와 경로를 확인하세요",
                i + 1
            ));
        }
        let mut step = json!({"title":s.title.trim(), "body":s.body.trim(), "page":page});
        if !s.selector.trim().is_empty() {
            step["target"] = json!({"selector":s.selector.trim()});
        }
        // Same-page actions need a manual Next. A change of path is a
        // checkable outcome even when the original document is gone.
        if let Some(next) = steps.get(i + 1)
            && !s.path.is_empty()
            && !next.path.is_empty()
            && next.path != s.path
        {
            step["done"] =
                json!({"url":format!("^{origin}{}(?:[?#]|$)", regex::escape(&next.path))});
        }
        output.push(step);
    }
    let guide = serde_json::to_string_pretty(&json!({"start":start.as_str(), "steps":output}))
        .map_err(|e| e.to_string())?;
    if guide.len() as u64 > MAX_FILE {
        return Err("가이드가 너무 큽니다. 단계나 설명을 줄여 주세요".into());
    }
    // Validate with the same parser as the launcher before creating any files.
    parse(&md, Some(&guide), Source::User, None, vec![], Some(&name)).map_err(|e| e.0)?;
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let dir = root.join(&name);
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    // SKILL.md is the discovery marker. Publish it last.
    let write = || -> std::io::Result<()> {
        fs::write(dir.join("guide.json"), guide)?;
        fs::write(dir.join("SKILL.tmp"), md)?;
        fs::rename(dir.join("SKILL.tmp"), dir.join("SKILL.md"))
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(dir.join("guide.json"));
        let _ = fs::remove_file(dir.join("SKILL.tmp"));
        let _ = fs::remove_dir(dir);
        return Err(format!("가이드를 저장하지 못했습니다. {e}"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(path: &str) -> DraftStep {
        DraftStep {
            title: "버튼 누르기".into(),
            body: "여기를 눌러 보세요".into(),
            selector: "#next".into(),
            path: path.into(),
        }
    }

    #[test]
    fn refuses_credentials_and_private_url_parts() {
        for raw in [
            "file:///x",
            "javascript:alert(1)",
            "https://a:b@example.com",
            "example.com/?token=x",
            "example.com/#secret",
        ] {
            assert!(start_url(raw).is_err(), "{raw}");
        }
        assert_eq!(
            start_url("example.com").unwrap().as_str(),
            "https://example.com/"
        );
    }

    #[test]
    fn saved_folder_loads_as_a_guide_and_never_overwrites() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let title = "첫 가이드: #1 '예시'";
        let start = "https://example.com/";
        let steps = [step("/"), step("/a.b"), step("/a.b")];
        assert!(save(&root, title, start, &[]).is_err());
        assert!(save(&root, title, start, &[step("/?q=secret")]).is_err());
        assert!(!root.exists());
        let id = save(&root, title, start, &steps).unwrap();
        assert_ne!(id, save(&root, title, start, &steps).unwrap());
        let skill = super::super::load_folder(&root.join(&id), Source::User).unwrap();
        assert_eq!(skill.title(), title);
        let g = skill.guide.unwrap();
        assert_eq!(g.steps.len(), 3);
        let done = g.steps[0].done.as_ref().unwrap().url.as_ref().unwrap();
        let re = regex::Regex::new(done).unwrap();
        assert!(re.is_match("https://example.com/a.b?x=1"));
        assert!(!re.is_match("https://example.com/axb"));
        assert!(!re.is_match("https://example.com.evil/a.b"));
        assert!(g.steps[1].done.is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
