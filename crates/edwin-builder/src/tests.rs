use super::resolve::resolve;
use edwin_core::{
    Context,
    edition::Bundle,
    launcher::UsageLog,
    settings::{MemoryStore, Settings},
    skill::search::{Scope, SkillIndex},
};
use std::{fs, path::Path, sync::Arc};
use tempfile::tempdir;

fn layer(root: &Path, id: &str, body: &str) {
    let dir = root.join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("edition.yaml"),
        format!("id: {id}\nname: Edwin {id}\nversion: 1.0.0\n{body}\n"),
    )
    .unwrap();
}

fn skill(root: &Path, id: &str, text: &str) {
    let dir = root.join(id).join("skills/check");
    fs::create_dir_all(dir.join("references")).unwrap();
    fs::write(dir.join("SKILL.md"),format!("---\nname: check\ndescription: 업무 확인\nedwin:\n  sites: ['*.example.com']\n---\n{text}")).unwrap();
    fs::write(dir.join("references/test.md"), format!("{text} reference")).unwrap();
    fs::write(dir.join("notes.txt"), "never-include-this").unwrap();
}

fn context(bundle: Bundle) -> Context {
    Context::new(
        Settings::default(),
        None,
        Arc::new(MemoryStore::default()),
        std::env::temp_dir(),
    )
    .with_bundle(bundle)
    .unwrap()
}

const ROOT: &str = "features: {browser: true}\nllm: {baseUrl: 'https://gateway.example.com/v1', model: test}\npolicy: {allowedSites: [internal.example.com], allowExternalLlm: false, allowScreenshots: false}";

#[test]
fn verify_requires_one_matching_bundle_and_identifier() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editions");
    let a = resolve(&root, "platform").unwrap();
    let b = resolve(&root, "qa").unwrap();
    let mut bytes = serde_json::to_vec(&a).unwrap();
    assert!(super::verify_payload(&a, &bytes).is_err());
    bytes.extend_from_slice(a.edition.identifier().as_bytes());
    super::verify_payload(&a, &bytes).unwrap();
    assert!(super::verify_payload(&b, &bytes).is_err());
    bytes.extend(serde_json::to_vec(&b).unwrap());
    assert!(super::verify_payload(&a, &bytes).is_err());
}

#[test]
fn employee_preview_applies_the_unsaved_draft_without_changing_the_edition() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editions");
    let original = super::workspace::read(&root, "platform").unwrap();
    let mut draft = original["config"].clone();
    draft["name"] = serde_json::json!("체험용 팀");
    draft["skills"] = serde_json::json!([]);
    let bundle = super::workspace::resolve(&root, "platform", &draft).unwrap();
    let dir = tempdir().unwrap();
    let ctx = Context::employee_preview(bundle, dir.path()).unwrap();
    assert_eq!(ctx.edition().unwrap().name, "체험용 팀");
    assert!(ctx.skill("meeting-notes").is_some());
    assert!(ctx.skill("release-review").is_none());
    assert!(ctx.skills_dir.is_none());
    assert!(ctx.llm().is_err());
    draft["features"]["browser"] = serde_json::json!(true);
    assert!(super::workspace::resolve(&root, "platform", &draft).is_err());
    assert_eq!(
        super::workspace::read(&root, "platform").unwrap()["config"],
        original["config"]
    );
}

#[test]
fn samples_only_ship_selected_skills() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editions");
    for (team, own, other) in [
        ("qa", "defect-report", "release-review"),
        ("platform", "release-review", "defect-report"),
    ] {
        let b = resolve(&root, team).unwrap();
        let bytes = serde_json::to_string(&b).unwrap();
        assert!(!bytes.contains(other));
        let ctx = context(b);
        let index = SkillIndex::new(UsageLog::new(None));
        let search = index.search(&ctx, "", Scope::Skills);
        assert_eq!(search.total, 2);
        assert!(ctx.skill("meeting-notes").unwrap().is_guide());
        assert!(ctx.skill(own).is_some());
        assert!(ctx.skill(other).is_none());
        assert!(ctx.llm().is_err());
        assert!(ctx.skills_dir.is_none());
    }
}

#[test]
fn inheritance_requires_explicit_override_and_only_packs_winner() {
    let root = tempdir().unwrap();
    let p = root.path();
    layer(p, "corp", &format!("{ROOT}\nskills: [check]"));
    layer(p, "division", "extends: [corp]");
    layer(p, "lab", "extends: [corp, division]");
    layer(p, "team", "extends: [lab]\nskills: [check]");
    skill(p, "corp", "ancestor-content");
    skill(p, "team", "team-content");
    assert!(resolve(p, "team").is_err());
    layer(
        p,
        "team",
        "extends: [lab]\nskills: [check]\noverrides: [check]",
    );
    let b = resolve(p, "team").unwrap();
    let text = serde_json::to_string(&b).unwrap();
    assert!(!text.contains("ancestor-content") && !text.contains("never-include-this"));
    drop(root);
    let ctx = context(b);
    let s = ctx.skill("check").unwrap();
    assert_eq!(
        s.read_reference("references/test.md").unwrap(),
        "team-content reference"
    );
    assert!(s.site_allowed("internal.example.com") && !s.site_allowed("secret.example.com"));
    assert!(s.read_reference("../other").is_err());
    assert_eq!(
        ctx.llm().unwrap().base_url,
        "https://gateway.example.com/v1"
    );
    let mut settings = ctx.settings();
    settings.llm.base_url = "https://outside.example.com/v1".into();
    settings.llm.vision = true;
    settings.disabled_skills.push("check".into());
    assert!(ctx.llm_connection(&settings.llm).is_err());
    assert!(
        ctx.set_llm_key(Some("test"), Some(&settings.llm.base_url))
            .is_err()
    );
    ctx.save_settings(settings).unwrap();
    assert_eq!(
        ctx.llm().unwrap().base_url,
        "https://gateway.example.com/v1"
    );
    assert!(!ctx.llm().unwrap().vision);
    assert!(ctx.skill("check").is_some());
}

#[test]
fn personal_skills_cannot_replace_organization_skills() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    layer(root, "corp", &format!("{ROOT}\nskills: [check]"));
    layer(
        root,
        "team",
        "extends: [corp]\npolicy: {allowPersonalSkills: true}",
    );
    skill(root, "corp", "official");
    skill(root, "local", "personal");
    let ctx = Context::new(
        Settings::default(),
        None,
        Arc::new(MemoryStore::default()),
        root.into(),
    )
    .with_skills_dir(root.join("local/skills"))
    .with_bundle(resolve(root, "team").unwrap())
    .unwrap();
    let (skills, errors) = ctx.skill_catalog();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].body, "official");
    assert_eq!(errors.len(), 1);
}

#[test]
fn invalid_layers_fail_closed() {
    let dir = tempdir().unwrap();
    let p = dir.path();
    layer(p, "corp", &format!("{ROOT}\n"));
    layer(p, "lab", "extends: [corp]\nfeatures: {setup: false}");
    layer(p, "offline", "policy: {allowExternalLlm: false}");
    layer(p, "open", "policy: {allowCustomEndpoint: false}");
    let gateway = "llm: {baseUrl: 'https://gateway.example.com/v1', model: test}";
    layer(p, "team", &format!("extends: [open]\n{gateway}"));
    assert!(resolve(p, "team").is_ok());
    for bad in [
        "extends: [team]",
        "extends: [corp, corp]",
        "extends: [lab]\npolicy: {allowExternalLLM: true}",
        "extends: ['../corp']",
        "skills: ['../private']",
        "extends: [missing]",
        "features: {githyb: true}",
        "policy: {allowCustomEndpont: true}",
        "skills: [missing]",
        "llm: {baseUrl: 'https://name:pass@host/v1', model: test}",
        "llm: {baseUrl: 'https://host/v1', model: test, apiKey: secret}",
        "extends: [lab]\nfeatures: {setup: true}",
        "extends: [lab]\npolicy: {allowExternalLlm: true}",
        "extends: [lab]\npolicy: {allowScreenshots: true}",
        "extends: [lab]\npolicy: {allowedSites: [evil.example.com]}",
        "extends: [corp]\nllm: {baseUrl: 'https://other.example.com', model: test}",
        "extends: [corp]\nfeatures: {webTask: true}",
        "features: {recorder: true}",
        &format!("extends: [offline]\n{gateway}"),
        &format!("extends: [open, offline]\n{gateway}"),
    ] {
        layer(p, "team", bad);
        assert!(resolve(p, "team").is_err(), "{bad}");
    }
}

#[test]
fn workspace_previews_without_writing_and_detects_conflicts() {
    use crate::workspace as ws;
    use serde_json::json;
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    ws::create(root, "parent", "전사", None).unwrap();
    ws::create(root, "division", "개발실", Some("parent")).unwrap();
    assert!(ws::create(root, "division", "덮어쓰기", None).is_err());
    assert!(ws::create(root, "../escape", "외부", None).is_err());
    assert_eq!(
        ws::list(root).unwrap()["items"].as_array().unwrap().len(),
        2
    );
    let before = ws::read(root, "division").unwrap();
    let original = before["original"].as_str().unwrap();
    let mut draft = before["config"].clone();
    draft["version"] = json!("2.1.0");
    let preview = ws::preview(root, "division", &draft).unwrap();
    assert_eq!(preview["edition"]["features"]["guide"], true);
    assert_eq!(preview["edition"]["version"], "2.1.0");
    assert_eq!(ws::read(root, "division").unwrap()["original"], original);
    ws::save(root, "division", original, &draft).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("division/edition.yaml.bak")).unwrap(),
        original
    );
    assert!(ws::save(root, "division", original, &before["config"]).is_err());
    assert_eq!(resolve(root, "division").unwrap().edition.version, "2.1.0");
}

#[test]
fn workspace_import_is_explicit_and_only_copies_packaged_files() {
    use crate::workspace as ws;
    use serde_json::json;
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    layer(root, "corp", ROOT);
    skill(root, "somewhere", "test");
    let from = root.join("somewhere/skills/check");
    let name = ws::import(root, "corp", &from).unwrap();
    assert_eq!(name, "check");
    assert!(ws::import(root, "corp", &from).is_err());
    let dir = root.join("corp/skills/check");
    assert!(!dir.join("notes.txt").exists());
    assert!(dir.join("references/test.md").is_file());
    assert!(resolve(root, "corp").unwrap().skills.is_empty());
    let doc = ws::read(root, "corp").unwrap();
    assert_eq!(doc["local"][0]["name"], "check");
    let mut draft = doc["config"].clone();
    draft["skills"] = json!(["check"]);
    assert_eq!(
        ws::preview(root, "corp", &draft).unwrap()["skills"][0]["owner"],
        "corp"
    );
    draft["extends"] = json!(["corp"]);
    assert!(ws::save(root, "corp", doc["original"].as_str().unwrap(), &draft).is_err());
    assert!(!root.join("corp/edition.yaml.bak").exists());
}
