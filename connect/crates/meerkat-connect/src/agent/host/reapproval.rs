//! Review a second request without replacing a server or editing a grant.
use super::{Accounts, Candidate, HttpRoutes, LiveSession, Result, Session, Terminal, prepare};
use meerkat_connect::provisioning::live::AttachError;

async fn same_source(candidate: &Candidate, accounts: &Accounts, routes: &HttpRoutes) -> bool {
    match candidate {
        Candidate::Local(local) => {
            let Some(installed) = local.installed.clone() else {
                return false;
            };
            installed.offer().id() == candidate.offer().id()
                && installed.staged().check_account_free().is_ok()
                && matches!(
                    tokio::task::spawn_blocking(move || installed.staged().recheck()).await,
                    Ok(Ok(()))
                )
        }
        Candidate::Http(route) => {
            routes.owns(routes.router(), route)
                && match route.selected_read() {
                    Some(read) => matches!(
                        accounts.status(read).await,
                        Ok(meerkat::HostMcpAuthPhase::Authorized)
                    ),
                    None => true,
                }
        }
    }
}

impl Session<'_> {
    pub(super) async fn review_attached(
        &mut self,
        index: usize,
        terminal: &Terminal,
    ) -> Result<()> {
        let candidate = &self.candidates[index];
        let offer = candidate.offer().clone();
        let name = &offer.server;
        let held = self.grants.pending(&offer)?;
        let session = LiveSession {
            machine: &self.grants.machine,
            bindings: &self.grants.bindings,
            router: self.routes.router(),
            catalog: || self.agent.tool_catalog_view(),
        };
        self.grants.present(&held)?;
        let attachment = self.attachments.get_mut(name.as_str());
        let eligible = match &attachment {
            Some(previous) => {
                previous
                    .check_reapproval(self.agent.tool_scope(), &session, &held, &offer)
                    .await
            }
            None => Err(AttachError::Unconfirmed),
        };
        let prompt = match eligible {
            Ok(()) => {
                eprintln!(
                    "The previous grant expired. A new grant would use the existing connection without launching or installing software."
                );
                format!("Type approve {name} or deny {name}")
            }
            Err(ref error) => {
                if matches!(error, AttachError::Grant) {
                    eprintln!(
                        "Cannot confirm expiry without overlapping access. An earlier grant may still be active."
                    );
                } else {
                    eprintln!(
                        "The original connection could not be confirmed. Start a new session to connect again."
                    );
                }
                format!("Type deny {name} to reject this new request or leave it pending")
            }
        };
        let answer = terminal.ask(&prompt).await?;
        if answer == format!("deny {name}") {
            self.grants.decide(&held, false).await?;
            eprintln!("New request denied. Existing grants are unchanged.");
            return Ok(());
        }
        if eligible.is_err() || answer != format!("approve {name}") {
            eprintln!("No decision made.");
            return Ok(());
        }
        let Some(action) = prepare::confirm_attachment(
            terminal,
            &format!("renew {name}"),
            self.grants.outstanding()?,
            self.options.continue_after_approval,
        )
        .await?
        else {
            eprintln!("No decision made.");
            return Ok(());
        };
        let attachment = attachment.ok_or(AttachError::Unconfirmed)?;
        if !same_source(candidate, &self.accounts, &self.routes).await
            || attachment
                .check_reapproval(self.agent.tool_scope(), &session, &held, &offer)
                .await
                .is_err()
        {
            eprintln!(
                "The original connection, account or installation could not be verified. No decision made."
            );
            return Ok(());
        }
        self.grants.decide(&held, true).await?;
        attachment
            .confirm_reapproval(self.agent.tool_scope(), &session, &held, &offer)
            .await?;
        self.after_access(&offer, action, terminal).await
    }
}
