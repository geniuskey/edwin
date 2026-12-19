//! Developer tools Edwin can check and install.

use crate::shell::{self, RunError, ShellEnv};
use crate::version::{Constraint, parse_loose};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Git,
    Node,
    Pnpm,
    Yarn,
    Bun,
    Rust,
    MsvcBuildTools,
    Python,
    Go,
    DotNet,
    Java,
    Maven,
    Gradle,
    CMake,
}

impl Tool {
    pub fn id(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Node => "node",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
            Self::Rust => "rust",
            Self::MsvcBuildTools => "msvc",
            Self::Python => "python",
            Self::Go => "go",
            Self::DotNet => "dotnet",
            Self::Java => "java",
            Self::Maven => "maven",
            Self::Gradle => "gradle",
            Self::CMake => "cmake",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::Node => "Node.js",
            Self::Pnpm => "pnpm",
            Self::Yarn => "Yarn",
            Self::Bun => "Bun",
            Self::Rust => "Rust (rustc/cargo)",
            Self::MsvcBuildTools => "Visual Studio C++ 빌드 도구",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::DotNet => ".NET SDK",
            Self::Java => "JDK",
            Self::Maven => "Maven",
            Self::Gradle => "Gradle",
            Self::CMake => "CMake",
        }
    }

    /// Command that prints the version, run in the platform shell.
    fn version_command(self) -> &'static str {
        match self {
            Self::Git => "git --version",
            Self::Node => "node --version",
            Self::Pnpm => "pnpm --version",
            Self::Yarn => "yarn --version",
            Self::Bun => "bun --version",
            Self::Rust => "rustc --version",
            Self::MsvcBuildTools => {
                if cfg!(windows) {
                    r#""%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property catalog_productDisplayVersion"#
                } else {
                    "cc --version"
                }
            }
            Self::Python => {
                if cfg!(windows) {
                    "python --version"
                } else {
                    "python3 --version"
                }
            }
            Self::Go => "go version",
            Self::DotNet => "dotnet --list-sdks",
            Self::Java => "java -version 2>&1",
            Self::Maven => "mvn -v",
            Self::Gradle => "gradle --version",
            Self::CMake => "cmake --version",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Found {
    Missing,
    /// Present; version may be unreadable.
    Present {
        version: Option<Version>,
        raw: String,
    },
}

/// Pick the version out of a tool's output.
fn read_version(tool: Tool, out: &str) -> Option<Version> {
    match tool {
        // "8.0.204 [C:\Program Files\dotnet\sdk]" per line: take the highest.
        Tool::DotNet => out.lines().filter_map(parse_loose).max(),
        // Windows Store "python" alias prints nothing useful and exits 9009.
        Tool::Python => out
            .lines()
            .find(|l| l.starts_with("Python"))
            .and_then(parse_loose),
        // 'openjdk version "21.0.2"' / 'java version "1.8.0_391"'
        Tool::Java => {
            let line = out.lines().find(|l| l.contains("version"))?;
            let quoted = line.split('"').nth(1).unwrap_or(line);
            let v = parse_loose(quoted)?;
            Some(if v.major == 1 {
                Version::new(v.minor, 0, 0)
            } else {
                v
            })
        }
        Tool::Maven => out
            .lines()
            .find(|l| l.contains("Maven"))
            .and_then(parse_loose),
        Tool::Gradle => out
            .lines()
            .find(|l| l.starts_with("Gradle"))
            .and_then(parse_loose),
        _ => out.lines().find_map(parse_loose),
    }
}

/// Every installed version the output lists: all .NET SDKs, one version
/// for other tools.
pub fn installed_versions(tool: Tool, out: &str) -> Vec<Version> {
    match tool {
        Tool::DotNet => out.lines().filter_map(parse_loose).collect(),
        _ => read_version(tool, out).into_iter().collect(),
    }
}

/// Runs outside the repository: in a folder with a rust-toolchain file,
/// `rustc --version` would download that toolchain without asking.
pub async fn check(
    tool: Tool,
    env: &ShellEnv,
    cancel: &CancellationToken,
) -> Result<Found, RunError> {
    match shell::capture(tool.version_command(), None, env, cancel).await? {
        Some(out) if !out.trim().is_empty() => Ok(Found::Present {
            version: read_version(tool, &out),
            raw: out,
        }),
        _ => Ok(Found::Missing),
    }
}

/// How to install a tool on this OS.
#[derive(Debug, Clone)]
pub struct InstallPlan {
    pub commands: Vec<String>,
    pub automatic: bool,
    pub note: Option<String>,
}

fn winget(id: &str) -> String {
    format!(
        "winget install --id {id} -e --source winget --accept-source-agreements --accept-package-agreements --disable-interactivity --silent"
    )
}

fn winget_upgrade(id: &str) -> String {
    format!(
        "winget upgrade --id {id} -e --source winget --accept-source-agreements --accept-package-agreements --disable-interactivity --silent"
    )
}

/// Newest Python minor in this list that satisfies the constraint.
fn python_minor(c: Option<&Constraint>) -> Option<String> {
    for minor in (8..=14).rev() {
        let v = Version::new(3, minor, 0);
        let latest_patch = Version::new(3, minor, 99);
        if c.is_none_or(|c| c.matches(&v) || c.matches(&latest_patch)) {
            // Prefer a stable, widely supported line when unconstrained.
            if c.is_none() && minor > 13 {
                continue;
            }
            return Some(format!("3.{minor}"));
        }
    }
    None
}

/// LTS JDK major that satisfies the constraint.
fn java_major(c: Option<&Constraint>) -> Option<u64> {
    [21u64, 17, 25, 11, 8]
        .into_iter()
        .find(|&m| c.is_none_or(|c| c.matches(&Version::new(m, 0, 0))))
}

/// The SDK major to install: the constraint's lower bound, else the newest
/// major an upper bound ("<9") allows.
fn dotnet_major(c: Option<&Constraint>) -> Option<u64> {
    let Some(c) = c else { return Some(8) };
    match c.min_version() {
        Some(v) => Some(v.major.max(6)),
        None => (6..=10)
            .rev()
            .find(|&m| c.matches(&Version::new(m, 0, 100))),
    }
}

fn no_package(tool: Tool, c: Option<&Constraint>) -> InstallPlan {
    InstallPlan {
        commands: vec![],
        automatic: false,
        note: Some(format!(
            "요구 버전({})에 맞는 {} 설치 패키지가 없어 자동으로 설치하지 않습니다. 직접 설치하세요.",
            c.map_or("", |c| c.raw.as_str()),
            tool.name()
        )),
    }
}

/// The SDK feature band global.json asks for ("8.0.3xx"), if any.
pub fn dotnet_band(c: Option<&Constraint>) -> Option<String> {
    let v = c?.min_version()?;
    (v.patch >= 100).then(|| format!("{}.{}.{}xx", v.major, v.minor, v.patch / 100))
}

pub fn dotnet_band_note(band: String) -> String {
    format!(
        "global.json이 .NET SDK {band} 기능 밴드를 요구합니다. winget은 그 메이저의 최신 SDK만 설치하므로, 맞지 않으면 dotnet.microsoft.com에서 {band} SDK를 설치하거나 global.json의 rollForward를 조정하세요."
    )
}

pub fn install_plan(
    tool: Tool,
    constraint: Option<&Constraint>,
    upgrade: bool,
    pin: Option<&str>,
) -> InstallPlan {
    if cfg!(windows) {
        windows_plan(tool, constraint, upgrade, pin)
    } else if cfg!(target_os = "macos") {
        mac_plan(tool, constraint, upgrade, pin)
    } else {
        InstallPlan {
            commands: vec![],
            automatic: false,
            note: Some(format!(
                "{}를 배포판 패키지 관리자로 설치하세요.",
                tool.name()
            )),
        }
    }
}

fn npm_global(pkg: &str, pin: Option<&str>) -> String {
    match pin {
        Some(v) => format!("npm install -g {pkg}@{v}"),
        None => format!("npm install -g {pkg}"),
    }
}

/// Yarn 2+ is not published as the npm "yarn" package (that is 1.x). On
/// Windows the corepack bundled in Program Files comes first on PATH and
/// cannot write its shims there, so the npm-installed one is called by path
/// and writes only the yarn shims into the npm folder. Yarn 1.x overwrites
/// such shims with --force.
fn yarn_commands(pin: Option<&str>) -> Vec<String> {
    match pin {
        Some(v) if parse_loose(v).is_some_and(|v| v.major >= 2) => {
            let (corepack, enable) = if cfg!(windows) {
                (
                    r#""%APPDATA%\npm\corepack.cmd""#,
                    r#"enable yarn --install-directory "%APPDATA%\npm""#,
                )
            } else {
                ("corepack", "enable yarn")
            };
            vec![
                "npm install -g corepack".into(),
                format!("{corepack} {enable}"),
                format!("{corepack} prepare yarn@{v} --activate"),
            ]
        }
        _ => vec![format!("{} --force", npm_global("yarn", pin))],
    }
}

/// Major lines winget's "OpenJS.NodeJS.LTS" may install.
const NODE_LTS_MAJORS: [u64; 2] = [24, 26];

/// winget installs the newest release of an LTS line, so a constraint fits
/// when the top of every candidate line satisfies it (">=24.11" does, "^24"
/// does not once 26 is LTS).
fn node_lts_fits(c: Option<&Constraint>) -> bool {
    c.is_none_or(|c| {
        NODE_LTS_MAJORS
            .iter()
            .all(|&m| c.matches(&Version::new(m, 999, 999)))
    })
}

fn windows_plan(
    tool: Tool,
    c: Option<&Constraint>,
    upgrade: bool,
    pin: Option<&str>,
) -> InstallPlan {
    let auto = |commands: Vec<String>| InstallPlan {
        commands,
        automatic: true,
        note: None,
    };
    let wg = |id: &str| {
        if upgrade {
            winget_upgrade(id)
        } else {
            winget(id)
        }
    };
    match tool {
        Tool::Git => auto(vec![wg("Git.Git")]),
        Tool::Node if node_lts_fits(c) => auto(vec![wg("OpenJS.NodeJS.LTS")]),
        Tool::Node => InstallPlan {
            commands: vec![],
            automatic: false,
            note: Some(
                "요구 버전이 Node.js LTS와 맞지 않아 자동으로 설치하지 않습니다. 버전 관리자(nvm-windows, Volta, fnm)로 요구 버전을 설치하세요."
                    .into(),
            ),
        },
        Tool::Pnpm => auto(vec![npm_global("pnpm", pin)]),
        Tool::Yarn => auto(yarn_commands(pin)),
        Tool::Bun => auto(vec![wg("Oven-sh.Bun")]),
        Tool::Rust => {
            if upgrade {
                auto(vec!["rustup update stable".into()])
            } else {
                auto(vec![
                    wg("Rustlang.Rustup"),
                    "rustup toolchain install stable".into(),
                    "rustup default stable".into(),
                ])
            }
        }
        // Build Tools already installed without the C++ workload: winget
        // refuses to reinstall, so add the workload with the VS installer.
        Tool::MsvcBuildTools => InstallPlan {
            commands: vec![format!(
                "{} --override \"--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended\" || \"%ProgramFiles(x86)%\\Microsoft Visual Studio\\Installer\\setup.exe\" modify --channelId VisualStudio.17.Release --productId Microsoft.VisualStudio.Product.BuildTools --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive --wait",
                winget("Microsoft.VisualStudio.2022.BuildTools")
            )],
            automatic: true,
            note: Some("설치에 10~20분 걸리고 관리자 권한 확인 창이 뜰 수 있습니다.".into()),
        },
        Tool::Python => match python_minor(c) {
            Some(m) => auto(vec![winget(&format!("Python.Python.{m}"))]),
            None => no_package(tool, c),
        },
        Tool::Go => auto(vec![wg("GoLang.Go")]),
        Tool::DotNet => {
            let Some(major) = dotnet_major(c) else {
                return no_package(tool, c);
            };
            let id = format!("Microsoft.DotNet.SDK.{major}");
            // The same major may be installed in an older feature band.
            let command = if upgrade {
                format!("{} || {}", winget(&id), winget_upgrade(&id))
            } else {
                winget(&id)
            };
            InstallPlan {
                commands: vec![command],
                automatic: true,
                note: dotnet_band(c).map(dotnet_band_note),
            }
        }
        Tool::Java => match java_major(c) {
            Some(m) => auto(vec![winget(&format!("EclipseAdoptium.Temurin.{m}.JDK"))]),
            None => no_package(tool, c),
        },
        Tool::CMake => auto(vec![wg("Kitware.CMake")]),
        Tool::Maven | Tool::Gradle => InstallPlan {
            commands: vec![],
            automatic: false,
            note: Some(format!(
                "{}는 자동 설치를 지원하지 않습니다. 저장소에 래퍼(mvnw/gradlew)를 추가하거나 직접 설치하세요.",
                tool.name()
            )),
        },
    }
}

fn mac_plan(tool: Tool, c: Option<&Constraint>, upgrade: bool, pin: Option<&str>) -> InstallPlan {
    let verb = if upgrade { "upgrade" } else { "install" };
    let brew = |f: &str| InstallPlan {
        commands: vec![format!("brew {verb} {f}")],
        automatic: true,
        note: None,
    };
    match tool {
        Tool::Git => brew("git"),
        Tool::Node => brew("node"),
        Tool::Pnpm => InstallPlan {
            commands: vec![npm_global("pnpm", pin)],
            automatic: true,
            note: None,
        },
        Tool::Yarn => InstallPlan {
            commands: yarn_commands(pin),
            automatic: true,
            note: None,
        },
        Tool::Bun => brew("oven-sh/bun/bun"),
        Tool::Rust => {
            if upgrade {
                InstallPlan {
                    commands: vec!["rustup update stable".into()],
                    automatic: true,
                    note: None,
                }
            } else {
                InstallPlan {
                    commands: vec![
                        "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y"
                            .into(),
                    ],
                    automatic: true,
                    note: None,
                }
            }
        }
        Tool::MsvcBuildTools => InstallPlan {
            commands: vec![],
            automatic: false,
            note: Some("Xcode Command Line Tools를 설치하세요: xcode-select --install".into()),
        },
        Tool::Python => match python_minor(c) {
            Some(m) => brew(&format!("python@{m}")),
            None => no_package(tool, c),
        },
        Tool::Go => brew("go"),
        Tool::DotNet => brew("dotnet"),
        Tool::Java => match java_major(c) {
            Some(m) => brew(&format!("openjdk@{m}")),
            None => no_package(tool, c),
        },
        Tool::Maven => brew("maven"),
        Tool::Gradle => brew("gradle"),
        Tool::CMake => brew("cmake"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_from_tool_output() {
        assert_eq!(
            read_version(
                Tool::DotNet,
                "6.0.400 [C:\\dotnet\\sdk]\n8.0.204 [C:\\dotnet\\sdk]"
            ),
            Some(Version::new(8, 0, 204))
        );
        assert_eq!(
            read_version(
                Tool::Java,
                "openjdk version \"21.0.2\" 2024-01-16\nOpenJDK Runtime"
            ),
            Some(Version::new(21, 0, 2))
        );
        assert_eq!(
            read_version(Tool::Java, "java version \"1.8.0_391\""),
            Some(Version::new(8, 0, 0))
        );
        assert_eq!(
            read_version(Tool::Node, "v20.11.1"),
            Some(Version::new(20, 11, 1))
        );
        assert_eq!(
            read_version(Tool::Python, "Python 3.12.2"),
            Some(Version::new(3, 12, 2))
        );
        assert_eq!(
            read_version(Tool::MsvcBuildTools, "17.9.6"),
            Some(Version::new(17, 9, 6))
        );
    }

    #[test]
    fn picks_installer_versions() {
        assert_eq!(
            python_minor(Constraint::pep440(">=3.9,<3.12").as_ref()).as_deref(),
            Some("3.11")
        );
        assert_eq!(python_minor(None).as_deref(), Some("3.13"));
        assert_eq!(python_minor(Constraint::pep440("<3.8").as_ref()), None);
        assert_eq!(java_major(Constraint::at_least("17").as_ref()), Some(21));
        assert_eq!(java_major(Constraint::pin("11", false).as_ref()), Some(11));
        assert_eq!(java_major(Constraint::pin("9", false).as_ref()), None);
        assert_eq!(dotnet_major(Constraint::at_least("9.0").as_ref()), Some(9));
        assert_eq!(dotnet_major(Constraint::npm("<9").as_ref()), Some(8));
        assert_eq!(dotnet_major(Constraint::npm("<6").as_ref()), None);
        assert!(
            !install_plan(
                Tool::Python,
                Constraint::pep440("<3.8").as_ref(),
                false,
                None
            )
            .automatic
        );
        let band = Constraint::dotnet_sdk("8.0.300", None)
            .unwrap()
            .and(&Constraint::at_least("8.0").unwrap());
        assert_eq!(dotnet_band(Some(&band)).as_deref(), Some("8.0.3xx"));
        assert_eq!(dotnet_band(Constraint::at_least("8.0").as_ref()), None);
    }

    #[cfg(windows)]
    #[test]
    fn installed_tools_are_not_reinstalled() {
        let msvc = install_plan(Tool::MsvcBuildTools, None, false, None);
        assert!(msvc.commands[0].contains(
            r#"|| "%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\setup.exe" modify "#
        ));
        let c = Constraint::dotnet_sdk("8.0.300", None);
        let dotnet = install_plan(Tool::DotNet, c.as_ref(), true, None);
        assert!(dotnet.commands[0].contains("|| winget upgrade --id Microsoft.DotNet.SDK.8 "));
        assert!(dotnet.note.unwrap().contains("8.0.3xx"));
        assert!(!install_plan(Tool::DotNet, c.as_ref(), false, None).commands[0].contains("||"));
    }

    #[test]
    fn node_and_yarn_plans() {
        assert!(node_lts_fits(None));
        assert!(node_lts_fits(Constraint::npm(">=18").as_ref()));
        assert!(!node_lts_fits(Constraint::pin("20.11.0", false).as_ref()));
        assert!(node_lts_fits(Constraint::npm(">=24.11").as_ref()));
        assert!(!node_lts_fits(Constraint::npm("^24.11").as_ref()));
        assert!(!node_lts_fits(Constraint::npm(">=18 <24.5").as_ref()));
        assert_eq!(
            yarn_commands(Some("1.22.19")),
            ["npm install -g yarn@1.22.19 --force"]
        );
        let berry = yarn_commands(Some("4.1.0"));
        assert!(
            berry[1].contains("enable yarn") && berry[2].ends_with("prepare yarn@4.1.0 --activate")
        );
        if cfg!(windows) {
            assert!(
                berry[1..]
                    .iter()
                    .all(|c| c.starts_with(r#""%APPDATA%\npm\corepack.cmd" "#))
            );
            assert!(berry[1].ends_with(r#"--install-directory "%APPDATA%\npm""#));
        }
        assert_eq!(
            installed_versions(Tool::DotNet, "6.0.400 [C:\\sdk]\n8.0.204 [C:\\sdk]").len(),
            2
        );
    }
}
