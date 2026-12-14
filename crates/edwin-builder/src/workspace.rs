//! Editable organization folders. The GUI only writes the selected leaf.
use crate::{
    installer,
    resolve::{check_path, read_package, resolve_draft, validate_id},
};
use anyhow::{Context, Result, ensure};
use edwin_core::edition::Bundle;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub fn edition_dir(root: &Path, id: &str) -> Result<PathBuf> {
    validate_id(id)?;
    let dir = root.join(id);
    check_path(&dir)?;
    Ok(dir)
}

fn source(root: &Path, id: &str) -> Result<String> {
    let path = edition_dir(root, id)?.join("edition.yaml");
    check_path(&path)?;
    Ok(fs::read_to_string(&path)?)
}

fn draft(source: &str) -> Result<Value> {
    let mut value: Value = serde_yaml_ng::from_str(source)?;
    ensure!(value.is_object(), "edition.yaml 형식을 확인하세요");
    if let Some(policy) = value.get_mut("policy").and_then(Value::as_object_mut)
        && let Some(v) = policy.remove("allowExternalLLM")
    {
        ensure!(
            !policy.contains_key("allowExternalLlm"),
            "allowExternalLlm이 중복되었습니다"
        );
        policy.insert("allowExternalLlm".into(), v);
    }
    for key in ["extends", "skills", "overrides"] {
        if let Some(v) = value.get(key) {
            ensure!(
                v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
                "{key}은 문자열 목록이어야 합니다"
            );
        }
    }
    Ok(value)
}

pub fn list(root: &Path) -> Result<Value> {
    let mut items = vec![];
    for entry in fs::read_dir(root).with_context(|| root.display().to_string())? {
        let entry = entry?;
        let id = entry.file_name().to_string_lossy().to_string();
        if !entry.file_type()?.is_dir() || !entry.path().join("edition.yaml").is_file() {
            continue;
        }
        match source(root, &id).and_then(|s| draft(&s)) {
            Ok(m) => items.push(
                json!({"id":id,"name":m["name"],"parents":m["extends"],"version":m["version"]}),
            ),
            Err(e) => items.push(json!({"id":id,"error":format!("{e:#}")})),
        }
    }
    items.sort_by_key(|v| v["id"].as_str().unwrap_or_default().to_string());
    Ok(json!({"path":root,"items":items}))
}

pub fn read(root: &Path, id: &str) -> Result<Value> {
    let original = source(root, id)?;
    let config = draft(&original)?;
    let dir = edition_dir(root, id)?.join("skills");
    let mut local = vec![];
    if dir.try_exists()? {
        check_path(&dir)?;
        for item in fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            if !item.file_type()?.is_dir() || !path.join("SKILL.md").is_file() {
                continue;
            }
            let name = item.file_name().to_string_lossy().to_string();
            let info = match read_package(&path, id, &name) {
                Ok((_, s)) => json!({
                    "name":name,"title":s.title(),"description":s.description,
                    "guide":s.is_guide(),"version":s.meta.version
                }),
                Err(e) => json!({"name":name,"error":format!("{e:#}")}),
            };
            local.push(info);
        }
    }
    local.sort_by_key(|v| v["name"].as_str().unwrap_or_default().to_string());
    Ok(json!({"config":config,"original":original,"local":local}))
}

pub fn resolve(root: &Path, id: &str, config: &Value) -> Result<Bundle> {
    let yaml = serde_yaml_ng::to_string(config)?;
    resolve_draft(root, id, Some(&yaml))
}

pub fn preview(root: &Path, id: &str, config: &Value) -> Result<Value> {
    let bundle = resolve(root, id, config)?;
    let path = installer(&bundle);
    let mut rows = vec![];
    let owners: Vec<_> = bundle.skills.iter().map(|s| s.owner_id.clone()).collect();
    let (edition, skills) = bundle.load()?;
    for (s, owner) in skills.into_iter().zip(owners) {
        rows.push(json!({"name":s.name,"title":s.title(),"owner":owner,"description":s.description,
            "guide":s.is_guide(),"version":s.meta.version,"references":s.references,"sites":s.meta.sites,"warnings":s.warnings}));
    }
    Ok(json!({"edition":edition,"skills":rows,"installer":path,"exists":path.is_file()}))
}

pub fn create(root: &Path, id: &str, name: &str, parent: Option<&str>) -> Result<()> {
    validate_id(id)?;
    ensure!(!name.trim().is_empty(), "배포판 이름을 입력하세요");
    let mut config = json!({"id":id,"name":name.trim(),"version":"1.0.0","skills":[]});
    if let Some(parent) = parent {
        crate::resolve::resolve(root, parent)?;
        config["extends"] = json!([parent]);
    } else {
        config["features"] = json!({"guide":true});
    }
    let dir = root.join(id);
    fs::create_dir(&dir).context("같은 ID의 폴더가 있거나 폴더를 만들 수 없습니다")?;
    fs::create_dir(dir.join("skills"))?;
    fs::write(dir.join("edition.yaml"), serde_yaml_ng::to_string(&config)?)?;
    Ok(())
}

pub fn save(root: &Path, id: &str, original: &str, config: &Value) -> Result<()> {
    resolve(root, id, config)?;
    let dir = edition_dir(root, id)?;
    let path = dir.join("edition.yaml");
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    let header = original
        .lines()
        .next()
        .filter(|l| l.starts_with("# yaml-language-server:"));
    if let Some(header) = header {
        writeln!(temp, "{header}")?;
    }
    temp.write_all(serde_yaml_ng::to_string(config)?.as_bytes())?;
    temp.as_file().sync_all()?;
    let mut backup = tempfile::NamedTempFile::new_in(&dir)?;
    backup.write_all(original.as_bytes())?;
    ensure!(
        source(root, id)? == original,
        "다른 곳에서 설정이 변경됐습니다. 새로고침 후 다시 편집하세요."
    );
    backup.persist(dir.join("edition.yaml.bak"))?;
    temp.persist(path)?;
    Ok(())
}

// Import only the files the packager understands. Do not copy arbitrary content
// from the chosen folder or overwrite any existing skill.
pub fn import(root: &Path, id: &str, from: &Path) -> Result<String> {
    let name = from
        .file_name()
        .and_then(|s| s.to_str())
        .context("스킬 폴더를 선택하세요")?;
    let (package, _) = read_package(from, id, name)?;
    let skills = edition_dir(root, id)?.join("skills");
    if !skills.try_exists()? {
        fs::create_dir(&skills)?;
    }
    check_path(&skills)?;
    let dest = skills.join(name);
    ensure!(!dest.try_exists()?, "이미 같은 이름의 스킬이 있습니다");
    let tmp = tempfile::tempdir_in(&skills)?;
    let staging = tmp.path().join(name);
    fs::create_dir(&staging)?;
    fs::write(staging.join("SKILL.md"), package.markdown)?;
    if let Some(guide) = package.guide {
        fs::write(staging.join("guide.json"), guide)?;
    }
    for (rel, text) in package.references {
        let path = staging.join(rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, text)?;
    }
    fs::rename(staging, dest)?;
    Ok(name.into())
}
