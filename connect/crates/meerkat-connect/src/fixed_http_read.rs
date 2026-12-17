//! Connect a reviewed, account-bound HTTP operation with no business arguments.
//!
//! Use this only for a dedicated server whose operator has verified the
//! operation is read-only and the server fixes the entire resource scope.
//! Core owns login, approval, startup, grant checks and transport.

use crate::embedded::{Id, McpRead, RegistrationError, ServiceAccess};
use async_trait::async_trait;
use meerkat_auth_core::mcp_oauth::McpServerIdentity;
use meerkat_core::{
    McpServerConfig, ToolCallView, ToolDispatchContext, ToolMutationClass,
    mcp_config::McpTransportConfig, tool_grant::GrantGatedTools,
};
use meerkat_mcp::{McpCallContext, McpCallContextError, McpCallContextProvider, McpCallTarget};
use std::time::Duration;

/// A host declaration for one trusted operation, available before login.
/// Keep it stable while the session, any decisions or grants can survive.
/// Use as the call context provider on a dedicated factory. It refuses all
/// other destinations. Do not replace another provider's call policy.
pub struct FixedHttpRead {
    server: McpServerConfig,
    identity: McpServerIdentity,
    operation: String,
    request: McpRead,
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
        let invalid = || RegistrationError::InvalidScope;
        server.validate_access().map_err(|_| invalid())?;
        let McpTransportConfig::Http(http) = &server.transport else {
            return Err(invalid());
        };
        if http.oauth_account.is_none() || !http.headers.is_empty() || server.connector.is_some() {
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
            identity,
            server,
            request,
        })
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
            || !matches!(call.parse_args::<serde_json::Value>(), Ok(serde_json::Value::Object(fields)) if fields.is_empty())
        {
            return Err(McpCallContextError::Denied);
        }
        // No caller credentials or extra call parameters. The router's
        // configured OAuth resolver remains the only credential owner.
        Ok(None)
    }
}
