//! Search by meaning over the notes of a team (17 Nov 2026).
//!
//! `memory` with the command `recall` finds the parts of the notes that answer a question,
//! also when they share no word with it. A small embedding model turns each part of a note
//! and the question into numbers, and the nearest parts are the answer. The words of the
//! question count too: a name or a number still matches word for word.
//!
//! The model runs in this program, on the team's machine: no text leaves it and no key is
//! needed. It is `bge-small-en-v1.5` in its small form (one file of 66.5 MB, MIT), read
//! from Hugging Face one time and kept in a folder of the machine. The numbers of each
//! part are kept beside the notes, so that a note is read by the model one time only.
//!
//! The design follows GBrain (MIT): its search by words and by meaning, ranked together.

use anyhow::{anyhow, Result};
use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The most characters of one part of a note.
const PART_MOST: usize = 700;
/// What the words of the question add to the nearness of a part, at most.
const WORDS_WEIGHT: f32 = 0.15;
/// The most tokens of one text that the model reads, and the texts that it reads at one
/// time: a hosted team's machine has 1 GB of memory.
const MODEL_TOKENS: usize = 256;
const MODEL_BATCH: usize = 8;
/// The file beside the notes that keeps the numbers of each part.
const KEPT: &str = ".recall.json";
/// What the model wants before a question (and not before a passage).
const QUESTION: &str = "Represent this sentence for searching relevant passages: ";

/// One part of a note: where it is, and its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub path: String,
    pub text: String,
}

/// One answer of the search.
#[derive(Clone, Debug)]
pub struct Hit {
    pub path: String,
    pub text: String,
    pub near: f32,
}

/// The parts of one note: its paragraphs, joined up to `PART_MOST`, each with the heading
/// that it stands under.
pub fn parts_of(path: &str, text: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let (mut heading, mut now) = (String::new(), String::new());
    let mut push = |now: &mut String, heading: &str| {
        let body = now.trim();
        if !body.is_empty() {
            let text = if heading.is_empty() || body.starts_with('#') {
                body.to_string()
            } else {
                format!("{heading}\n{body}")
            };
            out.push(Part {
                path: path.to_string(),
                text,
            });
        }
        now.clear();
    };
    for para in text.split("\n\n") {
        let para = para.trim();
        if para.is_empty() {
            continue;
        }
        if para.starts_with('#') {
            push(&mut now, &heading);
            heading = para.lines().next().unwrap_or("").to_string();
        }
        if !now.is_empty() && now.len() + para.len() > PART_MOST {
            push(&mut now, &heading);
        }
        if !now.is_empty() {
            now.push_str("\n\n");
        }
        now.push_str(para);
    }
    push(&mut now, &heading);
    out
}

/// The notes of one folder as parts. `shown` is the path that an agent knows the folder by.
pub fn parts_in(shown: &str, dir: &Path) -> Vec<Part> {
    fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
        names.sort();
        for name in names {
            let n = name.to_string_lossy();
            if n.starts_with('.') {
                continue;
            }
            let (full, r) = (dir.join(&name), rel.join(&name));
            if full.is_dir() {
                walk(&full, &r, out);
            } else if n.ends_with(".md") || n.ends_with(".txt") {
                out.push(r);
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, Path::new(""), &mut files);
    files
        .iter()
        .filter_map(|rel| {
            let text = std::fs::read_to_string(dir.join(rel)).ok()?;
            Some(parts_of(
                &format!("{shown}/{}", rel.to_string_lossy()),
                &text,
            ))
        })
        .flatten()
        .collect()
}

fn key(text: &str) -> String {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn near(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let len = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let (la, lb) = (len(a), len(b));
    if la == 0.0 || lb == 0.0 {
        0.0
    } else {
        dot / (la * lb)
    }
}

/// The part of the words of the question (three letters or more) that a text has.
fn words_in(question: &str, text: &str) -> f32 {
    let low = text.to_lowercase();
    let words: Vec<String> = question
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        return 0.0;
    }
    words.iter().filter(|w| low.contains(w.as_str())).count() as f32 / words.len() as f32
}

/// The search over the notes of some folders: the `most` nearest parts, the nearest first.
/// `embed` turns texts into numbers: the model, or a stand-in of a test. The numbers of
/// each part are kept in its folder, and only a new or changed part is given to `embed`.
pub fn search(
    folders: &[(&str, &Path)],
    question: &str,
    most: usize,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f32>>>,
) -> Result<Vec<Hit>> {
    let question = question.trim();
    if question.is_empty() {
        return Err(anyhow!("give the question"));
    }
    let mut all: Vec<(Part, Vec<f32>)> = Vec::new();
    for (shown, dir) in folders {
        let parts = parts_in(shown, dir);
        let file = dir.join(KEPT);
        let before: BTreeMap<String, Vec<f32>> = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let new: Vec<String> = parts
            .iter()
            .filter(|p| !before.contains_key(&key(&p.text)))
            .map(|p| p.text.clone())
            .collect();
        let mut now: BTreeMap<String, Vec<f32>> = BTreeMap::new();
        if !new.is_empty() {
            let numbers = embed(&new)?;
            if numbers.len() != new.len() {
                return Err(anyhow!(
                    "the model gave {} answers for {} parts",
                    numbers.len(),
                    new.len()
                ));
            }
            for (text, v) in new.iter().zip(numbers) {
                now.insert(key(text), v);
            }
        }
        // only the parts that are in the notes now stay in the file
        for p in &parts {
            let k = key(&p.text);
            if let Some(v) = now.get(&k).or_else(|| before.get(&k)).cloned() {
                now.insert(k, v.clone());
                all.push((p.clone(), v));
            }
        }
        if now != before && dir.is_dir() {
            let _ = std::fs::write(&file, serde_json::to_vec(&now)?);
        }
    }
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let q = embed(&[format!("{QUESTION}{question}")])?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("the model gave no answer for the question"))?;
    let mut hits: Vec<Hit> = all
        .into_iter()
        .map(|(p, v)| Hit {
            near: near(&q, &v) + WORDS_WEIGHT * words_in(question, &p.text),
            path: p.path,
            text: p.text,
        })
        .collect();
    hits.sort_by(|a, b| b.near.total_cmp(&a.near));
    hits.truncate(most);
    Ok(hits)
}

/// Where the model's file is kept on this machine: the data folder of a hosted team, else
/// a folder in the home of the person, so that each team of the computer uses one copy.
fn model_folder() -> PathBuf {
    if let Some(data) = std::env::var_os("DOLTON_DATA") {
        return PathBuf::from(data).join("models");
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".dolton").join("models"))
        .unwrap_or_else(|| std::env::temp_dir().join("dolton-models"))
}

/// The model of this machine: it is read from Hugging Face at its first use, then from the
/// folder.
pub fn model(texts: &[String]) -> Result<Vec<Vec<f32>>> {
    use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};
    static MODEL: OnceLock<Mutex<TextEmbedding>> = OnceLock::new();
    if MODEL.get().is_none() {
        let folder = model_folder();
        std::fs::create_dir_all(&folder)?;
        let made = TextEmbedding::try_new(
            TextInitOptions::new(EmbeddingModel::BGESmallENV15Q)
                .with_cache_dir(folder)
                // a part of a note is short: a small limit keeps the memory of a small
                // machine free
                .with_max_length(MODEL_TOKENS)
                .with_show_download_progress(false),
        )
        .map_err(|e| anyhow!("the model for the search could not start: {e}"))?;
        let _ = MODEL.set(Mutex::new(made));
    }
    let mut m = MODEL.get().expect("set above").lock().unwrap();
    m.embed(texts, Some(MODEL_BATCH))
        .map_err(|e| anyhow!("the model for the search failed: {e}"))
}

/// The answers in words for an agent.
pub fn words(question: &str, hits: &[Hit]) -> String {
    if hits.is_empty() {
        return format!("Nothing in the notes answers \"{question}\" yet.");
    }
    let mut out = format!("The parts of the notes nearest to \"{question}\", the nearest first:\n");
    for (i, h) in hits.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. {} (nearness {:.2})\n{}\n",
            i + 1,
            h.path,
            h.near,
            h.text
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A stand-in for the model: one number for each of three subjects.
    fn stand_in(texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts
            .iter()
            .map(|t| {
                let t = t.to_lowercase();
                let has = |words: &[&str]| words.iter().any(|w| t.contains(w)) as u8 as f32;
                vec![
                    has(&["price", "expensive", "cost", "budget"]),
                    has(&["release", "ship", "deploy"]),
                    has(&["holiday", "leave"]),
                ]
            })
            .collect())
    }

    #[test]
    fn a_note_is_cut_into_parts_under_their_headings() {
        let text = "# Prices\n\nThe plan is 49 a month.\n\n## Renewal\n\nNotice is 60 days.\n";
        let parts = parts_of("/memories/workspace/prices.md", text);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert_eq!(parts[0].text, "# Prices\n\nThe plan is 49 a month.");
        assert_eq!(parts[1].text, "## Renewal\n\nNotice is 60 days.");
        let long = format!("# A\n\n{}\n\n{}", "x".repeat(500), "y".repeat(500));
        assert_eq!(parts_of("p", &long).len(), 2);
    }

    #[test]
    fn the_nearest_part_is_found_with_no_shared_word_and_a_part_is_read_one_time() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("calls.md"),
            "# Renewal call\n\nThe new plan is too expensive for next year's budget.\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("ship.md"),
            "# How we ship\n\nA release goes out on Tuesday.\n",
        )
        .unwrap();
        let read = std::cell::Cell::new(0usize);
        let embed = |t: &[String]| {
            read.set(read.get() + t.len());
            stand_in(t)
        };
        let folders = [("/memories/workspace", dir.path())];
        let hits = search(&folders, "Have customers raised price worries?", 2, &embed).unwrap();
        assert_eq!(hits[0].path, "/memories/workspace/calls.md");
        assert!(hits[0].near > hits[1].near);
        // two parts and the question
        assert_eq!(read.get(), 3);
        // the second search reads only the question: the numbers of the parts are kept
        search(&folders, "When do we deploy?", 1, &embed).unwrap();
        assert_eq!(read.get(), 4);
        // a changed note is read again, and a part that is gone leaves the file
        std::fs::write(
            dir.path().join("ship.md"),
            "# How we ship\n\nA release goes out on Friday.\n",
        )
        .unwrap();
        let hits = search(&folders, "When do we deploy?", 1, &embed).unwrap();
        assert!(hits[0].text.contains("Friday"));
        assert_eq!(read.get(), 6);
        let kept: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(KEPT)).unwrap()).unwrap();
        assert!(kept
            .as_object()
            .is_some_and(|o| o.values().all(Value::is_array) && o.len() == 2));
    }

    #[test]
    fn a_name_in_the_question_still_counts_word_for_word() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), "Ridgeline pays by invoice.\n").unwrap();
        std::fs::write(dir.path().join("b.md"), "Trailhead pays by card.\n").unwrap();
        let hits = search(
            &[("/m", dir.path())],
            "How does Trailhead pay?",
            1,
            &stand_in,
        )
        .unwrap();
        assert_eq!(hits[0].path, "/m/b.md");
        assert!(search(&[("/m", dir.path())], " ", 1, &stand_in).is_err());
        assert!(words("x", &[]).starts_with("Nothing in the notes"));
    }

    /// The real model, on this machine: run with DOLTON_MODEL_TEST=1 (it reads the model
    /// file from Hugging Face at its first run).
    #[test]
    fn the_real_model_finds_a_part_by_its_meaning() {
        if std::env::var_os("DOLTON_MODEL_TEST").is_none() {
            eprintln!("SKIPPED: set DOLTON_MODEL_TEST=1 to run the real model");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("calls.md"),
            "# Renewal call\n\nThe new plan is too expensive for next year's budget.\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("ship.md"),
            "# How we ship\n\nA release goes out on Tuesday after the tests pass.\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("team.md"),
            "# People\n\nMaya reports to Priya since August.\n",
        )
        .unwrap();
        let folders = [("/memories/workspace", dir.path())];
        let hits = search(
            &folders,
            "Have any customers raised pricing worries?",
            3,
            &model,
        )
        .unwrap();
        assert_eq!(hits[0].path, "/memories/workspace/calls.md", "{hits:?}");
        let hits = search(&folders, "Who is Maya's manager?", 3, &model).unwrap();
        assert_eq!(hits[0].path, "/memories/workspace/team.md", "{hits:?}");
    }
}
