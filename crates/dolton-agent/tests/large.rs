//! How the drive behaves with large files (1 Dec 2026). It is a measure, not a check:
//! run it by hand with
//! `cargo test -p dolton-agent --test large -- --ignored --nocapture`.
//!
//! It answers: how large a file an agent may write and a person may upload, what one
//! read gives of a large file, what a change of one line costs in time and on the disk
//! (each version is kept whole), and what the service holds in memory meanwhile.
//! The numbers of this measure are in the README (Status and limits).

use dolton_agent::drive::Who;
use dolton_agent::http::Http;
use serde_json::json;
use std::path::Path;
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1 << 20) as f64
}

/// The bytes of all files under a folder.
fn size(dir: &Path) -> u64 {
    let Ok(read) = std::fs::read_dir(dir) else {
        return 0;
    };
    read.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// The memory that this process holds now, in MB.
fn rss() -> f64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .unwrap_or(0.0)
        / 1024.0
}

/// The first words of an answer, on one line.
fn head(said: &Result<String, String>) -> String {
    let (kind, text) = match said {
        Ok(t) => ("ok", t),
        Err(t) => ("REFUSED", t),
    };
    format!(
        "{kind}: {}",
        text.chars()
            .take(110)
            .collect::<String>()
            .replace('\n', " | ")
    )
}

/// A text of about `bytes` bytes: lines of a log, each with its number.
fn log(bytes: usize) -> String {
    let mut out = String::with_capacity(bytes + 100);
    let mut n = 0;
    while out.len() < bytes {
        n += 1;
        out.push_str(&format!(
            "{n:07} 2026-12-01 order {n} of customer c{} was shipped from the east store\n",
            n % 977
        ));
    }
    out
}

/// The version of a file, from the list of its folder's history.
fn version(h: &Http, path: &str) -> u64 {
    h.drive
        .history(Some(path))
        .iter()
        .filter_map(|c| serde_json::to_value(c).ok())
        .filter_map(|c| c["version"].as_u64())
        .max()
        .unwrap_or(0)
}

#[test]
#[ignore]
fn large_files_in_one_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "Large", "person": "dana", "agents": [{"name": "a"}]}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join(".dolton-agent")).unwrap();
    let h = Http::new(tmp.path());
    let ws = dolton_agent::workspace::Workspace::load(tmp.path()).unwrap();
    let (agent, person) = (Who::Agent("a".into()), Who::Person("dana".into()));
    let state = tmp.path().join(".dolton-agent");
    let run = |who: &Who, v: serde_json::Value| h.drive.run(&ws, who, &v);

    println!("=== a text file that an agent writes ===");
    for kb in [100, 900, 1100, 5000] {
        let text = log(kb * 1000);
        let path = format!("/drive/team/logs/log-{kb}.md");
        let t = Instant::now();
        let said = run(
            &agent,
            json!({"command": "write", "path": path, "text": text, "why": "the log"}),
        );
        println!(
            "write of {:>5.1} MB in {:>6.1} ms  {}",
            mb(text.len() as u64),
            ms(t),
            head(&said)
        );
    }
    let path = "/drive/team/logs/log-900.md";
    let t = Instant::now();
    let said = run(&agent, json!({"command": "read", "path": path}));
    println!(
        "read (no line named) in {:.1} ms: {} characters come back; the end says: {}",
        ms(t),
        said.as_ref().map(|s| s.len()).unwrap_or(0),
        said.as_ref()
            .map(|s| s
                .lines()
                .last()
                .unwrap_or("")
                .chars()
                .take(120)
                .collect::<String>())
            .unwrap_or_default()
    );
    let t = Instant::now();
    let said = run(
        &agent,
        json!({"command": "read", "path": path, "from_line": 10000}),
    );
    println!(
        "read from line 10000 in {:.1} ms: {} characters; the first line: {}",
        ms(t),
        said.as_ref().map(|s| s.len()).unwrap_or(0),
        said.as_ref()
            .ok()
            .and_then(|s| s.lines().find(|l| l.contains("0010000")))
            .unwrap_or("(not there)")
            .chars()
            .take(60)
            .collect::<String>()
    );
    let t = Instant::now();
    let said = run(
        &agent,
        json!({"command": "find", "query": "order 10550 customer", "path": "/drive/team/logs"}),
    );
    println!("find in {:.1} ms  {}", ms(t), head(&said));
    let t = Instant::now();
    run(
        &agent,
        json!({"command": "find", "query": "order 9000 customer", "path": "/drive/team/logs"}),
    )
    .ok();
    println!("find again in {:.1} ms", ms(t));

    let before = size(&state);
    let t = Instant::now();
    let said = run(
        &agent,
        json!({"command": "edit", "path": path, "old": "0005000 2026-12-01 order 5000 ", "new": "0005000 2026-12-02 order 5000 ", "if_version": version(&h, path), "why": "the date"}),
    );
    println!("edit of one line in {:.1} ms  {}", ms(t), head(&said));
    println!(
        "  the disk grew by {:.2} MB for this one line",
        mb(size(&state) - before)
    );
    let before = size(&state);
    let t = Instant::now();
    let mut last = Ok(String::new());
    for n in 0..20 {
        last = run(
            &agent,
            json!({"command": "append", "path": path, "text": format!("added line {n}"), "if_version": version(&h, path), "why": "one more"}),
        );
    }
    println!(
        "20 appends of one line in {:.1} ms ({:.1} ms each)  {}",
        ms(t),
        ms(t) / 20.0,
        head(&last)
    );
    println!(
        "  the disk grew by {:.1} MB for these 20 lines",
        mb(size(&state) - before)
    );

    println!("=== a file that a person uploads ===");
    let base = rss();
    for (name, megs) in [
        ("orders-1.csv", 1),
        ("orders-10.csv", 10),
        ("orders-50.csv", 49),
        ("film-49.bin", 49),
        ("film-60.bin", 60),
    ] {
        let bytes: Vec<u8> = if name.ends_with(".bin") {
            // bytes that are no text and do not pack
            let mut x: u64 = 0x9E3779B97F4A7C15;
            (0..megs << 20)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 24) as u8
                })
                .collect()
        } else {
            log(megs << 20).into_bytes()
        };
        let path = format!("/drive/team/files/{name}");
        let before = size(&state) + size(&tmp.path().join("team"));
        let t = Instant::now();
        let said = h.drive.upload(&ws, &person, &path, &bytes, "the file");
        let took = ms(t);
        println!("upload of {:>4.0} MB in {:>7.0} ms; disk +{:>5.1} MB; memory {:>4.0} MB (was {base:.0})  {}", mb(bytes.len() as u64), took,
            mb(size(&state) + size(&tmp.path().join("team")) - before), rss(), head(&said));
        if said.is_err() {
            continue;
        }
        let t = Instant::now();
        let said = run(&agent, json!({"command": "read", "path": path}));
        println!(
            "  an agent reads it in {:.0} ms: {} characters  {}",
            ms(t),
            said.as_ref().map(|s| s.len()).unwrap_or(0),
            head(&said).chars().take(90).collect::<String>()
        );
        let t = Instant::now();
        let said = run(
            &agent,
            json!({"command": "read", "path": path, "from_line": 400000}),
        );
        println!(
            "  an agent reads from line 400000 in {:.0} ms: {} characters",
            ms(t),
            said.as_ref().map(|s| s.len()).unwrap_or(0)
        );
        let t = Instant::now();
        let said = run(
            &agent,
            json!({"command": "find", "query": "order 123456 customer", "path": "/drive/team/files"}),
        );
        println!(
            "  find in the folder in {:.0} ms  {}",
            ms(t),
            head(&said).chars().take(90).collect::<String>()
        );
        // the same file with one byte changed, as a second upload
        let mut again = bytes.clone();
        let at = again.len() / 2;
        again[at] = if again[at] == b'7' { b'8' } else { b'7' };
        let before = size(&state) + size(&tmp.path().join("team"));
        let t = Instant::now();
        let said = h
            .drive
            .upload(&ws, &person, &path, &again, "one byte changed");
        println!(
            "  the same file with one byte changed: {:.0} ms; disk +{:.1} MB  {}",
            ms(t),
            mb(size(&state) + size(&tmp.path().join("team")) - before),
            head(&said).chars().take(70).collect::<String>()
        );
    }
    println!("the whole workspace on the disk: {:.0} MB (the files of the team {:.0} MB, the kept versions and the index {:.0} MB)",
        mb(size(tmp.path())), mb(size(&tmp.path().join("team"))), mb(size(&state)));
    // as after a start of the service
    let t = Instant::now();
    let cold = Http::new(tmp.path());
    let said = cold.drive.run(
        &ws,
        &agent,
        &json!({"command": "find", "query": "order 123456 customer", "path": "/drive/team/files"}),
    );
    println!(
        "after a start of the service, the first find takes {:.0} ms  {}",
        ms(t),
        head(&said).chars().take(60).collect::<String>()
    );
}
