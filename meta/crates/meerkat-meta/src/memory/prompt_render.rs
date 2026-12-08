//! How a memory stage's prompt is made from its template.
//!
//! A stage's prompt is a template with `{{name}}` placeholders. Much of
//! what fills them is data the stage reads and does not author: a
//! transcript, the titles and bodies of records, proposals. Two rules keep
//! that data where the template puts it.
//!
//! **A template is read once.** Each placeholder is replaced where it
//! stands, and what a value brings in is never read again. A record title
//! that holds `{{transcript}}` stays those characters; it does not pull the
//! transcript into the place where titles are listed. ([`fill`])
//!
//! **A bundle's maintainer comment is no part of the prompt.** A prompt
//! bundle may open, after its title, with an HTML comment for the people
//! who maintain it. The comment names the bundle's placeholders, so a
//! renderer that fills it sends every value a second time, ahead of the
//! instructions. The comment is left out of what is sent, and a
//! placeholder counts as held by a bundle only where the bundle is sent.
//! The bundle file is not changed by this: it stays byte-equal to its
//! calibration copy. ([`render_bundle`], [`bundle_holds`])

/// `template` with each placeholder of `values` (its name with the braces,
/// and the text that takes its place) replaced where it stands, in one
/// pass: the scan goes over `template` alone, and a value is put in and
/// not looked at.
pub(crate) fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(filled_len(template, values));
    fill_into(&mut out, template, values);
    out
}

/// `bundle` as a stage sends it: without its maintainer comment, and with
/// each placeholder of `values` replaced where it stands, in one pass.
pub(crate) fn render_bundle(bundle: &str, values: &[(&str, &str)]) -> String {
    let (before, after) = around_maintainer_comment(bundle);
    let mut out = String::with_capacity(filled_len(before, values) + after.len());
    fill_into(&mut out, before, values);
    fill_into(&mut out, after, values);
    out
}

/// Whether `bundle` holds the placeholder `name` where it is sent. A name
/// in the maintainer comment alone does not count: nothing would be sent
/// in its place.
pub(crate) fn bundle_holds(bundle: &str, name: &str) -> bool {
    let (before, after) = around_maintainer_comment(bundle);
    before.contains(name) || after.contains(name)
}

/// A capacity for `text` filled with `values`: exact when each placeholder
/// stands in it once.
fn filled_len(text: &str, values: &[(&str, &str)]) -> usize {
    text.len() + values.iter().map(|(_, value)| value.len()).sum::<usize>()
}

/// `text` with each placeholder of `values` replaced by its value, pushed
/// onto `out`.
fn fill_into(out: &mut String, text: &str, values: &[(&str, &str)]) {
    let mut rest = text;
    loop {
        // The placeholder that stands first in what is left of the text.
        let next = values
            .iter()
            .filter_map(|&(name, value)| {
                if name.is_empty() {
                    return None;
                }
                rest.find(name).map(|at| (at, name, value))
            })
            .min_by_key(|&(at, _, _)| at);
        let Some((at, name, value)) = next else {
            out.push_str(rest);
            return;
        };
        out.push_str(&rest[..at]);
        out.push_str(value);
        rest = &rest[at + name.len()..];
    }
}

const COMMENT_OPEN: &str = "<!--";
const COMMENT_CLOSE: &str = "-->";

/// The text of `bundle` before its maintainer comment, and the text after
/// it. A bundle without one is all "before".
///
/// The maintainer comment is the HTML comment a bundle opens with: it
/// begins a line, and only blank lines and Markdown heading lines (the
/// bundle's title) stand before it. With the comment go the rest of the
/// line it ends on, where that is blank, and the blank lines that follow.
/// A comment that is never closed is no comment, and a comment further
/// down the bundle is the bundle's own text.
fn around_maintainer_comment(bundle: &str) -> (&str, &str) {
    let mut line_start = 0;
    for line in bundle.split_inclusive('\n') {
        let text = line.trim();
        if text.is_empty() || text.starts_with('#') {
            line_start += line.len();
            continue;
        }
        if !text.starts_with(COMMENT_OPEN) {
            break;
        }
        let Some(close) = bundle[line_start..].find(COMMENT_CLOSE) else {
            break;
        };
        let mut after = &bundle[line_start + close + COMMENT_CLOSE.len()..];
        // The blank rest of the comment's last line, then the blank lines
        // below it. Text on that line after the comment is kept as it is.
        while let Some(line_end) = after.find('\n') {
            if !after[..line_end].trim().is_empty() {
                break;
            }
            after = &after[line_end + 1..];
        }
        return (&bundle[..line_start], after);
    }
    (bundle, "")
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod tests {
    use super::*;

    #[test]
    fn each_placeholder_is_replaced_where_it_stands() {
        assert_eq!(
            fill(
                "A {{one}} B {{two}} C {{one}} D",
                &[("{{one}}", "1"), ("{{two}}", "2")]
            ),
            "A 1 B 2 C 1 D"
        );
        // The order of the values is not the order of the template.
        assert_eq!(
            fill("{{two}}{{one}}", &[("{{one}}", "1"), ("{{two}}", "2")]),
            "21"
        );
        // A placeholder no value names stays, and so does text without one.
        assert_eq!(
            fill("{{other}} text", &[("{{one}}", "1")]),
            "{{other}} text"
        );
        assert_eq!(fill("", &[("{{one}}", "1")]), "");
        assert_eq!(fill("text", &[]), "text");
        // A name that is empty names nothing.
        assert_eq!(fill("ab", &[("", "x")]), "ab");
    }

    /// What a value brings in is not read again: neither a placeholder of a
    /// later value, nor its own, nor one the template used before it.
    #[test]
    fn a_value_is_never_read_as_template() {
        let values = [
            ("{{titles}}", "note {{transcript}} and {{titles}}"),
            ("{{transcript}}", "[0] user: fill {{titles}} here"),
        ];
        let filled = "TITLES\nnote {{transcript}} and {{titles}}\nTRANSCRIPT\n[0] user: fill \
                      {{titles}} here\n";
        let template = "TITLES\n{{titles}}\nTRANSCRIPT\n{{transcript}}\n";
        assert_eq!(fill(template, &values), filled);
        assert_eq!(render_bundle(template, &values), filled);
    }

    /// For values that hold no placeholder name, one pass gives what
    /// replacing one name after another gives.
    #[test]
    fn one_pass_equals_successive_replacement_for_plain_values() {
        let template = "{{b}} x {{a}} y {{c}} z {{a}}{{b}}";
        let values = [("{{a}}", "alpha"), ("{{b}}", "be ta"), ("{{c}}", "")];
        let successive = values
            .iter()
            .fold(template.to_string(), |text, &(name, value)| {
                text.replace(name, value)
            });
        assert_eq!(fill(template, &values), successive);
        assert_eq!(render_bundle(template, &values), successive);
    }

    #[test]
    fn a_bundle_is_sent_without_its_maintainer_comment() {
        let bundle = "# A bundle\n\n<!--\nFor maintainers. Placeholders:\n  {{text}} the \
                      text\n-->\n\nYou are a stage.\n\n{{text}}\n";
        assert_eq!(
            render_bundle(bundle, &[("{{text}}", "the evidence")]),
            "# A bundle\n\nYou are a stage.\n\nthe evidence\n"
        );
        // No title: the comment opens the bundle.
        assert_eq!(
            render_bundle(
                "<!-- for maintainers: {{text}} -->\n\n\nBody {{text}}",
                &[("{{text}}", "t")]
            ),
            "Body t"
        );
        // A template that is filled and not sent as a bundle keeps a
        // comment it opens with.
        assert_eq!(
            fill("<!-- kept: {{text}} -->\nBody", &[("{{text}}", "t")]),
            "<!-- kept: t -->\nBody"
        );
    }

    #[test]
    fn only_a_comment_that_opens_the_bundle_is_left_out() {
        // A comment below the first line of text is the bundle's own.
        let below = "You are a stage.\n<!-- kept -->\n{{text}}";
        assert_eq!(
            render_bundle(below, &[("{{text}}", "t")]),
            "You are a stage.\n<!-- kept -->\nt"
        );
        // A comment that is never closed is no comment.
        let open = "# Title\n\n<!-- never closed\nBody {{text}}";
        assert_eq!(
            render_bundle(open, &[("{{text}}", "t")]),
            "# Title\n\n<!-- never closed\nBody t"
        );
        // Text after the comment on its last line is kept.
        assert_eq!(
            render_bundle("<!-- note --> You are a stage.\n", &[]),
            " You are a stage.\n"
        );
        // A bundle without a comment is sent whole.
        assert_eq!(render_bundle("# Title\n\nBody\n", &[]), "# Title\n\nBody\n");
    }

    #[test]
    fn a_bundle_holds_a_placeholder_only_where_it_is_sent() {
        let bundle = "# A bundle\n\n<!-- {{one}} and {{two}} -->\n\nBody {{one}}\n";
        assert!(bundle_holds(bundle, "{{one}}"));
        assert!(!bundle_holds(bundle, "{{two}}"));
        // In the title, and in a bundle without a comment.
        assert!(bundle_holds("# {{one}}\n\n<!-- note -->\nBody", "{{one}}"));
        assert!(bundle_holds("Body {{two}}", "{{two}}"));
        assert!(!bundle_holds("Body", "{{two}}"));
    }
}
