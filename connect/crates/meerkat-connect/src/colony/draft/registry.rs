//! Operator-controlled directory search. The finder may suggest a public
//! keyword but neither the finder nor a directory record selects a route.
use super::{Result, ask, drive, select};
use meerkat_connect::provisioning::research::registry::{Listing, Registry, valid_keyword};
use std::io::BufRead;

fn suggestion(provider: &str) -> Option<String> {
    let term = provider
        .split_ascii_whitespace()
        .filter(|word| {
            !["official", "mcp", "server"]
                .iter()
                .any(|suffix| word.eq_ignore_ascii_case(suffix))
        })
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    valid_keyword(&term).then_some(term)
}

fn confirm(input: &mut impl BufRead, provider: Option<&str>) -> Result<String> {
    eprintln!(
        "Enter a public product keyword only. Never include private names, settings or credentials."
    );
    let proposed = provider.and_then(suggestion);
    if let Some(value) = &proposed {
        eprintln!(
            "Suggested keyword from the unverified provider name   {value:?}. Type /suggested to select it."
        );
    }
    let term = ask(input, "Public registry keyword")?;
    let term = if term == "/suggested" {
        proposed.ok_or("No suggested keyword")?
    } else {
        term
    };
    if !valid_keyword(&term) {
        return Err(
            "Enter a short public keyword without spaces, slashes or query parameters".into(),
        );
    }
    eprintln!("Send {term:?} to the public MCP Registry.");
    if ask(
        input,
        "Type search for one directory lookup or press Enter to cancel",
    )? != "search"
    {
        return Err("Registry search cancelled".into());
    }
    Ok(term)
}

fn choose(input: &mut impl BufRead, leads: &[Listing]) -> Result<Option<String>> {
    if leads.is_empty() {
        eprintln!("No eligible server on the first page.");
        return Ok(None);
    }
    eprintln!(
        "Partial unverified results. Independently verify the publisher, address and account-free read before proceeding."
    );
    for (i, item) in leads.iter().enumerate() {
        eprintln!(
            "Registry lead {}   {:?} version {:?} at {:?}",
            i + 1,
            item.name,
            item.version,
            item.endpoint
        );
        if let Some(website) = &item.website {
            eprintln!("Unverified website   {website:?} (not visited)");
        }
    }
    let number = ask(
        input,
        "Registry lead number, back to choose another source, or press Enter to cancel",
    )?;
    if number == "back" {
        return Ok(None);
    }
    let item = select(leads, &number)?;
    eprintln!("Selected {:?} at {:?}", item.name, item.endpoint);
    Ok(Some(item.endpoint.clone()))
}

pub(super) fn lookup(input: &mut impl BufRead, provider: Option<&str>) -> Result<Option<String>> {
    let keyword = confirm(input, provider)?;
    let registry = Registry::default();
    match drive(registry.lookup(&keyword))? {
        Ok(listings) => choose(input, &listings),
        Err(reason) => {
            eprintln!("Directory lookup stopped. {reason}.");
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_needs_explicit_consent_for_one_public_keyword() {
        assert_eq!(
            confirm(
                &mut "/suggested\nsearch\n".as_bytes(),
                Some("Microsoft Learn MCP Server")
            )
            .unwrap(),
            "microsoft-learn"
        );
        assert_eq!(
            confirm(&mut "docs\nsearch\n".as_bytes(), Some("Different")).unwrap(),
            "docs"
        );
        for provider in [
            "Official MCP server",
            "Team/secret",
            "host?a=b",
            "https://example.com",
        ] {
            assert!(suggestion(provider).is_none());
        }
        for row in [
            "a\nsearch\n",
            "docs\n",
            "docs\nyes\n",
            "docs\nsearch",
            "/suggested\nsearch\n",
            "example.com/query\nsearch\n",
        ] {
            assert!(confirm(&mut row.as_bytes(), None).is_err());
        }
    }

    #[test]
    fn selection_is_limited_to_the_displayed_page() {
        let rows = ["one", "two"].map(|name| Listing {
            name: format!("com.example/{name}"),
            version: "1".into(),
            endpoint: format!("https://example.com/{name}"),
            website: None,
        });
        assert_eq!(
            choose(&mut "2\n".as_bytes(), &rows).unwrap(),
            Some(rows[1].endpoint.clone())
        );
        for input in ["0\n", "3\n", "2", "https://example.com/two\n", "1 extra\n"] {
            assert!(choose(&mut input.as_bytes(), &rows).is_err());
        }
        let mut input = "back\nnext\n".as_bytes();
        assert!(choose(&mut input, &[]).unwrap().is_none());
        assert!(choose(&mut input, &rows).unwrap().is_none());
        assert_eq!(input, b"next\n");
    }
}
