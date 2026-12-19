//! The destination pins one Slack registration and the operator's choice of
//! secret source. Parsing and restoring the route never request private input.

use super::{DestinationError, DestinationReads, Object, Route, present};
use crate::provisioning::slack::{ENDPOINT, OPERATION, SlackApp, SlackRegistration};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};

/// The host obtains private input only after separate operator confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlackSecretSource {
    File(PathBuf),
    BrowserPrompt,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    app_id: String,
    client_id: String,
    callback_port: u16,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    secret_file: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    browser_prompt: Option<bool>,
}

#[derive(Clone, Serialize)]
#[serde(transparent)]
pub struct SlackSettings(Settings);

impl<'de> Deserialize<'de> for SlackSettings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::from_object(d)
    }
}

impl SlackSettings {
    pub fn from_object<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Tagged browser commands buffer their fields. Require a map here
        // without relying on borrowed JSON bytes from the outer document.
        struct Selection;
        impl<'de> serde::de::Visitor<'de> for Selection {
            type Value = SlackSettings;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a Slack registration with exactly one secret source")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                let settings =
                    Settings::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                match (&settings.secret_file, settings.browser_prompt) {
                    (Some(_), None) | (None, Some(true)) => Ok(SlackSettings(settings)),
                    _ => Err(serde::de::Error::custom("choose one Slack secret source")),
                }
            }
        }
        d.deserialize_map(Selection)
    }

    fn source(&self) -> Result<SlackSecretSource, DestinationError> {
        let Some(file) = &self.0.secret_file else {
            return Ok(SlackSecretSource::BrowserPrompt);
        };
        let path = PathBuf::from(file);
        if file.len() > 4096
            || file.chars().any(char::is_control)
            || !path.is_absolute()
            || path.file_name().is_none()
            || path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
            || path.components().collect::<PathBuf>().as_os_str() != path.as_os_str()
        {
            return Err(DestinationError::Slack);
        }
        Ok(SlackSecretSource::File(path))
    }
}

pub(super) type Registration = SlackRegistration<SlackSecretSource>;

impl Route {
    pub(super) fn slack_registration(&self) -> Result<Option<Registration>, DestinationError> {
        let invalid = DestinationError::Slack;
        let Some(Object(settings)) = &self.slack else {
            // Previously saved generic routes have no client registration.
            // Never turn them into a Slack app or prevent unrelated reads from reopening.
            return Ok(None);
        };
        if self.url.as_deref() != Some(ENDPOINT)
            || self.hosted.is_some()
            || self.raw_operation != OPERATION
            || self.public_definition_sha256.is_some()
        {
            return Err(invalid);
        }
        let source = settings.source()?;
        let settings = &settings.0;
        let profile = SlackApp::from_settings(
            settings.app_id.clone(),
            settings.client_id.clone(),
            self.account.clone().ok_or(DestinationError::Slack)?,
            settings.callback_port,
        )
        .map_err(|_| DestinationError::Slack)?
        .for_server(self.server.clone());
        let args = self.public_arguments.as_map();
        let channel = args
            .get("channel_id")
            .and_then(|v| v.as_str())
            .ok_or(DestinationError::Slack)?;
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(DestinationError::Slack)?;
        let offer = profile
            .offer(channel, limit)
            .map_err(|_| DestinationError::Slack)?;
        if offer.public_arguments() != &self.public_arguments {
            return Err(invalid);
        }
        Ok(Some(SlackRegistration {
            profile: Arc::new(profile),
            settings: source,
        }))
    }
}

impl DestinationReads {
    /// Bind this registration to the Core account owner before login or use.
    pub fn slack_registration(&self) -> Option<Registration> {
        self.slack.as_ref().map(|slot| SlackRegistration {
            profile: slot.profile.clone(),
            settings: slot.settings.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable::{
        PortableTeam,
        destination::{StartupCatalog, StartupMatch},
    };
    use serde_json::{Value, json};
    use toolkit_package::ContentDigest;

    #[test]
    fn reviewed_source_round_trips_without_changing_pinned_field_order() {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Binding {
            Slack {
                #[serde(deserialize_with = "SlackSettings::from_object")]
                slack: SlackSettings,
            },
        }
        for raw in [
            r#"{"app_id":"A1","client_id":"12.34","callback_port":3118,"secret_file":"/private/input"}"#,
            r#"{"app_id":"A1","client_id":"12.34","callback_port":3118,"browser_prompt":true}"#,
        ] {
            let Object(settings) = serde_json::from_str::<Object<SlackSettings>>(raw).unwrap();
            assert_eq!(serde_json::to_string(&settings).unwrap(), raw);
            let value: Value = serde_json::from_str(raw).unwrap();
            let Binding::Slack { slack } =
                serde_json::from_value(json!({"kind":"slack","slack":value})).unwrap();
            assert_eq!(serde_json::to_string(&slack).unwrap(), raw);
        }
    }

    #[test]
    fn secret_source_is_explicit_exclusive_and_strict() {
        for source in [
            json!({}),
            json!({"browser_prompt":null}),
            json!({"browser_prompt":false}),
            json!({"browser_prompt":"true"}),
            json!({"secret_file":null}),
            json!({"secret_file":null,"browser_prompt":true}),
            json!({"secret_file":"/private/input","browser_prompt":null}),
            json!({"secret_file":"/private/input","browser_prompt":false}),
            json!({"secret_file":"/private/input","browser_prompt":true}),
            json!({"browser_prompt":true,"client_secret":"rejected"}),
        ] {
            let mut settings = json!({"app_id":"A1","client_id":"12.34","callback_port":3118});
            settings
                .as_object_mut()
                .unwrap()
                .extend(source.as_object().unwrap().clone());
            assert!(serde_json::from_value::<SlackSettings>(settings).is_err());
        }
        assert!(
            serde_json::from_value::<SlackSettings>(json!(["A1", "12.34", 3118, "/private/input"]))
                .is_err()
        );
        assert!(serde_json::from_str::<SlackSettings>(
            r#"{"app_id":"A1","client_id":"12.34","callback_port":3118,"browser_prompt":true,"browser_prompt":true}"#
        ).is_err());
    }

    #[test]
    fn optional_registration_is_loaded_from_the_reviewed_addition_only() {
        let team = PortableTeam::parse(
            "launch-brief",
            include_bytes!("../../../tests/fixtures/portable/team.json"),
        )
        .unwrap();
        let mut base: Value = serde_json::from_str(include_str!(
            "../../../examples/portable_team/launch-brief.destination.json"
        ))
        .unwrap();
        let mut route = base["http_reads"].as_array_mut().unwrap().pop().unwrap();
        route["url"] = json!(ENDPOINT);
        route["raw_operation"] = json!(OPERATION);
        route["account"] = json!("T1:U2");
        route["public_arguments"] = json!({"channel_id":"C1","limit":10});
        let load = |base: &Value, route: &Value| {
            let addition = json!({"project":"launch-brief","http_reads":[route]});
            DestinationReads::parse(
                &team,
                Some(&serde_json::to_vec(base).unwrap()),
                [serde_json::to_vec(&addition).unwrap().as_slice()],
                |_, _| true,
            )
        };
        // An old generic address cannot select an app or a secret file.
        assert!(load(&base, &route).unwrap().slack_registration().is_none());
        route["slack"] = json!({"app_id":"A1","client_id":"12.34","callback_port":3118,"secret_file":"/private/input"});
        let registration = load(&base, &route).unwrap().slack_registration().unwrap();
        assert_eq!(
            registration.profile.setup().server.as_str(),
            "launch-documents"
        );
        assert_eq!(
            registration.settings,
            SlackSecretSource::File("/private/input".into())
        );
        for file in [
            "relative",
            "/private/../input",
            "/private//input",
            "/private/input/",
            "/private/\ninput",
            "/",
        ] {
            let mut invalid = route.clone();
            invalid["slack"]["secret_file"] = json!(file);
            assert!(load(&base, &invalid).is_err());
        }
        let mut browser = route.clone();
        browser["slack"]
            .as_object_mut()
            .unwrap()
            .remove("secret_file");
        browser["slack"]["browser_prompt"] = json!(true);
        let prompt = load(&base, &browser).unwrap().slack_registration().unwrap();
        assert_eq!(prompt.settings, SlackSecretSource::BrowserPrompt);
        assert_eq!(prompt.profile.client_id(), "12.34");
        assert_eq!(prompt.profile.account(), registration.profile.account());
        for (field, bad) in [
            ("app_id", json!("T1")),
            ("client_id", json!("")),
            ("callback_port", json!(80)),
        ] {
            let mut invalid = browser.clone();
            invalid["slack"][field] = bad;
            assert!(load(&base, &invalid).is_err());
        }
        for (key, value) in [
            ("url", json!("https://other.example/mcp")),
            ("raw_operation", json!("slack_search")),
            (
                "public_arguments",
                json!({"channel_id":"C1","limit":10,"cursor":"other"}),
            ),
            ("slack", Value::Null),
        ] {
            let mut changed = route.clone();
            changed[key] = value;
            assert!(load(&base, &changed).is_err(), "{key}");
        }
        let mut required = route.clone();
        required["operation"] = json!("messages.history");
        required["resource"] = json!("launch-channel");
        required["purpose"] = json!("weekly-summary");
        required["server"] = json!("history");
        required["tool"] = json!("launch_history");
        let base = json!({"project":"launch-brief","startup_http_reads":[required]});
        assert!(matches!(load(&base, &route), Err(DestinationError::Slack)));
        assert!(matches!(
            load(&base, &browser),
            Err(DestinationError::Slack)
        ));
        let bytes = serde_json::to_vec(&base).unwrap();
        let catalog = StartupCatalog::parse(&bytes, &ContentDigest::of_bytes(&bytes)).unwrap();
        let need = team
            .plan
            .requirements()
            .unwrap()
            .find(|r| !r.operator_reviewed)
            .unwrap();
        assert!(matches!(
            catalog.suggest(need).unwrap(),
            StartupMatch::Missing
        ));
    }
}
