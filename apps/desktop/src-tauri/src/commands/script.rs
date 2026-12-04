//! BCScript-style automation and batch runner IPC command (`script_run`).
//!
//! Executes deterministic, line-oriented automation scripts directly from the
//! desktop app without shelling out:
//! - `load <left> <right>` — sets the active left/right paths (supports quoted paths)
//! - `filter <masks>` — sets semicolon-separated file masks for folder operations
//! - `criteria <binary|timestamp|size|ignore-case|ignore-space>` — sets compare rules
//! - `compare` — runs text or folder/archive comparison on loaded paths
//! - `sync <mirror|update:left->right|update:right->left> [dry-run]` — plans/applies folder sync
//! - `text-report [layout:side-by-side|unified] output-to:<path>` — exports a diff report
//! - `folder-report output-to:<path>` — exports a folder comparison summary
//!
//! Comments (`#` or `//`) and blank lines are ignored. Every handler is
//! `#![forbid(unsafe_code)]`, bounded, and returns structured errors as `String`.

#![forbid(unsafe_code)]

use std::path::Path;
use std::time::Instant;

use autocompare_compare::{
    FolderOptions, SyncDirection, SyncOptions, TextOptions, apply_sync,
    compare_text_uris_with_vfs_and_formats, plan_sync, vfs_uri_points_to_file,
};
use autocompare_format_api::FormatPluginRegistry;
use autocompare_vfs_api::VfsPluginRegistry;
use serde::{Deserialize, Serialize};
use tauri::State;

use super::folder::{folder_cancel, folder_compare_in, folder_get_tree};
use crate::state::AppState;

/// Maximum script lines accepted per invocation.
const MAX_SCRIPT_LINES: usize = 500;

/// One executed script step in [`ScriptRunReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptStepLog {
    pub line: u64,
    pub command: String,
    /// `"ok"` | `"error"` | `"skipped"`.
    pub status: String,
    pub message: String,
}

/// Structured result of executing a BCScript-compatible automation script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptRunReport {
    pub ok: bool,
    pub steps_executed: u64,
    pub dry_run: bool,
    pub elapsed_ms: u64,
    pub logs: Vec<ScriptStepLog>,
    pub outputs: Vec<String>,
}

/// Tokenizes one script line respecting single/double quoted arguments.
fn tokenize_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
            }
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
            }
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Parses `output-to:<path>` from a command's argument list.
fn extract_output_path(args: &[String]) -> Option<String> {
    for tok in args {
        if let Some(rest) = tok.strip_prefix("output-to:") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Executes a BCScript-style automation script over injected VFS and format registries.
pub fn script_run_in(
    vfs_reg: &VfsPluginRegistry,
    formats_reg: &FormatPluginRegistry,
    script: String,
    dry_run: Option<bool>,
) -> Result<ScriptRunReport, String> {
    if script.trim().is_empty() {
        return Err("script must not be empty".to_string());
    }
    let started = Instant::now();
    let global_dry_run = dry_run.unwrap_or(false);
    let mut left_path: Option<String> = None;
    let mut right_path: Option<String> = None;
    let mut masks: Option<String> = None;
    let mut content_compare = false;
    let mut ignore_case = false;
    let mut ignore_space = false;
    let mut convert_formats = false;

    let mut logs: Vec<ScriptStepLog> = Vec::new();
    let mut outputs: Vec<String> = Vec::new();
    let mut steps_executed: u64 = 0;

    for (idx, raw_line) in script.lines().take(MAX_SCRIPT_LINES).enumerate() {
        let line_no = (idx as u64).saturating_add(1);
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let tokens = tokenize_line(trimmed);
        let Some(cmd_raw) = tokens.first() else {
            continue;
        };
        let cmd = cmd_raw.to_ascii_lowercase();
        let args = tokens.get(1..).unwrap_or(&[]);
        steps_executed = steps_executed.saturating_add(1);

        match cmd.as_str() {
            "load" => {
                let (Some(l), Some(r)) = (args.first(), args.get(1)) else {
                    logs.push(ScriptStepLog {
                        line: line_no,
                        command: trimmed.to_string(),
                        status: "error".to_string(),
                        message: "load requires <left> <right>".to_string(),
                    });
                    return Ok(ScriptRunReport {
                        ok: false,
                        steps_executed,
                        dry_run: global_dry_run,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        logs,
                        outputs,
                    });
                };
                left_path = Some(l.clone());
                right_path = Some(r.clone());
                logs.push(ScriptStepLog {
                    line: line_no,
                    command: trimmed.to_string(),
                    status: "ok".to_string(),
                    message: format!("Loaded left={l} right={r}"),
                });
            }
            "filter" => {
                let joined = args.join(" ");
                masks = if joined.trim().is_empty() {
                    None
                } else {
                    Some(joined.clone())
                };
                logs.push(ScriptStepLog {
                    line: line_no,
                    command: trimmed.to_string(),
                    status: "ok".to_string(),
                    message: format!("Filter set to {}", masks.as_deref().unwrap_or("(none)")),
                });
            }
            "criteria" => {
                for flag in args {
                    match flag.to_ascii_lowercase().as_str() {
                        "binary" | "crc" | "rules-based" => content_compare = true,
                        "timestamp" | "size" | "quick" => content_compare = false,
                        "ignore-case" => ignore_case = true,
                        "ignore-space" | "ignore-whitespace" => ignore_space = true,
                        "convert" | "convert-formats" => convert_formats = true,
                        _ => {}
                    }
                }
                logs.push(ScriptStepLog {
                    line: line_no,
                    command: trimmed.to_string(),
                    status: "ok".to_string(),
                    message: format!(
                        "Criteria: content_compare={content_compare}, ignore_case={ignore_case}, ignore_space={ignore_space}, convert_formats={convert_formats}"
                    ),
                });
            }
            "compare" => {
                let (Some(l), Some(r)) = (left_path.as_ref(), right_path.as_ref()) else {
                    logs.push(ScriptStepLog {
                        line: line_no,
                        command: trimmed.to_string(),
                        status: "error".to_string(),
                        message: "compare requires prior `load <left> <right>`".to_string(),
                    });
                    return Ok(ScriptRunReport {
                        ok: false,
                        steps_executed,
                        dry_run: global_dry_run,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        logs,
                        outputs,
                    });
                };
                let lp = Path::new(l);
                let rp = Path::new(r);
                let both_vfs_files =
                    vfs_uri_points_to_file(vfs_reg, l) && vfs_uri_points_to_file(vfs_reg, r);
                if !both_vfs_files
                    && (lp.is_dir()
                        || rp.is_dir()
                        || vfs_reg.is_virtual_or_scoped_uri(l)
                        || vfs_reg.is_virtual_or_scoped_uri(r))
                {
                    match folder_compare_in(
                        vfs_reg,
                        l.clone(),
                        r.clone(),
                        masks.clone(),
                        Some(content_compare),
                        None,
                        None,
                        None,
                    ) {
                        Ok(dto) => {
                            let changed =
                                folder_get_tree(dto.session.clone(), 0, 500, "changed".to_string())
                                    .map(|p| p.total)
                                    .unwrap_or(0);
                            let _ = folder_cancel(dto.session);
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "ok".to_string(),
                                message: format!(
                                    "Folder compare complete: {} total entries, {} differences",
                                    dto.total, changed
                                ),
                            });
                        }
                        Err(e) => {
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "error".to_string(),
                                message: e,
                            });
                            return Ok(ScriptRunReport {
                                ok: false,
                                steps_executed,
                                dry_run: global_dry_run,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                logs,
                                outputs,
                            });
                        }
                    }
                } else {
                    let opts = TextOptions {
                        ignore_case,
                        ignore_space_change: ignore_space,
                        convert_formats,
                        ..TextOptions::default()
                    };
                    match compare_text_uris_with_vfs_and_formats(vfs_reg, formats_reg, l, r, &opts)
                    {
                        Ok(res) => {
                            let diffs = res
                                .script
                                .ops
                                .iter()
                                .filter(|op| !matches!(op, autocompare_diff::Op::Equal { .. }))
                                .count();
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "ok".to_string(),
                                message: format!(
                                    "Text compare complete: {}/{} lines, {} diff ops",
                                    res.left_lines.len(),
                                    res.right_lines.len(),
                                    diffs
                                ),
                            });
                        }
                        Err(e) => {
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "error".to_string(),
                                message: e.to_string(),
                            });
                            return Ok(ScriptRunReport {
                                ok: false,
                                steps_executed,
                                dry_run: global_dry_run,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                logs,
                                outputs,
                            });
                        }
                    }
                }
            }
            "sync" => {
                let (Some(l), Some(r)) = (left_path.as_ref(), right_path.as_ref()) else {
                    logs.push(ScriptStepLog {
                        line: line_no,
                        command: trimmed.to_string(),
                        status: "error".to_string(),
                        message: "sync requires prior `load <left> <right>`".to_string(),
                    });
                    return Ok(ScriptRunReport {
                        ok: false,
                        steps_executed,
                        dry_run: global_dry_run,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        logs,
                        outputs,
                    });
                };
                let mode = args
                    .first()
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let step_dry = global_dry_run
                    || args.iter().any(|a| {
                        a.eq_ignore_ascii_case("dry-run") || a.eq_ignore_ascii_case("preview")
                    });
                let (direction, prune) = match mode.as_str() {
                    "mirror" | "mirror:left->right" => (SyncDirection::LeftToRight, true),
                    "mirror:right->left" => (SyncDirection::RightToLeft, true),
                    "update:right->left" => (SyncDirection::RightToLeft, false),
                    _ => (SyncDirection::LeftToRight, false),
                };
                let sync_opts = SyncOptions { direction, prune };
                match plan_sync(Path::new(l), Path::new(r), &sync_opts) {
                    Ok(plan) => {
                        if step_dry {
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "ok".to_string(),
                                message: format!("Sync dry-run planned {} steps", plan.steps.len()),
                            });
                        } else {
                            match apply_sync(Path::new(l), Path::new(r), &plan) {
                                Ok(report) => logs.push(ScriptStepLog {
                                    line: line_no,
                                    command: trimmed.to_string(),
                                    status: "ok".to_string(),
                                    message: format!(
                                        "Sync applied: {} copied, {} deleted, {} failed",
                                        report.copied,
                                        report.deleted,
                                        report.failed.len()
                                    ),
                                }),
                                Err(e) => {
                                    logs.push(ScriptStepLog {
                                        line: line_no,
                                        command: trimmed.to_string(),
                                        status: "error".to_string(),
                                        message: e.to_string(),
                                    });
                                    return Ok(ScriptRunReport {
                                        ok: false,
                                        steps_executed,
                                        dry_run: global_dry_run,
                                        elapsed_ms: started.elapsed().as_millis() as u64,
                                        logs,
                                        outputs,
                                    });
                                }
                            }
                        }
                    }
                    Err(e) => {
                        logs.push(ScriptStepLog {
                            line: line_no,
                            command: trimmed.to_string(),
                            status: "error".to_string(),
                            message: e.to_string(),
                        });
                        return Ok(ScriptRunReport {
                            ok: false,
                            steps_executed,
                            dry_run: global_dry_run,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                            logs,
                            outputs,
                        });
                    }
                }
            }
            "text-report" => {
                let (Some(l), Some(r)) = (left_path.as_ref(), right_path.as_ref()) else {
                    logs.push(ScriptStepLog {
                        line: line_no,
                        command: trimmed.to_string(),
                        status: "error".to_string(),
                        message: "text-report requires prior `load <left> <right>`".to_string(),
                    });
                    return Ok(ScriptRunReport {
                        ok: false,
                        steps_executed,
                        dry_run: global_dry_run,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        logs,
                        outputs,
                    });
                };
                let Some(out_path) = extract_output_path(args) else {
                    logs.push(ScriptStepLog {
                        line: line_no,
                        command: trimmed.to_string(),
                        status: "error".to_string(),
                        message: "text-report requires output-to:<path>".to_string(),
                    });
                    return Ok(ScriptRunReport {
                        ok: false,
                        steps_executed,
                        dry_run: global_dry_run,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        logs,
                        outputs,
                    });
                };
                let opts = TextOptions {
                    ignore_case,
                    ignore_space_change: ignore_space,
                    convert_formats,
                    ..TextOptions::default()
                };
                match compare_text_uris_with_vfs_and_formats(vfs_reg, formats_reg, l, r, &opts) {
                    Ok(res) => {
                        let mut body = format!(
                            "# Text Diff Report\n\n- Left: `{l}`\n- Right: `{r}`\n\n```diff\n"
                        );
                        let mut li = 0usize;
                        let mut ri = 0usize;
                        for op in &res.script.ops {
                            match op {
                                autocompare_diff::Op::Equal { len } => {
                                    for _ in 0..*len {
                                        if let Some(line) = res.left_lines.get(li) {
                                            body.push_str("  ");
                                            body.push_str(line);
                                            body.push('\n');
                                        }
                                        li = li.saturating_add(1);
                                        ri = ri.saturating_add(1);
                                    }
                                }
                                autocompare_diff::Op::Delete { len } => {
                                    for _ in 0..*len {
                                        if let Some(line) = res.left_lines.get(li) {
                                            body.push_str("- ");
                                            body.push_str(line);
                                            body.push('\n');
                                        }
                                        li = li.saturating_add(1);
                                    }
                                }
                                autocompare_diff::Op::Insert { len } => {
                                    for _ in 0..*len {
                                        if let Some(line) = res.right_lines.get(ri) {
                                            body.push_str("+ ");
                                            body.push_str(line);
                                            body.push('\n');
                                        }
                                        ri = ri.saturating_add(1);
                                    }
                                }
                            }
                        }
                        body.push_str("```\n");
                        if global_dry_run {
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "skipped".to_string(),
                                message: format!(
                                    "Dry-run: would write {} bytes to {out_path}",
                                    body.len()
                                ),
                            });
                        } else if let Err(e) = std::fs::write(Path::new(&out_path), body.as_bytes())
                        {
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "error".to_string(),
                                message: format!("writing {out_path} failed: {e}"),
                            });
                            return Ok(ScriptRunReport {
                                ok: false,
                                steps_executed,
                                dry_run: global_dry_run,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                logs,
                                outputs,
                            });
                        } else {
                            outputs.push(out_path.clone());
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "ok".to_string(),
                                message: format!(
                                    "Wrote text report ({} bytes) to {out_path}",
                                    body.len()
                                ),
                            });
                        }
                    }
                    Err(e) => {
                        logs.push(ScriptStepLog {
                            line: line_no,
                            command: trimmed.to_string(),
                            status: "error".to_string(),
                            message: e.to_string(),
                        });
                        return Ok(ScriptRunReport {
                            ok: false,
                            steps_executed,
                            dry_run: global_dry_run,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                            logs,
                            outputs,
                        });
                    }
                }
            }
            "folder-report" => {
                let (Some(l), Some(r)) = (left_path.as_ref(), right_path.as_ref()) else {
                    logs.push(ScriptStepLog {
                        line: line_no,
                        command: trimmed.to_string(),
                        status: "error".to_string(),
                        message: "folder-report requires prior `load <left> <right>`".to_string(),
                    });
                    return Ok(ScriptRunReport {
                        ok: false,
                        steps_executed,
                        dry_run: global_dry_run,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        logs,
                        outputs,
                    });
                };
                let Some(out_path) = extract_output_path(args) else {
                    logs.push(ScriptStepLog {
                        line: line_no,
                        command: trimmed.to_string(),
                        status: "error".to_string(),
                        message: "folder-report requires output-to:<path>".to_string(),
                    });
                    return Ok(ScriptRunReport {
                        ok: false,
                        steps_executed,
                        dry_run: global_dry_run,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        logs,
                        outputs,
                    });
                };
                let _opts = FolderOptions {
                    masks: masks.clone(),
                    content_compare,
                    ..FolderOptions::default()
                };
                match folder_compare_in(
                    vfs_reg,
                    l.clone(),
                    r.clone(),
                    masks.clone(),
                    Some(content_compare),
                    None,
                    None,
                    None,
                ) {
                    Ok(dto) => {
                        let page = folder_get_tree(dto.session.clone(), 0, 500, "all".to_string())?;
                        let _ = folder_cancel(dto.session);
                        let mut body = format!(
                            "# Folder Compare Report\n\n- Left: `{l}`\n- Right: `{r}`\n- Entries: {}\n\n| Path | Status |\n|---|---|\n",
                            page.total
                        );
                        for e in &page.entries {
                            body.push_str(&format!("| `{}` | {:?} |\n", e.rel_path, e.status));
                        }
                        if global_dry_run {
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "skipped".to_string(),
                                message: format!(
                                    "Dry-run: would write {} bytes to {out_path}",
                                    body.len()
                                ),
                            });
                        } else if let Err(e) = std::fs::write(Path::new(&out_path), body.as_bytes())
                        {
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "error".to_string(),
                                message: format!("writing {out_path} failed: {e}"),
                            });
                            return Ok(ScriptRunReport {
                                ok: false,
                                steps_executed,
                                dry_run: global_dry_run,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                logs,
                                outputs,
                            });
                        } else {
                            outputs.push(out_path.clone());
                            logs.push(ScriptStepLog {
                                line: line_no,
                                command: trimmed.to_string(),
                                status: "ok".to_string(),
                                message: format!(
                                    "Wrote folder report ({} entries) to {out_path}",
                                    page.total
                                ),
                            });
                        }
                    }
                    Err(e) => {
                        logs.push(ScriptStepLog {
                            line: line_no,
                            command: trimmed.to_string(),
                            status: "error".to_string(),
                            message: e,
                        });
                        return Ok(ScriptRunReport {
                            ok: false,
                            steps_executed,
                            dry_run: global_dry_run,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                            logs,
                            outputs,
                        });
                    }
                }
            }
            other => {
                logs.push(ScriptStepLog {
                    line: line_no,
                    command: trimmed.to_string(),
                    status: "error".to_string(),
                    message: format!("unknown script command '{other}'"),
                });
                return Ok(ScriptRunReport {
                    ok: false,
                    steps_executed,
                    dry_run: global_dry_run,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    logs,
                    outputs,
                });
            }
        }
    }

    Ok(ScriptRunReport {
        ok: true,
        steps_executed,
        dry_run: global_dry_run,
        elapsed_ms: started.elapsed().as_millis() as u64,
        logs,
        outputs,
    })
}

/// Executes a BCScript-style automation script and returns a structured log.
#[tauri::command]
pub fn script_run(
    state: State<'_, AppState>,
    script: String,
    dry_run: Option<bool>,
) -> Result<ScriptRunReport, String> {
    let formats = state.formats();
    script_run_in(state.vfs(), &formats, script, dry_run)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use autocompare_compare::default_format_plugin_registry;
    use autocompare_vfs::default_vfs_plugin_registry;

    fn script_run(script: String, dry_run: Option<bool>) -> Result<ScriptRunReport, String> {
        let vfs = default_vfs_plugin_registry();
        let formats = default_format_plugin_registry();
        script_run_in(&vfs, &formats, script, dry_run)
    }

    #[test]
    fn script_run_executes_text_compare_and_report() {
        let dir =
            std::env::temp_dir().join(format!("autocompare-script-text-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let left = dir.join("left.txt");
        let right = dir.join("right.txt");
        let report = dir.join("diff.md");
        std::fs::write(&left, "alpha\nbeta\n").expect("write left");
        std::fs::write(&right, "alpha\nBETA\n").expect("write right");

        let script = format!(
            "# Sample BCScript\nload \"{}\" \"{}\"\ncriteria ignore-space\ncompare\ntext-report output-to:{}\n",
            left.display(),
            right.display(),
            report.display()
        );
        let res = script_run(script, Some(false)).expect("script_run must succeed");
        assert!(res.ok, "logs: {:?}", res.logs);
        assert_eq!(res.steps_executed, 4);
        assert_eq!(res.outputs.len(), 1);
        let written = std::fs::read_to_string(&report).expect("read report");
        assert!(written.contains("- beta"));
        assert!(written.contains("+ BETA"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn script_run_supports_folder_sync_dry_run_and_rejects_unknown_cmd() {
        let dir =
            std::env::temp_dir().join(format!("autocompare-script-sync-{}", std::process::id()));
        let left = dir.join("l");
        let right = dir.join("r");
        let _ = std::fs::create_dir_all(&left);
        let _ = std::fs::create_dir_all(&right);
        std::fs::write(left.join("a.txt"), "hello\n").expect("write a");

        let script = format!(
            "load \"{}\" \"{}\"\nfilter *.txt\nsync mirror dry-run\n",
            left.display(),
            right.display()
        );
        let res = script_run(script, Some(true)).expect("script_run dry-run");
        assert!(res.ok);
        assert!(!right.join("a.txt").exists(), "dry-run must not copy files");

        let bad = script_run("bogus-cmd foo".to_string(), None).expect("returns structured error");
        assert!(!bad.ok);
        assert!(
            bad.logs
                .first()
                .is_some_and(|l| l.message.contains("unknown script command"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
