//! Every process launch site in shipped code either routes through the
//! host's OS process confinement or is one of the typed host launch
//! exemptions ([`meerkat_core::HostLaunchExemption`]). A launch site this
//! inventory does not classify fails the test until it is classified here,
//! and a classified site that is gone fails it too.
//!
//! The other method `clippy.toml` disallows, the mob incarnation witness
//! constructor, has its own inventory here (`WITNESS_SITES`): both rely on
//! the same lint, so the lint's allows are counted against both lists.
//!
//! The same scan of shipped code keeps one more inventory, which no lint
//! can: every production `MobSessionService` impl of Core and Connect
//! answers the recorded build sections read
//! (`MobSessionService::recorded_build_instructions`, a provided method) or
//! is listed with the reason it has no committed read
//! (`NO_COMMITTED_SECTIONS_READ`).
//!
//! And one about the hosts' compositions: every shipped file of Core, Meta
//! and Connect that composes the agent-facing schedule tools attaches a
//! write judge to the schedule service (`SCHEDULE_TOOL_HOSTS`), and inside
//! the tools' crate every run of a schedule tool call but the host's own
//! wire call puts the call to that judge first (`SCHEDULE_TOOL_CALLS`).

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use meerkat_core::{ConfinementLaunchKind, HostLaunchExemption};

/// How a launch site starts its process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Launch {
    /// The OS confinement backend's own start of a confined process.
    ConfinementBackend,
    /// A confined launch kind's start as the trusted host: it runs only when
    /// the host's selection leaves the kind unconfined; a kind the host
    /// confines starts through the backend or is refused.
    TrustedHostBranch(ConfinementLaunchKind),
    /// A host launch exemption: the host runs the program as itself.
    Exempt(HostLaunchExemption),
    /// The command every exemption's fixed-program constructor builds (with
    /// its cleaned `PATH`); each constructor use is listed as its own
    /// exemption.
    ExemptionConstructor,
}

/// Each exemption's fixed-program constructor
/// (`HostLaunchExemption::<constructor>(`).
fn constructor(exemption: HostLaunchExemption) -> &'static str {
    match exemption {
        HostLaunchExemption::GitSkillSource => "git",
        HostLaunchExemption::CredentialHelper => "credential_command",
        HostLaunchExemption::BrowserOpener => "browser_opener",
        HostLaunchExemption::TerminalControl => "terminal_control",
        HostLaunchExemption::DeveloperBuildTooling => "wasm_pack",
        other => panic!("{other:?} has no constructor listed here"),
    }
}

/// Expressions that start a process.
const LAUNCH_PATTERNS: &[&str] = &[
    "Command::new(",
    "webbrowser::open",
    "libc::fork(",
    "libc::vfork(",
    "libc::clone(",
    "libc::posix_spawn(",
    "libc::posix_spawnp(",
    "libc::execv",
    "libc::fexecve(",
    "libc::system(",
    "nix::unistd::fork(",
    "nix::unistd::execv",
];

/// Every launch site in shipped code: the file, the expression, how many
/// times the file has it, and how it starts its process. Exempt launches
/// name their exemption's fixed-program constructor in code
/// (`HostLaunchExemption::<constructor>(`).
const SITES: &[(&str, &str, usize, Launch)] = &[
    (
        "crates/meerkat-auth-core/src/auth_store/command.rs",
        "HostLaunchExemption::credential_command(",
        1,
        Launch::Exempt(HostLaunchExemption::CredentialHelper),
    ),
    (
        "crates/meerkat-auth-core/src/mcp_oauth.rs",
        "HostLaunchExemption::browser_opener(",
        1,
        Launch::Exempt(HostLaunchExemption::BrowserOpener),
    ),
    (
        "crates/meerkat-cli/src/main.rs",
        "HostLaunchExemption::terminal_control(",
        2,
        Launch::Exempt(HostLaunchExemption::TerminalControl),
    ),
    (
        "crates/meerkat-cli/src/main.rs",
        "HostLaunchExemption::wasm_pack(",
        1,
        Launch::Exempt(HostLaunchExemption::DeveloperBuildTooling),
    ),
    (
        "crates/meerkat-core/src/confinement.rs",
        "Command::new(",
        1,
        Launch::ExemptionConstructor,
    ),
    (
        "crates/meerkat-skills/src/source/git.rs",
        "HostLaunchExemption::git(",
        1,
        Launch::Exempt(HostLaunchExemption::GitSkillSource),
    ),
    (
        "crates/meerkat-skills/src/source/protocol.rs",
        "Command::new(",
        1,
        Launch::TrustedHostBranch(ConfinementLaunchKind::McpStdio),
    ),
    (
        "crates/meerkat-mcp/src/connection.rs",
        "Command::new(",
        1,
        Launch::TrustedHostBranch(ConfinementLaunchKind::McpStdio),
    ),
    (
        "crates/meerkat-hooks/src/lib.rs",
        "Command::new(",
        1,
        Launch::TrustedHostBranch(ConfinementLaunchKind::CommandHooks),
    ),
    (
        "crates/meerkat-tools/src/builtin/shell/custody_spawn.rs",
        "Command::new(",
        1,
        Launch::TrustedHostBranch(ConfinementLaunchKind::Shell),
    ),
    (
        "crates/meerkat-tools/src/builtin/shell/custody/gate.rs",
        "Command::new(",
        1,
        Launch::TrustedHostBranch(ConfinementLaunchKind::Shell),
    ),
    // The Linux backend creates each launch's first process (pid 1 of the
    // launch's namespaces) and its command with one clone call, and
    // executes the command's program and the launch's init.
    (
        "crates/meerkat-sandbox/src/linux.rs",
        "libc::clone(",
        1,
        Launch::ConfinementBackend,
    ),
    (
        "crates/meerkat-sandbox/src/linux.rs",
        "libc::execv",
        1,
        Launch::ConfinementBackend,
    ),
    (
        "crates/meerkat-sandbox/src/linux.rs",
        "libc::fexecve(",
        1,
        Launch::ConfinementBackend,
    ),
    (
        "crates/meerkat-sandbox/src/native.rs",
        "libc::posix_spawn(",
        1,
        Launch::ConfinementBackend,
    ),
];

/// Where a witness site's code is compiled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WitnessSite {
    /// Shipped library or binary code, under its own
    /// `#[allow(clippy::disallowed_methods)]`.
    Shipped,
    /// Test code: a helper whose grants name no running mob.
    Test,
}

/// The mob incarnation witness constructor, as `clippy.toml` disallows it.
const WITNESS_CONSTRUCTOR: &str = "meerkat_core::service::LiveMobIncarnation::witnessed";

/// Every use of the witness constructor outside its definition: the file,
/// whether the code is shipped or test code, and how many uses the file has.
/// Shipped code makes a witness only in `MobHandle::live_incarnation`, so a
/// mob operator grant binds only an incarnation a mob runtime of this
/// process runs or ran at; a test site is a helper whose grants name no
/// running mob. The doc examples of the grant functions are outside the
/// count, as all comments are.
const WITNESS_SITES: &[(&str, WitnessSite, usize)] = &[
    (
        "crates/meerkat-mob/src/runtime/handle.rs",
        WitnessSite::Shipped,
        1,
    ),
    ("crates/meerkat-mob/src/tests/mod.rs", WitnessSite::Test, 1),
    (
        "crates/meerkat-runtime/src/mob_operator_authority.rs",
        WitnessSite::Test,
        1,
    ),
    (
        "crates/meerkat/tests/factory_build_agent.rs",
        WitnessSite::Test,
        1,
    ),
];

fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR -> crates/meerkat; parent x2 = workspace root.
    // Read at run time (cargo, nextest and the Bazel test rule set it), so an
    // archived test binary never carries the builder's path.
    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    );
    let root = manifest_dir
        .parent()
        .expect("crates/meerkat has a parent")
        .parent()
        .expect("crates has a parent (workspace root)")
        .to_path_buf();
    if root.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        root
    }
}

/// The roots of the repository's products other than Core
/// (`ci/products.json`): each holds a product with its own crates and its
/// own Clippy and Cargo configuration, which this test leaves to it. Core's
/// launch confinement, its Clippy configuration and its Cargo configuration
/// are the root's.
fn product_roots(root: &Path) -> Vec<PathBuf> {
    let path = root.join("ci/products.json");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let registry: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    registry["products"]
        .as_array()
        .unwrap_or_else(|| panic!("{} lists products", path.display()))
        .iter()
        .filter_map(|product| product["root"].as_str())
        .filter(|product_root| !product_root.is_empty())
        .map(|product_root| root.join(product_root))
        .collect()
}

/// Every `.rs` file under `root`, skipping build output and VCS metadata.
fn walk_rust_sources(root: &Path) -> Vec<PathBuf> {
    walk_files(root, |name| name.ends_with(".rs"))
}

/// Every directory under `root`, `root` included, skipping build output,
/// VCS metadata, Cargo's own directories and the product roots
/// ([`product_roots`]).
fn walk_directories(root: &Path) -> Vec<PathBuf> {
    let products = product_roots(root);
    let mut out = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if entry.file_type().is_ok_and(|file_type| file_type.is_dir())
                    && !matches!(
                        name.as_ref(),
                        "target" | ".git" | "node_modules" | ".cargo" | "dist"
                    )
                    && !name.starts_with("bazel-")
                    && !products.contains(&entry.path())
                {
                    pending.push(entry.path());
                }
            }
        }
        out.push(dir);
    }
    out
}

/// Every file under `root` whose name `keep` accepts, skipping build output
/// and VCS metadata.
fn walk_files(root: &Path, keep: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    walk_directories(root)
        .into_iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|entry| {
            entry.file_type().is_ok_and(|file_type| !file_type.is_dir())
                && keep(&entry.file_name().to_string_lossy())
        })
        .map(|entry| entry.path())
        .collect()
}

/// Every Cargo configuration file in the tree: a `.cargo/config.toml`, or
/// the older `.cargo/config`, in any directory the walk reaches. Cargo reads
/// the one of each directory from where it runs up to the filesystem root,
/// so a crate's own applies to a build run in that crate.
fn cargo_config_files(root: &Path) -> Vec<PathBuf> {
    walk_directories(root)
        .into_iter()
        .flat_map(|dir| {
            let cargo = dir.join(".cargo");
            [cargo.join("config.toml"), cargo.join("config")]
        })
        .filter(|path| path.is_file())
        .collect()
}

/// Whether a repository-relative source path is shipped library or binary
/// code: a crate's `src` tree, without the developer tooling crate, build
/// scripts, and test-only files.
fn is_shipped_source(relative: &str) -> bool {
    let Some(rest) = relative.strip_prefix("crates/") else {
        return false;
    };
    let Some((krate, in_crate)) = rest.split_once('/') else {
        return false;
    };
    if krate == "xtask" || !in_crate.starts_with("src/") {
        return false;
    }
    let file = in_crate.rsplit('/').next().unwrap_or(in_crate);
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    !(stem == "tests"
        || stem.ends_with("_tests")
        || in_crate.split('/').any(|part| part == "tests"))
}

/// `source` with comments and literals blanked and every test-only item
/// (`#[cfg(test)]`, `#[cfg(all(test, ..))]`, `#[test]` and `#[*::test]`)
/// removed, so only code a shipped build compiles remains.
fn shipped_code(source: &str) -> String {
    let code = blank_comments_and_literals(source);
    let bytes = code.as_bytes();
    let mut out = String::with_capacity(code.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'#'
            && let Some((attribute, end)) = attribute_at(&code, index)
        {
            if gates_test_only(attribute) {
                index = item_end(bytes, end);
                continue;
            }
            out.push_str(&code[index..end]);
            index = end;
            continue;
        }
        let character = code[index..].chars().next().unwrap();
        out.push(character);
        index += character.len_utf8();
    }
    out
}

/// The attribute starting at `start` (`#[...]` or `#![...]`) and the index
/// after it.
fn attribute_at(code: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = code.as_bytes();
    let mut index = start + 1;
    if bytes.get(index) == Some(&b'!') {
        index += 1;
    }
    if bytes.get(index) != Some(&b'[') {
        return None;
    }
    let mut depth = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&code[start..=index], index + 1));
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Whether an attribute makes its item test-only.
fn gates_test_only(attribute: &str) -> bool {
    let compact: String = attribute.chars().filter(|c| !c.is_whitespace()).collect();
    compact == "#[test]"
        || (compact.starts_with("#[") && compact.ends_with("::test]"))
        || (compact.contains("::test(") && !compact.starts_with("#[cfg"))
        || compact == "#[cfg(test)]"
        || compact.starts_with("#[cfg(all(test,")
        || (compact.starts_with("#[cfg(all(") && compact.contains(",test,"))
        || (compact.starts_with("#[cfg(all(") && compact.contains(",test))"))
}

/// The index after the item that starts at or after `start`: past any
/// further attributes, through its matching closing brace, or its `;` when
/// it has no body. A match arm, field, variant or argument (anything that
/// does not start with an item or statement keyword) also ends at its `,`,
/// and any item ends where the construct enclosing it closes, so the code
/// after it is scanned.
fn item_end(bytes: &[u8], start: usize) -> usize {
    let separated = !starts_with_item_keyword(bytes, start);
    let mut index = start;
    let mut depth = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'{' | b'(' | b'[' => depth += 1,
            closing @ (b'}' | b')' | b']') => {
                if depth == 0 {
                    return index;
                }
                depth -= 1;
                if depth == 0 && closing == b'}' {
                    return index + 1;
                }
            }
            b';' if depth == 0 => return index + 1,
            b',' if depth == 0 && separated => return index + 1,
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

/// Whether the code at `start`, past whitespace and attributes, starts with
/// an item or statement keyword (whose `,` at the top level, as in generic
/// parameters, does not end it).
fn starts_with_item_keyword(bytes: &[u8], start: usize) -> bool {
    const KEYWORDS: &[&str] = &[
        "async",
        "const",
        "enum",
        "extern",
        "fn",
        "impl",
        "let",
        "macro_rules",
        "mod",
        "pub",
        "static",
        "struct",
        "trait",
        "type",
        "union",
        "unsafe",
        "use",
    ];
    let mut index = start;
    loop {
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        if bytes.get(index) != Some(&b'#') {
            break;
        }
        let mut depth = 0usize;
        while let Some(&byte) = bytes.get(index) {
            index += 1;
            match byte {
                b'[' => depth += 1,
                b']' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    let word_end = bytes[index.min(bytes.len())..]
        .iter()
        .position(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
        .map_or(bytes.len(), |offset| index + offset);
    let word = std::str::from_utf8(&bytes[index.min(bytes.len())..word_end]).unwrap_or("");
    KEYWORDS.contains(&word)
}

/// `source` with every comment and string or character literal replaced by
/// spaces (newlines kept).
fn blank_comments_and_literals(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut index = 0;
    let blank = |out: &mut String, character: char| {
        out.push(if character == '\n' { '\n' } else { ' ' });
    };
    while index < chars.len() {
        let character = chars[index];
        let next = chars.get(index + 1).copied();
        if character == '/' && next == Some('/') {
            while index < chars.len() && chars[index] != '\n' {
                blank(&mut out, chars[index]);
                index += 1;
            }
            continue;
        }
        if character == '/' && next == Some('*') {
            let mut depth = 0usize;
            while index < chars.len() {
                if chars[index] == '/' && chars.get(index + 1) == Some(&'*') {
                    depth += 1;
                    blank(&mut out, chars[index]);
                    blank(&mut out, '*');
                    index += 2;
                    continue;
                }
                if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    depth -= 1;
                    blank(&mut out, '*');
                    blank(&mut out, '/');
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                    continue;
                }
                blank(&mut out, chars[index]);
                index += 1;
            }
            continue;
        }
        // Raw strings: r"..", r#".."#, br#".."#.
        let raw_start = match (character, next) {
            ('r', Some('"' | '#')) => Some(index + 1),
            ('b', Some('r')) if matches!(chars.get(index + 2), Some('"' | '#')) => Some(index + 2),
            _ => None,
        };
        if let Some(mut cursor) = raw_start
            && !identifier_continues(&chars, index)
        {
            let mut hashes = 0usize;
            while chars.get(cursor) == Some(&'#') {
                hashes += 1;
                cursor += 1;
            }
            if chars.get(cursor) == Some(&'"') {
                cursor += 1;
                while cursor < chars.len() {
                    if chars[cursor] == '"'
                        && (0..hashes).all(|offset| chars.get(cursor + 1 + offset) == Some(&'#'))
                    {
                        cursor += 1 + hashes;
                        break;
                    }
                    cursor += 1;
                }
                for &skipped in &chars[index..cursor.min(chars.len())] {
                    blank(&mut out, skipped);
                }
                index = cursor;
                continue;
            }
        }
        if character == '"' {
            blank(&mut out, character);
            index += 1;
            while index < chars.len() {
                let current = chars[index];
                blank(&mut out, current);
                index += 1;
                if current == '\\' {
                    if index < chars.len() {
                        blank(&mut out, chars[index]);
                        index += 1;
                    }
                } else if current == '"' {
                    break;
                }
            }
            continue;
        }
        if character == '\'' {
            // A character literal ('x', '\n', '\u{..}'); a lifetime has no
            // closing quote right after one character or escape.
            let end = if next == Some('\\') {
                chars
                    .get(index + 3..)
                    .and_then(|rest| rest.iter().position(|&c| c == '\''))
                    .map(|offset| index + 3 + offset)
            } else if chars.get(index + 2) == Some(&'\'') {
                Some(index + 2)
            } else {
                None
            };
            if let Some(end) = end {
                for &skipped in &chars[index..=end] {
                    blank(&mut out, skipped);
                }
                index = end + 1;
                continue;
            }
        }
        out.push(character);
        index += 1;
    }
    out
}

/// Whether the character before `index` continues an identifier, so an `r`
/// or `b` there is not a literal prefix.
fn identifier_continues(chars: &[char], index: usize) -> bool {
    index > 0 && (chars[index - 1].is_alphanumeric() || chars[index - 1] == '_')
}

/// The uses of the witness constructor in `code` (comments and literals
/// blanked): every path that ends in the associated function `witnessed`
/// (`<type>::witnessed`), however the type is spelled or aliased. A local
/// variable of that name is not a path, and the definition (`fn witnessed`)
/// is not one either.
fn witness_uses(code: &str) -> usize {
    let bytes = code.as_bytes();
    let identifier = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    code.match_indices("witnessed")
        .filter(|(at, name)| {
            let end = at + name.len();
            let ends = end == bytes.len() || !identifier(bytes[end]);
            ends && code[..*at].trim_end().ends_with("::")
        })
        .count()
}

/// `text` without whitespace.
fn compact(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// Whether `character` continues an identifier.
fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The attributes right before `start` in `code` (comments and literals
/// blanked), outermost first, each without whitespace.
fn attributes_before(code: &str, start: usize) -> Vec<String> {
    let mut rest = code[..start].trim_end();
    let mut attributes = Vec::new();
    while rest.ends_with(']') {
        let bytes = rest.as_bytes();
        let mut depth = 0usize;
        let mut open = None;
        for index in (0..bytes.len()).rev() {
            match bytes[index] {
                b']' => depth += 1,
                b'[' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        open = Some(index);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(open) = open.filter(|&open| open > 0 && bytes[open - 1] == b'#') else {
            break;
        };
        attributes.push(compact(&rest[open - 1..]));
        rest = rest[..open - 1].trim_end();
    }
    attributes.reverse();
    attributes
}

/// The body, between its braces, of the first block that opens at or after
/// `from` in `code` (comments and literals blanked).
fn block_after(code: &str, from: usize) -> Option<&str> {
    let open = from + code[from..].find('{')?;
    let mut depth = 0usize;
    for (offset, byte) in code.as_bytes()[open..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&code[open + 1..open + offset]);
                }
            }
            _ => {}
        }
    }
    None
}

/// What `code` (comments and literals blanked) does with a type named
/// `name`, beyond naming it.
#[derive(Debug, Default)]
struct TypeUses<'a> {
    /// Its `struct` declarations.
    declarations: usize,
    /// The bodies of its inherent `impl` blocks.
    inherent_impls: Vec<&'a str>,
    /// The traits implemented for it (`for <path>name`).
    trait_impls: usize,
    /// Its renames (`name as ..`), under which it could be built unseen.
    renames: usize,
    /// Every place it is built or destructured by name outside its
    /// declaration: `name(..)` and `name { 0: .. }`.
    constructions: usize,
}

fn type_uses<'a>(code: &'a str, name: &str) -> TypeUses<'a> {
    let mut uses = TypeUses::default();
    for (at, _) in code.match_indices(name) {
        let after = &code[at + name.len()..];
        if code[..at].ends_with(is_identifier_char) || after.starts_with(is_identifier_char) {
            continue;
        }
        // The word before the type, past any path to it (`crate::service::`)
        // and the generics of an `impl<..>`.
        let mut before = code[..at].trim_end();
        while let Some(path) = before.strip_suffix("::") {
            let path = path.trim_end();
            before = path.trim_end_matches(is_identifier_char).trim_end();
        }
        if before.ends_with('>') && !before.ends_with("->") {
            let mut depth = 0usize;
            for (index, character) in before.char_indices().rev() {
                match character {
                    '>' => depth += 1,
                    '<' => {
                        depth -= 1;
                        if depth == 0 {
                            before = before[..index].trim_end();
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        let previous = &before[before.trim_end_matches(is_identifier_char).len()..];
        let after = after.trim_start();
        match previous {
            "struct" => uses.declarations += 1,
            "for" => uses.trait_impls += 1,
            "impl" if after.starts_with('{') => {
                if let Some(body) = block_after(code, at) {
                    uses.inherent_impls.push(body);
                }
            }
            _ if after.starts_with("as") && !after[2..].starts_with(is_identifier_char) => {
                uses.renames += 1;
            }
            _ if after.starts_with('(') => uses.constructions += 1,
            _ if after.starts_with('{') && compact(&after[1..]).starts_with("0:") => {
                uses.constructions += 1;
            }
            _ => {}
        }
    }
    uses
}

/// Every launch expression in `code` with its count: each launch pattern,
/// and each exemption's `HostLaunchExemption::<constructor>(`.
fn launches(code: &str) -> BTreeMap<String, usize> {
    let mut found = BTreeMap::new();
    for pattern in LAUNCH_PATTERNS {
        let count = code.matches(pattern).count();
        if count > 0 {
            found.insert((*pattern).to_string(), count);
        }
    }
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    for exemption in HostLaunchExemption::ALL {
        let expression = format!("HostLaunchExemption::{}(", constructor(exemption));
        let count = compact.matches(&expression).count();
        if count > 0 {
            found.insert(expression, count);
        }
    }
    found
}

#[test]
fn every_process_launch_in_shipped_code_is_confined_or_a_typed_exemption() {
    let root = repo_root();
    let mut found: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut scanned = 0usize;
    for path in walk_rust_sources(&root) {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let relative = relative.trim_start_matches("./").to_string();
        if !is_shipped_source(&relative) {
            continue;
        }
        scanned += 1;
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        for (expression, count) in launches(&shipped_code(&source)) {
            found.insert((relative.clone(), expression), count);
        }
    }
    assert!(
        scanned > 100,
        "the workspace sources were not found under {} ({scanned} files)",
        root.display()
    );

    let expected: BTreeMap<(String, String), usize> = SITES
        .iter()
        .map(|(file, expression, count, _)| ((file.to_string(), expression.to_string()), *count))
        .collect();
    let unlisted: Vec<_> = found
        .iter()
        .filter(|(site, count)| expected.get(*site) != Some(count))
        .collect();
    let gone: Vec<_> = expected
        .iter()
        .filter(|(site, count)| found.get(*site) != Some(count))
        .collect();
    assert!(
        unlisted.is_empty() && gone.is_empty(),
        "every process launch in shipped code routes through the host's confinement or is a \
         typed host launch exemption, and SITES lists each one.\n\
         found but not listed (or a different count): {unlisted:#?}\n\
         listed but not found: {gone:#?}"
    );
}

/// The paths `clippy.toml` disallows (`disallowed-methods`), in file order.
fn clippy_disallowed_methods(root: &Path) -> Vec<String> {
    let path = root.join("clippy.toml");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let config: toml::Table = text
        .parse()
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    config
        .get("disallowed-methods")
        .and_then(toml::Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| match entry {
                    toml::Value::String(path) => Some(path.clone()),
                    toml::Value::Table(entry) => entry
                        .get("path")
                        .and_then(toml::Value::as_str)
                        .map(str::to_owned),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Clippy refuses every API that starts a process (`disallowed_methods` in
/// `clippy.toml`, which resolves aliased imports and calls through
/// re-exports), so a launch the text scan above cannot see still fails the
/// lint: each expression the scan looks for is one of them.
#[test]
fn clippy_disallows_every_process_launch_api() {
    let disallowed = clippy_disallowed_methods(&repo_root());
    for required in [
        "std::process::Command::new",
        "tokio::process::Command::new",
        "std::os::unix::process::CommandExt::exec",
        "libc::popen",
        "nix::unistd::execve",
    ] {
        assert!(
            disallowed.iter().any(|path| path == required),
            "clippy.toml disallows {required}: {disallowed:#?}"
        );
    }
    for pattern in LAUNCH_PATTERNS {
        let expression = pattern.trim_end_matches('(');
        assert!(
            disallowed
                .iter()
                .any(|path| path == expression || path.ends_with(&format!("::{expression}"))),
            "clippy.toml disallows the launch the scan finds as {pattern}: {disallowed:#?}"
        );
    }
}

/// The lint names an `allow` or `expect` attribute in `code` lists that
/// silence the launch lint with everything else: `warnings`, and the
/// `clippy::all` and `clippy::style` groups `disallowed_methods` and
/// `disallowed_types` belong to.
fn wholesale_lint_allows(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    for marker in ["allow(", "expect("] {
        let mut rest = code;
        while let Some(at) = rest.find(marker) {
            let after = &rest[at + marker.len()..];
            let list = after.split(')').next().unwrap_or_default();
            found.extend(
                list.split(',')
                    .map(str::trim)
                    .filter(|lint| matches!(*lint, "warnings" | "clippy::all" | "clippy::style"))
                    .map(str::to_owned),
            );
            rest = after;
        }
    }
    found
}

/// The lints whose allow silences the launch lint: the lints themselves,
/// the `clippy::style` and `clippy::all` groups they belong to, and
/// `warnings`.
const LAUNCH_LINT_SILENCERS: [&str; 5] = [
    "clippy::disallowed_methods",
    "clippy::disallowed_types",
    "clippy::style",
    "clippy::all",
    "warnings",
];

/// The flags of a rustc flag list that turn the launch lint off: an allow
/// (`-A`, `--allow`, with the lint attached or as the next flag) of one of
/// [`LAUNCH_LINT_SILENCERS`], and any `--cap-lints`.
fn lint_off_flags(flags: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    let mut flags = flags.iter().map(String::as_str);
    while let Some(flag) = flags.next() {
        let allowed = match flag {
            "-A" | "--allow" => flags.next(),
            "--cap-lints" => {
                found.push(format!("--cap-lints {}", flags.next().unwrap_or_default()));
                continue;
            }
            _ if flag.starts_with("--cap-lints=") => {
                found.push(flag.to_owned());
                continue;
            }
            _ => flag
                .strip_prefix("--allow=")
                .or_else(|| flag.strip_prefix("-A")),
        };
        for lint in allowed.into_iter().flat_map(|allowed| allowed.split(',')) {
            if LAUNCH_LINT_SILENCERS.contains(&lint.trim().replace('-', "_").as_str()) {
                found.push(format!("allows {lint}"));
            }
        }
    }
    found
}

/// What a Cargo configuration file states that turns the launch lint off
/// for the builds it applies to: such a flag in a `rustflags` list (of
/// `[build]`, `[host]`, a `[target.<triple>]` or `[target.'cfg(..)']`
/// table, or a profile), and an `[env]` entry that points Clippy at another
/// configuration (`CLIPPY_CONF_DIR`) or passes it other arguments
/// (`CLIPPY_ARGS`).
fn cargo_config_lint_overrides(config: &toml::Table) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending: Vec<(String, &toml::Value)> = config
        .iter()
        .map(|(key, value)| (key.clone(), value))
        .collect();
    while let Some((key, value)) = pending.pop() {
        match value {
            toml::Value::Table(table) => pending.extend(
                table
                    .iter()
                    .map(|(name, value)| (format!("{key}.{name}"), value)),
            ),
            _ if key == "rustflags" || key.ends_with(".rustflags") => {
                let flags: Vec<String> = match value {
                    toml::Value::String(text) => {
                        text.split_whitespace().map(str::to_owned).collect()
                    }
                    toml::Value::Array(items) => items
                        .iter()
                        .filter_map(toml::Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    _ => Vec::new(),
                };
                found.extend(
                    lint_off_flags(&flags)
                        .into_iter()
                        .map(|flag| format!("{key}: {flag}")),
                );
            }
            _ => {}
        }
    }
    if let Some(env) = config.get("env").and_then(toml::Value::as_table) {
        found.extend(
            ["CLIPPY_CONF_DIR", "CLIPPY_ARGS"]
                .into_iter()
                .filter(|name| env.contains_key(*name))
                .map(|name| format!("env.{name}")),
        );
    }
    found
}

/// The entries of a Cargo manifest's `[lints.clippy]` or
/// `[workspace.lints.clippy]` that would turn the launch lint off: any entry
/// for `disallowed_methods` or `disallowed_types`, and an `allow` of the
/// `all` or `style` group they belong to.
fn manifest_launch_lint_entries(manifest: &toml::Table) -> Vec<String> {
    let tables = [
        manifest.get("lints").and_then(|lints| lints.get("clippy")),
        manifest
            .get("workspace")
            .and_then(|workspace| workspace.get("lints"))
            .and_then(|lints| lints.get("clippy")),
    ];
    let mut found = Vec::new();
    for table in tables
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
    {
        for (lint, level) in table {
            let name = lint.replace('-', "_");
            let level = level
                .as_str()
                .or_else(|| level.get("level").and_then(toml::Value::as_str));
            if matches!(name.as_str(), "disallowed_methods" | "disallowed_types")
                || (matches!(name.as_str(), "all" | "style") && level == Some("allow"))
            {
                found.push(format!("{lint} = {level:?}"));
            }
        }
    }
    found
}

/// Shipped code allows the launch lint only at the sites `SITES` lists
/// as starting a process themselves (the confinement backend, a confined
/// kind's trusted-host branch, the exemptions' one constructor), once per
/// launch expression there; an exempt launch goes through its exemption's
/// fixed-program constructor and needs none. `SITES` stays the one list of
/// launches. The same lint fences the mob incarnation witness constructor,
/// so a shipped witness site `WITNESS_SITES` lists allows it once per use
/// too, and nothing else does.
///
/// Nothing turns the lint off in bulk either: Core's tree has one Clippy
/// configuration file (a crate's own `clippy.toml` or `.clippy.toml` would
/// replace the root one, and its disallowed list, for that crate; a product
/// root keeps its own for its own crates, [`product_roots`]), shipped
/// code allows neither `warnings` nor the `clippy::all` or `clippy::style`
/// group, no Cargo manifest configures the lint or allows its group, and no
/// Cargo configuration file in the tree passes rustc such an allow or a
/// `--cap-lints`, or sets `CLIPPY_CONF_DIR` (another configuration) or
/// `CLIPPY_ARGS` for the builds it applies to. What no file in the tree can
/// show is outside the check: those variables or `RUSTFLAGS` in a run's
/// environment, and Cargo configuration files above the checkout or in
/// Cargo's home. The repository's build lanes and CI set none that turns
/// the lint off.
#[test]
fn the_launch_lint_is_allowed_only_at_the_listed_launch_sites() {
    let root = repo_root();
    let mut expected: BTreeMap<String, usize> = BTreeMap::new();
    for (file, _, count, launch) in SITES {
        if !matches!(launch, Launch::Exempt(_)) {
            *expected.entry((*file).to_string()).or_default() += count;
        }
    }
    for (file, site, count) in WITNESS_SITES {
        if *site == WitnessSite::Shipped {
            *expected.entry((*file).to_string()).or_default() += count;
        }
    }
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    let mut bulk: Vec<String> = Vec::new();
    for path in walk_rust_sources(&root) {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let relative = relative.trim_start_matches("./").to_string();
        if !is_shipped_source(&relative) {
            continue;
        }
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let code = shipped_code(&source);
        let count = code.matches("clippy::disallowed_methods").count()
            + code.matches("clippy::disallowed_types").count();
        if count > 0 {
            found.insert(relative.clone(), count);
        }
        let wholesale = wholesale_lint_allows(&code);
        if !wholesale.is_empty() {
            bulk.push(format!("{relative}: allows {wholesale:?}"));
        }
    }
    assert_eq!(
        found, expected,
        "shipped code allows the process launch lint exactly once per launch expression \
         of the sites SITES lists as launching themselves, once per use at the shipped \
         witness sites WITNESS_SITES lists, and nowhere else"
    );

    let relative = |path: &Path| {
        path.strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let clippy_configs: Vec<String> =
        walk_files(&root, |name| matches!(name, "clippy.toml" | ".clippy.toml"))
            .iter()
            .map(|path| relative(path))
            .collect();
    assert_eq!(
        clippy_configs,
        ["clippy.toml"],
        "Core has one Clippy configuration, at the root (each product root keeps its own)"
    );
    for config in cargo_config_files(&root) {
        let text = fs::read_to_string(&config)
            .unwrap_or_else(|error| panic!("read {}: {error}", config.display()));
        let table: toml::Table = text
            .parse()
            .unwrap_or_else(|error| panic!("parse {}: {error}", config.display()));
        let overrides = cargo_config_lint_overrides(&table);
        if !overrides.is_empty() {
            bulk.push(format!("{}: {overrides:?}", relative(&config)));
        }
    }
    for manifest in walk_files(&root, |name| name == "Cargo.toml") {
        let text = fs::read_to_string(&manifest)
            .unwrap_or_else(|error| panic!("read {}: {error}", manifest.display()));
        let table: toml::Table = text
            .parse()
            .unwrap_or_else(|error| panic!("parse {}: {error}", manifest.display()));
        let entries = manifest_launch_lint_entries(&table);
        if !entries.is_empty() {
            bulk.push(format!("{}: {entries:?}", relative(&manifest)));
        }
    }
    assert!(
        bulk.is_empty(),
        "nothing turns the process launch lint off in bulk:\n{}",
        bulk.join("\n")
    );
}

/// The mob incarnation witness is made only where `WITNESS_SITES` says:
/// every use of the constructor in the workspace's Rust sources, shipped
/// or test code, is listed with its count, and a listed site that is gone
/// fails too.
#[test]
fn the_mob_incarnation_witness_is_made_only_at_the_listed_sites() {
    let root = repo_root();
    let mut found: BTreeMap<(String, WitnessSite), usize> = BTreeMap::new();
    let mut scanned = 0usize;
    for path in walk_rust_sources(&root) {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let relative = relative.trim_start_matches("./").to_string();
        // The workspace's Rust sources; a checkout nested in the tree (an
        // agent worktree) is another workspace.
        if !["crates/", "examples/", "tests/"]
            .iter()
            .any(|prefix| relative.starts_with(prefix))
        {
            continue;
        }
        scanned += 1;
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let uses = witness_uses(&blank_comments_and_literals(&source));
        if uses == 0 {
            continue;
        }
        let shipped = if is_shipped_source(&relative) {
            witness_uses(&shipped_code(&source))
        } else {
            0
        };
        if shipped > 0 {
            found.insert((relative.clone(), WitnessSite::Shipped), shipped);
        }
        if uses > shipped {
            found.insert((relative, WitnessSite::Test), uses - shipped);
        }
    }
    assert!(
        scanned > 100,
        "the workspace sources were not found under {} ({scanned} files)",
        root.display()
    );
    let expected: BTreeMap<(String, WitnessSite), usize> = WITNESS_SITES
        .iter()
        .map(|(file, site, count)| (((*file).to_string(), *site), *count))
        .collect();
    assert_eq!(
        found, expected,
        "the mob incarnation witness is made only at the sites WITNESS_SITES lists, with \
         these counts"
    );
    assert_eq!(
        WITNESS_SITES
            .iter()
            .filter(|(_, site, _)| *site == WitnessSite::Shipped)
            .map(|(file, _, count)| (*file, *count))
            .collect::<Vec<_>>(),
        [("crates/meerkat-mob/src/runtime/handle.rs", 1)],
        "shipped code makes a witness only in MobHandle::live_incarnation"
    );
}

/// Clippy refuses every call of the witness constructor
/// (`disallowed_methods`, which resolves aliased imports and calls through
/// re-exports), with a reason that names the way to get a witness.
#[test]
fn clippy_disallows_the_mob_incarnation_witness_constructor() {
    let path = repo_root().join("clippy.toml");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let config: toml::Table = text
        .parse()
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    let entry = config
        .get("disallowed-methods")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .find(|entry| entry.get("path").and_then(toml::Value::as_str) == Some(WITNESS_CONSTRUCTOR))
        .unwrap_or_else(|| panic!("clippy.toml disallows {WITNESS_CONSTRUCTOR}"));
    let reason = entry
        .get("reason")
        .and_then(toml::Value::as_str)
        .unwrap_or_default();
    assert!(
        reason.contains("MobHandle::live_incarnation"),
        "the clippy.toml entry for {WITNESS_CONSTRUCTOR} names the way to get a witness: {reason:?}"
    );
}

/// The witness use count sees every spelling of a path to the constructor
/// and skips its definition, other names and a variable called `witnessed`.
#[test]
fn the_witness_scan_counts_every_use_but_the_definition() {
    let source = r#"
impl LiveMobIncarnation {
    pub fn witnessed(incarnation: MobIncarnationId) -> Self { Self(incarnation) }
}
use meerkat_core::service::LiveMobIncarnation as Witness;
fn calls() {
    let _ = LiveMobIncarnation::witnessed(id);
    let _ = Witness:: witnessed (id);
    let make = meerkat_core::service::LiveMobIncarnation::witnessed;
    // LiveMobIncarnation::witnessed(in_a_comment)
    let _ = "LiveMobIncarnation::witnessed(in_a_literal)";
    let witnessed = Probe::witnessed_filter(unwitnessed());
    if witnessed {}
}
"#;
    assert_eq!(witness_uses(&blank_comments_and_literals(source)), 3);
}

/// The witness has one constructor, the type half of the fence the
/// inventory above completes: the service module declares
/// `LiveMobIncarnation` as a tuple struct over a private `MobIncarnationId`
/// with exactly these derives (no `Default`, no serde), builds it only in
/// `witnessed`, and no file of the workspace implements a trait for it. So
/// no `From`, `Default`, `Deserialize` or second constructor goes around
/// `witnessed`, whose calls the inventory counts. The type and `witnessed`
/// are declared where `WITNESS_CONSTRUCTOR` says: `clippy.toml` lets that
/// path go unresolved (`allow-invalid`), so a moved constructor would end
/// the lint without an error.
#[test]
fn the_mob_incarnation_witness_has_one_constructor() {
    let root = repo_root();
    let read = |relative: &str| {
        let path = root.join(relative);
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        blank_comments_and_literals(&source)
    };

    // Where the constructor is declared: the module WITNESS_CONSTRUCTOR names.
    assert_eq!(
        WITNESS_CONSTRUCTOR.strip_suffix("::LiveMobIncarnation::witnessed"),
        Some("meerkat_core::service"),
        "WITNESS_CONSTRUCTOR names the witness constructor in meerkat_core::service"
    );
    assert!(
        compact(&read("crates/meerkat-core/src/lib.rs")).contains("pubmodservice;"),
        "meerkat_core declares its service module public"
    );
    let service_path = "crates/meerkat-core/src/service/mod.rs";
    let service = read(service_path);

    // The declaration: a private field, and exactly these derives.
    let declaration = "pub struct LiveMobIncarnation(MobIncarnationId);";
    assert_eq!(
        service.matches(declaration).count(),
        1,
        "{service_path} declares `{declaration}`, its field private"
    );
    let declared_at = service.find(declaration).expect("declared");
    assert_eq!(
        attributes_before(&service, declared_at),
        ["#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]"],
        "LiveMobIncarnation derives no Default and no serde: neither may make a witness"
    );

    // The one inherent impl builds the tuple once, in `witnessed`, which is
    // public but hidden from the docs.
    let uses = type_uses(&service, "LiveMobIncarnation");
    assert_eq!(uses.declarations, 1);
    assert_eq!(
        uses.inherent_impls.len(),
        1,
        "{service_path} has one inherent impl of LiveMobIncarnation"
    );
    let body = compact(uses.inherent_impls[0]);
    assert_eq!(
        (
            body.matches("Self(").count(),
            body.matches("Self{0:").count()
        ),
        (1, 0),
        "the inherent impl of LiveMobIncarnation builds the tuple once: {body}"
    );
    assert!(
        body.contains("pubfnwitnessed(incarnation:MobIncarnationId)->Self{Self(incarnation)}"),
        "the one construction is `witnessed`: {body}"
    );
    let witnessed_at = service
        .find("pub fn witnessed(")
        .expect("witnessed is declared");
    assert_eq!(
        attributes_before(&service, witnessed_at),
        ["#[doc(hidden)]"],
        "witnessed is hidden from the docs"
    );

    // No other construction in meerkat-core, whose service module and its
    // children can reach the private field, and no trait impl anywhere.
    let mut core_constructions = Vec::new();
    let mut trait_impls = Vec::new();
    let mut scanned = 0usize;
    for path in walk_rust_sources(&root) {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let relative = relative.trim_start_matches("./").to_string();
        if !["crates/", "examples/", "tests/"]
            .iter()
            .any(|prefix| relative.starts_with(prefix))
        {
            continue;
        }
        scanned += 1;
        let code = read(&relative);
        let uses = type_uses(&code, "LiveMobIncarnation");
        if uses.trait_impls > 0 {
            trait_impls.push((relative.clone(), uses.trait_impls));
        }
        if relative.starts_with("crates/meerkat-core/src/") {
            let outside_the_impl = uses.inherent_impls.len()
                - usize::from(relative == service_path && !uses.inherent_impls.is_empty());
            let declared_elsewhere = if relative == service_path {
                uses.declarations.saturating_sub(1)
            } else {
                uses.declarations
            };
            let found = (
                uses.constructions,
                uses.renames,
                outside_the_impl,
                declared_elsewhere,
            );
            if found != (0, 0, 0, 0) {
                core_constructions.push((relative, found));
            }
        }
    }
    assert!(
        scanned > 100,
        "the workspace sources were not found under {} ({scanned} files)",
        root.display()
    );
    assert_eq!(
        core_constructions,
        Vec::<(String, (usize, usize, usize, usize))>::new(),
        "meerkat-core builds LiveMobIncarnation only in `witnessed`: (constructions by name, \
         renames, further inherent impls, further declarations) per file"
    );
    assert_eq!(
        trait_impls,
        Vec::<(String, usize)>::new(),
        "no trait is implemented for LiveMobIncarnation (a From, Default or Deserialize impl \
         would make a witness around `witnessed`)"
    );
}

/// The type scan sees the declaration, inherent and trait impls behind any
/// path or generics, renames and constructions by name, and skips a return
/// type before a body, a generic argument, comments and literals.
#[test]
fn the_type_scan_sees_impls_renames_and_constructions() {
    let source = r#"
pub struct LiveMobIncarnation(MobIncarnationId);
impl LiveMobIncarnation {
    pub fn witnessed(incarnation: MobIncarnationId) -> Self { Self(incarnation) }
}
impl<T> super::LiveMobIncarnation { fn other() {} }
impl From<MobIncarnationId> for crate::service::LiveMobIncarnation {
    fn from(incarnation: MobIncarnationId) -> Self { Self(incarnation) }
}
impl Default for LiveMobIncarnation { fn default() -> Self { todo!() } }
use super::LiveMobIncarnation as Witness;
fn build(id: MobIncarnationId) -> LiveMobIncarnation {
    let _ = LiveMobIncarnation (id);
    let _ = LiveMobIncarnation { 0: id };
    let _: Option<LiveMobIncarnation> = None;
    // LiveMobIncarnation(in_a_comment)
    let _ = "LiveMobIncarnation(in_a_literal)";
    let _ = MyLiveMobIncarnation(id);
    LiveMobIncarnation::witnessed(id)
}
"#;
    let code = blank_comments_and_literals(source);
    let uses = type_uses(&code, "LiveMobIncarnation");
    assert_eq!(uses.declarations, 1);
    assert_eq!(uses.inherent_impls.len(), 2);
    assert!(compact(uses.inherent_impls[0]).contains("Self(incarnation)"));
    assert_eq!(uses.trait_impls, 2);
    assert_eq!(uses.renames, 1);
    assert_eq!(uses.constructions, 2);
    let declared_at = code
        .find("pub struct LiveMobIncarnation")
        .expect("declared");
    assert!(attributes_before(&code, declared_at).is_empty());
    let attributed = "#[derive(Debug)]\n#[doc(hidden)]\nstruct Probe;";
    assert_eq!(
        attributes_before(attributed, attributed.find("struct").expect("declared")),
        ["#[derive(Debug)]", "#[doc(hidden)]"]
    );
}

#[test]
fn every_host_launch_exemption_is_in_use_and_named_where_it_launches() {
    for exemption in HostLaunchExemption::ALL {
        assert!(
            SITES
                .iter()
                .any(|(_, _, _, launch)| *launch == Launch::Exempt(exemption)),
            "{exemption:?} has no launch site"
        );
        assert!(
            !exemption.reason().is_empty(),
            "{exemption:?} states its reason"
        );
    }
    for (file, expression, _, launch) in SITES {
        if let Launch::Exempt(exemption) = launch
            && expression.starts_with("HostLaunchExemption::")
        {
            assert_eq!(
                *expression,
                format!("HostLaunchExemption::{}(", constructor(*exemption)),
                "{file}: the site names its own exemption's constructor"
            );
        }
    }
}

/// The bulk checks see what they look for: a `warnings` or group allow in
/// an `allow` or `expect` list, a manifest entry for the lint or an allow of
/// its group, and a Cargo configuration's rustc allow, `--cap-lints` or
/// Clippy variable, but not a lint, level or flag that leaves it on.
#[test]
fn the_bulk_lint_checks_see_what_turns_the_lint_off() {
    assert_eq!(
        wholesale_lint_allows(
            "#![allow(clippy::all)] #[allow(dead_code, warnings)] #[expect(clippy::style)] \
             #[allow(clippy::pedantic, clippy::allow_attributes)] fn allow(x: u8) {}"
        ),
        ["clippy::all", "warnings", "clippy::style"]
    );
    let manifest = |text: &str| -> Vec<String> {
        manifest_launch_lint_entries(&text.parse::<toml::Table>().unwrap())
    };
    assert_eq!(
        manifest(
            "[lints.clippy]\ndisallowed-methods = \"warn\"\nall = { level = \"allow\", priority = -1 }\n\
             pedantic = \"allow\"\n"
        )
        .len(),
        2
    );
    assert_eq!(
        manifest("[workspace.lints.clippy]\nstyle = \"allow\"\ndisallowed_types = \"allow\"\n")
            .len(),
        2
    );
    assert!(
        manifest(
            "[workspace.lints.clippy]\nall = { level = \"warn\", priority = -1 }\npanic = \"deny\"\n\
             [lints]\nworkspace = true\n"
        )
        .is_empty()
    );
    let cargo_config = |text: &str| -> Vec<String> {
        let mut found = cargo_config_lint_overrides(&text.parse::<toml::Table>().unwrap());
        found.sort();
        found
    };
    assert_eq!(
        cargo_config(
            "[build]\nrustflags = [\"-A\", \"clippy::disallowed_methods\", \"--cfg\", \"tokio_unstable\"]\n\
             [target.'cfg(unix)']\nrustflags = \"-Aclippy::style --allow=warnings -Dclippy::pedantic\"\n\
             [target.x86_64-unknown-linux-gnu]\n\
             rustflags = [\"--cap-lints\", \"warn\", \"--allow\", \"clippy::disallowed-types\"]\n\
             [profile.dev]\nrustflags = [\"-A\", \"clippy::all\"]\n\
             [env]\nCLIPPY_CONF_DIR = \"elsewhere\"\nRUST_MIN_STACK = \"8388608\"\n"
        ),
        [
            "build.rustflags: allows clippy::disallowed_methods",
            "env.CLIPPY_CONF_DIR",
            "profile.dev.rustflags: allows clippy::all",
            "target.cfg(unix).rustflags: allows clippy::style",
            "target.cfg(unix).rustflags: allows warnings",
            "target.x86_64-unknown-linux-gnu.rustflags: --cap-lints warn",
            "target.x86_64-unknown-linux-gnu.rustflags: allows clippy::disallowed-types",
        ]
    );
    assert!(
        cargo_config(
            "[build]\nrustflags = [\"-D\", \"warnings\", \"-A\", \"clippy::pedantic\", \"-Wclippy::style\"]\n\
             [env]\nRUST_MIN_STACK = \"8388608\"\n[alias]\nfast = [\"nextest\", \"run\"]\n"
        )
        .is_empty()
    );
}

#[test]
fn the_scanner_sees_code_and_skips_comments_literals_and_tests() {
    let source = r##"
// Command::new("in a comment")
/* Command::new("in a block") */
fn shipped() { let _ = std::process::Command::new("shipped"); }
fn literal() { let _ = "Command::new(" ; let _ = r#"webbrowser::open"#; let _ = 'x'; }
#[cfg(test)]
mod tests { fn t() { let _ = std::process::Command::new("test"); } }
#[cfg(all(unix, test))]
fn gated() { let _ = std::process::Command::new("gated"); }
#[cfg(not(test))]
fn not_test() { let _ = HostLaunchExemption::browser_opener("https://example.invalid", None); }
#[tokio::test]
async fn async_test() { let _ = std::process::Command::new("async test"); }
fn lifetime<'a>(value: &'a str) -> &'a str { value }
"##;
    let found = launches(&shipped_code(source));
    assert_eq!(found.get("Command::new("), Some(&1), "{found:?}");
    assert_eq!(found.get("webbrowser::open"), None, "{found:?}");
    assert_eq!(
        found.get("HostLaunchExemption::browser_opener("),
        Some(&1),
        "{found:?}"
    );
    assert!(is_shipped_source("crates/meerkat-cli/src/main.rs"));
    assert!(!is_shipped_source("crates/meerkat-mcp/src/egress_tests.rs"));
    assert!(!is_shipped_source(
        "crates/meerkat/tests/host_confinement.rs"
    ));
    assert!(!is_shipped_source("crates/xtask/src/main.rs"));
    assert!(!is_shipped_source("crates/meerkat/build.rs"));
    assert!(!is_shipped_source("tests/integration/src/harness_only.rs"));
}

/// A test-only item ends where the item does: a test-only match arm, field
/// or argument ends at its comma, and the shipped code after it is scanned.
#[test]
fn the_scanner_keeps_code_after_a_test_only_arm_or_field() {
    let source = r#"
fn arms(x: u8) {
    match x {
        #[cfg(test)]
        0 => helper(),
        _ => {
            let _ = std::process::Command::new("after-a-test-only-arm");
        }
    }
}
struct Fields {
    #[cfg(test)]
    probe: u8,
    kept: u8,
}
fn after_fields() { let _ = std::process::Command::new("after-a-test-only-field"); }
"#;
    let found = launches(&shipped_code(source));
    assert_eq!(found.get("Command::new("), Some(&2), "{found:?}");
}

/// The read of the instruction sections a session's committed build state
/// records, a provided method of meerkat-mob's `MobSessionService`.
const RECORDED_SECTIONS_READ: &str = "recorded_build_instructions";

/// What an impl's own `recorded_build_instructions` calls to count as an
/// answer: the same read of the service it wraps (a forward), or the
/// persistent service's metadata-only read of the committed build state.
const RECORDED_SECTIONS_SOURCES: &[&str] = &[
    "recorded_build_instructions(",
    "load_authoritative_session_build_state(",
];

/// The production `MobSessionService` impls of Core and Connect that do not
/// define `recorded_build_instructions`, each with the reason the trait
/// default is its answer: file, type, reason. Each keeps no committed
/// session store, so there is no committed read to forward to. Never add an
/// entry to silence the guard: a wrapper over a service that keeps committed
/// sessions forwards the read.
const NO_COMMITTED_SECTIONS_READ: &[(&str, &str, &str)] = &[
    (
        "crates/meerkat-mob/src/runtime/session_service.rs",
        "EphemeralSessionService",
        "keeps its sessions in memory and has no committed store: the trait default answers \
         from the live session",
    ),
    (
        "crates/meerkat-mob-mcp/src/lib.rs",
        "LocalSessionService",
        "keeps its sessions in memory and no session documents: no committed store, so every \
         session answers not known",
    ),
    (
        "crates/meerkat-cli/src/main.rs",
        "RunMobSessionService",
        "wraps the in-memory service, which has no committed store, and forwards both persisted \
         loads the trait default derives from; constructed in the CLI's tests only",
    ),
];

/// Which background jobs an archived session left not ended: a provided
/// method of meerkat-mob's `MobSessionService`. A retirement asks it for the
/// journal row it records.
const ARCHIVED_WORK_READ: &str = "archived_session_background_work_not_ended";

/// What an impl's own `archived_session_background_work_not_ended` calls to
/// count as an answer: the same read of the service it wraps (a forward), or
/// the persistent service's own read of that name.
const ARCHIVED_WORK_SOURCES: &[&str] = &["archived_session_background_work_not_ended("];

/// The production `MobSessionService` impls of Core and Connect that do not
/// define `archived_session_background_work_not_ended`, each with the reason
/// the trait default ("not known") is its answer: file, type, reason. Each
/// keeps its sessions in memory only, so it has no stored session that a
/// builder could list jobs for. Never add an entry to silence the guard: a
/// wrapper over the persistent service forwards the call, or every
/// retirement behind it records its jobs as not known.
const NO_ARCHIVED_WORK_READ: &[(&str, &str, &str)] = &[
    (
        "crates/meerkat-mob/src/runtime/session_service.rs",
        "EphemeralSessionService",
        "keeps its sessions in memory only: no stored session a builder could list jobs for",
    ),
    (
        "crates/meerkat-mob-mcp/src/lib.rs",
        "LocalSessionService",
        "keeps its sessions in memory only and builds no agent: it has no job store to list",
    ),
    (
        "crates/meerkat-cli/src/main.rs",
        "RunMobSessionService",
        "wraps the in-memory service, which has no stored session a builder could list jobs \
         for; constructed in the CLI's tests only, no production path builds a mob on it",
    ),
];

/// The read of the removed session actors a service still retains, a
/// provided method of meerkat-mob's `MobSessionService`. Its default answers
/// "cannot say", and a mob over a service that cannot say is never observed
/// idle.
const REMOVED_EXITS_READ: &str = "removed_actor_exits_read";

/// The production `MobSessionService` impls of Core and Connect that do not
/// define `removed_actor_exits_read`, each with the reason "cannot say" is
/// its answer: file, type, reason. Never add an entry to silence the guard:
/// a wrapper forwards the read to the service it wraps, and a service that
/// keeps no session actor task answers the empty read.
const NO_REMOVED_EXITS_READ: &[(&str, &str, &str)] = &[];

/// Source files in a `src` tree that hold test fixtures, not shipped code:
/// the file, the file that declares its module, and that declaration, which
/// compiles the module only for tests.
const TEST_SUPPORT_MODULES: &[(&str, &str, &str)] = &[(
    "crates/meerkat-mob/src/runtime/member_status_test_support.rs",
    "crates/meerkat-mob/src/runtime/mod.rs",
    "#[cfg(any(test, feature = \"test-support\"))]\nmod member_status_test_support;",
)];

/// One `MobSessionService` impl in scanned code.
#[derive(Debug, PartialEq, Eq)]
struct SessionServiceImpl {
    /// The type the impl is for, without its path and generics (`$name` for
    /// the type a macro writes the impl for).
    target: String,
    /// Whether the impl defines `recorded_build_instructions` with a body
    /// that calls one of `RECORDED_SECTIONS_SOURCES`, or names it in its
    /// `forward(..)` list.
    answers_recorded_sections: bool,
    /// Whether the impl defines `archived_session_background_work_not_ended`
    /// with a body that calls one of `ARCHIVED_WORK_SOURCES`, or names it in
    /// its `forward(..)` list.
    answers_archived_work: bool,
    /// Whether the impl defines `removed_actor_exits_read` at all, or names
    /// it in its `forward(..)` list.
    defines_removed_exits_read: bool,
}

/// Every `impl .. MobSessionService for <type>` in `code` (comments and
/// literals blanked). `Err` holds the text around a `MobSessionService for`
/// that is not an impl header this scan can read: the guard fails on it
/// instead of leaving an impl unchecked.
///
/// An impl may be a `whichever` partial impl block: the
/// `#[whichever::dispatch(forward(..))]` attribute on it writes each method
/// its `forward(..)` list names as a call of the same method on the service
/// the impl wraps. A read the list names is a forward, so it is answered.
fn mob_session_service_impls(code: &str) -> Result<Vec<SessionServiceImpl>, String> {
    const TRAIT: &str = "MobSessionService";
    let mut impls = Vec::new();
    for (at, _) in code.match_indices(TRAIT) {
        let after = &code[at + TRAIT.len()..];
        if code[..at].ends_with(is_identifier_char) || after.starts_with(is_identifier_char) {
            continue;
        }
        // `impl[<..>] [path::]MobSessionService for <type> [where ..] {`
        let Some(header) = after
            .trim_start()
            .strip_prefix("for")
            .filter(|rest| rest.starts_with(char::is_whitespace))
        else {
            continue;
        };
        let unreadable = || {
            let start = code[..at].rfind('\n').map_or(0, |newline| newline + 1);
            let end = code[at..]
                .find('\n')
                .map_or(code.len(), |newline| at + newline);
            code[start..end].trim().to_string()
        };
        // The word before the trait, past any path to it and the generics
        // of an `impl<..>` (a `->` in a bound closes nothing).
        let mut before = code[..at].trim_end();
        while let Some(path) = before.strip_suffix("::") {
            before = path
                .trim_end()
                .trim_end_matches(is_identifier_char)
                .trim_end();
        }
        if before.ends_with('>') {
            let mut depth = 0usize;
            for (index, character) in before.char_indices().rev() {
                match character {
                    '>' if !before[..index].ends_with('-') => depth += 1,
                    '<' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            before = before[..index].trim_end();
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        if &before[before.trim_end_matches(is_identifier_char).len()..] != "impl" {
            return Err(unreadable());
        }
        let (Some(open), Some(body)) = (header.find('{'), block_after(code, at)) else {
            return Err(unreadable());
        };
        let target: String = header[..open]
            .split_whitespace()
            .take_while(|word| *word != "where")
            .collect();
        let target = target.split('<').next().unwrap_or_default();
        let target = target.rsplit("::").next().unwrap_or_default();
        if target.is_empty() {
            return Err(unreadable());
        }
        let forwarded = forwarded_by_list(&attributes_before(code, before.len() - "impl".len()));
        let listed = |method: &str| forwarded.iter().any(|name| name == method);
        impls.push(SessionServiceImpl {
            target: target.to_string(),
            answers_recorded_sections: listed(RECORDED_SECTIONS_READ)
                || answers_read(body, RECORDED_SECTIONS_READ, RECORDED_SECTIONS_SOURCES),
            answers_archived_work: listed(ARCHIVED_WORK_READ)
                || answers_read(body, ARCHIVED_WORK_READ, ARCHIVED_WORK_SOURCES),
            defines_removed_exits_read: listed(REMOVED_EXITS_READ)
                || defines_method(body, REMOVED_EXITS_READ),
        });
    }
    Ok(impls)
}

/// The entries of the `forward(..)` list of a `#[whichever::dispatch(..)]`
/// attribute among `attributes` (as `attributes_before` gives them, without
/// whitespace): the methods the block forwards as they are.
fn forwarded_by_list(attributes: &[String]) -> Vec<String> {
    const LIST: &str = "forward(";
    let mut names = Vec::new();
    for attribute in attributes {
        let Some(options) = attribute
            .strip_prefix("#[")
            .map(|rest| rest.trim_start_matches("::"))
            .and_then(|rest| rest.strip_prefix("whichever::dispatch("))
        else {
            continue;
        };
        for (at, _) in options.match_indices(LIST) {
            // An option of its own, not the tail of a longer name.
            if at > 0 && !options[..at].ends_with(',') {
                continue;
            }
            let list = &options[at + LIST.len()..];
            let Some(end) = list.find(')') else {
                continue;
            };
            names.extend(
                list[..end]
                    .split(',')
                    .filter(|name| !name.is_empty())
                    .map(str::to_string),
            );
        }
    }
    names
}

/// Whether the body of a `MobSessionService` impl defines the method `read`
/// and that method calls one of `sources`.
fn answers_read(impl_body: &str, read: &str, sources: &[&str]) -> bool {
    impl_body.match_indices(read).any(|(at, _)| {
        let before = impl_body[..at].trim_end();
        let keyword = &before[before.trim_end_matches(is_identifier_char).len()..];
        let after = &impl_body[at + read.len()..];
        if keyword != "fn" || before.len() == at || after.starts_with(is_identifier_char) {
            return false;
        }
        block_after(impl_body, at).is_some_and(|method| {
            let method = compact(method);
            sources.iter().any(|source| method.contains(source))
        })
    })
}

/// Every production `MobSessionService` impl of Core and Connect, by file
/// and target type: the shipped sources of both, test fixtures left out.
fn production_session_service_impls() -> Vec<(String, SessionServiceImpl)> {
    const CONNECT_ROOT: &str = "connect";
    let root = repo_root();
    for (file, declared_in, declaration) in TEST_SUPPORT_MODULES {
        let path = root.join(declared_in);
        let parent = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        assert!(
            parent.contains(declaration),
            "{file} is skipped as a test fixture, so {declared_in} must compile its module \
             only for tests: {declaration:?}"
        );
    }
    let mut paths = walk_rust_sources(&root);
    paths.extend(rust_sources_under(&root.join(CONNECT_ROOT)));
    let mut found = Vec::new();
    let (mut core, mut connect) = (0usize, 0usize);
    for path in paths {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let relative = relative.trim_start_matches("./").to_string();
        let in_product = relative
            .strip_prefix(CONNECT_ROOT)
            .and_then(|rest| rest.strip_prefix('/'));
        if !is_shipped_source(in_product.unwrap_or(relative.as_str()))
            || TEST_SUPPORT_MODULES
                .iter()
                .any(|(file, _, _)| *file == relative)
        {
            continue;
        }
        if in_product.is_some() {
            connect += 1;
        } else {
            core += 1;
        }
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let impls = mob_session_service_impls(&shipped_code(&source)).unwrap_or_else(|header| {
            panic!(
                "{relative}: `MobSessionService for` in a form this scan cannot read as an \
                 impl header, so the impl would go unchecked: {header}"
            )
        });
        found.extend(
            impls
                .into_iter()
                .map(|implementation| (relative.clone(), implementation)),
        );
    }
    assert!(
        core > 100 && connect > 0,
        "the shipped sources were not found under {} ({core} Core files, {connect} Connect \
         files)",
        root.display()
    );
    found
}

/// Whether the body of an impl defines a method named `name` (`fn name`,
/// not a call of it and not a longer name).
fn defines_method(impl_body: &str, name: &str) -> bool {
    impl_body.match_indices(name).any(|(at, _)| {
        let before = impl_body[..at].trim_end();
        let keyword = &before[before.trim_end_matches(is_identifier_char).len()..];
        let after = &impl_body[at + name.len()..];
        keyword == "fn" && before.len() != at && !after.starts_with(is_identifier_char)
    })
}

/// Every `.rs` file under `dir`, skipping build output and VCS metadata.
fn rust_sources_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                if !matches!(name.as_ref(), "target" | ".git" | "node_modules" | "dist") {
                    pending.push(entry.path());
                }
            } else if name.ends_with(".rs") {
                out.push(entry.path());
            }
        }
    }
    out
}

/// Every production `MobSessionService` impl of Core and Connect answers the
/// recorded build sections read itself: its `recorded_build_instructions`
/// forwards to the service it wraps or reads the committed build state, or
/// the impl is listed in `NO_COMMITTED_SECTIONS_READ` with the reason it has
/// no committed read. The method is provided, so an impl without it
/// compiles and answers the trait default: that loads the session's
/// transcript for every read, and answers "not known" for a session whose
/// record exists when the impl forwards neither persisted load. A listed
/// impl that is gone, or that answers the read now, fails too. Meta's impls
/// are checked for every trait method by
/// `meta/scripts/verify-session-service-decorators.py`.
#[test]
fn every_mob_session_service_impl_answers_the_recorded_sections_read() {
    let mut found: BTreeMap<(String, String), bool> = BTreeMap::new();
    let mut exits_read: BTreeMap<(String, String), bool> = BTreeMap::new();
    for (relative, implementation) in production_session_service_impls() {
        *exits_read
            .entry((relative.clone(), implementation.target.clone()))
            .or_insert(true) &= implementation.defines_removed_exits_read;
        *found
            .entry((relative, implementation.target))
            .or_insert(true) &= implementation.answers_recorded_sections;
    }

    let listed: BTreeMap<(String, String), &str> = NO_COMMITTED_SECTIONS_READ
        .iter()
        .map(|(file, target, reason)| (((*file).to_string(), (*target).to_string()), *reason))
        .collect();
    assert!(
        listed.len() == NO_COMMITTED_SECTIONS_READ.len()
            && listed.values().all(|reason| !reason.trim().is_empty()),
        "every NO_COMMITTED_SECTIONS_READ entry is listed once, with its reason"
    );
    let unanswered: Vec<String> = found
        .iter()
        .filter(|(site, answers)| !**answers && !listed.contains_key(*site))
        .map(|((file, target), _)| format!("{target} ({file})"))
        .collect();
    assert!(
        unanswered.is_empty(),
        "these MobSessionService impls do not answer `{RECORDED_SECTIONS_READ}`: {unanswered:?}. \
         The method is provided, so the impl compiles and answers the trait default, which \
         loads the session's transcript for every read and answers \"not known\" when the \
         impl forwards neither persisted load. Forward it to the service the impl wraps \
         (or read the committed build state); list an impl in NO_COMMITTED_SECTIONS_READ \
         only when it keeps no committed session store"
    );
    let stale: Vec<String> = listed
        .keys()
        .filter(|site| found.get(*site) != Some(&false))
        .map(|(file, target)| format!("{target} ({file})"))
        .collect();
    assert!(
        stale.is_empty(),
        "NO_COMMITTED_SECTIONS_READ lists impls that are gone or that answer the read now: \
         {stale:?}"
    );
    // The scan is not passing on nothing: the service that owns the
    // committed read and Core's two wrappers of it are found answering.
    for (file, target) in [
        (
            "crates/meerkat-mob/src/runtime/session_service.rs",
            "PersistentSessionService",
        ),
        (
            "crates/meerkat-rpc/src/session_runtime.rs",
            "RpcMobSessionService",
        ),
        (
            "crates/meerkat-cli/src/mob_cli_session_service.rs",
            "MobCliSessionService",
        ),
    ] {
        assert_eq!(
            found.get(&(file.to_string(), target.to_string())),
            Some(&true),
            "the scan finds `impl MobSessionService for {target}` in {file} answering \
             `{RECORDED_SECTIONS_READ}`: {found:?}"
        );
    }

    // The same impls, held to the read of the removed session actors a
    // service still retains.
    let no_exits_read: BTreeMap<(String, String), &str> = NO_REMOVED_EXITS_READ
        .iter()
        .map(|(file, target, reason)| (((*file).to_string(), (*target).to_string()), *reason))
        .collect();
    assert!(
        no_exits_read.len() == NO_REMOVED_EXITS_READ.len()
            && no_exits_read
                .values()
                .all(|reason| !reason.trim().is_empty()),
        "every NO_REMOVED_EXITS_READ entry is listed once, with its reason"
    );
    let silent: Vec<String> = exits_read
        .iter()
        .filter(|(site, defines)| !**defines && !no_exits_read.contains_key(*site))
        .map(|((file, target), _)| format!("{target} ({file})"))
        .collect();
    assert!(
        silent.is_empty(),
        "these MobSessionService impls do not define `{REMOVED_EXITS_READ}`: {silent:?}. The \
         method is provided, so the impl compiles and answers the trait default, \"cannot \
         say\", and a mob over that service is never observed idle. Forward it to the service \
         the impl wraps; a service that keeps no session actor task answers the empty read"
    );
    let stale_exits: Vec<String> = no_exits_read
        .keys()
        .filter(|site| exits_read.get(*site) != Some(&false))
        .map(|(file, target)| format!("{target} ({file})"))
        .collect();
    assert!(
        stale_exits.is_empty(),
        "NO_REMOVED_EXITS_READ lists impls that are gone or that define the read now: \
         {stale_exits:?}"
    );
    // Not passing on nothing: the two base services, the three wrappers of
    // them and the in-memory service are found defining the read.
    for (file, target) in [
        (
            "crates/meerkat-mob/src/runtime/session_service.rs",
            "EphemeralSessionService",
        ),
        (
            "crates/meerkat-mob/src/runtime/session_service.rs",
            "PersistentSessionService",
        ),
        (
            "crates/meerkat-rpc/src/session_runtime.rs",
            "RpcMobSessionService",
        ),
        ("crates/meerkat-cli/src/main.rs", "RunMobSessionService"),
        (
            "crates/meerkat-cli/src/mob_cli_session_service.rs",
            "MobCliSessionService",
        ),
        ("crates/meerkat-mob-mcp/src/lib.rs", "LocalSessionService"),
    ] {
        assert_eq!(
            exits_read.get(&(file.to_string(), target.to_string())),
            Some(&true),
            "the scan finds `impl MobSessionService for {target}` in {file} defining \
             `{REMOVED_EXITS_READ}`: {exits_read:?}"
        );
    }
}

/// Every production `MobSessionService` impl of Core and Connect answers
/// itself which jobs an archived session left not ended: its
/// `archived_session_background_work_not_ended` forwards to the service it
/// wraps (or is the persistent service's own), or the impl is listed in
/// `NO_ARCHIVED_WORK_READ` with the reason it has no stored session a builder
/// could list jobs for. The
/// method is provided, so an impl without it compiles and answers the trait
/// default, "not known": every member retired behind such a wrapper then has
/// a journal row that names no job, whatever its session left. A listed impl
/// that is gone, or that answers the read now, fails too. Meta's impls are
/// checked for every trait method by
/// `meta/scripts/verify-session-service-decorators.py`.
#[test]
fn every_mob_session_service_impl_answers_the_archived_work_read() {
    let mut found: BTreeMap<(String, String), bool> = BTreeMap::new();
    for (relative, implementation) in production_session_service_impls() {
        *found
            .entry((relative, implementation.target))
            .or_insert(true) &= implementation.answers_archived_work;
    }
    let listed: BTreeMap<(String, String), &str> = NO_ARCHIVED_WORK_READ
        .iter()
        .map(|(file, target, reason)| (((*file).to_string(), (*target).to_string()), *reason))
        .collect();
    assert!(
        listed.len() == NO_ARCHIVED_WORK_READ.len()
            && listed.values().all(|reason| !reason.trim().is_empty()),
        "every NO_ARCHIVED_WORK_READ entry is listed once, with its reason"
    );
    let unanswered: Vec<String> = found
        .iter()
        .filter(|(site, answers)| !**answers && !listed.contains_key(*site))
        .map(|((file, target), _)| format!("{target} ({file})"))
        .collect();
    assert!(
        unanswered.is_empty(),
        "these MobSessionService impls do not answer `{ARCHIVED_WORK_READ}`: {unanswered:?}. \
         The method is provided, so the impl compiles and answers the trait default, \"not \
         known\": a member retired behind it has a journal row that names no job. Forward it \
         to the service the impl wraps; list an impl in NO_ARCHIVED_WORK_READ only when it \
         keeps no stored session a builder could list jobs for"
    );
    let stale: Vec<String> = listed
        .keys()
        .filter(|site| found.get(*site) != Some(&false))
        .map(|(file, target)| format!("{target} ({file})"))
        .collect();
    assert!(
        stale.is_empty(),
        "NO_ARCHIVED_WORK_READ lists impls that are gone or that answer the read now: {stale:?}"
    );
    // The scan is not passing on nothing: the service that owns the read
    // and Core's two wrappers of it are found answering.
    for (file, target) in [
        (
            "crates/meerkat-mob/src/runtime/session_service.rs",
            "PersistentSessionService",
        ),
        (
            "crates/meerkat-rpc/src/session_runtime.rs",
            "RpcMobSessionService",
        ),
        (
            "crates/meerkat-cli/src/mob_cli_session_service.rs",
            "MobCliSessionService",
        ),
    ] {
        assert_eq!(
            found.get(&(file.to_string(), target.to_string())),
            Some(&true),
            "the scan finds `impl MobSessionService for {target}` in {file} answering \
             `{ARCHIVED_WORK_READ}`: {found:?}"
        );
    }
}

/// The impl scan reads every form of an impl header (a path to the trait,
/// generics with a where clause, a macro's type), tells an impl that
/// forwards or reads the committed build state from one that omits the
/// method or answers it from nothing, reads the `forward(..)` list of a
/// `whichever` block, and skips comments, literals, test modules and other
/// mentions of the trait.
#[test]
fn the_session_service_scan_reads_every_impl_form() {
    let source = r#"
impl MobSessionService for Forwarding {
    async fn recorded_build_instructions(&self, id: &SessionId) -> Sections {
        self.inner.recorded_build_instructions(id).await
    }
    async fn archived_session_background_work_not_ended(&self, id: &SessionId) -> Jobs {
        self.inner.archived_session_background_work_not_ended(id).await
    }
}
impl meerkat_mob::MobSessionService for Forgetful {
    async fn load_persisted_session(&self, id: &SessionId) -> Loaded { self.inner.load_persisted_session(id).await }
}
impl<B: Fn() -> u8 + Send> MobSessionService for meerkat_session::Committed<B>
where
    B: Sync,
{
    async fn recorded_build_instructions(&self, id: &SessionId) -> Sections {
        Ok(self
            .load_authoritative_session_build_state(id)
            .await?
            .and_then(|state| state.additional_instructions))
    }
}
macro_rules! delegate {
    ($wrapper:ident) => {
        impl crate::MobSessionService for $wrapper {
            async fn recorded_build_instructions(&self, id: &SessionId) -> Sections {
                <Inner as MobSessionService>::recorded_build_instructions(&self.inner, id).await
            }
        }
    };
}
impl MobSessionService for Hollow {
    async fn recorded_build_instructions(&self, _id: &SessionId) -> Sections { Ok(None) }
    async fn archived_session_background_work_not_ended(&self, _id: &SessionId) -> Jobs { Ok(None) }
}
#[whichever::dispatch(forward(
    // Not archived_session_background_work_not_ended, a comment.
    recorded_build_instructions,
    removed_actor_exits_read,
))]
#[async_trait::async_trait]
impl meerkat_mob::MobSessionService for Listed {
    fn supports_persistent_sessions(&self) -> bool { true }
}
#[whichever::dispatch]
impl MobSessionService for Unlisted {}
// impl MobSessionService for InAComment {}
fn mentions(service: impl MobSessionService, other: &dyn MobSessionService) {
    let _ = "impl MobSessionService for InALiteral {}";
}
#[cfg(test)]
mod tests {
    impl MobSessionService for TestDouble {}
}
"#;
    let found: Vec<(String, bool, bool, bool)> = mob_session_service_impls(&shipped_code(source))
        .expect("every header is readable")
        .into_iter()
        .map(|found| {
            (
                found.target,
                found.answers_recorded_sections,
                found.answers_archived_work,
                found.defines_removed_exits_read,
            )
        })
        .collect();
    // A `whichever` block answers the reads its `forward(..)` list names,
    // and only those.
    assert_eq!(
        found,
        [
            ("Forwarding".to_string(), true, true, false),
            ("Forgetful".to_string(), false, false, false),
            ("Committed".to_string(), true, false, false),
            ("$wrapper".to_string(), true, false, false),
            ("Hollow".to_string(), false, false, false),
            ("Listed".to_string(), true, false, true),
            ("Unlisted".to_string(), false, false, false),
        ]
    );
    assert_eq!(
        mob_session_service_impls("fn build() -> Box<dyn MobSessionService for Odd> {}"),
        Err("fn build() -> Box<dyn MobSessionService for Odd> {}".to_string()),
        "a `MobSessionService for` that is no impl header is reported, not skipped"
    );
    // A definition of the exits read is found; a call of it, a longer name
    // and a mention are not.
    assert!(defines_method(
        "fn removed_actor_exits_read(&self) -> Option<Read> { self.inner.removed_actor_exits_read() }",
        REMOVED_EXITS_READ
    ));
    assert!(!defines_method(
        "fn other(&self) { let _ = self.inner.removed_actor_exits_read(); }",
        REMOVED_EXITS_READ
    ));
    assert!(!defines_method(
        "fn removed_actor_exits_read_twice(&self) {}",
        REMOVED_EXITS_READ
    ));
}

/// Expressions that compose the agent-facing schedule tools over a schedule
/// service.
const SCHEDULE_TOOL_COMPOSITIONS: &[&str] = &[
    "ScheduleToolDispatcher::new(",
    "ScheduleToolSurface::new(",
    "wire_schedule_tools(",
];

/// The call that attaches a host's judge of its agents' schedule writes to
/// the schedule service the tools write through.
const SCHEDULE_WRITE_JUDGE_ATTACH: &str = "attach_write_judge(";

/// The crate that defines the schedule tools: its own constructions are the
/// tools' definitions, not a host's composition, and are checked by
/// [`SCHEDULE_TOOL_CALLS`].
const SCHEDULE_TOOLS_CRATE: &str = "crates/meerkat-schedule/";

/// Every shipped file of Core, Meta and Connect that composes the schedule
/// tools for agents. Each attaches a write judge in the same file.
const SCHEDULE_TOOL_HOSTS: &[&str] = &[
    "crates/meerkat-cli/src/main.rs",
    "crates/meerkat-cli/src/mob_host.rs",
    "crates/meerkat-mcp-server/src/lib.rs",
    "crates/meerkat-rest/src/lib.rs",
    "crates/meerkat-rpc/src/session_runtime.rs",
    "meta/crates/meerkat-meta/src/schedule_wiring.rs",
];

/// Inside the schedule tools' crate: each shipped file that runs a schedule
/// tool call, how many times it does, and how many of those runs put the
/// call to the write judge first. The one run that does not is the host's
/// own wire call (`handle_schedule_tools_call`), which belongs to no
/// session's turn.
const SCHEDULE_TOOL_CALLS: &[(&str, usize, usize)] = &[
    ("crates/meerkat-schedule/src/tool_surface.rs", 1, 1),
    ("crates/meerkat-schedule/src/tools.rs", 2, 1),
];

/// The run of a schedule tool call, and the judge's question before it.
const SCHEDULE_TOOL_CALL: &str = "run_schedule_tools_call(";
const SCHEDULE_WRITE_JUDGED: &str = "refuse_write_out_of_reach(";

/// How often `code` uses `expression`, a path or call that ends in `(`: not
/// as the tail of a longer name, and not where it is defined.
fn uses_of(code: &str, expression: &str) -> usize {
    code.match_indices(expression)
        .filter(|(at, _)| {
            let before = &code[..*at];
            !before.chars().next_back().is_some_and(is_identifier_char)
                && !before.trim_end().ends_with("fn")
        })
        .count()
}

/// Every shipped file under `root` of Core and of the products `products`,
/// by repository path, with its shipped code.
fn shipped_files(root: &Path, products: &[&str]) -> Vec<(String, String)> {
    let mut paths = walk_rust_sources(root);
    for product in products {
        paths.extend(rust_sources_under(&root.join(product)));
    }
    let mut files = Vec::new();
    for path in paths {
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let relative = relative.trim_start_matches("./").to_string();
        let in_product = products.iter().find_map(|product| {
            relative
                .strip_prefix(product)
                .and_then(|rest| rest.strip_prefix('/'))
        });
        if !is_shipped_source(in_product.unwrap_or(relative.as_str())) {
            continue;
        }
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        files.push((relative, shipped_code(&source)));
    }
    files
}

/// Every composition that hands agents the schedule tools attaches a write
/// judge: a member's schedule create or update is judged as its own message
/// to the member the target names only where the host attached a judge to
/// the schedule service, so a host that composes the tools without one lets
/// any agent that holds them schedule for any member. A shipped file of
/// Core, Meta or Connect that composes the tools is listed in
/// `SCHEDULE_TOOL_HOSTS` and attaches a judge itself; a listed file that no
/// longer composes them fails too. Inside the tools' own crate, every run of
/// a schedule tool call but the host's own wire call puts the call to the
/// judge first (`SCHEDULE_TOOL_CALLS`).
#[test]
fn every_composition_of_the_schedule_tools_attaches_a_write_judge() {
    let root = repo_root();
    let files = shipped_files(&root, &["meta", "connect"]);
    assert!(
        files.len() > 100,
        "the shipped sources were not found under {} ({} files)",
        root.display(),
        files.len()
    );

    let mut hosts: BTreeMap<&str, bool> = BTreeMap::new();
    let mut calls: Vec<(&str, usize, usize)> = Vec::new();
    for (relative, code) in &files {
        if relative.starts_with(SCHEDULE_TOOLS_CRATE) {
            let runs = uses_of(code, SCHEDULE_TOOL_CALL);
            if runs > 0 {
                calls.push((
                    relative.as_str(),
                    runs,
                    uses_of(code, SCHEDULE_WRITE_JUDGED),
                ));
            }
            continue;
        }
        if SCHEDULE_TOOL_COMPOSITIONS
            .iter()
            .any(|expression| uses_of(code, expression) > 0)
        {
            hosts.insert(
                relative.as_str(),
                code.contains(SCHEDULE_WRITE_JUDGE_ATTACH),
            );
        }
    }

    let unlisted: Vec<&str> = hosts
        .keys()
        .filter(|file| !SCHEDULE_TOOL_HOSTS.contains(*file))
        .copied()
        .collect();
    assert!(
        unlisted.is_empty(),
        "these shipped files compose the schedule tools and are not in SCHEDULE_TOOL_HOSTS: \
         {unlisted:?}. A host that hands agents the tools attaches a write judge to the \
         schedule service (`ScheduleService::attach_write_judge`) and is listed"
    );
    let gone: Vec<&str> = SCHEDULE_TOOL_HOSTS
        .iter()
        .filter(|file| !hosts.contains_key(*file))
        .copied()
        .collect();
    assert!(
        gone.is_empty(),
        "SCHEDULE_TOOL_HOSTS lists files that no longer compose the schedule tools: {gone:?}"
    );
    let unjudged: Vec<&str> = hosts
        .iter()
        .filter(|(_, attaches)| !**attaches)
        .map(|(file, _)| *file)
        .collect();
    assert!(
        unjudged.is_empty(),
        "these shipped files compose the schedule tools and attach no write judge: \
         {unjudged:?}. An agent that holds the tools there could schedule for any member"
    );

    calls.sort_unstable();
    assert_eq!(
        calls, SCHEDULE_TOOL_CALLS,
        "the runs of a schedule tool call in the tools' crate (file, runs, runs judged first) \
         differ from SCHEDULE_TOOL_CALLS: a dispatcher that runs a call puts it to the write \
         judge first (`refuse_write_out_of_reach`)"
    );
}

/// The composition scan counts a use, not a longer name that ends in the
/// expression, a definition, a comment, a literal or test code.
#[test]
fn the_schedule_tool_scan_counts_uses_only() {
    let source = r#"
fn host() { let tools = ScheduleToolDispatcher::new(service.clone()); }
fn wrapped() { let tools = CurrentSessionScheduleToolDispatcher::new(tools, session); }
fn run_schedule_tools_call() {}
fn runs() { run_schedule_tools_call(); crate::tools::run_schedule_tools_call(); }
// ScheduleToolDispatcher::new(in_a_comment)
fn literal() { let _ = "ScheduleToolDispatcher::new("; }
#[cfg(test)]
mod tests {
    fn fixture() { let tools = ScheduleToolDispatcher::new(service); }
}
"#;
    let code = shipped_code(source);
    assert_eq!(uses_of(&code, "ScheduleToolDispatcher::new("), 1);
    assert_eq!(uses_of(&code, SCHEDULE_TOOL_CALL), 2);
}

/// The file and name of meerkat-runtime's reconfigure host trait.
const RECONFIGURE_HOST_TRAIT: (&str, &str) = (
    "crates/meerkat-runtime/src/meerkat_machine_types.rs",
    "SessionLlmReconfigureHost",
);

/// The file and name of the facade's private host that keeps an earlier host
/// and hands each call to the one whose service holds the session.
const ROUTED_RECONFIGURE_HOST: (&str, &str) = (
    "crates/meerkat/src/session_runtime/llm_reconfigure.rs",
    "SessionRoutedLlmReconfigureHost",
);

/// What a method of the routed host calls to hand its call to the host whose
/// service holds the session.
const ROUTED_HOST_ASKS_HOLDER: &str = "ask_holder!(";

/// The methods of the reconfigure host trait that name no session, so the
/// routed host cannot hand them to a holder: it forwards them without
/// `ROUTED_HOST_ASKS_HOLDER`. Every other method asks the holder. Never add a
/// method that names a session: one forwarded past the holder reaches a host
/// whose service does not hold the session.
const ROUTED_HOST_SESSIONLESS: &[&str] = &["resolve_target_session_llm_identity"];

/// The methods a trait or impl body (comments and literals blanked) defines
/// itself, in order: each name with its own body, `None` for a declaration
/// without one. A function nested in a method's body is not one of them.
fn methods_of(body: &str) -> Vec<(&str, Option<&str>)> {
    let bytes = body.as_bytes();
    let mut methods = Vec::new();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b'f' if depth == 0
                && body[index..].starts_with("fn")
                && !body[..index].ends_with(is_identifier_char)
                && body[index + 2..].starts_with(char::is_whitespace) =>
            {
                let rest = body[index + 2..].trim_start();
                let name_len = rest.len() - rest.trim_start_matches(is_identifier_char).len();
                let after_name = body.len() - rest.len() + name_len;
                let method_body = body[after_name..]
                    .find(['{', ';'])
                    .map(|offset| after_name + offset)
                    .filter(|&at| bytes[at] == b'{')
                    .and_then(|at| block_after(body, at));
                methods.push((&rest[..name_len], method_body));
                index = after_name;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    methods
}

/// What keeps `impl <trait_name> for <impl_type>` in `impl_code` from
/// forwarding every method of `trait <trait_name>` in `trait_code` to the
/// holder (both with comments and literals blanked): a method of the trait
/// the impl does not define; one whose body does not call the method of the
/// same name on another value; one whose body calls it without `asks_holder`,
/// unless `sessionless` names the method. An entry of `sessionless` that is
/// no method of the trait is a gap too. `Err` says the trait or the impl was
/// not found.
fn forwarding_gaps(
    trait_code: &str,
    trait_name: &str,
    impl_code: &str,
    impl_type: &str,
    asks_holder: &str,
    sessionless: &[&str],
) -> Result<Vec<String>, String> {
    let header = |code: &str, text: &str| {
        code.match_indices(text).map(|(at, _)| at).find(|&at| {
            !code[..at].ends_with(is_identifier_char)
                && !code[at + text.len()..].starts_with(is_identifier_char)
        })
    };
    let trait_header = format!("trait {trait_name}");
    let declared = header(trait_code, &trait_header)
        .and_then(|at| block_after(trait_code, at))
        .ok_or_else(|| format!("no `{trait_header}` with a body"))?;
    let impl_header = format!("{trait_name} for {impl_type}");
    let defined = header(impl_code, &impl_header)
        .and_then(|at| block_after(impl_code, at))
        .ok_or_else(|| format!("no `impl {impl_header}` with a body"))?;
    let declared = methods_of(declared);
    if declared.is_empty() {
        return Err(format!(
            "`{trait_header}` declares no method this scan reads"
        ));
    }
    let defined: BTreeMap<&str, Option<&str>> = methods_of(defined).into_iter().collect();
    let mut gaps: Vec<String> = sessionless
        .iter()
        .filter(|listed| !declared.iter().any(|(name, _)| *name == **listed))
        .map(|listed| format!("{listed}: listed as naming no session, but no method of the trait"))
        .collect();
    gaps.extend(declared.into_iter().filter_map(|(name, _)| {
        let Some(body) = defined.get(name) else {
            return Some(format!(
                "{name}: not defined, so it takes the trait default"
            ));
        };
        let body = body.map(compact).unwrap_or_default();
        let call = format!(".{name}(");
        if !body.contains(&call) {
            return Some(format!("{name}: defined, but its body calls no `{call}`"));
        }
        (!sessionless.contains(&name) && !body.contains(asks_holder)).then(|| {
            format!(
                "{name}: calls `{call}` without `{asks_holder}`, so not on the session's holder"
            )
        })
    }));
    Ok(gaps)
}

/// The facade's routed reconfigure host hands every method of
/// meerkat-runtime's `SessionLlmReconfigureHost` to the host whose service
/// holds the session, the provided ones too. It stands in the machine's one
/// host slot in front of the host of each service composed over that
/// machine. A provided method it does not define compiles and takes the
/// trait default, which passes by what the host it routes to implements for
/// that method; a method it forwards without asking for the holder reaches a
/// host whose service may not hold the session. So a method added to the
/// trait is handed to the holder there, or this fails. The one method that
/// names no session is listed in `ROUTED_HOST_SESSIONLESS`.
#[test]
fn the_routed_reconfigure_host_forwards_every_method_of_the_host_trait() {
    let root = repo_root();
    let read = |file: &str| {
        let path = root.join(file);
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        shipped_code(&source)
    };
    let (trait_file, trait_name) = RECONFIGURE_HOST_TRAIT;
    let (impl_file, impl_type) = ROUTED_RECONFIGURE_HOST;
    let gaps = forwarding_gaps(
        &read(trait_file),
        trait_name,
        &read(impl_file),
        impl_type,
        ROUTED_HOST_ASKS_HOLDER,
        ROUTED_HOST_SESSIONLESS,
    )
    .unwrap_or_else(|missing| {
        panic!("{missing}: the trait is read from {trait_file}, its impl from {impl_file}")
    });
    assert!(
        gaps.is_empty(),
        "{impl_type} ({impl_file}) does not hand every method of {trait_name} ({trait_file}) \
         to the session's holder: {gaps:#?}. Define each there with \
         `{ROUTED_HOST_ASKS_HOLDER}..)`"
    );
}

/// The forwarding scan reads required and provided methods, skips a
/// function nested in a method's body, and reports a method left to the
/// trait default, one whose body forwards nothing, one forwarded without
/// asking for the holder, and a listed exception the trait does not have.
#[test]
fn the_forwarding_scan_sees_a_method_left_to_its_default() {
    let source = r"
pub trait Host: Send + Sync {
    async fn required(&self, id: &Id) -> Result<(), Error>;
    // async fn in_a_comment(&self);
    async fn provided(&self, id: &Id) -> u8 { fn nested() {} 1 }
    async fn names_no_session(&self) -> u8 { 2 }
    async fn answered_locally(&self) -> u8 { 3 }
    async fn added_later(&self) -> u8 { 4 }
}
struct Routed;
impl Host for Routed {
    async fn required(&self, id: &Id) -> Result<(), Error> {
        ask_holder!(self, id, |host| host
            .required(id))
    }
    async fn provided(&self, id: &Id) -> u8 { self.own . provided(id).await }
    async fn names_no_session(&self) -> u8 { self.own.names_no_session().await }
    async fn answered_locally(&self) -> u8 { 3 }
}
impl Host for Other {}
";
    let code = shipped_code(source);
    let gaps = |impl_type: &str, sessionless: &[&str]| {
        forwarding_gaps(&code, "Host", &code, impl_type, "ask_holder!(", sessionless)
    };
    assert_eq!(
        gaps("Routed", &["names_no_session"]),
        Ok(vec![
            "provided: calls `.provided(` without `ask_holder!(`, so not on the session's holder"
                .to_string(),
            "answered_locally: defined, but its body calls no `.answered_locally(`".to_string(),
            "added_later: not defined, so it takes the trait default".to_string(),
        ])
    );
    assert_eq!(
        gaps("Routed", &["gone_from_the_trait"]),
        Ok(vec![
            "gone_from_the_trait: listed as naming no session, but no method of the trait"
                .to_string(),
            "provided: calls `.provided(` without `ask_holder!(`, so not on the session's holder"
                .to_string(),
            "names_no_session: calls `.names_no_session(` without `ask_holder!(`, so not on \
             the session's holder"
                .to_string(),
            "answered_locally: defined, but its body calls no `.answered_locally(`".to_string(),
            "added_later: not defined, so it takes the trait default".to_string(),
        ])
    );
    assert_eq!(
        gaps("Other", &[]),
        Ok(vec![
            "required: not defined, so it takes the trait default".to_string(),
            "provided: not defined, so it takes the trait default".to_string(),
            "names_no_session: not defined, so it takes the trait default".to_string(),
            "answered_locally: not defined, so it takes the trait default".to_string(),
            "added_later: not defined, so it takes the trait default".to_string(),
        ])
    );
    assert_eq!(
        gaps("Missing", &[]),
        Err("no `impl Host for Missing` with a body".to_string())
    );
    assert_eq!(
        forwarding_gaps(&code, "Absent", &code, "Routed", "ask_holder!(", &[]),
        Err("no `trait Absent` with a body".to_string())
    );
}
