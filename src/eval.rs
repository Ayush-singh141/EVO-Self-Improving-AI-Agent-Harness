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
}

/// Built-in, stable benchmark suite (file writes, code fix, reading comprehension).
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
    }
}

async fn run_one(agent: &mut Agent, task: &BenchTask, ws: &Path, guidance: Option<String>) -> bool {
    let old_ws = agent.workspace.clone();
    let old_learning = agent.learning;
    let old_extra = agent.extra_strategy.clone();
    agent.workspace = ws.to_path_buf();
    agent.learning = false;
    agent.extra_strategy = guidance;
    let res = agent.run_task(task.objective, RunOptions::default()).await;
    agent.workspace = old_ws;
    agent.learning = old_learning;
    agent.extra_strategy = old_extra;
    match res {
        Ok(t) => t.status == "completed" && t.result.is_some(),
        Err(e) => {
            eprintln!("benchmark task '{}' error: {}", task.name, e);
            false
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
    let mut details: Vec<Value> = Vec::new();

    for (i, t) in tasks.iter().enumerate() {
        let base_ws = run_dir.join(format!("{}_{}_baseline", i, t.name));
        setup(t.kind, &base_ws)?;
        let base_run = run_one(agent, t, &base_ws, None).await;
        let base_ok = base_run && check(t.kind, &base_ws);
        let cand_ws = run_dir.join(format!("{}_{}_candidate", i, t.name));
        setup(t.kind, &cand_ws)?;
        let cand_run = run_one(agent, t, &cand_ws, candidate_guidance.clone()).await;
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
        details.push(json!({"task": t.name, "baseline": base_ok, "candidate": cand_ok}));
        agent.emit(
            "evaluation.task.completed",
            json!({"task": t.name, "baseline": base_ok, "candidate": cand_ok}),
        );
    }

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
