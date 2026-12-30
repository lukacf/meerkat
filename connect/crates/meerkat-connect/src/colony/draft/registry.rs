//! Operator-controlled directory search. The finder may suggest a public
//! keyword but neither the finder nor a directory record selects a route.
use super::{Result, ask, drive, select};
use meerkat_connect::provisioning::research::registry::{
    Listing, Registry, RegistryPage, valid_keyword,
};
use std::io::BufRead;
use toolkit_package::ContentDigest;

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
    confirm_term(input, term)
}

fn confirm_term(input: &mut impl BufRead, term: String) -> Result<String> {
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

fn show(leads: &[Listing], start: usize) {
    eprintln!(
        "Partial unverified results. Independently verify the publisher, address and account-free read before proceeding."
    );
    for (i, item) in leads.iter().enumerate().skip(start) {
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
}

// The keyword was confirmed once. Every continuation needs its own complete
// line, even when the current page has no eligible results.
fn choose(
    input: &mut impl BufRead,
    mut lookup: impl FnMut(Option<&ContentDigest>) -> Result<Option<RegistryPage>>,
) -> Result<Option<String>> {
    let mut leads = Vec::new();
    let mut after = None;
    loop {
        let mut next = None;
        if let Some(page) = lookup(after.as_ref())? {
            let start = leads.len();
            for item in page.listings {
                if !leads.contains(&item) {
                    leads.push(item);
                }
            }
            next = page.next_after;
            if leads.len() > start {
                show(&leads, start);
            } else if after.is_none() {
                eprintln!("No eligible server on the first page.");
            } else {
                eprintln!("No new eligible server on this page.");
            }
        }
        let prompt = match (leads.is_empty(), next.is_some()) {
            (true, false) => return Ok(None),
            (true, true) => {
                "Type more to request the next registry page, back to choose another source, or press Enter to cancel"
            }
            (false, true) => {
                "Registry lead number, more to request the next registry page, back to choose another source, or press Enter to cancel"
            }
            (false, false) => {
                "Registry lead number, back to choose another source, or press Enter to cancel"
            }
        };
        let number = ask(input, prompt)?;
        if number == "back" {
            return Ok(None);
        }
        if number == "more" && next.is_some() {
            after = next;
            continue;
        }
        let item = select(&leads, &number)?;
        eprintln!("Selected {:?} at {:?}", item.name, item.endpoint);
        return Ok(Some(item.endpoint.clone()));
    }
}

pub(super) fn lookup(input: &mut impl BufRead, provider: Option<&str>) -> Result<Option<String>> {
    let keyword = confirm(input, provider)?;
    search(input, &keyword)
}

fn keyword(input: &mut impl BufRead, terms: &[String]) -> Result<String> {
    eprintln!("Unverified suggestions. Check for private details before sending a keyword.");
    for (index, term) in terms.iter().enumerate() {
        eprintln!("Suggested keyword {}   {term:?}", index + 1);
    }
    let number = ask(input, "Keyword number or press Enter to cancel")?;
    let term = select(terms, &number)?;
    confirm_term(input, term.to_owned())
}

pub(super) fn discover(input: &mut impl BufRead, terms: &[String]) -> Result<Option<String>> {
    let keyword = keyword(input, terms)?;
    search(input, &keyword)
}

fn search(input: &mut impl BufRead, keyword: &str) -> Result<Option<String>> {
    let registry = Registry::default();
    choose(input, |after| {
        match drive(registry.lookup_page(keyword, after))? {
            Ok(page) => Ok(Some(page)),
            Err(reason) => {
                eprintln!("Directory lookup stopped. {reason}.");
                Ok(None)
            }
        }
    })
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
    fn suggested_keyword_needs_both_a_displayed_number_and_search_confirmation() {
        let terms = ["docs".to_owned(), "reference".to_owned()];
        for row in [
            "0\nsearch\n",
            "3\nsearch\n",
            "docs\nsearch\n",
            "2\n",
            "2\nsearch",
            "2\nkeywords\n",
            "1\ninspect docs\n",
            "1\n\n",
        ] {
            assert!(keyword(&mut row.as_bytes(), &terms).is_err());
        }
        let mut responses = "2\nsearch\nnext\n".as_bytes();
        assert_eq!(keyword(&mut responses, &terms).unwrap(), "reference");
        assert_eq!(responses, b"next\n");
        assert!(keyword(&mut "1\nsearch\n".as_bytes(), &["private/path".into()]).is_err());
    }

    fn listing(name: &str) -> Listing {
        Listing {
            name: format!("com.example/{name}"),
            version: "1".into(),
            endpoint: format!("https://example.com/{name}"),
            website: None,
        }
    }

    fn page(listings: Vec<Listing>, next_after: Option<ContentDigest>) -> RegistryPage {
        RegistryPage {
            listings,
            next_after,
        }
    }

    #[test]
    fn selection_is_limited_to_the_displayed_page() {
        let rows = ["one", "two"].map(listing);
        let first = |_: Option<&ContentDigest>| Ok(Some(page(rows.to_vec(), None)));
        assert_eq!(
            choose(&mut "2\n".as_bytes(), first).unwrap(),
            Some(rows[1].endpoint.clone())
        );
        for input in [
            "0\n",
            "3\n",
            "2",
            "https://example.com/two\n",
            "1 extra\n",
            "more\n",
        ] {
            assert!(choose(&mut input.as_bytes(), first).is_err());
        }
        let mut input = "back\nnext\n".as_bytes();
        assert!(
            choose(&mut input, |_| Ok(Some(page(vec![], None))))
                .unwrap()
                .is_none()
        );
        assert!(choose(&mut input, first).unwrap().is_none());
        assert_eq!(input, b"next\n");
    }

    #[test]
    fn every_page_needs_more_even_when_empty_and_numbers_are_stable() {
        let second = ContentDigest::of_bytes(b"second");
        let third = ContentDigest::of_bytes(b"third");
        let mut updated = listing("one");
        updated.version = "2".into();
        updated.endpoint.push_str("-v2");
        for (number, expected) in [("1", "one"), ("2", "two"), ("3", "one-v2")] {
            let lines = format!("more\nmore\n{number}\nnext\n");
            let mut input = lines.as_bytes();
            let mut pages = [
                (None, page(vec![listing("one")], Some(second.clone()))),
                (Some(&second), page(vec![], Some(third.clone()))),
                (
                    Some(&third),
                    page(vec![listing("one"), listing("two"), updated.clone()], None),
                ),
            ]
            .into_iter();
            let selected = choose(&mut input, |after| {
                let (expected, page) = pages.next().unwrap();
                assert_eq!(after, expected);
                Ok(Some(page))
            })
            .unwrap();
            assert!(pages.next().is_none());
            assert_eq!(selected, Some(listing(expected).endpoint));
            assert_eq!(input, b"next\n");
        }
    }

    #[test]
    fn first_empty_page_does_not_automatically_follow_a_continuation() {
        let next = ContentDigest::of_bytes(b"next");
        for answer in [
            "back\n", "\n", "more", "More\n", "more \n", "search\n", "1\n",
        ] {
            let result = choose(&mut answer.as_bytes(), |after| {
                assert!(after.is_none());
                Ok(Some(page(vec![], Some(next.clone()))))
            });
            if answer == "back\n" {
                assert!(result.unwrap().is_none());
            } else {
                assert!(result.is_err(), "{answer:?}");
            }
        }
        let mut input = "more\n1\nnext\n".as_bytes();
        let selected = choose(&mut input, |after| {
            if after.is_none() {
                Ok(Some(page(vec![], Some(next.clone()))))
            } else {
                assert_eq!(after, Some(&next));
                Ok(Some(page(vec![listing("one")], None)))
            }
        })
        .unwrap();
        assert_eq!(selected, Some(listing("one").endpoint));
        assert_eq!(input, b"next\n");
    }

    #[test]
    fn failed_continuation_keeps_prior_selections_without_retries() {
        let mut input = "more\n1\nnext\n".as_bytes();
        let selected = choose(&mut input, |after| {
            Ok(after
                .is_none()
                .then(|| page(vec![listing("one")], Some(ContentDigest::of_bytes(b"next")))))
        })
        .unwrap();
        assert_eq!(selected, Some(listing("one").endpoint));
        assert_eq!(input, b"next\n");
    }
}
