//! Reading what a repository needs to build from its own files.

use crate::tools::Tool;
use crate::version::Constraint;
use regex::Regex;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Requirement {
    pub tool: Tool,
    pub constraint: Option<Constraint>,
    /// Files and fields the requirement came from.
    pub sources: Vec<String>,
    /// Exact version to install when the project pins one (packageManager).
    pub pin: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BuildCommand {
    pub label: String,
    pub command: String,
    pub cwd: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub requirements: Vec<Requirement>,
    pub builds: Vec<BuildCommand>,
    pub notes: Vec<String>,
    /// Channel from rust-toolchain(.toml), installed with rustup if missing.
    pub rust_toolchain: Option<String>,
}

impl Profile {
    fn need(&mut self, tool: Tool, constraint: Option<Constraint>, source: impl Into<String>) {
        self.need_pinned(tool, constraint, source, None)
    }

    fn need_pinned(
        &mut self,
        tool: Tool,
        constraint: Option<Constraint>,
        source: impl Into<String>,
        pin: Option<String>,
    ) {
        let source = source.into();
        if let Some(r) = self.requirements.iter_mut().find(|r| r.tool == tool) {
            if !r.sources.contains(&source) {
                r.sources.push(source);
            }
            r.constraint = match (r.constraint.take(), constraint) {
                (Some(a), Some(b)) => Some(a.and(&b)),
                (a, b) => a.or(b),
            };
            if r.pin.is_none() {
                r.pin = pin;
            }
        } else {
            self.requirements.push(Requirement {
                tool,
                constraint,
                sources: vec![source],
                pin,
            });
        }
    }

    fn build(&mut self, label: impl Into<String>, command: impl Into<String>, cwd: &Path) {
        self.builds.push(BuildCommand {
            label: label.into(),
            command: command.into(),
            cwd: cwd.to_path_buf(),
        });
    }
}

/// Values from repository files that end up in install commands.
fn safe_version(v: &str) -> bool {
    !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

fn safe_channel(ch: &str) -> bool {
    !ch.is_empty()
        && !ch.starts_with('-')
        && ch
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// A range that is present but unreadable is ignored, with a note.
fn range(
    p: &mut Profile,
    raw: Option<&str>,
    src: &str,
    parse: fn(&str) -> Option<Constraint>,
) -> Option<Constraint> {
    let raw = raw?;
    let c = parse(raw);
    let t = raw.trim();
    if c.is_none() && !(t.is_empty() || t == "*" || t.eq_ignore_ascii_case("latest")) {
        p.notes.push(format!(
            "{src}의 버전 조건 ‘{t}’을 해석하지 못해 버전은 확인하지 않습니다."
        ));
    }
    c
}

fn read(p: &Path) -> Option<String> {
    let text = std::fs::read_to_string(p).ok()?;
    Some(match text.strip_prefix('\u{feff}') {
        Some(t) => t.to_string(),
        None => text,
    })
}

/// "src-tauri/Cargo.toml" style label relative to the repository root.
fn label(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .display()
        .to_string()
        .replace('\\', "/")
}

pub fn analyze(root: &Path) -> Profile {
    let mut p = Profile::default();
    p.need(Tool::Git, None, "Git 저장소");

    let mut dirs = vec![root.to_path_buf()];
    let root_has_manifest = has_manifest(root);
    let is_js_workspace = read(&root.join("package.json"))
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .is_some_and(|v| v.get("workspaces").is_some())
        || root.join("pnpm-workspace.yaml").exists();
    if let Ok(entries) = std::fs::read_dir(root) {
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .filter(|d| {
                let name = d
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                !name.starts_with('.')
                    && !matches!(
                        name.as_str(),
                        "node_modules" | "target" | "dist" | "build" | "vendor"
                    )
            })
            .filter(|d| has_manifest(d))
            .collect();
        children.sort();
        for c in children {
            let name = c
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            // Tauri's Rust half always builds separately; other sub-projects
            // only when the root has no build of its own.
            if name == "src-tauri" || (!root_has_manifest && !is_js_workspace) {
                dirs.push(c);
            }
        }
    }

    for d in &dirs {
        detect_node(root, d, &mut p);
        detect_python(root, d, &mut p);
        detect_go(root, d, &mut p);
        detect_dotnet(root, d, &mut p);
        detect_java(root, d, &mut p);
        detect_cmake(root, d, &mut p);
        detect_rust(root, d, &mut p);
    }
    if p.builds.is_empty() {
        p.notes.push(
            "빌드 방법을 알 수 있는 파일(package.json, Cargo.toml, go.mod 등)을 찾지 못했습니다."
                .into(),
        );
    }
    p
}

fn has_manifest(d: &Path) -> bool {
    [
        "package.json",
        "Cargo.toml",
        "go.mod",
        "pyproject.toml",
        "requirements.txt",
        "setup.py",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "CMakeLists.txt",
        "global.json",
    ]
    .iter()
    .any(|f| d.join(f).exists())
        || dotnet_projects(d).next().is_some()
}

fn detect_node(root: &Path, d: &Path, p: &mut Profile) {
    let pkg_path = d.join("package.json");
    let Some(pkg) =
        read(&pkg_path).and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
    else {
        return;
    };
    let src = label(root, &pkg_path);

    let engines_node = pkg.pointer("/engines/node").and_then(|v| v.as_str());
    let c = range(
        p,
        engines_node,
        &format!("{src} engines.node"),
        Constraint::npm,
    );
    p.need(
        Tool::Node,
        c,
        match engines_node {
            Some(_) => format!("{src} engines.node"),
            None => src.clone(),
        },
    );
    if let Some(v) = pkg.pointer("/volta/node").and_then(|v| v.as_str()) {
        p.need(
            Tool::Node,
            Constraint::pin(v, false),
            format!("{src} volta.node"),
        );
    }
    for f in [".nvmrc", ".node-version"] {
        if let Some(v) = read(&d.join(f)) {
            let v = v.trim();
            if v.starts_with("lts") || v == "node" || v.is_empty() {
                p.need(Tool::Node, None, label(root, &d.join(f)));
            } else {
                p.need(
                    Tool::Node,
                    Constraint::pin(v, false),
                    label(root, &d.join(f)),
                );
            }
        }
    }

    // Package manager: the packageManager field wins over lockfiles.
    let declared = pkg.get("packageManager").and_then(|v| v.as_str()).map(|s| {
        let (name, ver) = s.split_once('@').unwrap_or((s, ""));
        let ver = ver.split('+').next().unwrap_or("").to_string();
        (name.to_string(), ver)
    });
    let lock = |f: &str| d.join(f).exists() || root.join(f).exists();
    let pm = match declared.as_ref().map(|(n, _)| n.as_str()) {
        Some("pnpm") => "pnpm",
        Some("yarn") => "yarn",
        Some("bun") => "bun",
        Some("npm") => "npm",
        _ if lock("pnpm-lock.yaml") => "pnpm",
        _ if lock("yarn.lock") => "yarn",
        _ if lock("bun.lockb") || lock("bun.lock") => "bun",
        _ => "npm",
    };
    let pm_tool = match pm {
        "pnpm" => Some(Tool::Pnpm),
        "yarn" => Some(Tool::Yarn),
        "bun" => Some(Tool::Bun),
        _ => None,
    };
    if let Some(tool) = pm_tool {
        if let Some((_, ver)) = &declared
            && !ver.is_empty()
            && !safe_version(ver)
        {
            p.notes.push(format!(
                "{src} packageManager의 버전 ‘{ver}’이 올바르지 않아 무시합니다."
            ));
        }
        match &declared {
            Some((_, ver)) if safe_version(ver) => p.need_pinned(
                tool,
                Constraint::pin(ver, false),
                format!("{src} packageManager"),
                Some(ver.clone()),
            ),
            _ => p.need(tool, None, format!("{src} 잠금 파일")),
        }
        if let Some(e) = pkg
            .pointer(&format!("/engines/{pm}"))
            .and_then(|v| v.as_str())
        {
            let field = format!("{src} engines.{pm}");
            let c = range(p, Some(e), &field, Constraint::npm);
            p.need(tool, c, field);
        }
    }

    // Workspace members are installed from the root.
    let at_root = d == root;
    if at_root || !root.join("package.json").exists() {
        let install = match pm {
            "pnpm" if lock("pnpm-lock.yaml") => "pnpm install --frozen-lockfile",
            "pnpm" => "pnpm install",
            "yarn" => "yarn install",
            "bun" => "bun install",
            _ if d.join("package-lock.json").exists() => "npm ci",
            _ => "npm install",
        };
        p.build("의존성 설치", install, d);
    }
    if pkg.pointer("/scripts/build").is_some() {
        p.build("빌드", format!("{pm} run build"), d);
    }
}

fn detect_rust(root: &Path, d: &Path, p: &mut Profile) {
    let cargo = d.join("Cargo.toml");
    let Some(text) = read(&cargo) else { return };
    let src = label(root, &cargo);
    let manifest: Option<toml::Table> = text.parse().ok();
    let root_manifest: Option<toml::Table> = (d != root)
        .then(|| read(&root.join("Cargo.toml"))?.parse().ok())
        .flatten();
    let package_value = |key: &str| {
        let own = manifest.as_ref()?.get("package").and_then(|p| p.get(key));
        if let Some(v) = own.and_then(|v| v.as_str()) {
            return Some(v.to_string());
        }
        [manifest.as_ref(), root_manifest.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|m| {
                m.get("workspace")?
                    .get("package")?
                    .get(key)?
                    .as_str()
                    .map(str::to_string)
            })
    };
    let rust_version = package_value("rust-version");
    // Without rust-version, the edition still needs a recent enough compiler.
    let edition_minimum = match package_value("edition").as_deref() {
        Some("2024") => Some("1.85"),
        Some("2021") => Some("1.56"),
        _ => None,
    };
    let (minimum, source) = match (&rust_version, edition_minimum) {
        (Some(v), _) => (Some(v.as_str()), format!("{src} rust-version")),
        (None, Some(v)) => (Some(v), format!("{src} edition")),
        (None, None) => (None, src.clone()),
    };
    p.need(Tool::Rust, minimum.and_then(Constraint::at_least), source);

    for f in ["rust-toolchain.toml", "rust-toolchain"] {
        let path = d.join(f);
        let Some(t) = read(&path) else { continue };
        let channel = t
            .parse::<toml::Table>()
            .ok()
            .and_then(|tbl| {
                tbl.get("toolchain")?
                    .get("channel")?
                    .as_str()
                    .map(str::to_string)
            })
            .or_else(|| Some(t.trim().to_string()).filter(|s| !s.contains('[') && !s.is_empty()));
        if let Some(ch) = channel.as_ref().filter(|c| !safe_channel(c)) {
            p.notes.push(format!(
                "{}의 Rust 툴체인 ‘{ch}’이 올바르지 않아 무시합니다.",
                label(root, &path)
            ));
        } else if let Some(ch) = channel {
            p.notes.push(format!(
                "{}이 Rust 툴체인 {ch}을 지정합니다.",
                label(root, &path)
            ));
            p.rust_toolchain = Some(ch);
        }
        break;
    }

    let gnu = p
        .rust_toolchain
        .as_deref()
        .is_some_and(|c| c.contains("gnu"));
    if cfg!(windows) && !gnu {
        p.need(
            Tool::MsvcBuildTools,
            None,
            format!("{src} (Windows MSVC 링커)"),
        );
    }
    // A member of a parent Cargo workspace is built from there.
    let is_member = d != root && root.join("Cargo.toml").exists();
    if !is_member {
        p.build("Rust 빌드", "cargo build", d);
    }
}

fn detect_go(root: &Path, d: &Path, p: &mut Profile) {
    let gomod = d.join("go.mod");
    let Some(text) = read(&gomod) else { return };
    let src = label(root, &gomod);
    let go_line = text.lines().find_map(|l| {
        l.trim()
            .strip_prefix("go ")
            .map(str::trim)
            .map(str::to_string)
    });
    p.need(
        Tool::Go,
        go_line.as_deref().and_then(Constraint::at_least),
        match &go_line {
            Some(_) => format!("{src} go 지시어"),
            None => src,
        },
    );
    p.build("Go 빌드", "go build ./...", d);
}

fn detect_python(root: &Path, d: &Path, p: &mut Profile) {
    let pyproject = d.join("pyproject.toml");
    let reqs = d.join("requirements.txt");
    let setup = d.join("setup.py");
    if !pyproject.exists() && !reqs.exists() && !setup.exists() {
        return;
    }
    let mut constraint = None;
    let mut src = label(
        root,
        if pyproject.exists() {
            &pyproject
        } else if reqs.exists() {
            &reqs
        } else {
            &setup
        },
    );
    if let Some(tbl) = read(&pyproject).and_then(|t| t.parse::<toml::Table>().ok()) {
        if let Some(rp) = tbl
            .get("project")
            .and_then(|p| p.get("requires-python"))
            .and_then(|v| v.as_str())
        {
            src = format!("{src} requires-python");
            constraint = range(p, Some(rp), &src, Constraint::pep440);
        } else if let Some(py) = tbl
            .get("tool")
            .and_then(|t| t.get("poetry"))
            .and_then(|p| p.get("dependencies"))
            .and_then(|d| d.get("python"))
            .and_then(|v| v.as_str())
        {
            src = format!("{src} tool.poetry python");
            constraint = range(p, Some(py), &src, Constraint::npm);
        }
    }
    p.need(Tool::Python, constraint, src);
    if let Some(v) = read(&d.join(".python-version")) {
        p.need(
            Tool::Python,
            Constraint::pin(v.lines().next().unwrap_or(""), true),
            label(root, &d.join(".python-version")),
        );
    }

    let (py, venv_py) = if cfg!(windows) {
        ("python", r".venv\Scripts\python")
    } else {
        ("python3", ".venv/bin/python")
    };
    p.build("가상환경 만들기 (.venv)", format!("{py} -m venv .venv"), d);
    if reqs.exists() {
        p.build(
            "의존성 설치",
            format!("{venv_py} -m pip install -r requirements.txt"),
            d,
        );
    }
    if pyproject.exists() || setup.exists() {
        p.build(
            "패키지 빌드·설치",
            format!("{venv_py} -m pip install -e ."),
            d,
        );
    }
}

fn dotnet_projects(d: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|e| {
                e == "csproj" || e == "fsproj" || e == "vbproj" || e == "sln" || e == "slnx"
            })
        })
}

fn detect_dotnet(root: &Path, d: &Path, p: &mut Profile) {
    let mut projects: Vec<PathBuf> = dotnet_projects(d).collect();
    let global = d.join("global.json");
    if projects.is_empty() && !global.exists() {
        return;
    }
    projects.sort();
    let tfm = Regex::new(r"<TargetFrameworks?>\s*([^<]+)</TargetFrameworks?>").unwrap();
    let mut constraint = None;
    let mut sources = vec![];
    let sdk = read(&global)
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|j| j.get("sdk").cloned());
    if let Some(v) = sdk.as_ref().and_then(|s| s.get("version")?.as_str()) {
        let roll = sdk.as_ref().and_then(|s| s.get("rollForward")?.as_str());
        constraint = Constraint::dotnet_sdk(v, roll);
        sources.push(format!("{} sdk.version", label(root, &global)));
    }
    for proj in projects
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e != "sln" && e != "slnx"))
    {
        if let Some(c) = read(proj).and_then(|t| tfm.captures(&t).map(|c| c[1].to_string())) {
            // "net8.0;net6.0" -> highest modern .NET target
            let best = c
                .split(';')
                .filter_map(|t| t.trim().strip_prefix("net"))
                .filter(|v| {
                    v.contains('.') && !v.starts_with("standard") && !v.starts_with("coreapp")
                })
                .filter_map(crate::version::parse_loose)
                .max();
            if let Some(v) = best {
                let at = Constraint::at_least(&format!("{}.{}", v.major, v.minor));
                constraint = match (constraint, at) {
                    (Some(a), Some(b)) => Some(a.and(&b)),
                    (a, b) => a.or(b),
                };
                sources.push(format!("{} TargetFramework", label(root, proj)));
            }
        }
    }
    if sources.is_empty() {
        sources.push(label(root, projects.first().unwrap_or(&global)));
    }
    for (i, s) in sources.into_iter().enumerate() {
        p.need(
            Tool::DotNet,
            if i == 0 { constraint.clone() } else { None },
            s,
        );
    }
    let sln = projects
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "sln" || e == "slnx"));
    let sln_name = sln.map(|s| s.file_name().unwrap().to_string_lossy().into_owned());
    match sln_name {
        Some(n) if !n.contains(['"', '%', '!', '^']) => {
            p.build(".NET 빌드", format!("dotnet build \"{n}\""), d)
        }
        Some(n) => p.notes.push(format!(
            "솔루션 파일 이름 ‘{n}’에 명령에 쓸 수 없는 문자가 있어 빌드 명령을 만들지 않았습니다."
        )),
        None if !projects.is_empty() => p.build(".NET 빌드", "dotnet build", d),
        None => {}
    }
}

fn detect_java(root: &Path, d: &Path, p: &mut Profile) {
    let pom = d.join("pom.xml");
    let gradle = [d.join("build.gradle.kts"), d.join("build.gradle")]
        .into_iter()
        .find(|f| f.exists());
    if let Some(text) = read(&pom) {
        let re = Regex::new(
            r"<(?:maven\.compiler\.release|maven\.compiler\.source|java\.version|release)>\s*([\d.]+)\s*<",
        )
        .unwrap();
        let ver = re.captures(&text).map(|c| c[1].to_string());
        p.need(
            Tool::Java,
            ver.as_deref().and_then(Constraint::at_least),
            label(root, &pom),
        );
        let wrapper = d.join("mvnw").exists() || d.join("mvnw.cmd").exists();
        if !wrapper {
            p.need(Tool::Maven, None, label(root, &pom));
        }
        let mvn = match (wrapper, cfg!(windows)) {
            (true, true) => r".\mvnw.cmd",
            (true, false) => "./mvnw",
            _ => "mvn",
        };
        p.build(
            "Maven 빌드 (테스트 제외)",
            format!("{mvn} -B package -DskipTests"),
            d,
        );
    } else if let Some(g) = gradle {
        let text = read(&g).unwrap_or_default();
        let re = Regex::new(r"(?:languageVersion(?:\.set\()?\s*=?\s*JavaLanguageVersion\.of\((\d+)\)|JavaVersion\.VERSION_(\d+)|sourceCompatibility\s*=\s*['\x22]?(\d+))").unwrap();
        // A toolchain asks for exactly that major; the others are minimums.
        let constraint = re.captures(&text).and_then(|c| match c.get(1) {
            Some(toolchain) => Constraint::pin(toolchain.as_str(), false),
            None => c
                .iter()
                .skip(2)
                .flatten()
                .next()
                .and_then(|m| Constraint::at_least(m.as_str())),
        });
        p.need(Tool::Java, constraint, label(root, &g));
        let wrapper = d.join("gradlew").exists() || d.join("gradlew.bat").exists();
        if !wrapper {
            p.need(Tool::Gradle, None, label(root, &g));
        }
        let cmd = match (wrapper, cfg!(windows)) {
            (true, true) => r".\gradlew.bat",
            (true, false) => "./gradlew",
            _ => "gradle",
        };
        p.build(
            "Gradle 빌드 (테스트 제외)",
            format!("{cmd} build -x test"),
            d,
        );
    }
}

fn detect_cmake(root: &Path, d: &Path, p: &mut Profile) {
    let f = d.join("CMakeLists.txt");
    let Some(text) = read(&f) else { return };
    // Only when CMake is the project's own build, not a native part of a
    // Rust/Node/Python package.
    if ["Cargo.toml", "package.json", "pyproject.toml", "setup.py"]
        .iter()
        .any(|m| d.join(m).exists())
    {
        return;
    }
    let re = Regex::new(r"(?i)cmake_minimum_required\s*\(\s*VERSION\s+([\d.]+)").unwrap();
    let ver = re.captures(&text).map(|c| c[1].to_string());
    p.need(
        Tool::CMake,
        ver.as_deref().and_then(Constraint::at_least),
        label(root, &f),
    );
    p.need(
        Tool::MsvcBuildTools,
        None,
        format!("{} (C/C++ 컴파일러)", label(root, &f)),
    );
    p.build("CMake 구성", "cmake -S . -B build", d);
    p.build("CMake 빌드", "cmake --build build", d);
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::Version;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("edwin-req-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn req(p: &Profile, t: Tool) -> &Requirement {
        p.requirements
            .iter()
            .find(|r| r.tool == t)
            .unwrap_or_else(|| panic!("no {t:?}"))
    }

    #[test]
    fn tauri_pnpm_project() {
        let d = tmp();
        std::fs::write(
            d.join("package.json"),
            r#"{"name":"folder-ai","packageManager":"pnpm@9.12.0","engines":{"node":">=20"},"scripts":{"build":"vite build"}}"#,
        )
        .unwrap();
        std::fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(d.join(".nvmrc"), "20.11.0\n").unwrap();
        std::fs::create_dir_all(d.join("src-tauri")).unwrap();
        std::fs::write(
            d.join("src-tauri/Cargo.toml"),
            "[package]\nname='app'\nrust-version='1.77'\n",
        )
        .unwrap();
        std::fs::write(
            d.join("src-tauri/rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.80.0\"\n",
        )
        .unwrap();

        let p = analyze(&d);
        let node = req(&p, Tool::Node);
        let c = node.constraint.as_ref().unwrap();
        assert!(c.matches(&Version::new(20, 12, 0)) && !c.matches(&Version::new(22, 0, 0)));
        assert_eq!(node.sources, ["package.json engines.node", ".nvmrc"]);
        let pnpm = req(&p, Tool::Pnpm);
        assert_eq!(pnpm.pin.as_deref(), Some("9.12.0"));
        let rust = req(&p, Tool::Rust);
        assert!(
            !rust
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(1, 76, 0))
        );
        assert_eq!(p.rust_toolchain.as_deref(), Some("1.80.0"));
        let cmds: Vec<_> = p.builds.iter().map(|b| b.command.as_str()).collect();
        assert_eq!(
            cmds,
            [
                "pnpm install --frozen-lockfile",
                "pnpm run build",
                "cargo build"
            ]
        );
        assert_eq!(p.builds[2].cwd, d.join("src-tauri"));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn python_go_dotnet() {
        let d = tmp();
        std::fs::write(
            d.join("pyproject.toml"),
            "[project]\nname='x'\nrequires-python='>=3.10,<3.13'\n",
        )
        .unwrap();
        std::fs::write(d.join("go.mod"), "module x\n\ngo 1.22\n").unwrap();
        std::fs::write(d.join("App.csproj"), "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>").unwrap();
        std::fs::write(
            d.join("global.json"),
            r#"{"sdk":{"version":"8.0.100","rollForward":"latestFeature"}}"#,
        )
        .unwrap();
        let p = analyze(&d);
        let dotnet = req(&p, Tool::DotNet).constraint.as_ref().unwrap();
        assert!(
            dotnet.matches(&Version::new(8, 0, 204)) && !dotnet.matches(&Version::new(9, 0, 100))
        );
        assert!(
            req(&p, Tool::Python)
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(3, 12, 0))
        );
        assert!(
            !req(&p, Tool::Go)
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(1, 21, 0))
        );
        assert!(
            !req(&p, Tool::DotNet)
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(7, 0, 100))
        );
        assert!(p.builds.iter().any(|b| b.command == "go build ./..."));
        assert!(p.builds.iter().any(|b| b.command == "dotnet build"));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn subprojects_when_root_is_empty() {
        let d = tmp();
        std::fs::create_dir_all(d.join("backend")).unwrap();
        std::fs::write(
            d.join("backend/pom.xml"),
            "<project><properties><java.version>17</java.version></properties></project>",
        )
        .unwrap();
        std::fs::write(d.join("backend/mvnw"), "").unwrap();
        let p = analyze(&d);
        assert!(
            req(&p, Tool::Java)
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(21, 0, 0))
        );
        assert!(p.requirements.iter().all(|r| r.tool != Tool::Maven));
        assert_eq!(p.builds[0].cwd, d.join("backend"));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn unsafe_values_are_ignored() {
        let d = tmp();
        std::fs::write(
            d.join("package.json"),
            r#"{"packageManager":"pnpm@9.0.0&calc","engines":{"node":">=18 <20 &&"}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(d.join("src-tauri")).unwrap();
        std::fs::write(d.join("src-tauri/Cargo.toml"), "[package]\nname='app'\n").unwrap();
        std::fs::write(d.join("src-tauri/rust-toolchain"), "stable & calc\n").unwrap();
        let p = analyze(&d);
        let pnpm = req(&p, Tool::Pnpm);
        assert!(pnpm.pin.is_none() && pnpm.constraint.is_none());
        assert!(req(&p, Tool::Node).constraint.is_none());
        assert!(p.rust_toolchain.is_none());
        assert_eq!(p.notes.len(), 3, "{:?}", p.notes);
        assert!(safe_version("4.1.0-rc.1+sha") && safe_channel("nightly-2024-01-01"));
        assert!(!safe_version("1.0;x") && !safe_channel("1.80 x") && !safe_channel("--force"));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn rust_workspace_version_and_edition() {
        let d = tmp();
        std::fs::create_dir_all(d.join("src-tauri")).unwrap();
        let rust = |p: &Profile| req(p, Tool::Rust).constraint.clone().unwrap();
        std::fs::write(
            d.join("Cargo.toml"),
            "[package]\nname='root'\nrust-version={ workspace = true }\n[workspace]\nmembers=['src-tauri']\n[workspace.package]\nrust-version='1.80'\n",
        )
        .unwrap();
        let p = analyze(&d);
        assert!(!rust(&p).matches(&Version::new(1, 79, 0)));

        std::fs::write(
            d.join("Cargo.toml"),
            "[workspace]\nmembers=['src-tauri']\n[workspace.package]\nedition='2024'\n",
        )
        .unwrap();
        std::fs::write(
            d.join("src-tauri/Cargo.toml"),
            "[package]\nname='app'\nedition.workspace=true\n",
        )
        .unwrap();
        let p = analyze(&d);
        let c = rust(&p);
        assert!(!c.matches(&Version::new(1, 84, 0)) && c.matches(&Version::new(1, 85, 0)));

        std::fs::write(
            d.join("src-tauri/Cargo.toml"),
            "[package]\nname='app'\nedition='2021'\n",
        )
        .unwrap();
        let p = analyze(&d.join("src-tauri"));
        assert!(!rust(&p).matches(&Version::new(1, 55, 0)));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn gradle_toolchain_is_an_exact_major() {
        let d = tmp();
        std::fs::write(
            d.join("build.gradle.kts"),
            "java { toolchain { languageVersion.set(JavaLanguageVersion.of(17)) } }",
        )
        .unwrap();
        let p = analyze(&d);
        let c = req(&p, Tool::Java).constraint.clone().unwrap();
        assert!(c.matches(&Version::new(17, 0, 9)) && !c.matches(&Version::new(21, 0, 0)));
        std::fs::write(d.join("build.gradle"), "sourceCompatibility = '17'").unwrap();
        std::fs::remove_file(d.join("build.gradle.kts")).unwrap();
        let p = analyze(&d);
        assert!(
            req(&p, Tool::Java)
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(21, 0, 0))
        );
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn files_with_a_bom_are_read() {
        let d = tmp();
        std::fs::write(
            d.join("package.json"),
            "\u{feff}{\"engines\":{\"node\":\">=20\"}}",
        )
        .unwrap();
        std::fs::write(d.join("App.csproj"), "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>").unwrap();
        std::fs::write(
            d.join("global.json"),
            "\u{feff}{\"sdk\":{\"version\":\"8.0.300\"}}",
        )
        .unwrap();
        let p = analyze(&d);
        assert!(
            !req(&p, Tool::Node)
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(18, 0, 0))
        );
        assert!(
            !req(&p, Tool::DotNet)
                .constraint
                .as_ref()
                .unwrap()
                .matches(&Version::new(8, 0, 204))
        );
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn nothing_buildable() {
        let d = tmp();
        let p = analyze(&d);
        assert!(p.builds.is_empty() && !p.notes.is_empty());
        std::fs::remove_dir_all(d).ok();
    }
}
