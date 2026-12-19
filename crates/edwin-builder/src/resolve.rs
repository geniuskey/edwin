use anyhow::{Context, Result, bail, ensure};
use edwin_core::{
    edition::{Branding, Bundle, Edition, Feature, Gateway, PackagedSkill},
    skill::{self, Source},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    extends: Vec<String>,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    overrides: Vec<String>,
    #[serde(default)]
    features: BTreeMap<Feature, bool>,
    #[serde(default)]
    policy: Rules,
    branding: Option<Branding>,
    llm: Option<Gateway>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rules {
    allow_personal_skills: Option<bool>,
    #[serde(alias = "allowExternalLLM")]
    allow_external_llm: Option<bool>,
    allow_custom_endpoint: Option<bool>,
    allow_screenshots: Option<bool>,
    allowed_sites: Option<Vec<String>>,
}

pub fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "잘못된 ID: {id}"
    );
    Ok(())
}

// Never follow a link or Windows junction into a sibling organization's files.
pub(crate) fn check_path(p: &Path) -> Result<()> {
    let m = p
        .symlink_metadata()
        .with_context(|| p.display().to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "링크를 포함할 수 없습니다: {}",
            p.display()
        );
    }
    ensure!(
        m.is_file() || m.is_dir(),
        "일반 파일 또는 폴더만 허용합니다: {}",
        p.display()
    );
    Ok(())
}

fn check_tree(dir: &Path) -> Result<()> {
    check_path(dir)?;
    for item in fs::read_dir(dir)? {
        let path = item?.path();
        check_path(&path)?;
        if path.is_dir() {
            check_tree(&path)?;
        }
    }
    Ok(())
}

fn package(root: &Path, id: &str, name: &str) -> Result<PackagedSkill> {
    validate_id(name)?;
    let folder = root.join(id).join("skills");
    check_path(&folder)?;
    read_package(&folder.join(name), id, name).map(|(package, _)| package)
}

pub(crate) fn read_package(
    dir: &Path,
    id: &str,
    name: &str,
) -> Result<(PackagedSkill, skill::Skill)> {
    validate_id(name)?;
    check_tree(dir)?;
    let skill = skill::load_folder(dir, Source::Team).map_err(|(e, _)| anyhow::anyhow!(e))?;
    ensure!(name == skill.name, "요청한 스킬과 폴더 이름이 다릅니다");
    for w in &skill.warnings {
        eprintln!("경고 {id}/{name}: {w}");
    }
    let mut references = BTreeMap::new();
    for file in &skill.references {
        ensure!(
            file.ends_with(".md"),
            "참고 파일은 .md만 허용합니다: {file}"
        );
        references.insert(
            file.clone(),
            skill.read_reference(file).map_err(anyhow::Error::msg)?,
        );
    }
    Ok((
        PackagedSkill {
            name: name.into(),
            owner_id: id.into(),
            markdown: fs::read_to_string(dir.join("SKILL.md"))?,
            guide: skill
                .is_guide()
                .then(|| fs::read_to_string(dir.join("guide.json")))
                .transpose()?,
            references,
        },
        skill,
    ))
}

fn visit(
    root: &Path,
    id: &str,
    seen: &mut BTreeSet<String>,
    layers: &mut Vec<Manifest>,
    draft: Option<&str>,
) -> Result<()> {
    validate_id(id)?;
    if layers.iter().any(|m| m.id == id) {
        return Ok(());
    }
    ensure!(seen.insert(id.into()), "extends 순환 참조: {id}");
    let dir = root.join(id);
    check_path(&dir)?;
    let file = dir.join("edition.yaml");
    let source = if let Some(draft) = draft {
        draft.to_string()
    } else {
        check_path(&file)?;
        fs::read_to_string(&file)?
    };
    let m: Manifest =
        serde_yaml_ng::from_str(&source).with_context(|| file.display().to_string())?;
    ensure!(
        m.id == id && !m.name.trim().is_empty(),
        "{id}: id는 폴더와 같아야 하며 name은 필수입니다"
    );
    let v = semver::Version::parse(&m.version)?;
    ensure!(
        v.pre.is_empty()
            && v.build.is_empty()
            && v.major <= 65535
            && v.minor <= 65535
            && v.patch <= 65535,
        "{id}: Windows 설치 버전은 숫자 3개(각 0~65535)로 지정하세요"
    );
    for (field, values) in [("extends", &m.extends), ("overrides", &m.overrides)] {
        ensure!(
            values.iter().collect::<BTreeSet<_>>().len() == values.len(),
            "{id}: {field}에 중복된 ID가 있습니다"
        );
    }
    for parent in &m.extends {
        visit(root, parent, seen, layers, None)?;
    }
    layers.push(m);
    Ok(())
}

fn tighten(old: &mut Option<bool>, new: Option<bool>, key: &str) -> Result<()> {
    if let Some(value) = new {
        ensure!(
            !value || *old != Some(false),
            "상위 정책을 완화할 수 없습니다: {key}"
        );
        *old = Some(value);
    }
    Ok(())
}

pub fn resolve(root: &Path, id: &str) -> Result<Bundle> {
    resolve_draft(root, id, None)
}

pub fn resolve_draft(root: &Path, id: &str, draft: Option<&str>) -> Result<Bundle> {
    let mut layers = vec![];
    visit(root, id, &mut BTreeSet::new(), &mut layers, draft)?;
    let mut e = Edition::default();
    let mut rules = Rules::default();
    let mut selected: Vec<(String, String)> = vec![];
    for m in layers {
        e.id = m.id;
        e.name = m.name;
        e.version = m.version;
        if let Some(b) = m.branding {
            if !b.organization.is_empty() {
                e.branding.organization = b.organization;
            }
            if !b.support.is_empty() {
                e.branding.support = b.support;
            }
        }
        for (key, value) in m.features {
            ensure!(
                !value || e.features.get(&key) != Some(&false),
                "{}: 상위 조직에서 끈 기능입니다: {key:?}",
                e.id
            );
            e.features.insert(key, value);
        }
        let p = m.policy;
        let no_llm = rules.allow_external_llm == Some(false) && e.llm.is_none();
        tighten(
            &mut rules.allow_personal_skills,
            p.allow_personal_skills,
            "allowPersonalSkills",
        )?;
        tighten(
            &mut rules.allow_external_llm,
            p.allow_external_llm,
            "allowExternalLlm",
        )?;
        tighten(
            &mut rules.allow_custom_endpoint,
            p.allow_custom_endpoint,
            "allowCustomEndpoint",
        )?;
        tighten(
            &mut rules.allow_screenshots,
            p.allow_screenshots,
            "allowScreenshots",
        )?;
        if let Some(sites) = p.allowed_sites {
            ensure!(
                sites.iter().collect::<BTreeSet<_>>().len() == sites.len(),
                "{}: allowedSites에 중복된 호스트가 있습니다",
                e.id
            );
            for host in &sites {
                ensure!(
                    skill::valid_host(host),
                    "잘못된 allowedSites 호스트: {host}"
                );
                ensure!(
                    rules
                        .allowed_sites
                        .as_ref()
                        .is_none_or(|s| s.contains(host)),
                    "상위 조직에서 허용하지 않은 호스트: {host}"
                );
            }
            rules.allowed_sites = Some(sites);
        }
        if let Some(g) = m.llm {
            ensure!(
                valid_gateway(&g),
                "{}: HTTPS 게이트웨이 주소와 모델이 필요합니다 (인증정보·쿼리·프래그먼트 금지)",
                e.id
            );
            ensure!(
                !no_llm,
                "{}: 상위 조직에서 게이트웨이 없이 외부 LLM을 금지했습니다",
                e.id
            );
            ensure!(
                e.llm.as_ref().is_none_or(|old| old.base_url == g.base_url),
                "상위 조직의 게이트웨이 주소는 바꿀 수 없습니다"
            );
            e.llm = Some(g);
        }
        let mut local = BTreeSet::new();
        for name in &m.skills {
            validate_id(name)?;
            ensure!(local.insert(name), "{}: 중복 스킬 {name}", e.id);
            if let Some(i) = selected.iter().position(|(_, n)| n == name) {
                ensure!(
                    m.overrides.contains(name),
                    "{name}: 재정의하려면 overrides에도 명시하세요"
                );
                selected.remove(i);
            } else if m.overrides.contains(name) {
                bail!("{name}: 재정의할 상위 스킬이 없습니다");
            }
            selected.push((e.id.clone(), name.clone()));
        }
        ensure!(
            m.overrides.iter().all(|n| local.contains(n)),
            "overrides 항목이 skills에 없습니다"
        );
    }
    e.policy.allow_personal_skills = rules.allow_personal_skills.unwrap_or(false);
    e.policy.allow_external_llm = rules.allow_external_llm.unwrap_or(false);
    e.policy.allow_custom_endpoint = rules.allow_custom_endpoint.unwrap_or(false);
    e.policy.allow_screenshots = rules.allow_screenshots.unwrap_or(false);
    e.policy.allowed_sites = rules.allowed_sites;
    ensure!(
        !e.enabled(Feature::Recorder)
            || (e.enabled(Feature::Browser)
                && e.enabled(Feature::Guide)
                && e.policy.allow_personal_skills
                && e.policy.allowed_sites.is_none()),
        "recorder는 browser, guide, 개인 스킬 허용과 사이트 제한 해제가 필요합니다"
    );
    ensure!(
        !e.enabled(Feature::WebTask) || e.allows_task(edwin_core::intent::WEB_TASK),
        "webTask는 browser, LLM 및 사이트 제한 해제가 필요합니다"
    );
    let skills = selected
        .into_iter()
        .map(|(owner, n)| package(root, &owner, &n).with_context(|| format!("{owner}/{n}")))
        .collect::<Result<Vec<_>>>()?;
    let bundle = Bundle { edition: e, skills };
    // Exercise the same decoder and policy checks as the installed app.
    serde_json::from_slice::<Bundle>(&serde_json::to_vec(&bundle)?)?.load()?;
    Ok(bundle)
}

fn valid_gateway(g: &Gateway) -> bool {
    edwin_core::edition::valid_gateway_url(&g.base_url) && !g.model.trim().is_empty()
}
