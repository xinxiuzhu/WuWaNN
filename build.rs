//! 编译期采集 WuWaNN 仓库自身最近提交记录，供 `ww更新记录` 离线渲染展示。

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const REPOSITORY_URL: &str = "https://github.com/xinxiuzhu/nuono-wutheringwaves";
const DISPLAY_LIMIT: usize = 20;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("Cargo 未提供 OUT_DIR"));

    watch_git_head(&manifest_dir);

    let revision = run_git(&manifest_dir, &["rev-parse", "HEAD"])
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();

    let raw_log = run_git(
        &manifest_dir,
        &["log", "-n", "20", "--no-merges", "--format=%H%x1f%cI%x1f%s"],
    )
    .unwrap_or_default();

    let mut entries = Vec::new();
    for line in raw_log.lines() {
        let mut parts = line.splitn(3, '\x1f');
        let (Some(sha), Some(committed_at), Some(subject)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let sha = sha.trim();
        let committed_at = committed_at.trim();
        let subject = subject.trim();
        if sha.len() == 40 && !committed_at.is_empty() && !subject.is_empty() {
            entries.push((sha.to_owned(), committed_at.to_owned(), subject.to_owned()));
        }
    }

    let mut json = String::from("{\n");
    json.push_str(&format!(
        "  \"repository\": {},\n",
        json_string(REPOSITORY_URL)
    ));
    json.push_str(&format!("  \"revision\": {},\n", json_string(&revision)));
    json.push_str(&format!("  \"display_limit\": {DISPLAY_LIMIT},\n"));
    json.push_str("  \"entries\": [\n");
    for (idx, (sha, committed_at, subject)) in entries.iter().enumerate() {
        let comma = if idx + 1 < entries.len() { "," } else { "" };
        json.push_str(&format!(
            "    {{\"commit_sha\": {}, \"committed_at\": {}, \"subject\": {}}}{comma}\n",
            json_string(sha),
            json_string(committed_at),
            json_string(subject)
        ));
    }
    json.push_str("  ]\n}\n");

    fs::write(out_dir.join("update_history.json"), json).expect("写入内置更新记录失败");
}

fn watch_git_head(manifest_dir: &Path) {
    let git_dir = manifest_dir.join(".git");
    let head = git_dir.join("HEAD");
    if !head.is_file() {
        return;
    }
    println!("cargo:rerun-if-changed={}", head.display());
    if let Ok(content) = fs::read_to_string(&head)
        && let Some(ref_path) = content.trim().strip_prefix("ref:")
    {
        let target = git_dir.join(ref_path.trim());
        if target.is_file() {
            println!("cargo:rerun-if-changed={}", target.display());
        }
    }
}

fn run_git(manifest_dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(manifest_dir)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
