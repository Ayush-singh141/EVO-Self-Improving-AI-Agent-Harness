use crate::db::{new_id, now, EvaluationRecord, ProposalRecord};
use crate::learning;
use crate::runtime::{Agent, RunOptions};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;

pub struct BenchTask {
    pub name: &'static str,
    pub objective: &'static str,
    pub kind: BenchKind,
}

#[derive(Clone, Copy)]
pub enum BenchKind {
    WriteFile,
    FixBug,
    Summarize,
    MultiFileEdit,
    FailingTestFix,
}

/// Built-in, stable benchmark suite (file writes, code fix, reading comprehension,
/// multi-file edits and fixing a failing test).
pub fn suite() -> Vec<BenchTask> {
    vec![
        BenchTask {
            name: "write-file",
            objective: "Create a file named hello.txt in the workspace with the exact content EVO benchmark OK",
            kind: BenchKind::WriteFile,
        },
        BenchTask {
            name: "fix-bug",
            objective: "The file calc.py has a bug in add(). Read it, fix it so add(2, 3) returns 5, and verify with the python tool.",
            kind: BenchKind::FixBug,
        },
        BenchTask {
            name: "summarize",
            objective: "Read notes.txt and write a file summary.txt that contains the total value mentioned in notes.txt.",
            kind: BenchKind::Summarize,
        },
        BenchTask {
            name: "multi-file-edit",
            objective: "In this workspace, mathlib.py has a bug in multiply() (it adds instead of multiplying) and app.py adds 1 to the result. Fix both files so that running app.py prints 42. Verify the fix with the python tool.",
            kind: BenchKind::MultiFileEdit,
        },
        BenchTask {
            name: "failing-test-fix",
            objective: "test_mathops.py has a failing test for square() in mathops.py. Read both files, fix square() so the tests in test_mathops.py pass, and verify with the python tool (for example run pytest or a short python script that checks square(4)).",
            kind: BenchKind::FailingTestFix,
        },
    ]
}

fn setup(kind: BenchKind, ws: &Path) -> Result<()> {
    std::fs::create_dir_all(ws)?;
    match kind {
        BenchKind::WriteFile => {}
        BenchKind::FixBug => {
            std::fs::write(ws.join("calc.py"), "def add(a, b):\n    return a - b\n\nprint(add(2, 3))\n")?;
        }
        BenchKind::Summarize => {
            std::fs::write(ws.join("notes.txt"), "alpha: 10\nbeta: 32\nTotal: 42\n")?;
        }
        BenchKind::MultiFileEdit => {
            std::fs::write(ws.join("mathlib.py"), "def multiply(a, b):\n    return a + b\n")?;
            std::fs::write(
                ws.join("app.py"),
                "from mathlib import multiply\n\nresult = multiply(6, 7) + 1\nprint(result)\n",
            )?;
        }
        BenchKind::FailingTestFix => {
            std::fs::write(ws.join("mathops.py"), "def square(n):\n    return n * 3\n")?;
            std::fs::write(
                ws.join("test_mathops.py"),
                "from mathops import square\n\n\ndef test_square_positive():\n    assert square(4) == 16\n\n\ndef test_square_zero():\n    assert square(0) == 0\n",
            )?;
        }
    }
    Ok(())
}

fn check(kind: BenchKind, ws: &Path) -> bool {
    match kind {
        BenchKind::WriteFile => std::fs::read_to_string(ws.join("hello.txt"))
            .map(|s| s.contains("EVO benchmark OK"))
            .unwrap_or(false),
        BenchKind::FixBug => std::fs::read_to_string(ws.join("calc.py"))
            .map(|s| s.contains("a + b") || s.contains("a+b"))
            .unwrap_or(false),
        BenchKind::Summarize => std::fs::read_to_string(ws.join("summary.txt"))
            .map(|s| s.contains("42"))
            .unwrap_or(false),
        BenchKind::MultiFileEdit => {
            let lib_ok = std::fs::read_to_string(ws.join("mathlib.py"))
                .map(|s| s.contains("a * b") || s.contains("a*b") || s.contains("b * a") || s.contains("b*a"))
                .unwrap_or(false);
            let app_ok = std::fs::read_to_string(ws.join("app.py"))
                .map(|s| {
                    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
                    !compact.contains("+1")
                        && (compact.contains("multiply(6,7)") || compact.contains("multiply(6, 7)"))
                })
                .unwrap_or(false);
            lib_ok && app_ok
        }
        BenchKind::FailingTestFix => {
            let impl_ok = std::fs::read_to_string(ws.join("mathops.py"))
                .map(|s| {
                    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
                    compact.contains("n*n") || compact.contains("n**2") || compact.contains("pow(n,2)")
                })
                .unwrap_or(false);
            let test_intact = std::fs::read_to_string(ws.join("test_mathops.py"))
                .map(|s| s.contains("square(4) == 16") && s.contains("square(0) == 0"))
                .unwrap_or(false);
            impl_ok && test_intact
        }
    }
}

/// Run one benchmark task. Returns (passed, steps_taken, elapsed_ms).
async fn run_one(agent: &mut Agent, task: &BenchTask, ws: &Path, guidance: Option<String>) -> (bool, usize, u64) {
    let old_ws = agent.workspace.clone();
    let old_learning = agent.learning;
    let old_extra = agent.extra_strategy.clone();
    agent.workspace = ws.to_path_buf();
    agent.learning = false;
    agent.extra_strategy = guidance;
    let started = std::time::Instant::now();
    let res = agent.run_task(task.objective, RunOptions::default()).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    agent.workspace = old_ws;
    agent.learning = old_learning;
    agent.extra_strategy = old_extra;
    match res {
        Ok(t) => {
            let steps = t.current_step.max(0) as usize;
            (t.status == "completed" && t.result.is_some(), steps, elapsed_ms)
        }
        Err(e) => {
            eprintln!("benchmark task '{}' error: {}", task.name, e);
            (false, 0, elapsed_ms)
        }
    }
}

/// Run the benchmark suite in isolated workspaces. Compares a baseline run with an optional
/// candidate strategy proposal. Promotes or rejects the proposal based on the evidence.
pub async fn run_suite(agent: &mut Agent, proposal: Option<&ProposalRecord>, limit: Option<usize>) -> Result<EvaluationRecord> {
    if agent.router.is_none() {
        bail!("evaluation needs a model provider. Configure one and set its API key first.");
    }
    let candidate_guidance: Option<String> = match proposal {
        Some(p) => {
            if p.level != 3 {
                bail!("only Level 3 (strategy) proposals are benchmark-gated; proposal {} is level {}", p.id, p.level);
            }
            let v: Value = serde_json::from_str(&p.payload).unwrap_or(json!({}));
            Some(v["guidance"].as_str().map(|s| s.to_string()).unwrap_or_else(|| p.payload.clone()))
        }
        None => None,
    };
    let mut tasks = suite();
    if let Some(l) = limit {
        tasks.truncate(l.max(1));
    }
    let run_dir = agent.dir.join("eval").join(new_id("run"));
    std::fs::create_dir_all(&run_dir)?;
    let mut baseline_passed = 0usize;
    let mut candidate_passed = 0usize;
    let mut regressions = 0usize;
    let mut base_steps_total = 0usize;
    let mut cand_steps_total = 0usize;
    let mut base_ms_total = 0u64;
    let mut cand_ms_total = 0u64;
    let mut details: Vec<Value> = Vec::new();

    for (i, t) in tasks.iter().enumerate() {
        let base_ws = run_dir.join(format!("{}_{}_baseline", i, t.name));
        setup(t.kind, &base_ws)?;
        let (base_run, base_steps, base_ms) = run_one(agent, t, &base_ws, None).await;
        let base_ok = base_run && check(t.kind, &base_ws);
        let cand_ws = run_dir.join(format!("{}_{}_candidate", i, t.name));
        setup(t.kind, &cand_ws)?;
        let (cand_run, cand_steps, cand_ms) = run_one(agent, t, &cand_ws, candidate_guidance.clone()).await;
        let cand_ok = cand_run && check(t.kind, &cand_ws);
        if base_ok {
            baseline_passed += 1;
        }
        if cand_ok {
            candidate_passed += 1;
        }
        if base_ok && !cand_ok {
            regressions += 1;
        }
        base_steps_total += base_steps;
        cand_steps_total += cand_steps;
        base_ms_total += base_ms;
        cand_ms_total += cand_ms;
        details.push(json!({
            "task": t.name,
            "baseline": base_ok,
            "candidate": cand_ok,
            "baseline_steps": base_steps,
            "candidate_steps": cand_steps,
            "baseline_ms": base_ms,
            "candidate_ms": cand_ms,
        }));
        agent.emit(
            "evaluation.task.completed",
            json!({
                "task": t.name,
                "baseline": base_ok,
                "candidate": cand_ok,
                "baseline_steps": base_steps,
                "candidate_steps": cand_steps,
                "baseline_ms": base_ms,
                "candidate_ms": cand_ms,
            }),
        );
    }
    let count_f = tasks.len().max(1) as f64;

    let total = tasks.len().max(1) as f64;
    let baseline_score = baseline_passed as f64 / total;
    let candidate_score = candidate_passed as f64 / total;
    let regression_rate = if baseline_passed == 0 {
        0.0
    } else {
        regressions as f64 / baseline_passed as f64
    };
    // A proposal is promoted only on the full suite and only with a strict gain
    // over the baseline. Ties do not promote.
    let full_suite = tasks.len() == suite().len();
    let passed = full_suite && candidate_score > baseline_score && regression_rate == 0.0;
    let rec = EvaluationRecord {
        id: new_id("eval"),
        proposal_id: proposal.map(|p| p.id.clone()),
        suite: "default".into(),
        candidate: candidate_guidance.clone().unwrap_or_else(|| "baseline".into()),
        baseline_score,
        candidate_score,
        regression_rate,
        metrics: json!({
            "total": tasks.len(),
            "full_suite": full_suite,
            "baseline_passed": baseline_passed,
            "candidate_passed": candidate_passed,
            "regressions": regressions,
            "metrics": {
                "avg_steps_baseline": (base_steps_total as f64 / count_f),
                "avg_steps_candidate": (cand_steps_total as f64 / count_f),
                "avg_ms_baseline": (base_ms_total as f64 / count_f),
                "avg_ms_candidate": (cand_ms_total as f64 / count_f),
                "total_ms_baseline": base_ms_total,
                "total_ms_candidate": cand_ms_total,
            },
            "details": details,
        })
        .to_string(),
        passed,
        created_at: now(),
    };
    {
        let store = agent.store.clone();
        let guard = store.lock().map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        guard.insert_evaluation(&rec)?;
        if let Some(p) = proposal {
            if !full_suite {
                // Partial run: record the evaluation but leave the proposal pending.
            } else if passed {
                learning::promote_strategy(&guard, p)?;
            } else {
                guard.set_proposal_status(&p.id, "rejected")?;
            }
        }
    }
    Ok(rec)
}
