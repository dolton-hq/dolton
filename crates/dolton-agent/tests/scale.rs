//! How the data of an application behave when they are many (1 Dec 2026). It is a
//! measure, not a check: run it by hand with
//! `SCALE_N=50000 cargo test -p dolton-agent --test scale -- --ignored --nocapture`.
//!
//! A record is one file of the team. Before 1 Dec 2026 the records of a collection were
//! one file that each write wrote again: at 5,000 records one write took 4.6 ms and grew
//! with each record, and a collection held 4 MB at most. The numbers of this measure are
//! in the README (Status and limits).

use dolton_agent::drive::Who;
use dolton_agent::http::Http;
use serde_json::json;
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
#[ignore]
fn many_records_of_one_application() {
    let n: usize = std::env::var("SCALE_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5000);
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "Scale", "person": "dana", "agents": [{"name": "a"}]}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join(".dolton-agent")).unwrap();
    let h = Http::new(tmp.path());
    // (a small record, so that many of them stay under the most of one collection)
    let record = |i: usize| json!({"title": format!("Note {i}"), "owner": "a", "n": i});
    let tab = dolton_agent::applications::make(&h, "Notes", "a").unwrap();

    let t = Instant::now();
    let mut last = 0.0;
    let mut kept = n;
    for i in 0..n {
        let one = Instant::now();
        if let Err(e) = dolton_agent::inapp::set_record(
            &h,
            &tab.id,
            "notes",
            &format!("n{i}"),
            Some(record(i)),
            "a",
        ) {
            println!("stopped at record {i}: {e:#}");
            kept = i;
            break;
        }
        last = ms(one);
    }
    println!(
        "{kept} records written in {:.0} ms ({:.2} ms each); the last write took {last:.2} ms",
        ms(t),
        ms(t) / kept.max(1) as f64
    );
    let one = Instant::now();
    let _ = dolton_agent::inapp::set_record(
        &h,
        &tab.id,
        "notes",
        "n7",
        Some(json!({"title": "Note 7", "owner": "a", "state": "Done"})),
        "a",
    );
    println!("one change of one record in {:.2} ms", ms(one));
    let t = Instant::now();
    let all = dolton_agent::inapp::records(&h, &tab.id, "notes").unwrap();
    println!(
        "all {} records read in {:.2} ms (the map is kept in memory)",
        all.len(),
        ms(t)
    );
    // as after a start of the service: nothing is in memory
    let cold = Http::new(tmp.path());
    let t = Instant::now();
    let all = dolton_agent::inapp::records(&cold, &tab.id, "notes").unwrap();
    println!(
        "all {} records read after a start of the service in {:.0} ms (each file is read one time)",
        all.len(),
        ms(t)
    );
    let t = Instant::now();
    dolton_agent::inapp::records(&cold, &tab.id, "notes").unwrap();
    println!("and read again in {:.2} ms", ms(t));

    let ws = dolton_agent::workspace::Workspace::load(tmp.path()).unwrap();
    let path = format!("/drive/team/data/{}/notes/n7.json", tab.id);
    let t = Instant::now();
    let one = h.drive.history(Some(&path));
    println!(
        "the history of one record ({} lines) in {:.2} ms",
        one.len(),
        ms(t)
    );
    let t = Instant::now();
    let one = h.drive.history(Some(&path));
    println!(
        "the history of one record again ({} lines) in {:.2} ms",
        one.len(),
        ms(t)
    );
    let t = Instant::now();
    let all = h.drive.changes_for(&ws, &Who::Person("dana".into()));
    println!(
        "the changes of the whole drive ({} lines) in {:.2} ms",
        all.len(),
        ms(t)
    );
    let who = Who::Agent("a".into());
    let find = json!({"command": "find", "query": format!("Note {}", kept - 1), "path": format!("/drive/team/data/{}", tab.id)});
    let t = Instant::now();
    h.drive.run(&ws, &who, &find).unwrap();
    println!(
        "a search of the records in {:.0} ms (the first one reads each file)",
        ms(t)
    );
    let t = Instant::now();
    h.drive.run(&ws, &who, &find).unwrap();
    println!("the same search again in {:.0} ms", ms(t));
    let size = |p: &std::path::Path| std::fs::metadata(p).map_or(0, |m| m.len());
    println!(
        "on the disk: history.jsonl {} KB",
        size(&tmp.path().join(".dolton-agent/drive/history.jsonl")) / 1024
    );
}
