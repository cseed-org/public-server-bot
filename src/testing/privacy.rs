//! Looks for private text where it must never be.

use std::{fs, io::ErrorKind, path::Path, thread, time::Duration};

/// How often to look at the database files before giving up, and how long to wait in between.
const ATTEMPTS: usize = 100;
const WAIT: Duration = Duration::from_millis(50);

/// Says where any of `private` appears: in the logs, or in any file of `dir` whose name starts
/// with `bot.sqlite3`. Case does not matter. It reads the raw files, so it also sees deleted rows
/// and the write-ahead log.
#[must_use]
pub fn leaks(logs: &str, dir: &Path, private: &[&str]) -> Vec<String> {
    let files = settled(ATTEMPTS, || database_files(dir, |_| ()));
    assert!(!files.is_empty(), "there is no database to check");
    let mut places = vec![("the logs".to_owned(), logs.as_bytes().to_vec())];
    places.extend(files);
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

type Files = Vec<(String, Vec<u8>)>;

/// Looks again until the files held still. A bot that has just stopped may still be closing them.
fn settled(attempts: usize, mut look: impl FnMut() -> Option<Files>) -> Files {
    for _ in 0..attempts {
        if let Some(files) = look() {
            return files;
        }
        thread::sleep(WAIT);
    }
    panic!("the database files kept changing, so they could not be checked");
}

/// Every database file, or `None` if one came or went meanwhile. On closing, SQLite moves the
/// write-ahead log into the main file and deletes it, so text could slip past a reader that had
/// already read the main file. `after_reading` is told the name of each file.
fn database_files(dir: &Path, mut after_reading: impl FnMut(&str)) -> Option<Files> {
    let names = names(dir);
    let mut files = Vec::new();
    for name in &names {
        match fs::read(dir.join(name)) {
            Ok(bytes) => files.push((name.clone(), bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => return None,
            Err(error) => panic!("{name} could not be read: {error}"),
        }
        after_reading(name);
    }
    (self::names(dir) == names).then_some(files)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("bot.sqlite3"))
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const MAIN: &str = "bot.sqlite3";
    const LOG: &str = "bot.sqlite3-wal";

    /// Private text that is still only in the write-ahead log.
    fn unfinished() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(MAIN), "main").unwrap();
        fs::write(dir.path().join(LOG), "private").unwrap();
        dir
    }

    /// What SQLite does on closing.
    fn close(dir: &Path) {
        fs::rename(dir.join(LOG), dir.join(MAIN)).unwrap();
    }

    #[test]
    fn it_starts_over_when_the_database_closes_meanwhile() {
        // Closing before the log is read, and just after.
        for when in [MAIN, LOG] {
            let dir = unfinished();
            let looked = database_files(dir.path(), |name| {
                if name == when {
                    close(dir.path());
                }
            });
            assert_eq!(looked, None, "closed after reading {when}");
            let found = leaks("", dir.path(), &["private"]);
            assert_eq!(found, ["\"private\" is in bot.sqlite3"]);
        }
    }

    #[test]
    #[should_panic(expected = "kept changing")]
    fn it_gives_up_in_the_end() {
        settled(2, || None);
    }
}
