//! Why the evidence count a wait for evidence compares never falls.
//!
//! A wait for evidence on a checklist is met by the first evidence on any
//! direct entry, whether written after the wait opened or brought by an
//! entry linked after it opened: the count it compares is the sum of the
//! evidence records of the item's direct entries, and the wait is met by the
//! first sum above the one it was opened at. That reading holds because the
//! sum never falls: nothing unlinks an entry and nothing removes an evidence
//! record.
//!
//! This row pins that by reading the crate's sources as text. It fails when
//! code outside the crate's test code deletes or rewrites rows of the edges
//! table, removes from the in-memory store's edge list, or removes from or
//! replaces an item's evidence list, anywhere but in
//! `rebuild_projection_from_events`, which empties the projection tables to
//! build them again from the events and is allowed by name.

#![allow(clippy::expect_used, clippy::panic)]
#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The one function that may empty the edges table: it rebuilds the
/// projection from the events, which hold every link.
const ALLOWED_FUNCTION: &str = "rebuild_projection_from_events";

/// Statements over the edges table that remove or rewrite a row, as they
/// read with their whitespace folded and in upper case.
const EDGE_TABLE_STATEMENTS: &[&str] = &[
    "DELETE FROM WORKGRAPH_EDGES",
    "UPDATE WORKGRAPH_EDGES",
    "REPLACE INTO WORKGRAPH_EDGES",
    "DROP TABLE WORKGRAPH_EDGES",
    "DROP TABLE IF EXISTS WORKGRAPH_EDGES",
    "TRUNCATE TABLE WORKGRAPH_EDGES",
];

/// Calls that take an element out of a list.
const REMOVING_CALLS: &[&str] = &[
    "retain",
    "retain_mut",
    "remove",
    "swap_remove",
    "pop",
    "clear",
    "truncate",
    "drain",
    "split_off",
    "dedup",
    "dedup_by",
    "dedup_by_key",
];

/// The lists nothing is taken out of: the in-memory store's edges and an
/// item's evidence records, as fields.
const KEPT_LISTS: &[&str] = &[".edges", ".evidence_refs"];

#[derive(Debug, PartialEq, Eq)]
struct Finding {
    line: usize,
    function: String,
    what: String,
}

fn indentation(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// The name of the function a line declares, if it declares one.
fn declared_function(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let at = if rest.starts_with("fn ") {
        Some(0)
    } else {
        rest.find(" fn ").map(|at| at + 1)
    }?;
    let before = &rest[..at];
    if !before
        .split_whitespace()
        .all(|word| word.starts_with("pub") || matches!(word, "async" | "const" | "unsafe"))
    {
        return None;
    }
    let name = &rest[at + 3..];
    let end = name
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(name.len());
    (end > 0).then(|| &name[..end])
}

/// Whether `line` is an attribute that keeps its item to test builds.
fn keeps_to_tests(line: &str) -> bool {
    let line = line.trim();
    line == "#[cfg(test)]" || line.starts_with("#[cfg(all(test,")
}

/// The lines of `source` outside its test-only modules, with their line
/// numbers, and the names of the modules it declares as test-only files.
fn production_lines(source: &str) -> (Vec<(usize, &str)>, Vec<String>) {
    let lines: Vec<&str> = source.lines().collect();
    let mut kept = Vec::new();
    let mut test_files = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if keeps_to_tests(line) {
            // The item the attribute is on, past any further attributes
            // (one may run over several lines).
            let mut item = index + 1;
            while item < lines.len() && lines[item].trim_start().starts_with("#[") {
                while item < lines.len() && !lines[item].trim_end().ends_with(']') {
                    item += 1;
                }
                item += 1;
            }
            let declared = lines.get(item).map_or("", |line| line.trim());
            let module = declared.strip_prefix("mod ").or_else(|| {
                declared
                    .split_once(" mod ")
                    .filter(|(visibility, _)| visibility.starts_with("pub"))
                    .map(|(_, module)| module)
            });
            if let Some(module) = module {
                if let Some(name) = module.strip_suffix(';') {
                    test_files.push(name.trim().to_string());
                    index = item + 1;
                    continue;
                }
                if module.ends_with('{') {
                    // An inline test module ends at the closing brace that
                    // stands at its own indentation.
                    let close = format!("{}}}", indentation(lines[item]));
                    let mut end = item + 1;
                    while end < lines.len() && lines[end] != close {
                        end += 1;
                    }
                    index = end + 1;
                    continue;
                }
            }
        }
        kept.push((index + 1, line));
        index += 1;
    }
    (kept, test_files)
}

/// What `source` holds, outside its test modules, that would let the sum
/// fall, each with the function it stands in.
fn findings(source: &str) -> Vec<Finding> {
    let (lines, _) = production_lines(source);
    let mut found = Vec::new();
    let mut function = String::from("(no function)");
    for (position, (number, line)) in lines.iter().enumerate() {
        if let Some(name) = declared_function(line) {
            function = name.to_string();
        }
        if line.trim_start().starts_with("//") {
            continue;
        }
        let mut what = Vec::new();
        // A statement may break after its verb: read this line with the next.
        let next = lines.get(position + 1).map_or("", |(_, next)| *next);
        let folded = format!("{line} {next}")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase();
        let own = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase();
        for statement in EDGE_TABLE_STATEMENTS {
            // Counted on the line the statement starts on.
            let verb = statement.split(' ').next().unwrap_or(statement);
            if folded.contains(statement) && own.contains(verb) {
                what.push((*statement).to_string());
            }
        }
        for list in KEPT_LISTS {
            for call in REMOVING_CALLS {
                if line.contains(&format!("{list}.{call}(")) {
                    what.push(format!("{list}.{call}("));
                }
            }
            if line.contains(&format!("{list} = ")) {
                what.push(format!("{list} = "));
            }
            if line.contains(&format!("take(&mut {}", &list[1..]))
                || (line.contains(&format!("{list})")) && line.contains("mem::"))
            {
                what.push(format!("the list {list} taken or replaced whole"));
            }
        }
        for what in what {
            if function != ALLOWED_FUNCTION {
                found.push(Finding {
                    line: *number,
                    function: function.clone(),
                    what,
                });
            }
        }
    }
    found
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("read a source directory")
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            into.push(path);
        }
    }
}

/// Where the file module `name` declared in `declaring` lives: beside a
/// `lib.rs`, `main.rs` or `mod.rs`, and under the directory named after any
/// other file.
fn module_paths(declaring: &Path, name: &str) -> [PathBuf; 2] {
    let dir = declaring.parent().expect("a source file has a directory");
    let stem = declaring
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("a source file has a name");
    let base = if matches!(stem, "lib" | "main" | "mod") {
        dir.to_path_buf()
    } else {
        dir.join(stem)
    };
    [base.join(format!("{name}.rs")), base.join(name)]
}

#[test]
fn nothing_unlinks_an_entry_and_nothing_removes_an_evidence_record() {
    let src = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(
        files.iter().any(|path| path.ends_with("store.rs"))
            && files.iter().any(|path| path.ends_with("machine.rs")),
        "the crate's sources are read: {files:?}"
    );

    let sources: Vec<(PathBuf, String)> = files
        .into_iter()
        .map(|path| {
            let source = fs::read_to_string(&path).expect("read a source file");
            (path, source)
        })
        .collect();
    // The files and directories that hold test-only modules.
    let mut test_only = BTreeSet::new();
    for (path, source) in &sources {
        for name in production_lines(source).1 {
            test_only.extend(module_paths(path, &name));
        }
    }

    let mut found = Vec::new();
    let mut read = 0;
    for (path, source) in &sources {
        if test_only
            .iter()
            .any(|test| path == test || path.starts_with(test))
        {
            continue;
        }
        read += 1;
        for finding in findings(source) {
            found.push(format!(
                "{}:{} in `{}`: {}",
                path.strip_prefix(&src).unwrap_or(path).display(),
                finding.line,
                finding.function,
                finding.what
            ));
        }
    }
    assert!(read > 0, "no source file was read");
    assert!(
        found.is_empty(),
        "the sum of evidence over a checklist's entries must never fall: nothing but \
         `{ALLOWED_FUNCTION}` may delete or rewrite a row of the edges table, take an edge out \
         of the in-memory store, or take a record out of an item's evidence list. Found:\n{}",
        found.join("\n")
    );

    // The allowed function is where the one statement stands: the allowance
    // names something that exists.
    let store = sources
        .iter()
        .find(|(path, _)| path.ends_with("store.rs"))
        .map(|(_, source)| source.as_str())
        .expect("store.rs");
    assert!(
        store.contains(&format!("fn {ALLOWED_FUNCTION}("))
            && store.contains("DELETE FROM workgraph_edges"),
        "`{ALLOWED_FUNCTION}` is the function that empties the edges table"
    );
}

/// The check sees what it looks for: each kind of statement in a function
/// of another name is a finding, the same statement in the allowed function
/// and in a test module is none, and what only adds or reads is none.
#[test]
fn the_source_check_finds_each_kind_of_removal() {
    let found = |source: &str| -> Vec<(String, String)> {
        findings(source)
            .into_iter()
            .map(|finding| (finding.function, finding.what))
            .collect()
    };
    let one = |function: &str, what: &str| vec![(function.to_string(), what.to_string())];

    assert_eq!(
        found(
            "fn unlink(tx: &Tx) {\n    tx.execute(\"DELETE FROM workgraph_edges WHERE from_id = ?1\", [])\n}\n"
        ),
        one("unlink", "DELETE FROM WORKGRAPH_EDGES")
    );
    assert_eq!(
        found(
            "pub(crate) async fn relink(tx: &Tx) {\n    tx.execute(\n        \"update\n           workgraph_edges SET to_id = ?1\",\n    )\n}\n"
        ),
        one("relink", "UPDATE WORKGRAPH_EDGES")
    );
    assert_eq!(
        found("fn undo(&mut self) {\n    self.edges.pop();\n}\n"),
        one("undo", ".edges.pop(")
    );
    assert_eq!(
        found("fn unlink(guard: &mut State) {\n    guard.edges.retain(|edge| edge != gone);\n}\n"),
        one("unlink", ".edges.retain(")
    );
    assert_eq!(
        found("fn forget(item: &mut WorkItem) {\n    item.evidence_refs.clear();\n}\n"),
        one("forget", ".evidence_refs.clear(")
    );
    assert_eq!(
        found("fn replace(item: &mut WorkItem) {\n    item.evidence_refs = Vec::new();\n}\n"),
        one("replace", ".evidence_refs = ")
    );
    assert_eq!(
        found(
            "fn empty(item: &mut WorkItem) {\n    let all = std::mem::take(&mut item.evidence_refs);\n}\n"
        ),
        one("empty", "the list .evidence_refs taken or replaced whole")
    );

    for allowed in [
        "pub fn rebuild_projection_from_events(&self) {\n    tx.execute(\"DELETE FROM workgraph_edges\", [])\n}\n",
        "#[cfg(test)]\n#[allow(clippy::unwrap_used)]\nmod tests {\n    fn wipe(conn: &Conn) {\n        conn.execute(\"DELETE FROM workgraph_edges\", [])\n    }\n}\n",
        "fn link(&mut self) {\n    self.edges.push(edge.clone());\n}\n",
        "fn add(item: &mut WorkItem) {\n    item.evidence_refs.push(evidence);\n}\n",
        "fn page(&self) {\n    let mut edges = self.list();\n    edges.truncate(limit);\n    edges.retain(|edge| keep(edge));\n}\n",
        "fn read(conn: &Conn) {\n    conn.prepare(\"SELECT edge_json FROM workgraph_edges\")\n}\n",
        "// self.edges.pop() was here once\nfn noted() {}\n",
    ] {
        assert_eq!(found(allowed), Vec::new(), "{allowed}");
    }

    // Code after a test module is read again.
    assert_eq!(
        found(
            "#[cfg(test)]\nmod tests {\n    fn wipe() {}\n}\n\nfn undo(&mut self) {\n    self.edges.pop();\n}\n"
        ),
        one("undo", ".edges.pop(")
    );
}
