use crate::config::{Config, PROVIDER_NAMES};
use crate::db::{ScheduleRecord, Store};
use crate::runtime::{build_agent, AgentOptions, RunOptions};
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, Timelike};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Parse an interval such as "30m", "2h", "1d" or plain seconds.
pub fn parse_interval(spec: &str) -> Result<i64> {
    let s = spec.trim().to_lowercase();
    if s.is_empty() {
        bail!("empty interval");
    }
    let (num, mult) = if let Some(n) = s.strip_suffix('s') {
        (n, 1)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3600)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, 86400)
    } else {
        (s.as_str(), 1)
    };
    let n: i64 = num
        .trim()
        .parse()
        .map_err(|_| anyhow!("invalid interval '{}' (use e.g. 30m, 2h, 1d or seconds)", spec))?;
    let secs = n
        .checked_mul(mult)
        .ok_or_else(|| anyhow!("interval '{}' is too large", spec))?;
    if secs < 10 {
        bail!("interval is too short; use at least 10 seconds");
    }
    Ok(secs)
}

fn expand_field(field: &str, min: u32, max: u32) -> Result<Vec<u32>> {
    let mut out: Vec<u32> = Vec::new();
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            bail!("empty cron field part");
        }
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, Some(s.parse::<u32>().map_err(|_| anyhow!("invalid cron step '{}'", s))?)),
            None => (part, None),
        };
        let step = step.unwrap_or(1);
        if step == 0 {
            bail!("cron step must be > 0");
        }
        let (lo, hi) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            let a: u32 = a.parse().map_err(|_| anyhow!("invalid cron value '{}'", a))?;
            let b: u32 = b.parse().map_err(|_| anyhow!("invalid cron value '{}'", b))?;
            if a > b || a < min || b > max {
                bail!("cron range {}-{} is out of bounds {}..{}", a, b, min, max);
            }
            (a, b)
        } else {
            let v: u32 = range.parse().map_err(|_| anyhow!("invalid cron value '{}'", range))?;
            if v < min || v > max {
                bail!("cron value {} is out of bounds {}..{}", v, min, max);
            }
            (v, v)
        };
        let mut x = lo;
        while x <= hi {
            out.push(x);
            x += step;
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

struct CronSpec {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    doms: Vec<u32>,
    months: Vec<u32>,
    dows: Vec<u32>,
}

fn parse_cron(expr: &str) -> Result<CronSpec> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        bail!("cron expression must have 5 fields: minute hour day-of-month month day-of-week");
    }
    Ok(CronSpec {
        minutes: expand_field(parts[0], 0, 59)?,
        hours: expand_field(parts[1], 0, 23)?,
        doms: expand_field(parts[2], 1, 31)?,
        months: expand_field(parts[3], 1, 12)?,
        dows: expand_field(parts[4], 0, 6)?,
    })
}

fn next_cron(spec: &CronSpec, from: DateTime<Local>) -> Option<DateTime<Local>> {
    let mut dt = from.with_second(0)?.with_nanosecond(0)? + ChronoDuration::minutes(1);
    let dom_any = spec.doms.len() == 31;
    let dow_any = spec.dows.len() == 7;
    for _ in 0..(366 * 24 * 60) {
        let dow = dt.weekday().num_days_from_sunday();
        let day_ok = match (dom_any, dow_any) {
            (true, true) => true,
            (false, true) => spec.doms.contains(&dt.day()),
            (true, false) => spec.dows.contains(&dow),
            // Standard cron: when both day fields are restricted, either one may match.
            (false, false) => spec.doms.contains(&dt.day()) || spec.dows.contains(&dow),
        };
        if day_ok
            && spec.months.contains(&dt.month())
            && spec.hours.contains(&dt.hour())
            && spec.minutes.contains(&dt.minute())
        {
            return Some(dt);
        }
        dt += ChronoDuration::minutes(1);
    }
    None
}

/// Compute the next run time for a schedule kind ("interval" or "cron").
pub fn compute_next(kind: &str, spec: &str, from: DateTime<Local>) -> Result<Option<DateTime<Local>>> {
    match kind {
        "interval" => {
            let secs = parse_interval(spec)?;
            Ok(Some(from + ChronoDuration::seconds(secs)))
        }
        "cron" => {
            let parsed = parse_cron(spec)?;
            Ok(next_cron(&parsed, from))
        }
        other => bail!("unknown schedule kind '{}'", other),
    }
}

fn due(s: &ScheduleRecord, now: DateTime<Local>) -> bool {
    if !s.enabled {
        return false;
    }
    match s.next_run.as_deref().and_then(|t| DateTime::parse_from_rfc3339(t).ok()) {
        Some(t) => t.with_timezone(&Local) <= now,
        // No next_run recorded: compute it now instead of running immediately.
        None => false,
    }
}

/// Run all due schedules and return their ids. Tasks run in the background.
pub async fn due_and_run(dir: &Path, cfg: &Config, store: &Arc<Mutex<Store>>, events: Option<tokio::sync::broadcast::Sender<serde_json::Value>>) -> Vec<String> {
    let now = Local::now();
    let list = match store.lock() {
        Ok(s) => s.list_schedules().unwrap_or_default(),
        Err(_) => return vec![],
    };
    let mut started = Vec::new();
    for s in list {
        if !due(&s, now) {
            continue;
        }
        let next = compute_next(&s.kind, &s.spec, now).ok().flatten();
        let next_str = next.map(|t| t.to_rfc3339());
        if let Ok(st) = store.lock() {
            let _ = st.record_schedule_run(&s.id, &now.to_rfc3339(), next_str.as_deref());
        }
        let dir = dir.to_path_buf();
        let mut run_cfg = cfg.clone();
        run_cfg.max_steps = cfg.max_steps;
        let objective = s.objective.clone();
        let sid = s.id.clone();
        let auto = s.auto_approve;
        let learning = cfg.learning_enabled;
        let ev = events.clone();
        started.push(s.id.clone());
        tokio::spawn(async move {
            let opts = AgentOptions {
                auto_approve: auto,
                interactive: false,
                learning,
                json_events: false,
                quiet: true,
            };
            match build_agent(&dir, run_cfg, opts).await {
                Ok(mut agent) => {
                    agent.event_tx = ev.clone();
                    let res = agent
                        .run_task(
                            &objective,
                            RunOptions { session_id: Some(format!("sched:{}", sid)), max_steps: None },
                        )
                        .await;
                    crate::browser::shutdown().await;
                    if let Some(tx) = &ev {
                        let evt = match &res {
                            Ok(t) => serde_json::json!({"event":"schedule.completed","schedule_id":sid,"task_id":t.id,"status":t.status}),
                            Err(e) => serde_json::json!({"event":"schedule.failed","schedule_id":sid,"error":e.to_string()}),
                        };
                        let _ = tx.send(evt);
                    }
                }
                Err(e) => {
                    eprintln!("schedule {}: cannot start agent: {}", sid, e);
                    if let Some(tx) = &ev {
                        let _ = tx.send(serde_json::json!({"event":"schedule.failed","schedule_id":sid,"error":e.to_string()}));
                    }
                }
            }
        });
    }
    // Keep the compiler aware that only known provider names are valid in config.
    let _ = PROVIDER_NAMES.len();
    let _ = now;
    started
}

/// Scheduler loop. Runs until the process is stopped.
pub async fn run_loop(dir: PathBuf, cfg: Config, store: Arc<Mutex<Store>>, events: Option<tokio::sync::broadcast::Sender<serde_json::Value>>) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(15));
    loop {
        ticker.tick().await;
        let _ = due_and_run(&dir, &cfg, &store, events.clone()).await;
    }
}

use std::path::PathBuf;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn interval_and_cron_math() {
        assert_eq!(parse_interval("2h").unwrap(), 7200);
        assert_eq!(parse_interval("30m").unwrap(), 1800);
        assert!(parse_interval("5s").is_err());
        let base = Local.with_ymd_and_hms(2026, 1, 1, 10, 30, 0).unwrap();
        let next = compute_next("cron", "0 9 * * *", base).unwrap().unwrap();
        assert_eq!((next.hour(), next.minute(), next.day()), (9, 0, 2));
        let next2 = compute_next("cron", "*/15 * * * *", base).unwrap().unwrap();
        assert_eq!(next2.minute(), 45);
        assert!(compute_next("cron", "bad cron", base).is_err());
        assert_eq!(compute_next("interval", "1d", base).unwrap().unwrap(), base + ChronoDuration::days(1));
    }
}
