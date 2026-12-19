//! Assemble exactly one organization's effective configuration and skill set.
pub mod resolve;
#[cfg(test)]
mod tests;
pub mod workspace;
use anyhow::{Context, Result, ensure};
use edwin_core::edition::Bundle;
use serde_json::json;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn installer(bundle: &Bundle) -> PathBuf {
    let e = &bundle.edition;
    PathBuf::from(format!("dist/Edwin-{}-{}-Setup.exe", e.id, e.version))
}

pub fn verify(bundle: &Bundle) -> Result<()> {
    let path = installer(bundle);
    ensure!(path.is_file(), "설치 파일이 없습니다: {}", path.display());
    verify_payload(bundle, &embedded_app(&path)?)?;
    println!(
        "{} · 배포판 ID, 설정, 스킬 {}개와 참고 파일이 일치합니다",
        path.display(),
        bundle.skills.len()
    );
    Ok(())
}

// Read the executable straight from NSIS. Do not install it or launch any code.
fn embedded_app(path: &Path) -> Result<Vec<u8>> {
    let mut command = Command::new("7z");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let out = command
        .args(["x", "-so"])
        .arg(path)
        .arg("edwin.exe")
        .output()
        .context("설치 파일 검증에는 PATH에 등록된 7-Zip(7z)이 필요합니다")?;
    ensure!(
        out.status.success(),
        "7-Zip에서 설치 파일을 열 수 없습니다: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}

fn verify_payload(bundle: &Bundle, exe: &[u8]) -> Result<()> {
    let expected = serde_json::to_vec(bundle)?;
    let marker = br#"{"edition":{"id":"#;
    let mut found = exe
        .windows(marker.len())
        .enumerate()
        .filter(|(_, b)| *b == marker);
    let (start, _) = found.next().context("조직별 배포판 정보가 없습니다")?;
    ensure!(
        found.next().is_none() && exe[start..].starts_with(&expected),
        "설치 파일의 설정 또는 스킬 내용이 현재 배포판과 다릅니다"
    );
    let identifier = bundle.edition.identifier();
    ensure!(
        exe.windows(identifier.len())
            .any(|b| b == identifier.as_bytes()),
        "설치 파일의 앱 ID가 다릅니다"
    );
    Ok(())
}

pub fn build(bundle: &Bundle, offline: bool, progress: impl Fn(String)) -> Result<()> {
    ensure!(cfg!(windows), "Windows에서 실행하세요");
    let cli = Path::new("node_modules/@tauri-apps/cli/tauri.js");
    ensure!(
        cli.is_file() && Path::new("src-tauri/tauri.conf.json").exists(),
        "Edwin 저장소 루트에서 pnpm install 후 실행하세요"
    );
    // The file name only carries the leaf's version, so a parent change must
    // not silently replace an installer that was already handed out.
    let dest = installer(bundle);
    if dest.exists() {
        embedded_app(&dest)
            .and_then(|exe| verify_payload(bundle, &exe))
            .with_context(|| {
                format!(
                    "{}: 같은 버전의 기존 설치 파일과 구성이 같은지 확인할 수 없어 덮어쓰지 않습니다. \
                     구성이 바뀌었다면 version을 올리고, 같은 버전으로 다시 만들려면 기존 파일을 삭제하세요",
                    dest.display()
                )
            })?;
    }
    let e = &bundle.edition;
    let product = format!("Edwin-{}", e.id);
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("edition.json");
    fs::write(&file, serde_json::to_vec(bundle)?)?;
    let config = temp.path().join("edition.conf.json");
    let mut conf = json!({"identifier":e.identifier(),"productName":product,"version":e.version});
    if offline {
        conf["bundle"] = json!({"windows":{"webviewInstallMode":{"type":"offlineInstaller"}}});
    }
    fs::write(&config, serde_json::to_vec(&conf)?)?;
    let target = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target"));
    let out = target.join("release/bundle/nsis");
    fs::create_dir_all(&target)?;
    let lock = fs::File::create(target.join("edition-build.lock"))?;
    lock.lock()?;
    let mut command = Command::new("node");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .arg(cli)
        .args(["build", "--bundles", "nsis", "--config"])
        .arg(config)
        .args(["--", "--locked"])
        .env("EDWIN_EDITION_FILE", file)
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    use std::io::{BufRead, BufReader};
    let stream = BufReader::new(child.stderr.take().unwrap());
    for line in stream.split(b'\n').map_while(Result::ok) {
        progress(String::from_utf8_lossy(&line).trim_end().to_string());
    }
    let status = child.wait()?;
    ensure!(status.success(), "Tauri 빌드 실패: {status}");
    // Refuse to publish another edition if a parallel build replaced the app.
    verify_payload(bundle, &fs::read(target.join("release/edwin.exe"))?)?;
    let prefix = format!("{product}_{}_", e.version);
    let files: Vec<_> = fs::read_dir(&out)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|p| {
            let name = p.file_name();
            let s = name.to_string_lossy();
            s.starts_with(&prefix) && s.ends_with("-setup.exe")
        })
        .collect();
    ensure!(
        files.len() == 1,
        "{}에서 {prefix}…-setup.exe 한 개를 찾을 수 없습니다",
        out.display()
    );
    fs::create_dir_all("dist")?;
    let tmp = tempfile::NamedTempFile::new_in("dist")?;
    fs::copy(files[0].path(), tmp.path())?;
    tmp.persist(&dest)?;
    println!("배포판 생성 완료: {}", dest.display());
    Ok(())
}
