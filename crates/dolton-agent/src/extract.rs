//! The text of a file, for search and for reading (1 Dec 2026).
//!
//! The drive keeps a file of any kind. An agent works with text, so the drive reads the
//! text of the kinds that a firm has most: a text file as it is (Markdown, CSV, JSON and
//! each other UTF-8 text), and the text inside a PDF, a Word file (`.docx`), an Excel file
//! (`.xlsx`) and a PowerPoint file (`.pptx`). The text is for `find` and for `read`; the
//! file itself is not changed, and an agent does not write such a file.
//!
//! A scanned PDF has no text, and a file with a password is not read: then there is no
//! text, and `read` says so.

use std::io::Read;
use std::path::Path;

/// The most bytes of a document whose text is read.
pub const DOCUMENT_MOST: u64 = 50 * 1024 * 1024;
/// The most characters of text that are kept of one document.
const TEXT_MOST: usize = 4_000_000;
/// The most bytes of one part of an Office file.
const PART_MOST: u64 = 40 * 1024 * 1024;

/// The kind of a document by the end of its name: `PDF`, `Word`, `Excel`, `PowerPoint`.
pub fn document(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_lowercase().as_str() {
        "pdf" => Some("PDF"),
        "docx" => Some("Word"),
        "xlsx" => Some("Excel"),
        "pptx" => Some("PowerPoint"),
        _ => None,
    }
}

/// The text inside a document, from its bytes. None: the file has no text that can be
/// read (a scan, a password, a broken file).
pub fn text(path: &Path, bytes: &[u8]) -> Option<String> {
    let text = match document(path)? {
        "PDF" => pdf(bytes),
        "Word" => word(bytes),
        "Excel" => excel(bytes),
        _ => slides(bytes),
    }?;
    let text: String = text
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .take(TEXT_MOST)
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

fn pdf(bytes: &[u8]) -> Option<String> {
    // the reader of PDF files stops the program on some broken files: such a file has no text
    let bytes = bytes.to_vec();
    std::panic::catch_unwind(move || pdf_extract::extract_text_from_mem(&bytes).ok())
        .ok()
        .flatten()
}

/// One part of an Office file (a zip of XML parts), as text.
fn part(zip: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>, name: &str) -> Option<String> {
    let file = zip.by_name(name).ok()?;
    if file.size() > PART_MOST {
        return None;
    }
    let mut text = String::new();
    file.take(PART_MOST).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The names of the parts that start with `before` and end with a number and `.xml`, in
/// the order of their numbers (`ppt/slides/slide2.xml` before `slide10.xml`).
fn numbered(zip: &zip::ZipArchive<std::io::Cursor<&[u8]>>, before: &str) -> Vec<String> {
    let mut names: Vec<(u32, String)> = zip
        .file_names()
        .filter_map(|n| {
            // (a name that is no text is no part of a document)
            let n = n.ok()?;
            Some((
                n.strip_prefix(before)?
                    .strip_suffix(".xml")?
                    .parse::<u32>()
                    .ok()?,
                n.to_string(),
            ))
        })
        .collect();
    names.sort();
    names.into_iter().map(|(_, n)| n).collect()
}

fn plain(xml: &str) -> String {
    xml.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The text of each element `tag` in a part, with a new line after each element `line`
/// (a paragraph) and a tab for each element `tab`.
fn words(xml: &str, tag: &str, line: &str, tab: &str) -> String {
    let (open, close, line) = (format!("<{tag}"), format!("</{tag}>"), format!("</{line}>"));
    let tab = if tab.is_empty() {
        String::new()
    } else {
        format!("<{tab}")
    };
    let mut out = String::new();
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if rest.starts_with(&open) && rest[open.len()..].starts_with([' ', '>']) {
            let Some(start) = rest.find('>') else { break };
            let Some(end) = rest.find(&close) else { break };
            if start < end {
                out.push_str(&plain(&rest[start + 1..end]));
            }
            rest = &rest[end + close.len()..];
            continue;
        }
        if rest.starts_with(&line) {
            out.push('\n');
        } else if !tab.is_empty()
            && rest.starts_with(&tab)
            && rest[tab.len()..].starts_with([' ', '/', '>'])
        {
            out.push('\t');
        }
        rest = &rest[1..];
    }
    out
}

fn word(bytes: &[u8]) -> Option<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    Some(words(
        &part(&mut zip, "word/document.xml")?,
        "w:t",
        "w:p",
        "w:tab",
    ))
}

fn slides(bytes: &[u8]) -> Option<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let mut out = String::new();
    for (n, name) in numbered(&zip, "ppt/slides/slide").into_iter().enumerate() {
        let text = words(&part(&mut zip, &name)?, "a:t", "a:p", "");
        out.push_str(&format!("Slide {}\n{}\n", n + 1, text.trim()));
    }
    Some(out)
}

/// The value of an attribute in the start of an element (`r="B2"`).
fn attribute<'a>(start: &'a str, name: &str) -> Option<&'a str> {
    let at = start.find(&format!(" {name}=\""))? + name.len() + 3;
    start[at..].split('"').next()
}

fn excel(bytes: &[u8]) -> Option<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    // the texts that the cells share: each <si> is one text
    let shared: Vec<String> = part(&mut zip, "xl/sharedStrings.xml")
        .map(|x| {
            x.split("<si>")
                .skip(1)
                .map(|si| {
                    words(si.split("</si>").next().unwrap_or(""), "t", "si", "")
                        .trim()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = String::new();
    for (n, name) in numbered(&zip, "xl/worksheets/sheet")
        .into_iter()
        .enumerate()
    {
        let xml = part(&mut zip, &name)?;
        out.push_str(&format!("Sheet {}\n", n + 1));
        for row in xml.split("<row").skip(1) {
            let row = row.split("</row>").next().unwrap_or("");
            let mut cells: Vec<String> = Vec::new();
            for cell in row.split("<c ").skip(1) {
                let start = cell.split('>').next().unwrap_or("");
                let start = format!(" {start}");
                let kind = attribute(&start, "t").unwrap_or("");
                let value = |tag: &str| {
                    cell.find(&format!("<{tag}"))
                        .and_then(|a| cell[a..].find('>').map(|b| a + b + 1))
                        .and_then(|a| {
                            cell[a..]
                                .find(&format!("</{tag}>"))
                                .map(|b| plain(&cell[a..a + b]))
                        })
                };
                let text = match kind {
                    "s" => value("v")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .and_then(|i| shared.get(i).cloned()),
                    "inlineStr" => value("t"),
                    _ => value("v"),
                };
                cells.push(text.unwrap_or_default().replace(['\n', ','], " "));
            }
            if cells.iter().any(|c| !c.trim().is_empty()) {
                out.push_str(&cells.join(","));
                out.push('\n');
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn office(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn the_text_of_a_word_an_excel_and_a_powerpoint_file() {
        let doc = office(&[(
            "word/document.xml",
            r#"<w:document><w:body><w:p><w:r><w:t>Refund policy</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">A refund over 500 USD </w:t></w:r><w:r><w:tab/><w:t>needs Dana &amp; Luis.</w:t></w:r></w:p><w:tbl/></w:body></w:document>"#,
        )]);
        assert_eq!(
            text(Path::new("policy.docx"), &doc).unwrap(),
            "Refund policy\nA refund over 500 USD \tneeds Dana & Luis.\n"
        );
        let sheet = office(&[
            ("xl/sharedStrings.xml", "<sst><si><t>Firm</t></si><si><t>Stage</t></si><si><r><t>Ac</t></r><r><t>me</t></r></si></sst>"),
            ("xl/worksheets/sheet1.xml", r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="inlineStr"><is><t>Amount</t></is></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>3</v></c><c r="C2"><v>1250.5</v></c></row><row r="3"></row></sheetData></worksheet>"#),
        ]);
        assert_eq!(
            text(Path::new("pipeline.xlsx"), &sheet).unwrap(),
            "Sheet 1\nFirm,Stage,Amount\nAcme,3,1250.5\n"
        );
        let deck = office(&[
            ("ppt/slides/slide10.xml", "<p:sld><a:p><a:r><a:t>Last</a:t></a:r></a:p></p:sld>"),
            ("ppt/slides/slide2.xml", "<p:sld><a:p><a:r><a:t>Second</a:t></a:r></a:p><a:p><a:r><a:t>line</a:t></a:r></a:p></p:sld>"),
        ]);
        assert_eq!(
            text(Path::new("deck.pptx"), &deck).unwrap(),
            "Slide 1\nSecond\nline\nSlide 2\nLast\n"
        );
    }

    #[test]
    fn a_file_that_is_no_document_or_has_no_text_gives_none() {
        assert_eq!(document(Path::new("a/b/Report.PDF")), Some("PDF"));
        assert_eq!(document(Path::new("notes.md")), None);
        assert!(text(Path::new("notes.md"), b"# Notes").is_none());
        // broken files: no text, and the program goes on
        assert!(text(Path::new("broken.pdf"), b"this is no pdf").is_none());
        assert!(text(Path::new("broken.docx"), b"this is no zip").is_none());
        assert!(text(
            Path::new("empty.docx"),
            &office(&[("word/document.xml", "<w:document/>")])
        )
        .is_none());
    }
}
