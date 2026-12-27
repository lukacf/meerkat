//! Test-only item boundaries for the production source guards.

pub fn is_ident(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The source with every comment and every string or char literal blanked
/// to spaces, newlines kept, so braces and calls are read from code only.
pub fn code_only(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let blank = |character: char| if character == '\n' { '\n' } else { ' ' };
    let mut out = String::with_capacity(source.len());
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        let next = chars.get(index + 1).copied();
        if character == '/' && next == Some('/') {
            while index < chars.len() && chars[index] != '\n' {
                out.push(' ');
                index += 1;
            }
            continue;
        }
        if character == '/' && next == Some('*') {
            let mut depth = 0usize;
            while index < chars.len() {
                let pair = (chars[index], chars.get(index + 1).copied());
                if pair == ('/', Some('*')) {
                    depth += 1;
                    out.push_str("  ");
                    index += 2;
                } else if pair == ('*', Some('/')) {
                    depth -= 1;
                    out.push_str("  ");
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(blank(chars[index]));
                    index += 1;
                }
            }
            continue;
        }
        let starts_raw = character == 'r'
            && (index == 0
                || !is_ident(chars[index - 1])
                || (chars[index - 1] == 'b' && (index < 2 || !is_ident(chars[index - 2]))));
        if starts_raw {
            let mut hashes = 0;
            while chars.get(index + 1 + hashes) == Some(&'#') {
                hashes += 1;
            }
            if chars.get(index + 1 + hashes) == Some(&'"') {
                let open = 2 + hashes;
                out.push_str(&" ".repeat(open));
                index += open;
                while index < chars.len() {
                    if chars[index] == '"'
                        && (1..=hashes).all(|offset| chars.get(index + offset) == Some(&'#'))
                    {
                        out.push_str(&" ".repeat(1 + hashes));
                        index += 1 + hashes;
                        break;
                    }
                    out.push(blank(chars[index]));
                    index += 1;
                }
                continue;
            }
        }
        if character == '"' {
            out.push(' ');
            index += 1;
            while index < chars.len() {
                match chars[index] {
                    '\\' => {
                        out.push(' ');
                        if let Some(escaped) = chars.get(index + 1) {
                            out.push(blank(*escaped));
                        }
                        index += 2;
                    }
                    '"' => {
                        out.push(' ');
                        index += 1;
                        break;
                    }
                    other => {
                        out.push(blank(other));
                        index += 1;
                    }
                }
            }
            continue;
        }
        if character == '\'' {
            // A char literal, not a lifetime: `'x'`, or an escape such as
            // `'\''`, `'\n'` or `'\u{7b}'`.
            let end = if next == Some('\\') {
                (index + 2..chars.len().min(index + 12))
                    .find(|&at| chars[at] == '\'' && at > index + 2)
            } else if chars.get(index + 2) == Some(&'\'') {
                Some(index + 2)
            } else {
                None
            };
            if let Some(end) = end {
                out.push_str(&" ".repeat(end + 1 - index));
                index = end + 1;
                continue;
            }
        }
        out.push(character);
        index += 1;
    }
    out
}

/// Find the item after a test marker and any further outer attributes.
/// In particular the unit-split cfg can occupy several lines. A feature
/// gate alone (including cfg(any(test, ...))) is not a test marker.
fn test_item_start(lines: &[&str], index: usize) -> Option<usize> {
    let marker = lines[index].trim();
    let test_fn = matches!(marker, "#[test]" | "#[tokio::test]");
    if !test_fn && marker != "#[cfg(test)]" && !marker.starts_with("#[cfg(all(test,") {
        return None;
    }

    let mut item = index;
    loop {
        let line = lines.get(item)?.trim();
        if line.starts_with("#[") {
            while !lines.get(item)?.contains(']') {
                item += 1;
            }
            // If the item shares this line, never skip ahead into the next one.
            if !lines[item].trim_end().ends_with(']') {
                return None;
            }
        } else if !line.is_empty() {
            if test_fn && !(line.starts_with("fn ") || line.starts_with("async fn ")) {
                return None;
            }
            return Some(item);
        }
        item += 1;
    }
}

/// Whether each line belongs to production. Pass the output of `code_only`
/// so braces in comments and literals cannot hide the following items.
/// The caller chooses which test items to omit by their first line.
pub fn production_lines(code: &str, omit: impl Fn(&str) -> bool) -> Vec<bool> {
    let lines: Vec<&str> = code.lines().collect();
    let mut kept = vec![true; lines.len()];
    let mut index = 0;
    while index < lines.len() {
        if let Some(mut item) = test_item_start(&lines, index)
            && omit(lines[item].trim_end())
        {
            // A one-line item: a `use`, a statement, a field or a match arm.
            let first = lines[item].trim_end();
            if first.ends_with(';') || (first.ends_with(',') && !first.contains('{')) {
                kept[index..=item].fill(false);
                index = item + 1;
                continue;
            }
            let start = item;
            let mut depth: i64 = 0;
            let mut opened = false;
            while item < lines.len() {
                for character in lines[item].chars() {
                    match character {
                        '{' => {
                            depth += 1;
                            opened = true;
                        }
                        '}' => depth -= 1,
                        _ => {}
                    }
                }
                if opened && depth <= 0 {
                    break;
                }
                if !opened && depth < 0 {
                    // The enclosing block closed before the item opened one:
                    // the item was its first line only.
                    item = start;
                    break;
                }
                item += 1;
            }
            if item < lines.len() {
                kept[index..=item].fill(false);
            }
            index = item + 1;
            continue;
        }
        index += 1;
    }
    kept
}
