use anyhow::{Context, Result, bail};
use edwin_builder::{build, resolve, verify};
use edwin_core::edition::Bundle;
use std::{env, fs, path::PathBuf};

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let Some(id) = args.next() else {
        println!(
            "edwin-builder <init|validate|preview|build|verify> <id> [--root 폴더] [--offline]"
        );
        if command == "--help" || command == "-h" {
            return Ok(());
        }
        bail!("배포판 ID가 필요합니다");
    };
    resolve::validate_id(&id)?;
    let mut root = PathBuf::from("editions");
    let mut offline = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(args.next().context("--root 뒤에 폴더를 지정하세요")?),
            "--offline" if command == "build" => offline = true,
            _ => bail!("알 수 없는 옵션: {arg}"),
        }
    }
    if command == "init" {
        fs::create_dir_all(&root)?;
        let dir = root.join(&id);
        fs::create_dir(&dir).with_context(|| dir.display().to_string())?;
        fs::create_dir(dir.join("skills"))?;
        fs::write(
            dir.join("edition.yaml"),
            format!(
                "id: {id}\nname: Edwin {id}\nversion: 1.0.0\nextends: []\nskills: []\nfeatures:\n  guide: true\n"
            ),
        )?;
        println!("생성 완료: {}", dir.display());
        return Ok(());
    }
    let bundle = resolve::resolve(&root, &id)?;
    match command.as_str() {
        "validate" => println!("{} 검증 완료 · 스킬 {}개", id, bundle.skills.len()),
        "preview" => preview(&bundle)?,
        "build" => build(&bundle, offline, |line| eprintln!("{line}"))?,
        "verify" => verify(&bundle)?,
        _ => bail!("지원하지 않는 명령: {command}"),
    }
    Ok(())
}

fn preview(bundle: &Bundle) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&bundle.edition)?);
    for s in &bundle.skills {
        println!("{}/skills/{}/SKILL.md", s.owner_id, s.name);
        if s.guide.is_some() {
            println!("  guide.json");
        }
        for path in s.references.keys() {
            println!("  {path}");
        }
    }
    Ok(())
}
