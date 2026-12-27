//! Looks for private text where it must never be.

use std::{fs, path::Path};

/// Says where any of `private` appears: in the logs, or in any file of `dir` whose name starts
/// with `bot.sqlite3`. Case does not matter. It reads the raw files, so it also sees deleted rows
/// and the write-ahead log.
#[must_use]
pub fn leaks(logs: &str, dir: &Path, private: &[&str]) -> Vec<String> {
    let mut places = vec![("the logs".to_owned(), logs.as_bytes().to_vec())];
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if name.starts_with("bot.sqlite3") {
            places.push((name, fs::read(entry.path()).unwrap()));
        }
    }
    assert!(places.len() > 1, "there is no database to check");
    let mut found = Vec::new();
    for (place, bytes) in places {
        let bytes = bytes.to_ascii_lowercase();
        for text in private {
            let wanted = text.to_ascii_lowercase();
            assert!(!wanted.is_empty(), "empty text is everywhere");
            if bytes
                .windows(wanted.len())
                .any(|part| part == wanted.as_bytes())
            {
                found.push(format!("{text:?} is in {place}"));
            }
        }
    }
    found
}
