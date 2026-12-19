//! Deliberately small total-domain grammar for a byte-bound generated model
//! and config. Unknown syntax is not an error: it keeps the original schedule.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DomainKind {
    Empty,
    Bool,
    Number,
    String,
    Option(Box<Self>),
    Map(Box<Self>, Box<Self>),
}

#[derive(Clone, Debug)]
pub(crate) struct TotalDomain {
    pub kind: DomainKind,
    pub nonempty: bool,
    pub bool_values: u8,
}

pub(crate) struct DomainResolver {
    definitions: BTreeMap<String, String>,
    assignments: BTreeMap<String, String>,
    pub used_recipes: BTreeMap<String, String>,
    option_constructors: bool,
}

fn identifier(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn literal_number(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>()
        .ok()
        .filter(|n| i32::try_from(*n).is_ok())
}

/// Split scalar literals without treating commas or escapes inside a string
/// as syntax. Nothing except the generated string escape vocabulary is allowed.
fn scalar_items(text: &str) -> Option<Vec<&str>> {
    let mut items = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, c) in text.char_indices() {
        if escaped {
            if !matches!(c, '\\' | '"' | 'n' | 'r' | 't' | 'f' | 'b') {
                return None;
            }
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == ',' && !quoted {
            items.push(text[start..index].trim());
            start = index + 1;
        } else if c.is_control() && quoted {
            return None;
        }
    }
    if quoted || escaped {
        return None;
    }
    items.push(text[start..].trim());
    Some(items)
}

fn scalar_kind(text: &str) -> Option<(DomainKind, u8)> {
    match text {
        "TRUE" => Some((DomainKind::Bool, 2)),
        "FALSE" => Some((DomainKind::Bool, 1)),
        _ if literal_number(text).is_some() => Some((DomainKind::Number, 0)),
        _ if text.starts_with('"') && text.ends_with('"') && text.len() >= 2 => {
            // A closing quote before the end would admit an arbitrary suffix.
            let mut escaped = false;
            for c in text[1..text.len() - 1].chars() {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    return None;
                }
            }
            (!escaped).then_some((DomainKind::String, 0))
        }
        _ => None,
    }
}

impl DomainResolver {
    pub fn new(model: &str, config: &str) -> Self {
        let lines = model.lines().collect::<Vec<_>>();
        let mut definitions = BTreeMap::new();
        for (index, line) in lines.iter().enumerate() {
            let Some((name, body)) = line.split_once(" == ") else {
                continue;
            };
            if !identifier(name)
                || lines
                    .get(index + 1)
                    .is_some_and(|next| !next.is_empty() && next.starts_with(char::is_whitespace))
            {
                continue;
            }
            definitions.insert(name.to_owned(), body.to_owned());
        }
        let mut assignments = BTreeMap::new();
        for line in config.lines() {
            let assignment = line
                .trim()
                .split_once(" <- ")
                .or_else(|| line.trim().split_once(" = "));
            if let Some((name, value)) = assignment
                && identifier(name)
            {
                assignments.insert(name.to_owned(), value.to_owned());
            }
        }
        let option_constructors = model
            .lines()
            .any(|line| line == "None == [tag |-> \"none\", value |-> \"none\"]")
            && model
                .lines()
                .any(|line| line == "Some(v) == [tag |-> \"some\", value |-> v]");
        Self {
            definitions,
            assignments,
            used_recipes: BTreeMap::new(),
            option_constructors,
        }
    }

    pub fn resolve(&mut self, domain: &str) -> Option<TotalDomain> {
        self.resolve_inner(domain.trim(), &mut BTreeSet::new())
    }

    fn resolve_inner(
        &mut self,
        domain: &str,
        visiting: &mut BTreeSet<String>,
    ) -> Option<TotalDomain> {
        if domain == "BOOLEAN" {
            return Some(TotalDomain {
                kind: DomainKind::Bool,
                nonempty: true,
                bool_values: 3,
            });
        }
        if self.option_constructors
            && let Some(inner) = domain
                .strip_prefix("{None} \\cup {Some(x) : x \\in ")
                .and_then(|text| text.strip_suffix('}'))
        {
            let inner = self.resolve_inner(inner, visiting)?;
            if matches!(inner.kind, DomainKind::Option(_) | DomainKind::Map(_, _)) {
                return None;
            }
            self.used_recipes.insert(
                "model:None".into(),
                "[tag |-> \"none\", value |-> \"none\"]".into(),
            );
            self.used_recipes.insert(
                "model:Some(v)".into(),
                "[tag |-> \"some\", value |-> v]".into(),
            );
            return Some(TotalDomain {
                kind: DomainKind::Option(Box::new(inner.kind)),
                nonempty: true,
                bool_values: 0,
            });
        }
        // Exactly the canonical empty-function plus singleton-map recipe.
        // Both independently closed scalar domains must be total, even if one
        // is empty. The outer domain is nonempty because it retains the empty
        // function. Arbitrary function/collection expressions remain refused.
        if self.option_constructors
            && let Some(body) = domain
                .strip_prefix("{[x \\in {} |-> None]} \\cup { [x \\in {k} |-> v] : k \\in ")
                .and_then(|text| text.strip_suffix(" }"))
        {
            let (key_root, value_root) = body.split_once(", v \\in ")?;
            // These names occur inside the recipe's lexical binders. Never
            // mistake a captured local for a closed model/config domain.
            if [key_root, value_root]
                .iter()
                .any(|root| !identifier(root) || matches!(*root, "x" | "k" | "v"))
            {
                return None;
            }
            let key = self.resolve_inner(key_root, visiting)?;
            let value = self.resolve_inner(value_root, visiting)?;
            if [&key.kind, &value.kind].iter().any(|kind| {
                !matches!(
                    kind,
                    DomainKind::Empty | DomainKind::Bool | DomainKind::Number | DomainKind::String
                )
            }) {
                return None;
            }
            self.used_recipes.insert(
                "model:None".into(),
                "[tag |-> \"none\", value |-> \"none\"]".into(),
            );
            return Some(TotalDomain {
                kind: DomainKind::Map(Box::new(key.kind), Box::new(value.kind)),
                nonempty: true,
                bool_values: 0,
            });
        }
        if let Some(body) = domain.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            if body.trim().is_empty() {
                return Some(TotalDomain {
                    kind: DomainKind::Empty,
                    nonempty: false,
                    bool_values: 0,
                });
            }
            let mut kind = None;
            let mut bool_values = 0;
            for item in scalar_items(body)? {
                let (item_kind, bits) = scalar_kind(item)?;
                if kind.as_ref().is_some_and(|kind| *kind != item_kind) {
                    return None;
                }
                kind = Some(item_kind);
                bool_values |= bits;
            }
            return Some(TotalDomain {
                kind: kind?,
                nonempty: true,
                bool_values,
            });
        }
        // Numeric samples and field-local string literals extend domains of their own kind.
        if let Some(body) = domain.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
            && let Some((left, right)) = body.split_once(" \\cup ")
        {
            let left = self.resolve_inner(left, visiting)?;
            let right = self.resolve_inner(right, visiting)?;
            let kind = match (left.kind, right.kind) {
                (
                    DomainKind::Empty | DomainKind::Number,
                    DomainKind::Empty | DomainKind::Number,
                ) => DomainKind::Number,
                (DomainKind::Empty | DomainKind::String, DomainKind::String) => DomainKind::String,
                _ => return None,
            };
            return Some(TotalDomain {
                kind,
                nonempty: left.nonempty || right.nonempty,
                bool_values: 0,
            });
        }
        if let Some((low, high)) = domain.split_once("..") {
            let (low, high) = (literal_number(low)?, literal_number(high)?);
            return Some(TotalDomain {
                kind: DomainKind::Number,
                nonempty: low <= high,
                bool_values: 0,
            });
        }
        if !identifier(domain) || !visiting.insert(domain.to_owned()) {
            return None;
        }
        let (namespace, body) = if let Some(body) = self.assignments.get(domain) {
            ("cfg", body.clone())
        } else {
            ("model", self.definitions.get(domain)?.clone())
        };
        let result = self.resolve_inner(&body, visiting);
        visiting.remove(domain);
        if result.is_some() {
            self.used_recipes
                .insert(format!("{namespace}:{domain}"), body);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSTRUCTORS: &str = "None == [tag |-> \"none\", value |-> \"none\"]\nSome(v) == [tag |-> \"some\", value |-> v]\n";

    #[test]
    fn total_domains_resolve_actual_aliases_and_preserve_scalar_types() {
        let model = format!(
            "{CONSTRUCTORS}Base == {{\"a..b\", \"comma,quote\\\"\"}}\nAlias == Base\nMaybe == {{None}} \\cup {{Some(x) : x \\in Alias}}\n"
        );
        let mut resolver = DomainResolver::new(
            &model,
            "CONSTANTS\n  Strings <- Alias\n  Optional <- Maybe\n",
        );
        assert_eq!(
            resolver.resolve("Strings").expect("string alias").kind,
            DomainKind::String
        );
        assert_eq!(
            resolver.resolve("Optional").expect("option alias").kind,
            DomainKind::Option(Box::new(DomainKind::String))
        );
        assert_eq!(resolver.used_recipes["cfg:Strings"], "Alias");
        assert_eq!(resolver.used_recipes["model:Alias"], "Base");
        assert_eq!(
            resolver
                .resolve("(0..2 \\cup {7})")
                .expect("numeric union")
                .kind,
            DomainKind::Number
        );
        assert_eq!(
            resolver
                .resolve("{FALSE}")
                .expect("bool membership")
                .bool_values,
            1
        );
        for domain in [r#"(Strings \cup {""})"#, r#"({} \cup {""})"#] {
            let extended = resolver.resolve(domain).expect("string union");
            assert_eq!(extended.kind, DomainKind::String);
            assert!(extended.nonempty);
        }
        assert!(!resolver.resolve("{}").expect("empty set").nonempty);
        assert!(!resolver.resolve("2..1").expect("empty range").nonempty);
        assert_eq!(
            resolver
                .resolve("{None} \\cup {Some(x) : x \\in {}}")
                .expect("option empty base")
                .kind,
            DomainKind::Option(Box::new(DomainKind::Empty))
        );
    }

    #[test]
    fn unknown_cyclic_partial_mixed_or_out_of_range_recipes_are_refused() {
        let model = format!(
            "{CONSTRUCTORS}A == B\nB == A\nPartial == {{v \\in SUBSET {{0}} : IF v = {{}} THEN TRUE ELSE [ok |-> 0].missing}}\nMulti == {{0}}\n    \\cup {{[ok |-> 0].missing}}\n"
        );
        let mut resolver =
            DomainResolver::new(&model, "CONSTANTS\n  Root <- A\n  C <- D\n  D <- C\n");
        for domain in [
            "Root",
            "C",
            "Partial",
            "Multi",
            "Unknown",
            "{0, TRUE}",
            "{\"a\", 0}",
            "(0..2 \\cup {TRUE})",
            r#"(0..2 \cup {""})"#,
            r#"({"a"} \cup {0})"#,
            r#"(Partial \cup {""})"#,
            "{2147483648}",
            "0..2147483648",
            "{[ok |-> 0].missing}",
            "{\"bad\\q\"}",
            "{None} \\cup {Some(x) : x \\in {None} \\cup {Some(x) : x \\in {0}}}",
        ] {
            assert!(
                resolver.resolve(domain).is_none(),
                "unsupported recipe {domain}"
            );
        }
        // A failed cyclic traversal must not poison a later independent proof.
        assert!(
            resolver
                .resolve("BOOLEAN")
                .expect("independent proof")
                .nonempty
        );
        for key in ["cfg:Root", "model:A", "model:B", "cfg:C", "cfg:D"] {
            assert!(
                !resolver.used_recipes.contains_key(key),
                "cyclic recipe is not a proof: {key}"
            );
        }
    }

    #[test]
    fn option_constructor_bytes_are_part_of_the_proof() {
        for model in [
            "",
            "None == [tag |-> \"none\", value |-> \"none\"]\nSome(v) == [tag |-> \"some\", value |-> [ok |-> 0].missing]\n",
        ] {
            assert!(
                DomainResolver::new(model, "")
                    .resolve("{None} \\cup {Some(x) : x \\in {0}}")
                    .is_none()
            );
        }
    }

    fn singleton_maps(keys: &str, values: &str) -> String {
        format!(
            "{{[x \\in {{}} |-> None]}} \\cup {{ [x \\in {{k}} |-> v] : k \\in {keys}, v \\in {values} }}"
        )
    }

    #[test]
    fn canonical_scalar_maps_are_total_and_retain_the_empty_function() {
        let model = format!(
            "{CONSTRUCTORS}Strings == {{\"a\", \"b\"}}\nNumbers == 0..2\nEnums == {{\"Committed\", \"Abandoned\"}}\nEmpty == {{}}\nEmptyRange == 2..1\nAlias == Strings\nMaps == {}\n",
            singleton_maps("Alias", "Numbers")
        );
        let mut resolver = DomainResolver::new(&model, "CONSTANTS\n Root <- Maps\n");
        assert_eq!(
            resolver.resolve("Root").expect("map alias").kind,
            DomainKind::Map(Box::new(DomainKind::String), Box::new(DomainKind::Number))
        );
        assert_eq!(resolver.used_recipes["cfg:Root"], "Maps");
        assert_eq!(resolver.used_recipes["model:Alias"], "Strings");
        assert_eq!(
            resolver.used_recipes["model:Maps"],
            singleton_maps("Alias", "Numbers")
        );
        for (keys, values, key_kind, value_kind) in [
            ("Strings", "Enums", DomainKind::String, DomainKind::String),
            ("Numbers", "Strings", DomainKind::Number, DomainKind::String),
            ("BOOLEAN", "Numbers", DomainKind::Bool, DomainKind::Number),
            ("Empty", "Numbers", DomainKind::Empty, DomainKind::Number),
            ("Strings", "Empty", DomainKind::String, DomainKind::Empty),
            ("Empty", "Empty", DomainKind::Empty, DomainKind::Empty),
            (
                "Strings",
                "EmptyRange",
                DomainKind::String,
                DomainKind::Number,
            ),
        ] {
            let proved = resolver
                .resolve(&singleton_maps(keys, values))
                .expect("closed scalar map");
            assert!(proved.nonempty, "empty K or V leaves one empty function");
            assert_eq!(
                proved.kind,
                DomainKind::Map(Box::new(key_kind), Box::new(value_kind))
            );
            assert_eq!(proved.bool_values, 0);
        }
    }

    #[test]
    fn map_certificate_refuses_capture_partial_unknown_and_nested_domains() {
        let model = format!(
            "{CONSTRUCTORS}Keys == {{\"a\"}}\nValues == 0..2\nEmpty == {{}}\nA == B\nB == A\nPartial == {{[ok |-> 0].missing}}\nLazy == {{v \\in SUBSET {{0}} : IF v = {{}} THEN TRUE ELSE [ok |-> 0].missing}}\nSetValues == SUBSET {{0}}\nMaybe == {{None}} \\cup {{Some(x) : x \\in Values}}\nNested == {}\nx == Keys\nk == Keys\nv == Values\n",
            singleton_maps("Keys", "Values")
        );
        let mut resolver = DomainResolver::new(&model, "CONSTANTS\n Cycle <- A\n");
        for root in [
            "Unknown",
            "Cycle",
            "Partial",
            "Lazy",
            "SetValues",
            "Maybe",
            "Nested",
            "x",
            "k",
            "v",
        ] {
            for other in ["Values", "Empty"] {
                assert!(
                    resolver.resolve(&singleton_maps(root, other)).is_none(),
                    "key {root}"
                );
                assert!(
                    resolver.resolve(&singleton_maps(other, root)).is_none(),
                    "value {root}"
                );
            }
        }
        let canonical = singleton_maps("Keys", "Values");
        for changed in [
            canonical.replace("|-> v]", "|-> v.missing]"),
            canonical.replace("{k}", "{k, [ok |-> 0].missing}"),
            canonical.replace("None]", "[ok |-> 0].missing]"),
            canonical.replace("Values }", "Values \\cup {[ok |-> 0].missing} }"),
            "{[x \\in Keys |-> 0]}".into(),
            "[Keys -> Values]".into(),
            "SUBSET Values".into(),
            "{<<0>>, <<1>>}".into(),
            "{None} \\cup {Some(x) : x \\in Nested}".into(),
        ] {
            assert!(resolver.resolve(&changed).is_none(), "refuse {changed}");
        }
        for constructors in ["", "None == [ok |-> 0].missing\nSome(v) == v\n"] {
            let changed = format!("{constructors}Keys == {{\"a\"}}\nValues == 0..2\n");
            assert!(
                DomainResolver::new(&changed, "")
                    .resolve(&canonical)
                    .is_none()
            );
        }
        assert!(
            resolver
                .resolve(&canonical)
                .expect("failure does not poison proof")
                .nonempty
        );
    }
}
