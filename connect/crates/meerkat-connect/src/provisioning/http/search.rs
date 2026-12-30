//! An account-free operation may expose one finite choice to its member.
//! The host chooses every complete argument object before granting access.
use super::{HttpOfferError, PublicReadArguments};
use serde::{
    Deserialize, Serialize,
    de::{self, MapAccess, value::MapAccessDeserializer},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// A destination-owned list of exact public phrases, visible to the model.
/// No service URL, scope, operation or other argument can vary with a choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PublicSearch {
    parameter: String,
    phrases: Vec<String>,
}

impl<'de> Deserialize<'de> for PublicSearch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Search;
        impl<'de> de::Visitor<'de> for Search {
            type Value = PublicSearch;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a public search parameter and one to eight distinct phrases")
            }
            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Fields {
                    parameter: String,
                    phrases: Vec<String>,
                }
                let Fields { parameter, phrases } =
                    Fields::deserialize(MapAccessDeserializer::new(map))?;
                let mut unique = BTreeSet::new();
                if !PublicReadArguments::valid_name(&parameter)
                    || !(1..=8).contains(&phrases.len())
                    || !phrases.iter().all(|phrase| {
                        phrase.len() <= 120
                            && unique.insert(phrase)
                            && phrase.split(' ').all(|word| {
                                word.as_bytes()
                                    .first()
                                    .is_some_and(u8::is_ascii_alphanumeric)
                                    && word.bytes().all(|c| {
                                        c.is_ascii_alphanumeric()
                                            || matches!(c, b'.' | b'_' | b'+' | b'-')
                                    })
                            })
                    })
                {
                    return Err(de::Error::custom(
                        "invalid public search parameter or phrases",
                    ));
                }
                Ok(PublicSearch { parameter, phrases })
            }
        }
        d.deserialize_map(Search)
    }
}

impl PublicSearch {
    pub fn phrases(&self) -> &[String] {
        &self.phrases
    }

    pub(crate) fn fits(&self, fixed: &PublicReadArguments) -> bool {
        fixed.as_map().len() < PublicReadArguments::MAX_FIELDS
            && !fixed.as_map().contains_key(&self.parameter)
    }

    pub(super) fn arguments(
        &self,
        fixed: &PublicReadArguments,
        choice: &str,
    ) -> Result<Value, HttpOfferError> {
        if !self.fits(fixed) {
            return Err(HttpOfferError::Arguments);
        }
        let phrase = self
            .phrases
            .iter()
            .find(|p| *p == choice)
            .ok_or(HttpOfferError::Arguments)?;
        let mut args = json!(fixed);
        args[&self.parameter] = json!(phrase);
        Ok(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_public_phrases_in_a_named_object() {
        for bad in [
            json!(null),
            json!(["query", ["a"]]),
            json!({"parameter":"query","phrases":["a"],"other":true}),
            json!({"parameter":"query","phrases":[]}),
            json!({"parameter":"query","phrases":["A","A"]}),
            json!({"parameter":"query","phrases":(0..9).map(|i|i.to_string()).collect::<Vec<_>>()}),
        ] {
            assert!(serde_json::from_value::<PublicSearch>(bad).is_err());
        }
        assert!(
            serde_json::from_str::<PublicSearch>(
                r#"{"parameter":"query","parameter":"q","phrases":["a"]}"#
            )
            .is_err()
        );
        for parameter in ["1bad", "", "bad name", &"q".repeat(65)] {
            assert!(
                serde_json::from_value::<PublicSearch>(
                    json!({"parameter":parameter,"phrases":["a"]})
                )
                .is_err()
            );
        }
        for phrase in [
            "",
            " leading",
            "trailing ",
            "a  b",
            "url://a",
            "a\nb",
            "a\t",
            "abc #def",
            "a@b",
            "-flag",
            &"x".repeat(121),
        ] {
            assert!(
                serde_json::from_value::<PublicSearch>(json!({"parameter":"q","phrases":[phrase]}))
                    .is_err()
            );
        }
    }

    #[test]
    fn preserves_fixed_arguments_and_only_projects_reviewed_phrases() {
        let search: PublicSearch =
            serde_json::from_value(json!({"parameter":"q","phrases":["C++ guide","Rust 1.91"]}))
                .unwrap();
        let fixed = serde_json::from_value(json!({"limit":4,"recent":true})).unwrap();
        assert_eq!(
            search.arguments(&fixed, "C++ guide").unwrap(),
            json!({"q":"C++ guide","limit":4,"recent":true})
        );
        assert!(search.arguments(&fixed, "C++ Guide").is_err());
        let clash = serde_json::from_value(json!({"q":"fixed"})).unwrap();
        assert!(search.arguments(&clash, "C++ guide").is_err());
        let full = (0..16)
            .map(|i| (format!("arg{i}"), json!(i)))
            .collect::<serde_json::Map<_, _>>();
        assert!(!search.fits(&serde_json::from_value(Value::Object(full)).unwrap()));
    }
}
