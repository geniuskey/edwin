//! Effective settings and immutable skills embedded in an organization build.
use crate::{
    guide::Surface,
    intent::{self, Intent},
    settings::Settings,
    skill::{self, Skill, Source},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Feature {
    Github,
    Setup,
    Repos,
    Browser,
    WebTask,
    Guide,
    Recorder,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    pub allow_personal_skills: bool,
    pub allow_external_llm: bool,
    pub allow_custom_endpoint: bool,
    pub allow_screenshots: bool,
    pub allowed_sites: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Gateway {
    pub base_url: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Branding {
    pub organization: String,
    pub support: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Edition {
    pub id: String,
    pub name: String,
    pub version: String,
    pub branding: Branding,
    pub features: BTreeMap<Feature, bool>,
    pub policy: Policy,
    pub llm: Option<Gateway>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackagedSkill {
    pub name: String,
    pub owner_id: String,
    pub markdown: String,
    pub guide: Option<String>,
    pub references: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub edition: Edition,
    pub skills: Vec<PackagedSkill>,
}

impl Bundle {
    pub fn load(self) -> Result<(Edition, Vec<Skill>)> {
        let mut skills = vec![];
        for entry in self.skills {
            let mut skill = skill::parse(
                &entry.markdown,
                entry.guide.as_deref(),
                Source::Team,
                None,
                entry.references.keys().cloned().collect(),
                Some(&entry.name),
            )
            .map_err(|(e, _)| anyhow::anyhow!("{}: {e}", entry.name))?;
            skill.packaged = entry.references.into();
            ensure!(
                self.edition.permit_skill(&mut skill),
                "{} 스킬과 배포판 기능 또는 사이트 정책이 충돌합니다",
                entry.name
            );
            skills.push(skill);
        }
        Ok((self.edition, skills))
    }
}

pub fn valid_gateway_url(raw: &str) -> bool {
    reqwest::Url::parse(raw).is_ok_and(|u| {
        u.scheme() == "https"
            && u.has_host()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    }) && !raw.contains(char::is_whitespace)
}

impl Edition {
    pub fn identifier(&self) -> String {
        format!("com.euiyun.edwin.{}", self.id)
    }

    pub fn enabled(&self, feature: Feature) -> bool {
        self.features.get(&feature).copied().unwrap_or(false)
    }

    pub fn endpoint_locked(&self) -> bool {
        !self.policy.allow_external_llm || !self.policy.allow_custom_endpoint
    }

    pub fn check_endpoint(&self, url: &str) -> Result<(), String> {
        if url.trim().is_empty()
            || (self.endpoint_locked()
                && self.llm.as_ref().is_none_or(|g| g.base_url != url.trim()))
        {
            return Err("이 배포판에서 허용하지 않은 LLM 주소입니다".into());
        }
        Ok(())
    }

    pub fn apply(&self, s: &mut Settings) {
        // No editable team shares in an edition. Local extras are opt-in.
        s.skill_dirs.clear();
        s.disabled_skills.clear();
        if self.endpoint_locked() || s.llm.base_url.trim().is_empty() {
            s.llm.base_url = self
                .llm
                .as_ref()
                .map(|g| g.base_url.clone())
                .unwrap_or_default();
        }
        if let Some(g) = &self.llm
            && (self.endpoint_locked() || s.llm.model.trim().is_empty())
        {
            s.llm.model.clone_from(&g.model);
        }
        if self.endpoint_locked() && self.llm.is_none() {
            s.use_llm = false;
        }
        s.llm.vision &= self.policy.allow_screenshots;
    }

    pub fn allows_url(&self, url: &str) -> bool {
        self.policy
            .allowed_sites
            .as_ref()
            .is_none_or(|sites| skill::host_of(url).is_some_and(|h| sites.contains(&h)))
    }

    pub fn permit_skill(&self, s: &mut Skill) -> bool {
        if let Some(g) = &s.guide {
            return self.enabled(Feature::Guide)
                && (g.surface == Surface::Desktop
                    || (self.enabled(Feature::Browser) && self.allows_url(&g.start)));
        }
        if !self.enabled(Feature::Browser) || (self.endpoint_locked() && self.llm.is_none()) {
            return false;
        }
        if let Some(sites) = &self.policy.allowed_sites {
            // Convert wildcard/empty skill rules to a finite intersection.
            let allowed: Vec<_> = sites
                .iter()
                .filter(|h| s.site_allowed(h))
                .cloned()
                .collect();
            if allowed.is_empty() || s.meta.start.as_deref().is_some_and(|u| !self.allows_url(u)) {
                return false;
            }
            s.meta.sites = allowed;
        }
        true
    }

    pub fn allows_task(&self, name: &str) -> bool {
        match name {
            intent::DEV_SETUP => self.enabled(Feature::Setup),
            intent::ACTIONS_FAILURES => self.enabled(Feature::Github),
            intent::WEB_TASK => {
                self.enabled(Feature::WebTask)
                    && self.enabled(Feature::Browser)
                    && self.policy.allowed_sites.is_none()
                    && (self.llm.is_some() || !self.endpoint_locked())
            }
            _ => false,
        }
    }

    pub fn allows_intent(&self, intent: &Intent) -> bool {
        match intent {
            Intent::DevSetup { .. } => self.allows_task(intent::DEV_SETUP),
            Intent::ActionsFailures { .. } => self.allows_task(intent::ACTIONS_FAILURES),
            Intent::WebTask => self.allows_task(intent::WEB_TASK),
            Intent::Skill { .. } | Intent::Unsupported => true,
        }
    }
}
