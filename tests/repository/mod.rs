//! The files of this repository, for the tests that check its rules.

use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct File {
    /// From the root of the repository, with slashes.
    pub path: String,
    pub text: String,
}

pub fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Every file in these directories whose name ends like this, in order. Not those of builds, or of
/// other checkouts inside this one.
pub fn files(directories: &[&str], ending: &str) -> Vec<File> {
    let mut found = Vec::new();
    let mut waiting: Vec<PathBuf> = directories.iter().map(|name| root().join(name)).collect();
    while let Some(directory) = waiting.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap_or_default();
            if path.is_dir() {
                let is_hidden = name.starts_with('.') && name != ".github";
                if !is_hidden && name != "target" && !path.join(".git").exists() {
                    waiting.push(path);
                }
            } else if name.ends_with(ending) {
                let from_root = path.strip_prefix(root()).unwrap().to_str().unwrap();
                found.push(File {
                    path: from_root.replace('\\', "/"),
                    text: fs::read_to_string(&path).unwrap(),
                });
            }
        }
    }
    found.sort_by(|one, other| one.path.cmp(&other.path));
    found
}

#[track_caller]
pub fn check(problems: &[String]) {
    assert!(problems.is_empty(), "\n\n{}\n", problems.join("\n\n"));
}
