//! The content of each version of a file, kept small (1 Dec 2026).
//!
//! Before, each version was one whole file in `blobs/`: 20 lines added one by one to a
//! file of 0.9 MB took 17 MB of the disk. Now the newest content of a file is kept whole
//! and packed, and the version before it is kept as its difference from the newer one:
//! the bytes at the start and at the end that the two share are not kept twice.
//!
//! One content has one of three shapes in the folder, by its hash:
//! - `<hash>`: whole and plain (the shape of before, and of bytes that do not pack);
//! - `<hash>.z`: whole and packed;
//! - `<hash>.d`: a difference: a line `<hash of the newer content> <head> <tail>`, then
//!   the packed bytes between the shared head and the shared tail.
//!
//! A difference always names a content that was whole when the difference was made, so
//! the chain from a content to a whole one never comes back to itself. Each 50th version
//! of a file stays whole, so that the chain to an old version stays short.

use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::Path;

/// Each version with a number that this divides stays whole.
pub const WHOLE_EVERY: u64 = 50;
/// The bytes of a content that say if it packs well.
const SAMPLE: usize = 64 * 1024;

/// The name of a content: the same hash as the drive gives a version.
pub fn hash_of(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..32].to_string()
}

fn pack(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::DeflateEncoder::new(
        Vec::with_capacity(bytes.len() / 4 + 64),
        flate2::Compression::fast(),
    );
    // (a write to a Vec does not fail)
    let _ = e.write_all(bytes);
    e.finish().unwrap_or_default()
}

fn unpack(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(bytes)
        .read_to_end(&mut out)
        .context("a kept content does not unpack")?;
    Ok(out)
}

fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::drive::write_whole(path, bytes)
}

/// The whole content is kept (plain or packed), not only a difference.
fn is_whole(dir: &Path, hash: &str) -> bool {
    dir.join(hash).exists() || dir.join(format!("{hash}.z")).exists()
}

/// The content is kept, in any shape.
pub fn has(dir: &Path, hash: &str) -> bool {
    is_whole(dir, hash) || dir.join(format!("{hash}.d")).exists()
}

fn keep_whole(dir: &Path, hash: &str, bytes: &[u8]) -> Result<()> {
    let sample = &bytes[..bytes.len().min(SAMPLE)];
    if !sample.is_empty() && pack(sample).len() * 10 < sample.len() * 9 {
        let packed = pack(bytes);
        if packed.len() < bytes.len() {
            return write_whole(&dir.join(format!("{hash}.z")), &packed);
        }
    }
    write_whole(&dir.join(hash), bytes)
}

/// Keep `bytes` as the content `hash`. `before` is the content that the same file had
/// one version earlier: it becomes a difference from this one, unless `before_whole`.
pub fn put(
    dir: &Path,
    hash: &str,
    bytes: &[u8],
    before: Option<&str>,
    before_whole: bool,
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    if !is_whole(dir, hash) {
        keep_whole(dir, hash, bytes)?;
    }
    // this content is whole now: a difference of it from an earlier time is not needed
    let _ = std::fs::remove_file(dir.join(format!("{hash}.d")));
    if let Some(old) = before.filter(|o| !o.is_empty() && *o != hash && !before_whole) {
        // (a failure here loses nothing: the older content stays whole)
        let _ = lean(dir, old, hash, bytes);
    }
    Ok(())
}

/// Make the whole content `old` a difference from `new`, when that is smaller.
fn lean(dir: &Path, old: &str, new_hash: &str, new: &[u8]) -> Result<()> {
    let (plain, packed) = (dir.join(old), dir.join(format!("{old}.z")));
    let (bytes, had) = if let Ok(b) = std::fs::read(&plain) {
        let n = b.len();
        (b, n)
    } else if let Ok(z) = std::fs::read(&packed) {
        (unpack(&z)?, z.len())
    } else {
        // a difference already, or not kept
        return Ok(());
    };
    // (the reader checks a built content against its hash: make no difference of a
    // content that does not have its name)
    if hash_of(&bytes) != old {
        return Ok(());
    }
    let most = bytes.len().min(new.len());
    let head = bytes.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = bytes
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(most - head)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = format!("{new_hash} {head} {tail}\n").into_bytes();
    out.extend(pack(&bytes[head..bytes.len() - tail]));
    if out.len() >= had {
        return Ok(());
    }
    write_whole(&dir.join(format!("{old}.d")), &out)?;
    let _ = std::fs::remove_file(plain);
    let _ = std::fs::remove_file(packed);
    Ok(())
}

/// The parts of a difference: the newer content, the shared head and tail, and the rest.
fn parts(file: &[u8]) -> Result<(String, usize, usize, &[u8])> {
    let end = file
        .iter()
        .position(|b| *b == b'\n')
        .context("a kept difference has no first line")?;
    let line = std::str::from_utf8(&file[..end])?;
    let mut words = line.split(' ');
    let (Some(base), Some(head), Some(tail)) = (words.next(), words.next(), words.next()) else {
        bail!("a kept difference has a first line that is not complete");
    };
    Ok((
        base.to_string(),
        head.parse()?,
        tail.parse()?,
        &file[end + 1..],
    ))
}

/// The content `hash`, from any of its shapes.
pub fn get(dir: &Path, hash: &str) -> Result<Vec<u8>> {
    // the chain of differences to a whole content, then back from its end
    let mut steps: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    let mut at = hash.to_string();
    let mut bytes = loop {
        if let Ok(b) = std::fs::read(dir.join(&at)) {
            break b;
        }
        if let Ok(z) = std::fs::read(dir.join(format!("{at}.z"))) {
            break unpack(&z)?;
        }
        let file = std::fs::read(dir.join(format!("{at}.d")))
            .with_context(|| format!("the content {at} is not kept"))?;
        let (base, head, tail, middle) = parts(&file)?;
        if steps.len() > 100_000 {
            bail!("the chain of differences of {hash} does not end");
        }
        steps.push((head, tail, unpack(middle)?));
        at = base;
    };
    if steps.is_empty() {
        return Ok(bytes);
    }
    for (head, tail, middle) in steps.into_iter().rev() {
        if head + tail > bytes.len() {
            bail!("a kept difference of {hash} does not fit its newer content");
        }
        let mut old = Vec::with_capacity(head + middle.len() + tail);
        old.extend_from_slice(&bytes[..head]);
        old.extend_from_slice(&middle);
        old.extend_from_slice(&bytes[bytes.len() - tail..]);
        bytes = old;
    }
    if hash_of(&bytes) != hash {
        bail!("the kept content {hash} was built from its differences and is not what it was");
    }
    Ok(bytes)
}

/// Remove contents. A content that is a difference from a removed one is made whole
/// first, so it stays readable. Gives how many bytes of the disk came free.
pub fn remove(dir: &Path, hashes: &HashSet<String>) -> Result<u64> {
    if hashes.is_empty() {
        return Ok(0);
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return Ok(0);
    };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(own) = name.strip_suffix(".d") else {
            continue;
        };
        if hashes.contains(own) {
            continue;
        }
        // (the first line is short: the start of the file is enough)
        let mut start = Vec::new();
        if let Ok(f) = std::fs::File::open(entry.path()) {
            let _ = f.take(200).read_to_end(&mut start);
        }
        let base = start
            .split(|b| *b == b' ')
            .next()
            .map(|b| String::from_utf8_lossy(b).to_string())
            .unwrap_or_default();
        if hashes.contains(&base) {
            let bytes = get(dir, own)?;
            keep_whole(dir, own, &bytes)?;
            std::fs::remove_file(entry.path())?;
        }
    }
    let mut freed = 0;
    for hash in hashes {
        for file in [
            dir.join(hash),
            dir.join(format!("{hash}.z")),
            dir.join(format!("{hash}.d")),
        ] {
            if let Ok(m) = std::fs::metadata(&file) {
                if std::fs::remove_file(&file).is_ok() {
                    freed += m.len();
                }
            }
        }
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: usize) -> Vec<u8> {
        (0..lines)
            .map(|n| format!("{n:06} order {n} of customer c{} was shipped\n", n % 97))
            .collect::<String>()
            .into_bytes()
    }

    fn size(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.metadata().unwrap().len())
            .sum()
    }

    #[test]
    fn each_version_comes_back_as_it_was_and_the_folder_stays_small() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // 120 versions: a line added, a line changed in the middle, a line removed at the start
        let mut now = text(4000);
        let mut all: Vec<Vec<u8>> = Vec::new();
        for v in 1..=120u64 {
            match v % 3 {
                0 => now.extend_from_slice(format!("added at version {v}\n").as_bytes()),
                1 => {
                    let at = now.len() / 2;
                    now[at] = b'#';
                    now.splice(at..at, format!("<{v}>").into_bytes());
                }
                _ => {
                    now.drain(..40);
                }
            }
            let before = all.last().map(|b| hash_of(b));
            put(
                dir,
                &hash_of(&now),
                &now,
                before.as_deref(),
                v > 1 && (v - 1) % WHOLE_EVERY == 0,
            )
            .unwrap();
            all.push(now.clone());
        }
        for (n, bytes) in all.iter().enumerate() {
            assert_eq!(
                &get(dir, &hash_of(bytes)).unwrap(),
                bytes,
                "version {}",
                n + 1
            );
        }
        let whole: u64 = all.iter().map(|b| b.len() as u64).sum();
        assert!(
            size(dir) * 20 < whole,
            "the folder has {} bytes for {} bytes of versions",
            size(dir),
            whole
        );
        // each 50th version stayed whole
        assert!(is_whole(dir, &hash_of(&all[49])) && is_whole(dir, &hash_of(&all[99])));
        assert!(!is_whole(dir, &hash_of(&all[50])));
    }

    #[test]
    fn a_content_of_before_is_still_read() {
        let tmp = tempfile::tempdir().unwrap();
        let (one, two) = (text(300), text(301));
        // as the drive kept it before 1 Dec 2026: whole and plain
        std::fs::write(tmp.path().join(hash_of(&one)), &one).unwrap();
        assert_eq!(get(tmp.path(), &hash_of(&one)).unwrap(), one);
        // its file gets a new version: the old shape becomes a difference and still reads
        put(
            tmp.path(),
            &hash_of(&two),
            &two,
            Some(&hash_of(&one)),
            false,
        )
        .unwrap();
        assert!(!tmp.path().join(hash_of(&one)).exists());
        assert_eq!(get(tmp.path(), &hash_of(&one)).unwrap(), one);
    }

    #[test]
    fn a_file_that_goes_back_to_an_old_content_makes_no_circle() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (text(500), text(501));
        let (ha, hb) = (hash_of(&a), hash_of(&b));
        put(tmp.path(), &ha, &a, None, false).unwrap();
        put(tmp.path(), &hb, &b, Some(&ha), false).unwrap();
        // version 3 has the content of version 1 again, then version 4 that of version 2
        put(tmp.path(), &ha, &a, Some(&hb), false).unwrap();
        put(tmp.path(), &hb, &b, Some(&ha), false).unwrap();
        assert_eq!(get(tmp.path(), &ha).unwrap(), a);
        assert_eq!(get(tmp.path(), &hb).unwrap(), b);
    }

    #[test]
    fn bytes_that_do_not_pack_are_kept_and_a_small_change_of_them_is_small() {
        let tmp = tempfile::tempdir().unwrap();
        let mut x: u64 = 0x9E3779B97F4A7C15;
        let one: Vec<u8> = (0..300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        let mut two = one.clone();
        two[150_000] ^= 0xFF;
        put(tmp.path(), &hash_of(&one), &one, None, false).unwrap();
        put(
            tmp.path(),
            &hash_of(&two),
            &two,
            Some(&hash_of(&one)),
            false,
        )
        .unwrap();
        assert_eq!(get(tmp.path(), &hash_of(&one)).unwrap(), one);
        assert_eq!(get(tmp.path(), &hash_of(&two)).unwrap(), two);
        assert!(
            size(tmp.path()) < 310_000,
            "two versions of 300,000 bytes take {} bytes",
            size(tmp.path())
        );
    }

    #[test]
    fn a_removed_content_leaves_the_ones_built_on_it_readable() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, c) = (text(400), text(401), text(402));
        let (ha, hb, hc) = (hash_of(&a), hash_of(&b), hash_of(&c));
        put(tmp.path(), &ha, &a, None, false).unwrap();
        put(tmp.path(), &hb, &b, Some(&ha), false).unwrap();
        put(tmp.path(), &hc, &c, Some(&hb), false).unwrap();
        // a is a difference from b, and b one from c: remove b and c
        let freed = remove(tmp.path(), &HashSet::from([hb.clone(), hc.clone()])).unwrap();
        assert!(freed > 0);
        assert_eq!(get(tmp.path(), &ha).unwrap(), a);
        assert!(!has(tmp.path(), &hb) && !has(tmp.path(), &hc));
        assert!(get(tmp.path(), &hb).is_err());
    }
}
