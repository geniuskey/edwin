//! Runs browser toolset calls from a JSON-lines file (or stdin) against a
//! real browser, printing each result. A development aid for the executor.
//!
//!   cargo run --example browser_probe -- calls.jsonl [profile-dir]
//!
//! Each line: {"name": "navigate", "input": {"url": "example.com"}}

use edwin_core::browser::{BrowserManager, describe_call};
use serde_json::Value;
use std::io::BufRead;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let lines: Vec<String> = match args.get(1).filter(|a| *a != "-") {
        Some(p) => std::fs::read_to_string(p)?
            .lines()
            .map(str::to_string)
            .collect(),
        None => std::io::stdin()
            .lock()
            .lines()
            .map_while(Result::ok)
            .collect(),
    };
    let profile = args
        .get(2)
        .map(Into::into)
        .unwrap_or_else(|| std::env::temp_dir().join("edwin-probe-profile"));
    let shots = std::env::temp_dir().join("edwin-probe-shots");
    std::fs::create_dir_all(&shots)?;
    let manager = BrowserManager::new(profile);
    let mut guard = manager
        .acquire(&std::env::var("EDWIN_BROWSER").unwrap_or_else(|_| "auto".into()))
        .await?;
    let browser = guard.as_mut().unwrap();
    println!("browser: {}", browser.executable.display());
    for (i, line) in lines.iter().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let call: Value = serde_json::from_str(line)?;
        let (name, input) = (call["name"].as_str().unwrap_or_default(), &call["input"]);
        if name == "eval" {
            println!(
                "\n▶ eval {} → {:?}",
                input.as_str().unwrap_or_default(),
                browser
                    .eval_isolated(input.as_str().unwrap_or_default())
                    .await
            );
            continue;
        }
        let preview = browser.preview(name, input).await;
        println!(
            "\n▶ {} [{}]  gate: {} ({})",
            describe_call(name, input),
            name,
            if preview.consequential {
                "APPROVAL"
            } else {
                "free"
            },
            preview.what
        );
        let out = browser.execute(name, input).await;
        if out.is_error {
            println!("  ✗ ERROR");
        }
        for block in &out.content {
            match block["type"].as_str() {
                Some("text") => println!(
                    "  {}",
                    block["text"]
                        .as_str()
                        .unwrap_or_default()
                        .replace('\n', "\n  ")
                ),
                Some("image") => {
                    use base64::Engine as _;
                    let data = base64::engine::general_purpose::STANDARD
                        .decode(block["source"]["data"].as_str().unwrap_or_default())?;
                    let path = shots.join(format!("{i:02}-{name}.png"));
                    std::fs::write(&path, &data)?;
                    let img = image::load_from_memory(&data)?;
                    println!(
                        "  [image {}x{} → {}]",
                        img.width(),
                        img.height(),
                        path.display()
                    );
                }
                _ => println!("  {}", block),
            }
        }
    }
    Ok(())
}
