//! Keeps the crate readable from the bottom up: modules next to each other may
//! not depend on each other in a circle, and no file grows too long to follow.
//! A module and the modules inside it belong together and may use each other.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const MAX_LINES: usize = 450;

type ModulePath = Vec<String>;

#[test]
fn modules_do_not_depend_on_each_other_in_a_circle() {
    let sources: BTreeMap<ModulePath, String> = source_files()
        .iter()
        // Tests reach up to whatever makes what they look at.
        .filter(|path| !path.ends_with("tests.rs"))
        .map(|path| (module_path(path), production_code(path)))
        .collect();

    // Per folder of modules: which of them uses which.
    let mut folders: BTreeMap<&[String], BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
    for (module, code) in &sources {
        for path in used_paths(module, code) {
            let target = (0..=path.len())
                .rev()
                .find_map(|length| sources.get_key_value(&path[..length]))
                .map_or(&[][..], |(target, _)| target);
            let shared = module
                .iter()
                .zip(target)
                .take_while(|(a, b)| a == b)
                .count();
            if let (Some(from), Some(to)) = (module.get(shared), target.get(shared)) {
                let uses = folders.entry(&module[..shared]).or_default();
                uses.entry(from).or_default().insert(to);
            }
        }
    }
    assert!(folders.len() > 1, "the paths in the sources were not found");

    for (folder, mut uses) in folders {
        // Take away what uses nothing or is used by nothing that is left.
        loop {
            let before = uses.len();
            let used: BTreeSet<&str> = uses.values().flatten().copied().collect();
            uses.retain(|module, _| used.contains(module));
            let left: BTreeSet<&str> = uses.keys().copied().collect();
            uses.values_mut()
                .for_each(|used| used.retain(|module| left.contains(module)));
            uses.retain(|_, used| !used.is_empty());
            if uses.len() == before {
                break;
            }
        }
        assert!(
            uses.is_empty(),
            "modules in src/{} use each other: {uses:?}",
            folder.join("/")
        );
    }
}

#[test]
fn no_file_is_too_long() {
    for path in source_files() {
        let lines = production_code(&path).lines().count();
        assert!(
            lines <= MAX_LINES,
            "{} has {lines} lines without its tests, more than {MAX_LINES}",
            path.display()
        );
    }
}

fn source_files() -> Vec<PathBuf> {
    fn collect(folder: &Path, files: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && !path.ends_with("test_support.rs")
            {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    collect(&source_folder(), &mut files);
    files
}

fn source_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// `account/id.rs` is `["account", "id"]`, `lib.rs` is `[]`.
fn module_path(file: &Path) -> ModulePath {
    file.strip_prefix(source_folder())
        .unwrap()
        .with_extension("")
        .iter()
        .map(|part| part.to_str().unwrap().to_string())
        .filter(|part| part != "mod" && part != "lib")
        .collect()
}

/// The file without the items that exist only for tests. Leans on rustfmt: an
/// item ends with a line that is indented like its attribute.
fn production_code(file: &Path) -> String {
    let text = fs::read_to_string(file).unwrap();
    let mut lines = text.lines();
    let mut code = String::new();
    while let Some(line) = lines.next() {
        let item = line.trim_start();
        if item.starts_with("#[cfg(test)]") || item.starts_with("#[cfg(all(test") {
            let indent = &line[..line.len() - item.len()];
            lines.find(|line| {
                line.strip_prefix(indent).is_some_and(|line| {
                    !line.starts_with([' ', '#', '/']) && line.ends_with(['}', ';'])
                })
            });
        } else {
            code.push_str(line);
            code.push('\n');
        }
    }
    code
}

/// Every path of the crate that `module` names, imported or written out.
fn used_paths(module: &[String], code: &str) -> Vec<ModulePath> {
    let code: String = code
        .lines()
        .map(|line| line.split_once("//").map_or(line, |(code, _)| code))
        .collect();
    let mut paths = Vec::new();
    for (root, parent) in [("crate::", &[][..]), ("super::", module)] {
        for (at, _) in code.match_indices(root) {
            let parent = parent.split_last().map_or(&[][..], |(_, parent)| parent);
            expand(&code[at + root.len()..], parent.to_vec(), &mut paths);
        }
    }
    paths
}

/// Adds the paths of a `use` tree, or the one path that `text` starts with, and
/// returns the text after it.
fn expand<'a>(text: &'a str, mut path: ModulePath, paths: &mut Vec<ModulePath>) -> &'a str {
    let text = text.trim_start();
    if let Some(mut rest) = text.strip_prefix('{') {
        loop {
            rest = rest.trim_start_matches([',', ' ']);
            if let Some(rest) = rest.strip_prefix('}') {
                return rest;
            }
            rest = expand(rest, path.clone(), paths);
        }
    }
    let end = text
        .find(|c: char| !c.is_alphanumeric() && c != '_' && c != '*')
        .unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    path.push(name.to_string());
    match rest.strip_prefix("::") {
        Some(rest) => expand(rest, path, paths),
        None => {
            paths.push(path);
            rest.trim_start_matches(|c| c != ',' && c != '}')
        }
    }
}
