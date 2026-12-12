//! Finding local Git repositories by the name used in a request.

use crate::model::RepoCandidate;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_DEPTH: usize = 4;
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "bin",
    "obj",
    "vendor",
    "venv",
    ".venv",
    "AppData",
    "Library",
    "Applications",
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "ProgramData",
    "$Recycle.Bin",
    "System Volume Information",
    "Pictures",
    "Music",
    "Videos",
    "Movies",
];

/// Folders that usually hold repositories.
pub fn default_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = dirs::home_dir() {
        for sub in [
            "source/repos",
            "repos",
            "git",
            "dev",
            "projects",
            "Projects",
            "code",
            "src",
            "workspace",
            "work",
            "Documents/GitHub",
            "Documents/repos",
            "Desktop",
        ] {
            roots.push(home.join(sub));
        }
        roots.push(home.clone());
    }
    #[cfg(windows)]
    for drive in ["C:\\", "D:\\", "E:\\"] {
        for sub in [
            "dev",
            "git",
            "repos",
            "src",
            "work",
            "projects",
            "workspace",
            "source",
        ] {
            roots.push(PathBuf::from(drive).join(sub));
        }
    }
    roots
}

#[derive(Debug, Clone)]
pub struct LocalRepo {
    pub name: String,
    pub path: PathBuf,
    pub remote: Option<String>,
    pub modified: Option<SystemTime>,
}

/// All repositories under `roots`, deduplicated.
pub fn scan(roots: &[PathBuf]) -> Vec<LocalRepo> {
    let mut found: Vec<LocalRepo> = Vec::new();
    for root in roots {
        if root.is_dir() {
            // The home folder itself is scanned shallowly: its children are
            // covered by the specific roots.
            let depth = if Some(root.as_path()) == dirs::home_dir().as_deref() {
                2
            } else {
                MAX_DEPTH
            };
            walk(root, depth, &mut found);
        }
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|r| seen.insert(normalize_path(&r.path)));
    found
}

fn normalize_path(p: &Path) -> String {
    let s = std::fs::canonicalize(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .display()
        .to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<LocalRepo>) {
    let git = dir.join(".git");
    if git.exists() {
        out.push(LocalRepo {
            name: dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: dir.to_path_buf(),
            remote: read_remote(&git),
            modified: std::fs::metadata(&git).and_then(|m| m.modified()).ok(),
        });
        // Nested repositories (submodules) are not separate targets.
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || SKIP_DIRS.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
            continue;
        }
        walk(&e.path(), depth - 1, out);
    }
}

/// `origin` URL from .git/config (a worktree's .git is a file: skip).
fn read_remote(git: &Path) -> Option<String> {
    let cfg = std::fs::read_to_string(git.join("config")).ok()?;
    let mut in_origin = false;
    for line in cfg.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_origin = l == r#"[remote "origin"]"#;
        } else if in_origin
            && let Some(url) = l
                .strip_prefix("url")
                .map(|r| r.trim_start().trim_start_matches('=').trim())
        {
            return Some(url.to_string());
        }
    }
    None
}

fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Repositories matching `hint`, best first. Without a hint, the most
/// recently used ones.
pub fn rank(repos: &[LocalRepo], hint: Option<&str>) -> Vec<RepoCandidate> {
    let mut scored: Vec<(u32, &LocalRepo, &'static str)> = match hint {
        None => repos.iter().map(|r| (0, r, "최근 사용")).collect(),
        Some(h) => {
            let h = squash(h);
            if h.is_empty() {
                return vec![];
            }
            repos
                .iter()
                .filter_map(|r| {
                    let n = squash(&r.name);
                    let remote_name = r
                        .remote
                        .as_deref()
                        .and_then(|u| {
                            u.trim_end_matches('/')
                                .trim_end_matches(".git")
                                .rsplit(['/', ':'])
                                .next()
                        })
                        .map(squash)
                        .unwrap_or_default();
                    if n == h {
                        Some((300, r, "이름 일치"))
                    } else if remote_name == h {
                        Some((250, r, "원격 저장소 이름 일치"))
                    } else if n.starts_with(&h) || n.ends_with(&h) {
                        Some((150, r, "이름 일부 일치"))
                    } else if n.contains(&h) || (h.len() >= 4 && h.contains(&n) && n.len() >= 3) {
                        Some((100, r, "이름 유사"))
                    } else {
                        None
                    }
                })
                .collect()
        }
    };
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.modified.cmp(&a.1.modified)));
    scored
        .into_iter()
        .take(12)
        .map(|(_, r, reason)| RepoCandidate {
            name: r.name.clone(),
            path: r.path.display().to_string(),
            remote: r.remote.clone(),
            reason: reason.into(),
        })
        .collect()
}

/// A single exact name match is unambiguous; anything else needs the user.
pub fn unambiguous(candidates: &[RepoCandidate]) -> Option<&RepoCandidate> {
    let exact: Vec<_> = candidates
        .iter()
        .filter(|c| c.reason == "이름 일치")
        .collect();
    if exact.len() == 1 {
        Some(exact[0])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(dir: &Path, rel: &str, remote: Option<&str>) {
        let git = dir.join(rel).join(".git");
        std::fs::create_dir_all(&git).unwrap();
        if let Some(url) = remote {
            std::fs::write(
                git.join("config"),
                format!("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = {url}\n"),
            )
            .unwrap();
        }
    }

    #[test]
    fn finds_and_ranks() {
        let tmp = std::env::temp_dir().join(format!("edwin-repos-{}", uuid::Uuid::new_v4()));
        mk(
            &tmp,
            "work/FolderAI",
            Some("git@github.com:me/FolderAI.git"),
        );
        mk(&tmp, "old/folderai-legacy", None);
        mk(&tmp, "x/checkout", Some("https://github.com/me/folder-ai"));
        mk(&tmp, "node_modules/FolderAI", None);
        let repos = scan(std::slice::from_ref(&tmp));
        assert_eq!(repos.len(), 3);
        let ranked = rank(&repos, Some("FolderAI"));
        assert_eq!(ranked[0].name, "FolderAI");
        assert_eq!(ranked[1].name, "checkout"); // matched by its remote
        assert_eq!(ranked.len(), 3);
        assert_eq!(unambiguous(&ranked).unwrap().name, "FolderAI");
        // A second clone with the same name: the user must choose.
        mk(&tmp, "y/FolderAI", None);
        let ranked = rank(&scan(std::slice::from_ref(&tmp)), Some("folder ai"));
        assert!(unambiguous(&ranked).is_none());
        std::fs::remove_dir_all(tmp).ok();
    }
}
