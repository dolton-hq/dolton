//! Two saves of one file (30 Nov 2026): a merge of the edits that do not overlap.
//!
//! A writer names the version that it read. When another writer saved first, the drive
//! has three texts: the version that both read (`base`), the file as it is now
//! (`theirs`) and the new text (`mine`). When the two changes touch different parts,
//! both go into the file. When they touch the same part, there is no merge, and the
//! drive refuses the stale save: the writer reads again.
//!
//! A file merges by the parts of its kind:
//!
//! - A `.json` file that holds one object: by its fields.
//! - A `.csv` file with a column `id`: by its rows, and a row that both changed by its
//!   cells. A row is the row of its id, wherever it stands: so two writers that add a
//!   row, change other rows, or sort the table do not meet. A table with no column `id`,
//!   with an id two times, or with a quote in it, merges by its lines.
//! - Each other text, and a Markdown page: by its lines, so a change in one section and
//!   a change in another both stay.

use serde_json::Value;

/// The most cells of the table of the line compare: above it there is no merge.
const CELLS_MOST: usize = 4_000_000;

/// The text with both changes, or none when they touch the same part.
pub fn three(path: &str, base: &str, theirs: &str, mine: &str) -> Option<String> {
    if mine == theirs || mine == base {
        return Some(theirs.to_string());
    }
    if theirs == base {
        return Some(mine.to_string());
    }
    let json = path.to_lowercase().ends_with(".json");
    if json {
        // one object: its fields decide, and a field that both changed is no merge
        if let Some(merged) = fields(base, theirs, mine) {
            return merged;
        }
    }
    if path.to_lowercase().ends_with(".csv") {
        // a table with ids: its rows decide, and a cell that both changed is no merge
        if let Some(merged) = rows(base, theirs, mine) {
            return merged;
        }
    }
    let text = lines(base, theirs, mine)?;
    // a merge by lines must leave a .json file that still reads
    (!json || serde_json::from_str::<Value>(&text).is_ok()).then_some(text)
}

/// The merge of one JSON object by its fields. None: one of the three texts is no
/// object. Some(None): both changed one field.
fn fields(base: &str, theirs: &str, mine: &str) -> Option<Option<String>> {
    let object = |t: &str| {
        serde_json::from_str::<Value>(t)
            .ok()
            .and_then(|v| v.as_object().cloned())
    };
    let (b, t, m) = (object(base)?, object(theirs)?, object(mine)?);
    let mut out = m.clone();
    for k in b.keys().chain(t.keys()) {
        let (was, their, my) = (b.get(k), t.get(k), m.get(k));
        if their == my || their == was {
            continue;
        }
        if my != was {
            return Some(None);
        }
        match their {
            Some(v) => out.insert(k.clone(), v.clone()),
            None => out.remove(k),
        };
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(out)).ok()?;
    text.push('\n');
    Some(Some(text))
}

/// One table: its header, and each row by its id, in the order of the file.
struct Table<'a> {
    header: &'a str,
    rows: Vec<(&'a str, &'a str)>,
}

/// A table with a column `id` and one row for each id. None: the text is no such table.
fn table(text: &str) -> Option<Table<'_>> {
    if text.contains('"') {
        return None;
    }
    let mut all = text.lines();
    let header = all.next()?;
    let at = header
        .split(',')
        .position(|c| c.trim().eq_ignore_ascii_case("id"))?;
    let mut rows: Vec<(&str, &str)> = Vec::new();
    for line in all.filter(|l| !l.trim().is_empty()) {
        let id = line.split(',').nth(at)?.trim();
        if id.is_empty() || rows.iter().any(|(i, _)| *i == id) {
            return None;
        }
        rows.push((id, line));
    }
    Some(Table { header, rows })
}

/// The merge of a table by its rows. None: one of the three texts is no table with ids,
/// or the header changed. Some(None): both changed one cell, or one deleted a row that
/// the other changed.
fn rows(base: &str, theirs: &str, mine: &str) -> Option<Option<String>> {
    let (b, t, m) = (table(base)?, table(theirs)?, table(mine)?);
    if b.header != t.header || b.header != m.header {
        return None;
    }
    let row = |tb: &Table, id: &str| {
        tb.rows
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, r)| r.to_string())
    };
    let width = b.header.split(',').count();
    let mut out: Vec<String> = Vec::new();
    // the order of my table; then the rows that only the other writer added
    let ids = m.rows.iter().map(|(i, _)| *i).chain(
        t.rows
            .iter()
            .map(|(i, _)| *i)
            .filter(|i| row(&m, i).is_none()),
    );
    for id in ids {
        let (was, their, my) = (row(&b, id), row(&t, id), row(&m, id));
        let keep = if their == my || their == was {
            my
        } else if my == was {
            their
        } else {
            // both changed the row: its cells decide
            let (Some(their), Some(my)) = (their, my) else {
                return Some(None);
            };
            let cells = |r: &str| r.split(',').map(str::to_string).collect::<Vec<_>>();
            let (w, t, m) = (
                was.as_deref().map(cells).unwrap_or_default(),
                cells(&their),
                cells(&my),
            );
            if t.len() != width || m.len() != width || (!w.is_empty() && w.len() != width) {
                return Some(None);
            }
            let mut merged = m.clone();
            for n in 0..width {
                let before = w.get(n);
                if t[n] == m[n] || Some(&t[n]) == before {
                    continue;
                }
                if Some(&m[n]) != before {
                    return Some(None);
                }
                merged[n] = t[n].clone();
            }
            Some(merged.join(","))
        };
        out.extend(keep);
    }
    let mut text = std::iter::once(m.header.to_string())
        .chain(out)
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    Some(Some(text))
}

/// One change against the base: the lines `from..to` of the base become `with`.
#[derive(Debug, PartialEq)]
struct Hunk<'a> {
    from: usize,
    to: usize,
    with: Vec<&'a str>,
}

/// The changes that turn `base` into `other`, in the order of the base.
fn hunks<'a>(base: &[&str], other: &[&'a str]) -> Option<Vec<Hunk<'a>>> {
    let head = base.iter().zip(other).take_while(|(a, b)| a == b).count();
    let tail = base[head..]
        .iter()
        .rev()
        .zip(other[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (b, o) = (
        &base[head..base.len() - tail],
        &other[head..other.len() - tail],
    );
    if b.len().saturating_mul(o.len()) > CELLS_MOST {
        return None;
    }
    // the longest common run of lines, from the end
    let w = o.len() + 1;
    let mut t = vec![0u32; (b.len() + 1) * w];
    for i in (0..b.len()).rev() {
        for j in (0..o.len()).rev() {
            t[i * w + j] = if b[i] == o[j] {
                t[(i + 1) * w + j + 1] + 1
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    let mut out: Vec<Hunk> = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<Hunk> = None;
    while i < b.len() || j < o.len() {
        if i < b.len() && j < o.len() && b[i] == o[j] {
            out.extend(open.take());
            i += 1;
            j += 1;
            continue;
        }
        let h = open.get_or_insert(Hunk {
            from: head + i,
            to: head + i,
            with: Vec::new(),
        });
        if j < o.len() && (i == b.len() || t[i * w + j + 1] >= t[(i + 1) * w + j]) {
            h.with.push(o[j]);
            j += 1;
        } else {
            h.to += 1;
            i += 1;
        }
    }
    out.extend(open);
    Some(out)
}

/// The merge of a text by its lines.
fn lines(base: &str, theirs: &str, mine: &str) -> Option<String> {
    // a last line with no line end gets one: so a line added after it is a line of its own
    fn whole(t: &str) -> String {
        if t.is_empty() || t.ends_with('\n') {
            t.to_string()
        } else {
            format!("{t}\n")
        }
    }
    let (b, t, m) = (whole(base), whole(theirs), whole(mine));
    let (b, t, m): (Vec<&str>, Vec<&str>, Vec<&str>) = (
        b.split_inclusive('\n').collect(),
        t.split_inclusive('\n').collect(),
        m.split_inclusive('\n').collect(),
    );
    let (a, c) = (hunks(&b, &t)?, hunks(&b, &m)?);
    let mut out = String::new();
    let (mut at, mut i, mut j) = (0, 0, 0);
    while i < a.len() || j < c.len() {
        let (x, y) = (a.get(i), c.get(j));
        let take = match (x, y) {
            (Some(x), Some(y)) if x == y => {
                j += 1;
                x
            }
            (Some(x), Some(y)) => {
                // the two changes take lines of the base that are the same lines
                if x.from < y.to && y.from < x.to {
                    return None;
                }
                // lines added at the same place by both: theirs first, then mine
                if (x.from, x.to) <= (y.from, y.to) {
                    x
                } else {
                    y
                }
            }
            (Some(x), None) => x,
            (None, Some(y)) => y,
            (None, None) => break,
        };
        if x.is_some_and(|x| std::ptr::eq(x, take)) {
            i += 1;
        } else {
            j += 1;
        }
        for l in &b[at..take.from] {
            out.push_str(l);
        }
        for l in &take.with {
            out.push_str(l);
        }
        at = take.to;
    }
    for l in &b[at..] {
        out.push_str(l);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::three;

    #[test]
    fn two_rows_of_a_table_both_stay() {
        let base = "firm,stage\nAcme,Lead\nInitech,Lead\nGlobex,Demo\n";
        let theirs = "firm,stage\nAcme,Won\nInitech,Lead\nGlobex,Demo\n";
        let mine = "firm,stage\nAcme,Lead\nInitech,Lead\nGlobex,Won\n";
        assert_eq!(
            three("crm.csv", base, theirs, mine).unwrap(),
            "firm,stage\nAcme,Won\nInitech,Lead\nGlobex,Won\n"
        );
    }

    #[test]
    fn two_lines_added_at_the_end_both_stay() {
        let base = "a\n";
        assert_eq!(
            three("log.jsonl", base, "a\nb\n", "a\nc\n").unwrap(),
            "a\nb\nc\n"
        );
        // a file with no line end at its end
        assert_eq!(three("notes.md", "a", "a\nb", "a\nc").unwrap(), "a\nb\nc\n");
    }

    #[test]
    fn the_same_line_changed_by_both_is_no_merge() {
        assert!(three("plan.md", "one\ntwo\n", "one\nTWO\n", "one\n2\n").is_none());
        // a line changed by one and deleted by the other
        assert!(three(
            "plan.md",
            "one\ntwo\nthree\n",
            "one\nthree\n",
            "one\n2\nthree\n"
        )
        .is_none());
    }

    #[test]
    fn the_same_change_by_both_is_taken_one_time() {
        assert_eq!(
            three("plan.md", "one\ntwo\n", "one\n2\n", "one\n2\n").unwrap(),
            "one\n2\n"
        );
        assert_eq!(
            three(
                "plan.md",
                "one\ntwo\nthree\n",
                "one\n2\nthree\n",
                "one\n2\nthree\nfour\n"
            )
            .unwrap(),
            "one\n2\nthree\nfour\n"
        );
    }

    #[test]
    fn a_table_with_ids_merges_by_its_rows_and_its_cells() {
        let base = "id,firm,stage,owner\n1,Acme,Lead,ann\n2,Initech,Lead,bo\n3,Globex,Demo,ann\n";
        // one sorts the table and changes a cell of row 1; the other changes another cell
        // of row 1, deletes row 2 and adds row 4: all of it stays
        let theirs = "id,firm,stage,owner\n3,Globex,Demo,ann\n1,Acme,Won,ann\n2,Initech,Lead,bo\n";
        let mine = "id,firm,stage,owner\n1,Acme,Lead,cy\n3,Globex,Demo,ann\n4,Hooli,Lead,cy\n";
        assert_eq!(
            three("crm.csv", base, theirs, mine).unwrap(),
            "id,firm,stage,owner\n1,Acme,Won,cy\n3,Globex,Demo,ann\n4,Hooli,Lead,cy\n"
        );
        // each adds a row: both stay, mine first
        let (theirs, mine) = (
            format!("{base}9,Umbrella,Lead,bo\n"),
            format!("{base}8,Stark,Lead,ann\n"),
        );
        assert_eq!(
            three("crm.csv", base, &theirs, &mine).unwrap(),
            format!("{base}8,Stark,Lead,ann\n9,Umbrella,Lead,bo\n")
        );
        // one cell changed by both, and a row that one deleted and the other changed: no merge
        assert!(three(
            "crm.csv",
            base,
            &base.replace("1,Acme,Lead", "1,Acme,Won"),
            &base.replace("1,Acme,Lead", "1,Acme,Lost")
        )
        .is_none());
        assert!(three(
            "crm.csv",
            base,
            &base.replace("2,Initech,Lead,bo\n", ""),
            &base.replace("2,Initech,Lead", "2,Initech,Demo")
        )
        .is_none());
        // both add a row with the same id and other words: no merge
        assert!(three(
            "crm.csv",
            base,
            &format!("{base}7,Stark,Lead,ann\n"),
            &format!("{base}7,Wayne,Lead,bo\n")
        )
        .is_none());
        // a table with no column id merges by its lines, as each other text
        let plain = "firm,stage\nAcme,Lead\nInitech,Lead\n";
        assert_eq!(
            three(
                "t.csv",
                plain,
                &plain.replace("Acme,Lead", "Acme,Won"),
                &format!("{plain}Globex,Demo\n")
            )
            .unwrap(),
            "firm,stage\nAcme,Won\nInitech,Lead\nGlobex,Demo\n"
        );
    }

    #[test]
    fn two_fields_of_an_object_both_stay() {
        let base = r#"{"title": "Brief", "owner": "ann", "state": "open"}"#;
        let theirs = r#"{"title": "Brief", "owner": "bo", "state": "open"}"#;
        let mine = r#"{"title": "Brief", "owner": "ann", "state": "done", "note": "sent"}"#;
        let v: serde_json::Value =
            serde_json::from_str(&three("Task/t1.json", base, theirs, mine).unwrap()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"title": "Brief", "owner": "bo", "state": "done", "note": "sent"})
        );
    }

    #[test]
    fn one_field_changed_by_both_is_no_merge() {
        let base = r#"{"state": "open"}"#;
        assert!(three(
            "t.json",
            base,
            r#"{"state": "held"}"#,
            r#"{"state": "done"}"#
        )
        .is_none());
        // one takes the field away and the other changes it
        assert!(three(
            "t.json",
            r#"{"state": "open", "a": 1}"#,
            r#"{"a": 1}"#,
            r#"{"state": "done", "a": 1}"#
        )
        .is_none());
        // both add the same new field with another value, each on a line of its own: the
        // lines would merge, and the object would have the field two times
        assert!(three(
            "t.json",
            "{\n\"a\": 1\n}",
            "{\n\"a\": 1\n,\"x\": 2\n}",
            "{\n\"a\": 1\n,\"x\": 3\n}"
        )
        .is_none());
    }

    #[test]
    fn two_rows_next_to_each_other_both_stay() {
        let base = "a,1\nb,1\nc,1\n";
        assert_eq!(
            three("t.csv", base, "a,2\nb,1\nc,1\n", "a,1\nb,2\nc,1\nd,1\n").unwrap(),
            "a,2\nb,2\nc,1\nd,1\n"
        );
        // a line added before a line that the other changed
        assert_eq!(
            three("t.csv", base, "a,1\nB\nc,1\n", "a,1\nx\nb,1\nc,1\n").unwrap(),
            "a,1\nx\nB\nc,1\n"
        );
    }

    #[test]
    fn a_change_and_a_line_before_it_both_stay() {
        let base = "# Plan\n\n- goal one\n- goal two\n\n## Tasks\n- write\n- check\n";
        let theirs = "# Plan\n\n- goal one, sharper\n- goal two\n\n## Tasks\n- write\n- check\n";
        let mine = "# Plan\n\n- goal one\n- goal two\n\n## Tasks\n- write (owner: ann)\n- check (owner: bo)\n";
        assert_eq!(
            three("plan.md", base, theirs, mine).unwrap(),
            "# Plan\n\n- goal one, sharper\n- goal two\n\n## Tasks\n- write (owner: ann)\n- check (owner: bo)\n"
        );
    }
}
