//! Offline destination authoring for the trusted operator. The existing
//! preparation path checks the bytes before publication. There is no
//! durable proposal, approval or automatic application of a draft.

use super::{Result, stdio::read_line};
use meerkat_connect::{
    embedded::UnconfiguredRead, fixed_http_read::PublicReadArguments, hosted_read,
    hosted_read::HostedSuggestions,
};
use serde_json::json;
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

// Read whole lines only. A disconnect half way through a confirmation must
// never publish a file. Keep prompts separate from the JSON report on stdout.
fn ask(input: &mut impl BufRead, label: &str) -> Result<String> {
    eprint!("{label} > ");
    io::stderr().flush()?;
    let line = read_line(input)?.ok_or("draft cancelled")?;
    let answer = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .ok_or("incomplete input, draft cancelled")?;
    if answer.is_empty() {
        return Err("draft cancelled".into());
    }
    if answer.trim() != answer || answer.chars().any(char::is_control) {
        return Err("unexpected whitespace or control character".into());
    }
    Ok(answer.to_owned())
}

fn select<'a, T>(rows: &'a [T], number: &str) -> Result<&'a T> {
    number
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|index| rows.get(index))
        .ok_or_else(|| "choose a listed number".into())
}

enum Source {
    Text,
    Url,
    Hosted(hosted_read::HostedReadPin),
}

pub(super) fn collect(
    project: &str,
    missing: &[UnconfiguredRead],
    suggestions: &HostedSuggestions,
    input: &mut impl BufRead,
) -> Result<Vec<u8>> {
    if missing.is_empty() {
        return Err("no unconfigured optional reads".into());
    }
    eprintln!(
        "Prepare a read for {project}. A blank line cancels. Never enter passwords or tokens."
    );
    for (i, row) in missing.iter().enumerate() {
        eprintln!(
            "{}. {} may request {} on {} for {}",
            i + 1,
            row.identity,
            row.operation,
            row.resource,
            row.purpose
        );
    }
    let answer = ask(
        input,
        "Missing read number or read- reference from a member",
    )?;
    let (scope, source) = if answer.starts_with("read-") {
        let choice = suggestions
            .lookup(&answer)
            .filter(|choice| missing.contains(choice.scope))
            .ok_or("unknown reference for this team's missing reads")?;
        let scope = choice.scope;
        eprintln!(
            "Suggestion only. {} may request {} on {} for {}.",
            scope.identity, scope.operation, scope.resource, scope.purpose,
        );
        eprintln!("Recipe candidate   {}", json!(choice.pin));
        eprintln!("Endpoint   {}", choice.pin.resolve()?);
        (scope, Source::Hosted(choice.pin.clone()))
    } else {
        let scope = select(missing, &answer)?;
        let pins = hosted_read::candidates()?;
        for (i, pin) in pins.iter().enumerate() {
            eprintln!(
                "{}. {}/{} {} ({})  {}  SHA-256 {}",
                i + 1,
                pin.identity.publisher,
                pin.identity.name,
                pin.identity.version,
                pin.strategy,
                pin.resolve()?,
                pin.library_digest.as_str()
            );
        }
        let kind = ask(
            input,
            "Hosted candidate number, url for a direct route, or text for a local excerpt",
        )?;
        let source = match kind.as_str() {
            "text" => Source::Text,
            "url" => Source::Url,
            number => Source::Hosted(select(&pins, number)?.clone()),
        };
        (scope, source)
    };
    let mut row = json!({
        "member":scope.identity,"operation":scope.operation,
        "resource":scope.resource,"purpose":scope.purpose,
    });
    match &source {
        Source::Text => (),
        Source::Url => row["url"] = json!(ask(input, "Canonical MCP URL without secrets")?),
        Source::Hosted(pin) => row["hosted"] = json!(pin),
    }
    row["tool"] = json!(ask(input, "Published tool name")?);
    let document = if matches!(source, Source::Text) {
        row["operator_reviewed"] = json!(true);
        row["description"] = json!(ask(input, "Tool description for the member")?);
        row["data"] =
            json!({"text":ask(input, "One line of text the member may read after approval")?});
        json!({"project":project,"snapshots":[row]})
    } else {
        eprintln!("Verify the service and the operation's read-only scope independently.");
        row["server"] = json!(ask(input, "Distinct MCP server name")?);
        row["raw_operation"] = json!(ask(input, "Reviewed read-only operation on the server")?);
        let args: PublicReadArguments = serde_json::from_str(&ask(
            input,
            "Exact public arguments visible before approval (JSON object, {} for none)",
        )?)
        .map_err(|_| "invalid public read arguments")?;
        row["public_arguments"] = json!(args);
        row["account"] = json!(ask(input, "Verified account subject ID only")?);
        json!({"project":project,"http_reads":[row]})
    };
    let mut bytes = serde_json::to_vec_pretty(&document)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(super) fn save(path: &Path, bytes: &[u8], input: &mut impl BufRead) -> Result<()> {
    // Show the exact scope and public settings from the validated file.
    // Exclude the private endpoint, account ID and excerpt body.
    let file: serde_json::Value = serde_json::from_slice(bytes)?;
    let row = if let Some(rows) = file.get("http_reads") {
        &rows[0]
    } else {
        &file["snapshots"][0]
    };
    eprintln!(
        "Review this addition for {} before saving to {path:?}.",
        file["project"]
    );
    for field in [
        "member",
        "operation",
        "resource",
        "purpose",
        "tool",
        "description",
        "server",
        "hosted",
        "raw_operation",
        "public_arguments",
    ] {
        if let Some(value) = row.get(field) {
            eprintln!("  {field}   {value}");
        }
    }
    if let Some(hosted) = row.get("hosted") {
        let pin: hosted_read::HostedReadPin = serde_json::from_value(hosted.clone())?;
        eprintln!("  endpoint   {}", pin.resolve()?);
    } else if row.get("url").is_some() {
        eprintln!("  Uses the direct URL you entered.");
    }
    let tool = row["tool"].as_str().ok_or("missing tool in draft")?;
    if ask(
        input,
        "Type the published tool name to save without activating",
    )? != tool
    {
        return Err("confirmation did not match, draft cancelled".into());
    }
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("expected a file path")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).map_err(|e| e.error)?;
    eprintln!("Saved one draft. Review the file before using --add-reads. No grant issued.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_connect::embedded::Id;
    use std::fs;

    fn scope(member: &str, purpose: &str) -> UnconfiguredRead {
        UnconfiguredRead {
            identity: Id::new(member).unwrap(),
            operation: Id::new("documents.read").unwrap(),
            resource: Id::new("minutes").unwrap(),
            purpose: Id::new(purpose).unwrap(),
        }
    }

    #[test]
    fn draft_preserves_the_selected_member_and_purpose_across_shared_resources() {
        let rows = [
            scope("research:main", "find-decision"),
            scope("editor:main", "verify-dates"),
        ];
        let mut input = "2\r\ntext\r\nread_minutes\r\nRead the minutes\r\nFriday\r\n".as_bytes();
        let bytes = collect("launch-desk", &rows, &Default::default(), &mut input).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            parsed,
            json!({
                "project": "launch-desk",
                "snapshots": [{
                    "member": rows[1].identity, "operation": rows[1].operation,
                    "resource": rows[1].resource, "purpose": rows[1].purpose,
                    "operator_reviewed": true, "tool": "read_minutes",
                    "description": "Read the minutes", "data":{"text":"Friday"}
                }]
            })
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("decision.json");
        for incomplete in ["", "\n", "read_minutes", "other\n", "read_minutes \n"] {
            assert!(save(&path, &bytes, &mut incomplete.as_bytes()).is_err());
            assert!(!path.exists());
        }
        save(&path, &bytes, &mut "read_minutes\r\n".as_bytes()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::write(&path, b"existing").unwrap();
        assert!(save(&path, &bytes, &mut "read_minutes\n".as_bytes()).is_err());
        assert_eq!(fs::read(path).unwrap(), b"existing");
    }

    #[test]
    fn no_scope_or_bad_answers_never_create_a_draft() {
        let rows = [scope("research:main", "find-decision")];
        assert!(
            collect(
                "launch-desk",
                &[],
                &Default::default(),
                &mut "1\n".as_bytes()
            )
            .is_err()
        );
        for answers in [
            "0\n",
            "2\n",
            "1\n0\n",
            "1\ntext\n\n",
            "1\ntext\ntool\nDescription\nIncomplete",
            "1\n1\ntool\nserver\nread\n{\"id\":1,\"id\":2}\naccount\n",
            "1\n1\ntool\nserver\nread\n{\"id\":null}\naccount\n",
        ] {
            assert!(
                collect(
                    "launch-desk",
                    &rows,
                    &Default::default(),
                    &mut answers.as_bytes()
                )
                .is_err()
            );
        }
    }
}
