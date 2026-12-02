//! The runner behind feeds and jobs (30 Nov 2026). A team's machine sleeps when no
//! request comes, and a machine that sleeps asks no feed and sees no date. So the team
//! tells the gateway, which is always on, when its next feed or date is due
//! (`"due"` in `POST /_frame/work`), and at that time the gateway asks the team's
//! machine to do them (`POST /api/runner/tick`). The request starts a machine that
//! sleeps. The team then asks its feeds, writes the objects, wakes its agents, and says
//! when it is due next.
//!
//! The gateway reads no feed and holds no sign-in of a team: it only keeps one time for
//! each team (`due_at` on the team) and makes one request. A machine that does not
//! answer is asked again at the next round; the team's own page shows a feed that was
//! not asked when it was due.

use crate::serve::Gateway;
use dolton_core::pass::HEADER as PASS_HEADER;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// How often the gateway looks for a team that is due, in seconds
/// (`DOLTON_RUNNER_SECONDS`).
fn every() -> Duration {
    Duration::from_secs(
        std::env::var("DOLTON_RUNNER_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|s| *s > 0)
            .unwrap_or(30),
    )
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The team says when it is due next, in milliseconds; 0: nothing is due.
pub async fn due_set(db: &crate::db::Db, team: &str, at_ms: i64) -> anyhow::Result<()> {
    db.last(
        "UPDATE type::record('team', $team) SET due_at = <int> $at",
        json!({"team": team, "at": at_ms.max(0)}),
    )
    .await?;
    Ok(())
}

/// Ask each team that is due now. Gives the teams that were asked, each with true when
/// its machine answered.
pub async fn tick(gw: &Gateway, now: i64) -> Vec<(String, bool)> {
    let rows = match gw
        .db
        .last(
            "SELECT meta::id(id) AS team, upstream FROM team WHERE due_at > 0 AND due_at <= <int> $now",
            json!({"now": now}),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("the runner could not read the teams that are due: {e:#}");
            return vec![];
        }
    };
    let mut out = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let (Some(team), Some(upstream)) = (
            row["team"].as_str(),
            row["upstream"].as_str().filter(|u| !u.is_empty()),
        ) else {
            continue;
        };
        let asked = ask(gw, team, upstream).await;
        let (ok, due) = match &asked {
            Ok(v) => (true, v["due"].as_i64().unwrap_or(0)),
            Err(e) => {
                tracing::warn!(team, "the team's machine did not do its feeds: {e:#}");
                (false, now)
            }
        };
        // a machine that answered says its next time; one that did not is asked again
        let query = if ok {
            "UPDATE type::record('team', $team) SET due_at = <int> $due, runner_at = <int> $now, runner_ok = true, runner_fails = 0"
        } else {
            "UPDATE type::record('team', $team) SET due_at = <int> $due, runner_at = <int> $now, runner_ok = false, runner_fails = (runner_fails ?? 0) + 1"
        };
        let kept = gw
            .db
            .last(query, json!({"team": team, "due": due, "now": now}))
            .await;
        if let Err(e) = kept {
            tracing::warn!(team, "the runner could not keep the answer: {e:#}");
            // with no time kept, the same team would be asked at each round: stop that
            let _ = due_set(&gw.db, team, 0).await;
        }
        out.push((team.to_string(), ok));
    }
    out
}

async fn ask(gw: &Gateway, team: &str, upstream: &str) -> anyhow::Result<Value> {
    let pass = gw
        .signer
        .pass(
            team,
            "person",
            dolton_core::pass::RUNNER,
            "runner",
            "Dolton",
            2,
        )
        .map_err(|e| anyhow::anyhow!("no pass: {e}"))?;
    let res = gw
        .http
        .post(format!(
            "{}/api/runner/tick",
            upstream.trim_end_matches('/')
        ))
        .header(PASS_HEADER, pass)
        // a machine that sleeps needs some seconds to start
        .timeout(Duration::from_secs(60))
        .json(&json!({}))
        .send()
        .await?;
    if !res.status().is_success() {
        anyhow::bail!("the team's machine answered {}", res.status());
    }
    Ok(res.json().await.unwrap_or(Value::Null))
}

/// What the runner did last for a team, for its owner's page.
pub async fn state(db: &crate::db::Db, team: &str) -> anyhow::Result<Value> {
    let r = db
        .last(
            "SELECT due_at, runner_at, runner_ok, runner_fails FROM type::record('team', $team)",
            json!({"team": team}),
        )
        .await?;
    Ok(r.as_array()
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null))
}

/// While the gateway runs: each team that is due is asked.
pub fn start(gw: Arc<Gateway>) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let wait = every();
    rt.spawn(async move {
        loop {
            tokio::time::sleep(wait).await;
            tick(&gw, now_ms()).await;
        }
    });
}
