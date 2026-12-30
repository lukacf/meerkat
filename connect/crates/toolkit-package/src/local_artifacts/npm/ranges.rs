//! Common npm dependency ranges for acquisition and offline archive checks.
//! Unknown syntax, tags, aliases and non-registry specifiers fail closed.
use semver::{Comparator, Version, VersionReq};

fn clause(text: &str) -> Option<VersionReq> {
    let words: Vec<_> = text.split_ascii_whitespace().collect();
    match words.as_slice() {
        [] => return None,
        ["*" | "x" | "X"] => return Some(VersionReq::STAR),
        [low, "-", high] => {
            return Some(VersionReq {
                comparators: vec![
                    Comparator::parse(&format!(">={low}")).ok()?,
                    Comparator::parse(&format!("<={high}")).ok()?,
                ],
            });
        }
        _ => {}
    }
    let mut comparators = Vec::new();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        let prefix = [">=", "<=", ">", "<", "=", "^", "~"]
            .into_iter()
            .find(|op| word.starts_with(op));
        let number = match prefix {
            Some(op) if word == op => words.next()?,
            Some(op) => &word[op.len()..],
            None => word,
        };
        // A bare npm 1.2.3 is exact. A partial 1.2 admits only 1.2.x.
        // Rust's default caret would silently widen either selection.
        let op = prefix.unwrap_or("=");
        let number = number.strip_prefix('v').unwrap_or(number);
        comparators.push(Comparator::parse(&format!("{op}{number}")).ok()?);
    }
    Some(VersionReq { comparators })
}

fn parse(spec: &str) -> Option<Vec<VersionReq>> {
    if spec.len() > 512 || !spec.is_ascii() || spec.bytes().any(|b| b.is_ascii_control()) {
        return None;
    }
    spec.split("||").map(clause).collect()
}

/// Validate the whole expression before requesting any dependency metadata.
pub fn valid_range(spec: &str) -> bool {
    parse(spec).is_some()
}

/// Test a concrete registry version against the same range used at acquisition.
pub fn matches(spec: &str, version: &str) -> bool {
    let (Some(clauses), Ok(version)) = (parse(spec), Version::parse(version)) else {
        return false;
    };
    clauses.iter().any(|req| req.matches(&version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_ranges_do_not_inherit_cargo_defaults() {
        for (spec, yes, no) in [
            ("1.2.3", "1.2.3", "1.2.4"),
            ("1.2", "1.2.8", "1.3.0"),
            ("1.x", "1.7.0", "2.0.0"),
            ("v1.0.0", "1.0.0", "1.1.0"),
            ("~1.2.0", "1.2.9", "1.3.0"),
            ("^0.1.2", "0.1.8", "0.2.0"),
            ("^0.0.2", "0.0.2", "0.0.3"),
            (">= 1.0.2 <2 || ^3", "3.5.0", "2.9.1"),
            ("1.2 - 2.3", "2.3.7", "2.4.0"),
            ("*", "0.0.1", "1.0.0-beta.2"),
            (">=1.0.0-rc.1 <2", "1.0.0-rc.2", "1.1.0-rc.1"),
        ] {
            assert!(valid_range(spec), "{spec}");
            assert!(matches(spec, yes), "{spec} {yes}");
            assert!(!matches(spec, no), "{spec} {no}");
        }
    }

    #[test]
    fn unsupported_alternatives_invalidate_the_whole_range() {
        for spec in [
            "",
            "latest",
            "1.0.0 || ",
            "1 || latest",
            "git+https://example.org/repo",
            "file:../package",
            "npm:other@1",
            "1,2",
            ">=1\n<2",
            "01.2.3",
            "1.x.2",
            "~",
        ] {
            assert!(!valid_range(spec), "{spec}");
            assert!(!matches(spec, "1.0.0"), "{spec}");
        }
    }
}
