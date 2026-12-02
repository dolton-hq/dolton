//! The index of the drive, for `find` (1 Dec 2026).
//!
//! `find` gives the files that have each word of the question, anywhere in the file or in
//! its path, the best match first. Before, each search read each file. Now the drive
//! keeps, for each file, the groups of three letters that its text has. A search reads
//! only the files that can have each word.
//!
//! The index keeps itself right with no word from a writer: a search looks at the size
//! and the time of each file (it does not read it), and reads again only a file that
//! changed. So a file that a person dropped in, or that a program wrote with no word to
//! the drive, is found too. The index is in memory; a new start of the service builds it
//! at the first search.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What the index keeps of one file.
struct Entry {
    len: u64,
    modified: Option<std::time::SystemTime>,
    /// The groups of three letters of its text, sorted, each one time. None: the file has
    /// no text.
    grams: Option<Vec<u32>>,
}

#[derive(Default)]
pub struct Index {
    files: HashMap<PathBuf, Entry>,
}

fn hash3(a: char, b: char, c: char) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for ch in [a, b, c] {
        h = (h ^ ch as u32).wrapping_mul(16_777_619);
    }
    h
}

/// The groups of three letters of a text in small letters, sorted, each one time.
pub fn grams(low: &str) -> Vec<u32> {
    let chars: Vec<char> = low.chars().collect();
    let mut out: Vec<u32> = chars.windows(3).map(|w| hash3(w[0], w[1], w[2])).collect();
    out.sort_unstable();
    out.dedup();
    out
}

impl Index {
    /// Whether the file can have each of the words (in small letters). The index reads
    /// the file with `read` when it is new or changed. A word of one or two letters says
    /// nothing here: such a file can have it.
    pub fn can_have(
        &mut self,
        file: &Path,
        words: &[String],
        read: impl FnOnce(&Path) -> Option<String>,
    ) -> bool {
        let meta = std::fs::metadata(file).ok();
        let (len, modified) = (
            meta.as_ref().map_or(0, |m| m.len()),
            meta.and_then(|m| m.modified().ok()),
        );
        let fresh = self
            .files
            .get(file)
            .is_some_and(|e| e.len == len && e.modified == modified);
        if !fresh {
            let grams = read(file).map(|t| grams(&t.to_lowercase()));
            self.files.insert(
                file.to_path_buf(),
                Entry {
                    len,
                    modified,
                    grams,
                },
            );
        }
        let Some(have) = self.files.get(file).and_then(|e| e.grams.as_ref()) else {
            return false;
        };
        words
            .iter()
            .all(|w| grams(w).iter().all(|g| have.binary_search(g).is_ok()))
    }

    /// Take the files that are not in `kept` out of the index: files that are gone.
    pub fn keep_only(&mut self, kept: &std::collections::HashSet<&Path>) {
        if self.files.len() > kept.len() * 2 + 64 {
            self.files.retain(|p, _| kept.contains(p.as_path()));
        }
    }
}

/// One file that has the words: its rank, and its best lines.
pub struct Hit {
    pub path: String,
    pub score: f32,
    /// The best lines, in the order of the file: the number of the line and its text.
    pub lines: Vec<(usize, String)>,
    /// How many more lines have a word.
    pub more: usize,
}

/// The most lines that one file shows.
const LINES_OF_ONE: usize = 5;

/// A file against the words of a question (in small letters). None: the file does not
/// have each word, in its text or in its path.
pub fn hit(path: &str, text: &str, words: &[String]) -> Option<Hit> {
    let (low, low_path) = (text.to_lowercase(), path.to_lowercase());
    if !words
        .iter()
        .all(|w| low.contains(w.as_str()) || low_path.contains(w.as_str()))
    {
        return None;
    }
    // each line with a word: how many of the words it has
    let mut lines: Vec<(usize, usize, String)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let l = line.to_lowercase();
        let has = words.iter().filter(|w| l.contains(w.as_str())).count();
        if has > 0 {
            lines.push((n + 1, has, line.trim().chars().take(240).collect()));
        }
    }
    let all = lines.iter().filter(|l| l.1 == words.len()).count();
    // the rank: a word in the path, lines that have each word, and how often each word is
    // there (a word that is there ten times counts a little more than one that is there twice)
    let mut score = words
        .iter()
        .filter(|w| low_path.contains(w.as_str()))
        .count() as f32
        * 4.0;
    score += (all.min(10) as f32) * 2.0;
    for w in words {
        let n = low.matches(w.as_str()).count() as f32;
        score += 3.0 * n / (n + 1.5);
    }
    // the best lines: the most words first, then the order of the file
    let best = lines.iter().map(|l| l.1).max().unwrap_or(0);
    let mut shown: Vec<(usize, String)> = Vec::new();
    for want in (1..=best).rev() {
        for l in lines.iter().filter(|l| l.1 == want) {
            if shown.len() < LINES_OF_ONE {
                shown.push((l.0, l.2.clone()));
            }
        }
    }
    shown.sort();
    Some(Hit {
        path: path.to_string(),
        score,
        more: lines.len() - shown.len(),
        lines: shown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_the_words_anywhere_and_the_best_file_is_first() {
        let words: Vec<String> = ["refund", "dana"].iter().map(|w| w.to_string()).collect();
        // the words in two lines of one file: found, with both lines
        let spread = hit(
            "/drive/team/policy.md",
            "# Refund policy\n\nA payment back over 500 USD.\nDana says yes.\n",
            &words,
        )
        .unwrap();
        assert_eq!(
            spread.lines,
            [
                (1, "# Refund policy".to_string()),
                (4, "Dana says yes.".to_string())
            ]
        );
        // the words in one line count more; a word in the path counts too
        let one_line = hit(
            "/drive/team/notes.md",
            "Dana approved the refund of Acme.\nMore.\n",
            &words,
        )
        .unwrap();
        let in_path = hit("/drive/team/refund/dana.md", "nothing here\n", &words).unwrap();
        assert!(
            one_line.score > spread.score,
            "{} {}",
            one_line.score,
            spread.score
        );
        assert!(in_path.score > spread.score && in_path.lines.is_empty());
        // a file with only one of the words is not found
        assert!(hit("/drive/team/a.md", "A refund.\n", &words).is_none());
        // many lines: the best five, in the order of the file, and how many more
        let many: String =
            (0..9).map(|n| format!("refund {n}\n")).collect::<String>() + "dana and the refund\n";
        let h = hit("/drive/team/log.md", &many, &words).unwrap();
        assert_eq!((h.lines.len(), h.more), (5, 5));
        assert_eq!(
            h.lines.last().unwrap().0,
            10,
            "the line with both words is one of the five"
        );
    }

    #[test]
    fn the_index_reads_a_file_one_time_until_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.md");
        std::fs::write(&file, "The Northwind account").unwrap();
        let mut ix = Index::default();
        let reads = std::cell::Cell::new(0);
        let can = |ix: &mut Index, word: &str| {
            ix.can_have(&file, &[word.to_string()], |p| {
                reads.set(reads.get() + 1);
                std::fs::read_to_string(p).ok()
            })
        };
        assert!(
            can(&mut ix, "northwind") && can(&mut ix, "wind acc") && !can(&mut ix, "southwind")
        );
        // a short word says nothing: the file can have it
        assert!(can(&mut ix, "zz"));
        assert_eq!(reads.get(), 1);
        // the file changes: it is read again
        std::fs::write(&file, "The Southwind account, and more").unwrap();
        assert!(can(&mut ix, "southwind") && !can(&mut ix, "northwind"));
        assert_eq!(reads.get(), 2);
        // a file with no text is in the index as such, and has no word
        let bin = tmp.path().join("b.bin");
        std::fs::write(&bin, [0u8, 159, 146, 150]).unwrap();
        assert!(!ix.can_have(&bin, &["x".repeat(3)], |p| std::fs::read_to_string(p).ok()));
    }
}
