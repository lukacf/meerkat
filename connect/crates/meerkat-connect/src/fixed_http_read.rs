//! Connect a reviewed HTTP operation with exact public arguments.
//!
//! Use this only for a dedicated server whose operator has verified the
//! operation is read-only and the server and fixed arguments together
//! constrain the entire resource scope.
//! Core owns login, approval, startup, grant checks and transport.

use crate::embedded::{Id, McpRead, RegistrationError, ServiceAccess};
use async_trait::async_trait;
use meerkat_auth_core::mcp_oauth::McpServerIdentity;
use meerkat_core::{
    McpServerConfig, ToolCallView, ToolDispatchContext, ToolMutationClass,
    mcp_config::McpTransportConfig, tool_grant::GrantGatedTools,
};
use meerkat_mcp::{McpCallContext, McpCallContextError, McpCallContextProvider, McpCallTarget};
use serde::{
    Deserialize, Serialize,
    de::{Error as _, MapAccess, Visitor},
};
use serde_json::Value;
use std::{collections::BTreeMap, fmt, time::Duration};

/// The entire JSON object that this operation may receive. A host must
/// review these values for disclosure to the member and its model, even
/// before a grant. Never include account details, secrets or free text.
/// The empty object is the default. There are no wildcard values.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PublicReadArguments(BTreeMap<String, Value>);

impl PublicReadArguments {
    pub(crate) const MAX_FIELDS: usize = 16;

    pub(crate) fn valid_name(key: &str) -> bool {
        key.len() <= 64
            && key.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_map(&self) -> &BTreeMap<String, Value> {
        &self.0
    }
}

impl<'de> Deserialize<'de> for PublicReadArguments {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Arguments;
        impl<'de> Visitor<'de> for Arguments {
            type Value = PublicReadArguments;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of fixed public read arguments")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut arguments = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    if arguments.len() >= PublicReadArguments::MAX_FIELDS
                        || !PublicReadArguments::valid_name(&key)
                        || arguments.contains_key(&key)
                    {
                        return Err(M::Error::custom("invalid or duplicate argument name"));
                    }
                    // Keep integer selectors exact in JSON clients that use doubles.
                    let value = map.next_value::<Value>()?;
                    let valid = match &value {
                        Value::Bool(_) => true,
                        Value::Number(n) => n.as_u64().is_some_and(|n| n < (1 << 53)),
                        Value::String(s) => Id::new(s).is_ok(),
                        _ => false,
                    };
                    if !valid {
                        return Err(M::Error::custom(
                            "expected an identifier, boolean or unsigned safe integer",
                        ));
                    }
                    arguments.insert(key, value);
                }
                Ok(PublicReadArguments(arguments))
            }
        }
        deserializer.deserialize_map(Arguments)
    }
}

/// A host declaration for one trusted operation, available before login.
/// Keep it stable while the session, any decisions or grants can survive.
/// Use as the call context provider on a dedicated factory. It refuses all
/// other destinations. Do not replace another provider's call policy.
pub struct FixedHttpRead {
    server: McpServerConfig,
    identity: McpServerIdentity,
    operation: String,
    request: McpRead,
    arguments: PublicReadArguments,
}

impl FixedHttpRead {
    /// The host supplies a reviewed descriptor with one permitted raw
    /// operation, its explicit published name and the expected OAuth account.
    /// Never construct this declaration from model arguments or Forge input.
    pub fn reviewed(
        server: McpServerConfig,
        access: ServiceAccess,
        purpose: Id,
        duration: Duration,
    ) -> Result<Self, RegistrationError> {
        let McpTransportConfig::Http(http) = &server.transport else {
            return Err(RegistrationError::InvalidScope);
        };
        if http.oauth_account.is_none() || server.account.is_some() {
            return Err(RegistrationError::InvalidScope);
        }
        Self::checked(server, access, purpose, duration)
    }

    /// Only the standalone host's inspected public route uses this constructor.
    /// Do not infer a public read from a missing OAuth account.
    #[cfg(feature = "public-mcp")]
    pub(crate) fn public(
        server: McpServerConfig,
        access: ServiceAccess,
        purpose: Id,
        duration: Duration,
    ) -> Result<Self, RegistrationError> {
        let McpTransportConfig::Http(http) = &server.transport else {
            return Err(RegistrationError::InvalidScope);
        };
        if server.account != Some(meerkat_core::McpAccountDeclaration::NoAccount)
            || http.oauth_account.is_some()
            || http.oauth_account_selection.is_some()
        {
            return Err(RegistrationError::InvalidScope);
        }
        Self::checked(server, access, purpose, duration)
    }

    fn checked(
        server: McpServerConfig,
        access: ServiceAccess,
        purpose: Id,
        duration: Duration,
    ) -> Result<Self, RegistrationError> {
        let invalid = || RegistrationError::InvalidScope;
        server.validate_access().map_err(|_| invalid())?;
        let McpTransportConfig::Http(http) = &server.transport else {
            return Err(invalid());
        };
        if !http.headers.is_empty() || server.connector.is_some() {
            return Err(invalid());
        }
        let identity = McpServerIdentity::from_config(&server).map_err(|_| invalid())?;
        let ceiling = server.access.as_ref().ok_or_else(invalid)?;
        if ceiling.allowed_operations.len() != 1 || server.tool_names.len() != 1 {
            return Err(invalid());
        }
        let (raw, published) = server.tool_names.first_key_value().ok_or_else(invalid)?;
        if !ceiling.permits(raw) {
            return Err(invalid());
        }
        let request = McpRead {
            access,
            purpose,
            server: Id::new(&server.name).map_err(|_| invalid())?,
            tool: published.clone(),
            duration,
        };
        Ok(Self {
            operation: raw.clone(),
            arguments: PublicReadArguments::default(),
            identity,
            server,
            request,
        })
    }

    /// Fix the exact call arguments before publishing this route. Use a new
    /// grant target or fresh state for a different selection. Server grants
    /// identify a published tool, and never bind argument values themselves.
    pub fn with_public_arguments(mut self, arguments: PublicReadArguments) -> Self {
        self.arguments = arguments;
        self
    }

    pub fn public_arguments(&self) -> &PublicReadArguments {
        &self.arguments
    }

    /// Use on the first build and every rebuild, even before installation.
    pub fn gate(&self) -> GrantGatedTools {
        GrantGatedTools::default().with_mcp_server(self.server.name.clone())
    }

    /// Pass this to the session's configured read request tool.
    pub fn request(&self) -> McpRead {
        self.request.clone()
    }

    /// For Core's host-side account status and operator login.
    pub fn identity(&self) -> &McpServerIdentity {
        &self.identity
    }

    /// The same reviewed configuration for the gated Core build.
    pub fn server(&self) -> &McpServerConfig {
        &self.server
    }
}

#[async_trait]
impl McpCallContextProvider for FixedHttpRead {
    fn tool_mutation_class(&self, config: &McpServerConfig, operation: &str) -> ToolMutationClass {
        if config == &self.server && operation == self.operation {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    async fn prepare(
        &self,
        target: McpCallTarget<'_>,
        call: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Option<McpCallContext>, McpCallContextError> {
        if self.tool_mutation_class(target.config, target.raw_operation)
            != ToolMutationClass::ReadOnly
            || !call
                .parse_args::<PublicReadArguments>()
                .is_ok_and(|args| args == self.arguments)
        {
            return Err(McpCallContextError::Denied);
        }
        // No caller credentials or extra call parameters. The router's
        // configured OAuth resolver remains the only credential owner.
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reviewed_arguments_are_exact_and_unambiguous() {
        let parse = serde_json::from_str::<PublicReadArguments>;
        let arguments = parse(r#"{"owner":"team","issue_number":42,"summary":true}"#).unwrap();
        assert!(
            arguments == parse(r#"{"summary":true, "issue_number":42,"owner":"team"}"#).unwrap()
        );
        for wrong in [
            r#"{}"#,
            r#"{"owner":"team","issue_number":"42","summary":true}"#,
            r#"{"owner":"team","issue_number":42,"summary":true,"page":1}"#,
            r#"{"owner":"team","issue_number":43,"summary":true}"#,
        ] {
            assert!(arguments != parse(wrong).unwrap());
        }
        for invalid in [
            r#"[]"#,
            r#"null"#,
            r#"{"a":1,"a":1}"#,
            r#"{"a":2,"\u0061":1}"#,
            r#"{"a":42.0}"#,
            r#"{"a":-1}"#,
            r#"{"a":9007199254740992}"#,
            r#"{"a":null}"#,
            r#"{"a":{}}"#,
            r#"{"a":[]}"#,
            r#"{"a":"two words"}"#,
            r#"{"_meta":"other"}"#,
            r#"{"a":"../other"}"#,
        ] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }
        let too_many: BTreeMap<_, _> = (0..17).map(|i| (format!("id{i}"), i)).collect();
        assert!(serde_json::from_value::<PublicReadArguments>(json!(too_many)).is_err());
    }
}
