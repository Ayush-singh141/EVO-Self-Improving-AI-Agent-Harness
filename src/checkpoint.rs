use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Directories that are never snapshotted (build output, dependencies, VCS, runtime temp).
pub const SKIP_DIRS: &[&str] = &[
    ".git", "target", "node_modules", ".evo", ".evo_tmp", "dist", "build", "__pycache__",
    "subagents", ".venv", "venv",
];
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_FILES: usize = 1500;
const MAX_DIFF_LINES: usize = 80;

fn snapshot_root(dir: &Path, task_id: &str) -> PathBuf {
    dir.join("checkpoints").join(task_id).join("files")
}

fn collect_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= MAX_FILES {
            break;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        let mut items: Vec<_> = entries.filter_map(|e| e.ok()).collect();
        items.sort_by_key(|e| e.file_name());
        for entry in items {
            if out.len() >= MAX_FILES {
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
                continue;
            }
            if is_secret_name(&name) {
                continue;
            }
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Files that commonly hold credentials are not copied into checkpoints or repo maps.
pub fn is_secret_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    if matches!(lower.as_str(), ".env.example" | ".env.sample" | ".env.template" | ".env.dist") {
        return false;
    }
    lower == ".env"
        || lower.starts_with(".env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.ends_with(".keystore")
        || matches!(
            lower.as_str(),
            "secrets.toml" | "credentials.json" | "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc" | "service-account.json"
        )
}

/// Copy regular workspace files into an isolated directory (used for worker subagents).
pub fn copy_workspace(src: &Path, dst: &Path) -> Result<usize> {
    std::fs::create_dir_all(dst)?;
    let files = collect_files(src);
    let mut copied = 0usize;
    for f in files {
        let rel = f.strip_prefix(src).unwrap_or(&f);
        let target = dst.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::copy(&f, &target).is_ok() {
            copied += 1;
        }
    }
    Ok(copied)
}

/// Snapshot the workspace before the first mutation of a task. Returns true when a
/// new snapshot was created, false when one already existed.
pub fn ensure(dir: &Path, workspace: &Path, task_id: &str) -> Result<bool> {
    let root = snapshot_root(dir, task_id);
    if root.exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(&root)?;
    let ws = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    for f in collect_files(&ws) {
        let rel = f.strip_prefix(&ws).unwrap_or(&f);
        let target = root.join(rel);
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::copy(&f, &target);
    }
    Ok(true)
}

pub fn exists(dir: &Path, task_id: &str) -> bool {
    snapshot_root(dir, task_id).exists()
}

fn simple_diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut pre = 0usize;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0usize;
    while suf < a.len().saturating_sub(pre) && suf < b.len().saturating_sub(pre) && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let mut out = String::new();
    let ctx = 2usize;
    let hunk_start = pre.saturating_sub(ctx);
    for i in hunk_start..pre {
        out.push_str(&format!(" {} {}\n", i + 1, a[i]));
    }
    let mut lines = 0usize;
    let a_end = a.len() - suf;
    let b_end = b.len() - suf;
    for i in pre..a_end {
        if lines >= MAX_DIFF_LINES { out.push_str(" ... (diff truncated)\n"); break; }
        out.push_str(&format!("-{} {}\n", i + 1, a[i]));
        lines += 1;
    }
    for i in pre..b_end {
        if lines >= MAX_DIFF_LINES { out.push_str(" ... (diff truncated)\n"); break; }
        out.push_str(&format!("+{} {}\n", i + 1, b[i]));
        lines += 1;
    }
    for i in (a_end..(a_end + suf).min(a.len())).take(ctx) {
        out.push_str(&format!(" {} {}\n", i + 1, a[i]));
    }
    if out.trim().is_empty() {
        // Content differs only by trailing newline/whitespace.
        out.push_str(&format!("(bytes differ: {} -> {})\n", old.len(), new.len()));
    }
    out
}

fn rel_paths(root: &Path) -> BTreeSet<String> {
    collect_files(root)
        .into_iter()
        .filter_map(|p| p.strip_prefix(root).ok().map(|r| r.to_string_lossy().replace('\\', "/")))
        .collect()
}

/// Text diff between the task's snapshot and the current workspace.
pub fn diff(dir: &Path, workspace: &Path, task_id: &str) -> Result<String> {
    let snap = snapshot_root(dir, task_id);
    if !snap.exists() {
        return Ok(String::new());
    }
    let ws = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let mut names = rel_paths(&snap);
    names.extend(rel_paths(&ws));
    let mut out = String::new();
    let mut changed = 0usize;
    for rel in names {
        let a = std::fs::read_to_string(snap.join(&rel)).ok();
        let b = std::fs::read_to_string(ws.join(&rel)).ok();
        match (a, b) {
            (None, Some(_)) => {
                changed += 1;
                out.push_str(&format!("--- /dev/null\n+++ b/{}\n(new file)\n\n", rel));
            }
            (Some(_), None) => {
                changed += 1;
                out.push_str(&format!("--- a/{}\n+++ /dev/null\n(deleted file)\n\n", rel));
            }
            (Some(a), Some(b)) if a != b => {
                changed += 1;
                out.push_str(&format!("--- a/{}\n+++ b/{}\n{}", rel, rel, simple_diff(&a, &b)));
                out.push('\n');
            }
            _ => {}
        }
        if out.chars().count() > 60_000 {
            out.push_str("\n... (more changes omitted)\n");
            break;
        }
    }
    let _ = changed;
    Ok(out.trim_end().to_string())
}

/// Restore the workspace to the task's snapshot: modified/deleted files are copied
/// back and files created after the snapshot are removed. Returns a short summary.
pub fn restore(dir: &Path, workspace: &Path, task_id: &str) -> Result<String> {
    let snap = snapshot_root(dir, task_id);
    if !snap.exists() {
        anyhow::bail!("no checkpoint exists for task {}", task_id);
    }
    let ws = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let snap_names = rel_paths(&snap);
    let ws_names = rel_paths(&ws);
    let mut removed = 0usize;
    for rel in ws_names.difference(&snap_names) {
        let target = ws.join(rel);
        if std::fs::remove_file(&target).is_ok() {
            removed += 1;
        }
    }
    let mut restored = 0usize;
    for rel in &snap_names {
        let src = snap.join(rel);
        let dst = ws.join(rel);
        let same = std::fs::read(&src).ok() == std::fs::read(&dst).ok();
        if !same {
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
            }
            std::fs::copy(&src, &dst).with_context(|| format!("restore {}", rel))?;
            restored += 1;
        }
    }
    Ok(format!(
        "restored {} file(s) and removed {} file(s) created after the snapshot for task {}",
        restored, removed, task_id
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_diff_and_restore_roundtrip() {
        let base = std::env::temp_dir().join(format!("evo-ckpt-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("data");
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::create_dir_all(ws.join("target")).unwrap();
        std::fs::write(ws.join("target/skip.txt"), "x").unwrap();
        assert!(ensure(&dir, &ws, "task_1").unwrap());
        assert!(!ensure(&dir, &ws, "task_1").unwrap());
        std::fs::write(ws.join("a.txt"), "one\nTWO\n").unwrap();
        std::fs::write(ws.join("new.txt"), "new").unwrap();
        std::fs::create_dir_all(ws.join("sub")).unwrap();
        std::fs::write(ws.join("sub/b.txt"), "b").unwrap();
        let d = diff(&dir, &ws, "task_1").unwrap();
        assert!(d.contains("a.txt"));
        assert!(d.contains("-2 two"));
        assert!(d.contains("+2 TWO"));
        assert!(d.contains("new.txt"));
        assert!(d.contains("sub/b.txt"));
        assert!(!d.contains("target/skip.txt"));
        let msg = restore(&dir, &ws, "task_1").unwrap();
        assert!(msg.contains("restored"));
        assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "one\ntwo\n");
        assert!(!ws.join("new.txt").exists());
        assert!(!ws.join("sub/b.txt").exists());
        assert!(ws.join("target/skip.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
