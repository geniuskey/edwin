//! Lenient version parsing and constraints from the many formats project files
//! use: npm ranges, PEP 440, "go 1.22", "net8.0", ".nvmrc" pins.

use regex::Regex;
use semver::{Version, VersionReq};
use std::sync::LazyLock;

static NUM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d+)(?:\.(\d+))?(?:\.(\d+))?").unwrap());

/// First version-looking number in `s` ("rustc 1.80.1 (…)" -> 1.80.1,
/// "go1.22" -> 1.22.0, "v20" -> 20.0.0).
pub fn parse_loose(s: &str) -> Option<Version> {
    let c = NUM.captures(s)?;
    let n = |i: usize| {
        c.get(i)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0)
    };
    Some(Version::new(n(1), n(2), n(3)))
}

/// One or more alternatives ("||"), each a set of comparators that must all hold.
#[derive(Debug, Clone)]
pub struct Constraint {
    pub raw: String,
    alternatives: Vec<VersionReq>,
}

impl Constraint {
    pub fn matches(&self, v: &Version) -> bool {
        // Compare release numbers only: a "1.80.0-nightly" toolchain satisfies ">=1.80".
        let release = Version::new(v.major, v.minor, v.patch);
        self.alternatives.iter().any(|r| r.matches(&release))
    }

    /// Lowest version that satisfies the constraint, used to pick an
    /// installer version: the highest lower bound of each alternative.
    pub fn min_version(&self) -> Option<Version> {
        self.alternatives
            .iter()
            .filter_map(|req| {
                req.comparators
                    .iter()
                    .filter(|c| {
                        use semver::Op::*;
                        matches!(c.op, Exact | Greater | GreaterEq | Tilde | Caret | Wildcard)
                    })
                    .map(|c| Version::new(c.major, c.minor.unwrap_or(0), c.patch.unwrap_or(0)))
                    .max()
            })
            .min()
    }

    /// `v` is above every alternative: an upper bound ("<9", "^8", "~3.11",
    /// "=8.0.100") excludes it, so a newer release cannot satisfy it either.
    pub fn excludes_newer(&self, v: &Version) -> bool {
        use semver::Op::*;
        let v = Version::new(v.major, v.minor, v.patch);
        self.alternatives.iter().all(|req| {
            req.comparators.iter().any(|c| {
                let base = Version::new(c.major, c.minor.unwrap_or(0), c.patch.unwrap_or(0));
                let upper = matches!(c.op, Less | LessEq)
                    || (v > base && !matches!(c.op, Greater | GreaterEq));
                upper
                    && !VersionReq {
                        comparators: vec![c.clone()],
                    }
                    .matches(&v)
            })
        })
    }

    /// npm-style range: ">=18", "^20.11", "18.x", ">=18 <21", "16 || 18".
    pub fn npm(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() || raw == "*" || raw.eq_ignore_ascii_case("latest") {
            return None;
        }
        let alternatives = raw
            .split("||")
            .map(|alt| parse_req(&npm_alt_to_semver(alt)))
            .collect::<Option<Vec<_>>>()?;
        (!alternatives.is_empty()).then(|| Self {
            raw: raw.to_string(),
            alternatives,
        })
    }

    /// PEP 440 specifiers: ">=3.9,<3.13", "~=3.10", "==3.11.*".
    pub fn pep440(raw: &str) -> Option<Self> {
        let parts: Vec<String> = raw
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .filter_map(|p| {
                if let Some(v) = p.strip_prefix("~=") {
                    let v = v.trim();
                    let segs: Vec<&str> = v.split('.').collect();
                    // ~=3.10 means >=3.10, ==3.*; ~=3.10.2 means >=3.10.2, ==3.10.*
                    let upper = if segs.len() >= 3 {
                        format!("<{}.{}", segs[0], segs[1].parse::<u64>().ok()? + 1)
                    } else {
                        format!("<{}", segs[0].parse::<u64>().ok()? + 1)
                    };
                    Some(format!(">={v}, {upper}"))
                } else if let Some(v) = p.strip_prefix("===") {
                    Some(format!("={}", v.trim()))
                } else if let Some(v) = p.strip_prefix("==") {
                    let v = v.trim().trim_end_matches(".*");
                    Some(format!("~{v}"))
                } else if let Some(v) = p.strip_prefix("!=") {
                    // semver has no "not equal"; ignore exclusions.
                    let _ = v;
                    None
                } else if let Some(v) = p.strip_prefix("<=") {
                    Some(format!("<={}", pad3(v.trim())))
                } else if let Some(v) = p.strip_prefix('>').filter(|v| !v.starts_with('=')) {
                    Some(format!(">{}", pad3(v.trim())))
                } else {
                    Some(p.to_string())
                }
            })
            .collect();
        let joined = parts.join(", ");
        let req = parse_req(&joined)?;
        Some(Self {
            raw: raw.trim().to_string(),
            alternatives: vec![req],
        })
    }

    /// A minimum version: "go 1.22", rust-version, Java release, .NET target.
    pub fn at_least(raw: &str) -> Option<Self> {
        let v = parse_loose(raw)?;
        let req = VersionReq::parse(&format!(">={}.{}.{}", v.major, v.minor, v.patch)).ok()?;
        Some(Self {
            raw: format!(">= {}", raw.trim()),
            alternatives: vec![req],
        })
    }

    /// A pin from a version file (.nvmrc "20.11.0", .python-version "3.11"):
    /// same release line, at least the pinned version. `minor_line` keeps the
    /// minor fixed (Python), otherwise the major (Node).
    pub fn pin(raw: &str, minor_line: bool) -> Option<Self> {
        let raw = raw.trim().trim_start_matches('v');
        let v = parse_loose(raw)?;
        let has_minor = raw.split('.').count() >= 2;
        let req = if minor_line && has_minor {
            format!(
                ">={}.{}.{}, <{}.{}.0",
                v.major,
                v.minor,
                v.patch,
                v.major,
                v.minor + 1
            )
        } else {
            format!(
                ">={}.{}.{}, <{}.0.0",
                v.major,
                v.minor,
                v.patch,
                v.major + 1
            )
        };
        Some(Self {
            raw: raw.to_string(),
            alternatives: vec![VersionReq::parse(&req).ok()?],
        })
    }

    /// global.json `sdk.version` with its `rollForward` policy (default
    /// latestPatch). SDK patch numbers carry the feature band: 8.0.204 is
    /// band 8.0.200.
    pub fn dotnet_sdk(version: &str, roll_forward: Option<&str>) -> Option<Self> {
        let v = parse_loose(version)?;
        let (major, minor, patch) = (v.major, v.minor, v.patch);
        let policy = roll_forward.unwrap_or("latestPatch");
        let req = match policy.to_ascii_lowercase().as_str() {
            "disable" => format!("={major}.{minor}.{patch}"),
            "feature" | "latestfeature" => format!(">={v}, <{major}.{}.0", minor + 1),
            "minor" | "latestminor" => format!(">={v}, <{}.0.0", major + 1),
            "major" | "latestmajor" => format!(">={v}"),
            _ => format!(">={v}, <{major}.{minor}.{}", (patch / 100 + 1) * 100),
        };
        let raw = match roll_forward {
            Some(p) => format!("{} (rollForward {p})", version.trim()),
            None => version.trim().to_string(),
        };
        Some(Self {
            raw,
            alternatives: vec![VersionReq::parse(&req).ok()?],
        })
    }

    /// Combine two constraints on the same tool: both must hold.
    pub fn and(&self, other: &Constraint) -> Constraint {
        let mut alternatives = Vec::new();
        for a in &self.alternatives {
            for b in &other.alternatives {
                let mut comparators = a.comparators.clone();
                comparators.extend(b.comparators.iter().cloned());
                alternatives.push(VersionReq { comparators });
            }
        }
        Constraint {
            raw: format!("{} 그리고 {}", self.raw, other.raw),
            alternatives,
        }
    }
}

fn npm_alt_to_semver(alt: &str) -> String {
    let alt = alt.trim();
    // Hyphen range "1.2 - 2.3"
    if let Some((a, b)) = alt.split_once(" - ") {
        return format!(">={}, <={}", a.trim(), b.trim());
    }
    // Space-separated comparators become comma-separated; glue operators to
    // their numbers first (">= 18" -> ">=18").
    let glued = Regex::new(r"([<>=~^]+)\s+").unwrap().replace_all(alt, "$1");
    glued
        .split_whitespace()
        .map(|t| {
            t.trim_start_matches('v')
                .replace(".x", ".*")
                .replace(".X", ".*")
        })
        .map(|t| t.replace("=v", "="))
        .collect::<Vec<_>>()
        .join(", ")
}

/// PEP 440 compares "3.9" as "3.9.0"; semver reads ">3.9" as ">=3.10.0" and
/// "<=3.12" as "<3.13.0".
fn pad3(v: &str) -> String {
    let mut v = v.to_string();
    for _ in v.split('.').count()..3 {
        v.push_str(".0");
    }
    v
}

/// Unparsable ranges give no constraint rather than a guessed one that could
/// drop an upper bound.
fn parse_req(s: &str) -> Option<VersionReq> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    VersionReq::parse(s).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        parse_loose(s).unwrap()
    }

    #[test]
    fn loose() {
        assert_eq!(
            v("rustc 1.80.1 (3f5fd8dd4 2024-08-06)"),
            Version::new(1, 80, 1)
        );
        assert_eq!(
            v("go version go1.22.3 windows/amd64"),
            Version::new(1, 22, 3)
        );
        assert_eq!(v("v20"), Version::new(20, 0, 0));
        assert_eq!(v("Python 3.12.1"), Version::new(3, 12, 1));
    }

    #[test]
    fn npm_ranges() {
        let c = Constraint::npm(">=18.17.0").unwrap();
        assert!(c.matches(&v("20.1.0")) && !c.matches(&v("16.20.0")));
        let c = Constraint::npm(">= 18 < 21").unwrap();
        assert!(c.matches(&v("20.0.0")) && !c.matches(&v("22.0.0")));
        let c = Constraint::npm("^16 || ^18").unwrap();
        assert!(c.matches(&v("18.3.0")) && !c.matches(&v("20.0.0")));
        let c = Constraint::npm("20.x").unwrap();
        assert!(c.matches(&v("20.9.0")) && !c.matches(&v("21.0.0")));
        assert_eq!(
            Constraint::npm(">=18 <21").unwrap().min_version(),
            Some(Version::new(18, 0, 0))
        );
        assert!(Constraint::npm("*").is_none());
    }

    #[test]
    fn pep440() {
        let c = Constraint::pep440(">=3.9,<3.13").unwrap();
        assert!(c.matches(&v("3.12.4")) && !c.matches(&v("3.13.0")));
        let c = Constraint::pep440("~=3.10").unwrap();
        assert!(c.matches(&v("3.12.0")) && !c.matches(&v("4.0.0")) && !c.matches(&v("3.9.0")));
        let c = Constraint::pep440("==3.11.*").unwrap();
        assert!(c.matches(&v("3.11.9")) && !c.matches(&v("3.12.0")));
        let c = Constraint::pep440(">3.9").unwrap();
        assert!(c.matches(&v("3.9.5")) && !c.matches(&v("3.9.0")));
        let c = Constraint::pep440("<=3.12").unwrap();
        assert!(c.matches(&v("3.12.0")) && !c.matches(&v("3.12.4")));
    }

    #[test]
    fn unparsable_ranges_give_no_constraint() {
        assert!(Constraint::npm(">=18 <20 garbage!").is_none());
        assert!(Constraint::npm("^18 || nonsense").is_none());
        assert!(Constraint::pep440(">=3.9,<3.13abc").is_none());
    }

    #[test]
    fn pins_and_minimums() {
        let c = Constraint::pin("20.11.0", false).unwrap();
        assert!(c.matches(&v("20.15.0")) && !c.matches(&v("22.0.0")) && !c.matches(&v("20.10.0")));
        let c = Constraint::pin("3.11", true).unwrap();
        assert!(c.matches(&v("3.11.4")) && !c.matches(&v("3.12.0")));
        let c = Constraint::at_least("1.22").unwrap();
        assert!(c.matches(&v("1.23.0")) && !c.matches(&v("1.21.9")));
        let both = Constraint::npm(">=18")
            .unwrap()
            .and(&Constraint::pin("20", false).unwrap());
        assert!(both.matches(&v("20.1.0")) && !both.matches(&v("22.1.0")));
    }

    #[test]
    fn min_version_takes_the_highest_bound_of_each_alternative() {
        let sdk = Constraint::dotnet_sdk("8.0.300", None)
            .unwrap()
            .and(&Constraint::at_least("8.0").unwrap());
        assert_eq!(sdk.min_version(), Some(Version::new(8, 0, 300)));
        let py = Constraint::pep440(">=3.9")
            .unwrap()
            .and(&Constraint::pin("3.12", true).unwrap());
        assert_eq!(py.min_version(), Some(Version::new(3, 12, 0)));
        assert_eq!(
            Constraint::npm(">=20 || ^18.2").unwrap().min_version(),
            Some(Version::new(18, 2, 0))
        );
    }

    #[test]
    fn newer_than_an_upper_bound() {
        let above = |c: Option<Constraint>, have: &str| c.unwrap().excludes_newer(&v(have));
        assert!(above(Constraint::npm("<9"), "9.0.100"));
        assert!(above(Constraint::npm("^20"), "22.1.0"));
        assert!(!above(Constraint::npm("^20"), "18.1.0"));
        assert!(above(Constraint::pep440("~=3.10.2"), "3.11.0"));
        assert!(above(Constraint::dotnet_sdk("8.0.100", None), "9.0.100"));
        assert!(!above(Constraint::dotnet_sdk("8.0.300", None), "8.0.204"));
        assert!(!above(Constraint::at_least("1.22"), "1.21.0"));
        assert!(!above(Constraint::npm("^16 || ^20"), "18.0.0"));
        assert!(above(Constraint::npm("^16 || ^20"), "21.0.0"));
    }

    #[test]
    fn dotnet_roll_forward() {
        let ok = |roll: Option<&str>, have: &str| {
            Constraint::dotnet_sdk("8.0.100", roll)
                .unwrap()
                .matches(&v(have))
        };
        assert!(ok(None, "8.0.105") && !ok(None, "8.0.204") && !ok(None, "8.0.99"));
        assert!(ok(Some("patch"), "8.0.199") && !ok(Some("patch"), "8.0.200"));
        assert!(ok(Some("latestFeature"), "8.0.204") && !ok(Some("feature"), "8.1.100"));
        assert!(ok(Some("minor"), "8.1.100") && !ok(Some("latestMinor"), "9.0.100"));
        assert!(ok(Some("latestMajor"), "9.0.100") && !ok(Some("major"), "7.0.400"));
        assert!(ok(Some("disable"), "8.0.100") && !ok(Some("disable"), "8.0.101"));
    }
}
