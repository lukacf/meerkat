//! The lifecycle of an explicitly delegated Console credential. The
//! session record keys a named grant by SHA-256, never by its bearer or
//! public id. Login-bound leases and last use stay local to each router.
//! Only the issuing response can consume a newly minted secret.

use crate::auth::session_fence::ConsoleSessionFences;
use crate::decisions::ConsoleAccessRequest;
use crate::runtime::{ResolvedConsoleCaller, RuntimeDecisionState};
use base64::Engine as _;
use rand_core::{OsRng, RngCore as _};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::AuthProvider;

/// Stable wire names. Presets expand to a set at issuance, so adding a
/// permission can never expand the authority of an existing token.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Permission {
    AgentsRead,
    AgentsManage,
    ConversationsRead,
    MessagesSend,
    ApprovalsRead,
    ApprovalsDecide,
    WorkgraphRead,
    WorkgraphWrite,
    MemoryRead,
    MemoryWrite,
    SchedulesRead,
    SchedulesWrite,
    TopologyRead,
    TopologyWrite,
    OperationsRead,
    AccessRead,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct PersonalGrant {
    pub id: String,
    pub name: String,
    pub issuer: String,
    pub subject: String,
    pub provider: AuthProvider,
    pub principal: String,
    pub audience: String,
    pub require_verified_email: bool,
    /// The principal fence at issue. A subsequent advance, including by
    /// a host predating these grants, invalidates the grant permanently.
    pub principal_fence: Option<u64>,
    pub permissions: BTreeSet<Permission>,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub revoked_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Active,
    Revoked,
    Expired,
    Restricted,
}

/// Resolve the issuer and validate the configured keys once for a list
/// or a request. Every request gets a new binding. Later effect checks
/// within it use that same router's immutable OIDC configuration.
struct GrantPolicy {
    issuer: Option<String>,
}

impl GrantPolicy {
    fn new(decisions: &RuntimeDecisionState) -> Self {
        let issuer = if crate::gateway_composition::ConsoleAuthPosture::of(decisions).is_enforced()
        {
            super::parse_oidc_discovery_json(&decisions.trusted_oidc.discovery_json)
                .ok()
                .map(|discovery| discovery.issuer)
        } else {
            None
        };
        Self { issuer }
    }

    fn accepts(&self, decisions: &RuntimeDecisionState, grant: &PersonalGrant) -> bool {
        let oidc = &decisions.trusted_oidc;
        enabled(decisions, true)
            && grant.provider != AuthProvider::ServiceIdentity
            && !grant.subject.trim().is_empty()
            && !grant.permissions.is_empty()
            && oidc.audience == grant.audience
            && oidc.require_verified_email == grant.require_verified_email
            && self.issuer.as_ref() == Some(&grant.issuer)
            && crate::decisions::enforce_console_route_access(
                &decisions.auth,
                &decisions.console,
                &ConsoleAccessRequest {
                    email: grant.principal.clone(),
                    provider: grant.provider.clone(),
                },
            )
            .is_ok()
    }

    /// A single meaning of "active" for listing, initial resolution and
    /// deferred work. Expiry is exclusive. Never mutate on a read.
    fn status(
        &self,
        decisions: &RuntimeDecisionState,
        grant: &PersonalGrant,
        now: u64,
        fence: Option<u64>,
    ) -> Status {
        if grant.revoked_at.is_some() || grant.principal_fence != fence {
            Status::Revoked
        } else if grant.expires_at.is_some_and(|end| end <= now) {
            Status::Expired
        } else if grant.created_at > now || !self.accepts(decisions, grant) {
            Status::Restricted
        } else {
            Status::Active
        }
    }
}

/// A request can proceed only against its original, unchanged grant.
/// Fences, time and route access remain live at each point of use.
pub(crate) struct BoundGrant {
    key: String,
    issued: PersonalGrant,
    policy: GrantPolicy,
}

impl BoundGrant {
    pub(crate) fn new(
        decisions: &RuntimeDecisionState,
        key: String,
        issued: PersonalGrant,
    ) -> Self {
        Self {
            key,
            issued,
            policy: GrantPolicy::new(decisions),
        }
    }

    pub(crate) fn id(&self) -> &str {
        &self.issued.id
    }

    pub(crate) fn may_decide(&self) -> bool {
        self.issued
            .permissions
            .contains(&Permission::ApprovalsDecide)
    }

    pub(crate) fn current(
        &self,
        decisions: &RuntimeDecisionState,
        fences: &ConsoleSessionFences,
        now: u64,
    ) -> bool {
        fences.read_mcp_grants(|entries, fence| {
            entries.get(&self.key).is_some_and(|grant| {
                grant == &self.issued
                    && self
                        .policy
                        .status(decisions, grant, now, fence(&grant.principal))
                        == Status::Active
            })
        })
    }
}

pub(crate) fn enabled(decisions: &RuntimeDecisionState, authoritative: bool) -> bool {
    decisions.console.require_app_auth
        && !decisions.console.read_only
        && !decisions.trusted_oidc.shared_account_tokens
        && authoritative
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Invalid,
    Missing,
    LoginRequired,
    Forbidden,
    Capacity,
    Unavailable,
}

/// Secrets never implement Debug or Serialize. The HTTP success response
/// consumes the one presentation handle returned after the edit commits.
pub(crate) struct IssuedSecret(String);
impl IssuedSecret {
    pub(crate) fn present(self) -> String {
        self.0
    }
}

#[derive(Serialize)]
pub(crate) struct Summary {
    id: String,
    name: String,
    permissions: BTreeSet<Permission>,
    created_at: u64,
    expires_at: Option<u64>,
    revoked_at: Option<u64>,
    status: Status,
    last_used_at: Option<u64>,
}

pub(crate) enum Answer {
    Legacy {
        expires_at: Option<u64>,
        issued: Option<IssuedSecret>,
    },
    Listed {
        tokens: Vec<Summary>,
        durable: bool,
        legacy_expires_at: Option<u64>,
    },
    Created {
        id: String,
        secret: IssuedSecret,
        created_at: u64,
        expires_at: Option<u64>,
    },
    Revoked {
        id: String,
        revoked_at: u64,
    },
}

type ResultOfChange = Result<Answer, Refusal>;

pub(crate) const PREFIX: &str = "mcp_pat_";
const LIMIT: usize = 1024;
const OWNER_LIMIT: usize = 32;
const MAX_TTL: u64 = 366 * 24 * 3600;

#[derive(Clone, Default)]
pub(crate) struct Grants {
    legacy: Arc<Mutex<HashMap<[u8; 32], Legacy>>>,
    // Router-local telemetry. A read never rewrites the durable session file.
    used: Arc<Mutex<HashMap<String, u64>>>,
}

struct Legacy {
    owner: (String, String),
    expires: u64,
    caller: ResolvedConsoleCaller,
    _active: Arc<()>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Expiration {
    Duration { seconds: u64 },
    At { epoch_seconds: u64 },
    Never {},
}

impl Expiration {
    fn deadline(&self, now: u64) -> Result<Option<u64>, Refusal> {
        let ttl = match self {
            Self::Duration { seconds } => *seconds,
            Self::At { epoch_seconds } => epoch_seconds.saturating_sub(now),
            Self::Never {} => return Ok(None),
        };
        if !(1..=MAX_TTL).contains(&ttl) {
            return Err(Refusal::Invalid);
        }
        now.checked_add(ttl).map(Some).ok_or(Refusal::Invalid)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Issue {},
    Revoke {},
    Status {},
    List {},
    Create {
        name: String,
        permissions: BTreeSet<Permission>,
        expiration: Expiration,
    },
    RevokeNamed {
        id: String,
    },
}

fn mint() -> Result<(IssuedSecret, [u8; 32]), Refusal> {
    let mut bytes = [0; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Refusal::Unavailable)?;
    let secret = format!(
        "{PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    );
    let digest = Sha256::digest(secret.as_bytes()).into();
    Ok((IssuedSecret(secret), digest))
}

fn digest_key(digest: &[u8; 32]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

fn epoch_seconds(now: SystemTime) -> Result<u64, Refusal> {
    Ok(now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| Refusal::Unavailable)?
        .as_secs())
}

impl Grants {
    /// Each router owns one set of legacy leases and a last-used projection.
    /// The digest-keyed durable record alone owns the named credentials.
    pub(crate) fn resolve(
        &self,
        decisions: &RuntimeDecisionState,
        fences: &ConsoleSessionFences,
        token: &str,
    ) -> Option<(ResolvedConsoleCaller, Option<BTreeSet<Permission>>)> {
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let key = digest_key(&digest);
        let now = SystemTime::now();
        if let Some(grant) = fences.read_mcp_grants(|entries, _| entries.get(&key).cloned()) {
            let caller = ResolvedConsoleCaller::scoped_mcp(decisions, fences, &grant, key, digest)?;
            if let Ok(mut used) = self.used.lock() {
                if used.len() >= LIMIT && !used.contains_key(&grant.id) {
                    fences.read_mcp_grants(|entries, _| {
                        let current: BTreeSet<_> =
                            entries.values().map(|g| g.id.as_str()).collect();
                        used.retain(|id, _| current.contains(id.as_str()));
                    });
                }
                used.insert(grant.id, epoch_seconds(now).ok()?);
            }
            Some((caller, Some(grant.permissions)))
        } else {
            let caller = self.legacy.lock().ok()?.get(&digest)?.caller.clone();
            caller.verification.current_at(now)?;
            Some((caller, None))
        }
    }

    fn legacy(
        &self,
        caller: ResolvedConsoleCaller,
        owner: (String, String),
        action: Action,
    ) -> ResultOfChange {
        let now = SystemTime::now();
        let second = epoch_seconds(now)?;
        let mut grants = self.legacy.lock().map_err(|_| Refusal::Unavailable)?;
        grants.retain(|_, grant| grant.expires > second);
        match action {
            Action::Status {} => {
                let expires = grants
                    .values()
                    .find(|g| g.owner == owner)
                    .filter(|g| g.caller.verification.current_at(now).is_some())
                    .map(|g| g.expires);
                Ok(Answer::Legacy {
                    expires_at: expires,
                    issued: None,
                })
            }
            Action::Revoke {} => {
                grants.retain(|_, grant| grant.owner != owner);
                Ok(Answer::Legacy {
                    expires_at: None,
                    issued: None,
                })
            }
            Action::Issue {} => {
                if grants.len() >= LIMIT && !grants.values().any(|g| g.owner == owner) {
                    return Err(Refusal::Unavailable);
                }
                let (secret, digest) = mint()?;
                if grants.contains_key(&digest) {
                    return Err(Refusal::Unavailable);
                }
                let active = Arc::new(());
                let (caller, expires) = caller
                    .personal_mcp(Arc::downgrade(&active), digest, now)
                    .ok_or(Refusal::Forbidden)?;
                grants.retain(|_, grant| grant.owner != owner);
                grants.insert(
                    digest,
                    Legacy {
                        owner,
                        expires,
                        caller,
                        _active: active,
                    },
                );
                Ok(Answer::Legacy {
                    expires_at: Some(expires),
                    issued: Some(secret),
                })
            }
            _ => Err(Refusal::Invalid),
        }
    }

    /// Never authorize a management action with the credential it manages.
    /// The durable edit repeats the interactive-login check under the writer.
    pub(crate) fn manage(
        &self,
        decisions: &RuntimeDecisionState,
        fences: &ConsoleSessionFences,
        authoritative: bool,
        caller: ResolvedConsoleCaller,
        action: Action,
    ) -> ResultOfChange {
        if !enabled(decisions, authoritative) {
            return Err(Refusal::Forbidden);
        }
        if !caller.verification.login_current() {
            return Err(Refusal::LoginRequired);
        }
        let human = caller.human.as_ref().ok_or(Refusal::Forbidden)?;
        let owner = (human.issuer().to_string(), human.subject().to_string());
        match action {
            Action::List {} => {
                let now = epoch_seconds(SystemTime::now())?;
                let policy = GrantPolicy::new(decisions);
                let mut tokens = fences.read_mcp_grants(|entries, fence| {
                    entries
                        .values()
                        .filter(|g| belongs_to(g, human))
                        .map(|g| Summary {
                            id: g.id.clone(),
                            name: g.name.clone(),
                            permissions: g.permissions.clone(),
                            created_at: g.created_at,
                            expires_at: g.expires_at,
                            revoked_at: g.revoked_at,
                            status: policy.status(decisions, g, now, fence(&g.principal)),
                            last_used_at: None,
                        })
                        .collect::<Vec<_>>()
                });
                {
                    let used = self.used.lock().map_err(|_| Refusal::Unavailable)?;
                    for token in &mut tokens {
                        token.last_used_at = used.get(&token.id).copied();
                    }
                }
                tokens.sort_by_key(|token| std::cmp::Reverse(token.created_at));
                let Answer::Legacy { expires_at, .. } =
                    self.legacy(caller, owner, Action::Status {})?
                else {
                    return Err(Refusal::Unavailable);
                };
                Ok(Answer::Listed {
                    tokens,
                    durable: fences.is_durable(),
                    legacy_expires_at: expires_at,
                })
            }
            Action::Create { .. } | Action::RevokeNamed { .. } => fences
                .edit_mcp_grants(|entries| edit(decisions, fences, &caller, action, entries))
                .map_err(|_| Refusal::Unavailable)?,
            _ => self.legacy(caller, owner, action),
        }
    }
}

fn belongs_to(grant: &PersonalGrant, human: &crate::runtime::AuthenticatedConsoleHuman) -> bool {
    grant.issuer == human.issuer() && grant.subject == human.subject()
}

type Entries = BTreeMap<String, PersonalGrant>;

/// Retain up to 30 days of history while there is space. Never evict
/// live credentials, including those temporarily restricted by policy.
fn make_room(
    entries: &mut Entries,
    human: &crate::runtime::AuthenticatedConsoleHuman,
    now: u64,
) -> Result<(), Refusal> {
    entries.retain(|_, g| {
        g.revoked_at
            .or(g.expires_at)
            .is_none_or(|end| end.saturating_add(30 * 86400) > now)
    });
    for (personal, cap) in [(true, OWNER_LIMIT), (false, LIMIT)] {
        let selected = |g: &PersonalGrant| !personal || belongs_to(g, human);
        if entries.values().filter(|g| selected(g)).count() >= cap {
            let oldest = entries
                .iter()
                .filter(|(_, g)| {
                    selected(g)
                        && (g.revoked_at.is_some() || g.expires_at.is_some_and(|exp| exp <= now))
                })
                .min_by_key(|(_, g)| g.created_at)
                .map(|(key, _)| key.clone())
                .ok_or(Refusal::Capacity)?;
            entries.remove(&oldest);
        }
    }
    Ok(())
}

fn edit(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    caller: &ResolvedConsoleCaller,
    action: Action,
    entries: &mut Entries,
) -> ResultOfChange {
    if !caller.verification.login_current() {
        return Err(Refusal::LoginRequired);
    }
    let human = caller.human.as_ref().ok_or(Refusal::Forbidden)?;
    let second = epoch_seconds(SystemTime::now())?;
    if let Action::RevokeNamed { id } = action {
        let grant = entries
            .values_mut()
            .find(|g| belongs_to(g, human) && g.id == id)
            .ok_or(Refusal::Missing)?;
        let revoked_at = *grant.revoked_at.get_or_insert(second);
        return Ok(Answer::Revoked {
            id: grant.id.clone(),
            revoked_at,
        });
    }
    let Action::Create {
        name,
        permissions,
        expiration,
    } = action
    else {
        return Err(Refusal::Invalid);
    };
    if human
        .expires_at_epoch_seconds()
        .is_none_or(|exp| exp <= second)
    {
        return Err(Refusal::Forbidden);
    }
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
        || name.contains(PREFIX)
        || permissions.is_empty()
    {
        return Err(Refusal::Invalid);
    }
    let expires_at = expiration.deadline(second)?;
    make_room(entries, human, second)?;
    let (secret, digest) = mint()?;
    let key = digest_key(&digest);
    if entries.contains_key(&key) {
        return Err(Refusal::Unavailable);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let grant = PersonalGrant {
        id: id.clone(),
        name: name.to_string(),
        permissions,
        issuer: human.issuer().to_string(),
        subject: human.subject().to_string(),
        provider: human.provider().clone(),
        principal: caller.auth.email.clone(),
        audience: decisions.trusted_oidc.audience.clone(),
        require_verified_email: decisions.trusted_oidc.require_verified_email,
        principal_fence: fences.not_before(&caller.auth.email),
        created_at: second,
        expires_at,
        revoked_at: None,
    };
    if !GrantPolicy::new(decisions).accepts(decisions, &grant) {
        return Err(Refusal::Forbidden);
    }
    entries.insert(key, grant);
    Ok(Answer::Created {
        id,
        secret,
        created_at: second,
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (RuntimeDecisionState, PersonalGrant) {
        let mut state =
            RuntimeDecisionState::local_console(crate::decisions::ConsolePolicy::default(), None);
        state.trusted_oidc.jwks_json =
            r#"{"keys":[{"kid":"k1","kty":"oct","alg":"HS256","k":"c2VjcmV0LWJ5dGVz"}]}"#.into();
        let principal = String::from("reader@example.org");
        state.auth.email_allowlist.push(principal.clone());
        let grant = PersonalGrant {
            id: "one".into(),
            name: "fixture".into(),
            issuer: "https://noop.example.com".into(),
            subject: "reader".into(),
            provider: state.auth.default_provider.clone(),
            principal,
            audience: state.trusted_oidc.audience.clone(),
            require_verified_email: false,
            principal_fence: None,
            permissions: BTreeSet::from([Permission::ApprovalsRead]),
            created_at: 7,
            expires_at: Some(10),
            revoked_at: None,
        };
        (state, grant)
    }

    #[test]
    fn a_listing_and_a_waiting_operation_observe_the_same_grant()
    -> Result<(), Box<dyn std::error::Error>> {
        let (state, mut grant) = fixture();
        let policy = GrantPolicy::new(&state);
        let store = ConsoleSessionFences::detached();
        let replace = |item: &PersonalGrant| {
            store.edit_mcp_grants(|entries| {
                entries.insert("key".into(), item.clone());
                Ok::<(), std::convert::Infallible>(())
            })
        };
        let bind = |grant: &PersonalGrant| BoundGrant::new(&state, "key".into(), grant.clone());
        let bound = bind(&grant);
        assert_eq!(bound.id(), grant.id);
        assert!(!bound.may_decide());
        replace(&grant)??;
        for (when, expected) in [
            (6, Status::Restricted),
            (7, Status::Active),
            (9, Status::Active),
            (10, Status::Expired),
        ] {
            assert_eq!(policy.status(&state, &grant, when, None), expected);
            assert_eq!(
                bound.current(&state, &store, when),
                expected == Status::Active
            );
        }
        assert_eq!(policy.status(&state, &grant, 9, Some(1)), Status::Revoked);
        let mut restricted = state.clone();
        restricted.auth.email_allowlist.clear();
        assert!(!bound.current(&restricted, &store, 8));
        grant.expires_at = None;
        replace(&grant)??;
        assert!(!bound.current(&state, &store, 8));
        let waiting = bind(&grant);
        assert!(waiting.current(&state, &store, u64::MAX));
        grant.permissions.insert(Permission::ApprovalsDecide);
        replace(&grant)??;
        assert!(!waiting.current(&state, &store, 8));
        let waiting = bind(&grant);
        assert!(waiting.may_decide());
        assert!(waiting.current(&state, &store, 8));
        grant.revoked_at = Some(11);
        replace(&grant)??;
        assert_eq!(policy.status(&state, &grant, 12, None), Status::Revoked);
        assert!(!waiting.current(&state, &store, 12));
        assert!(!bind(&grant).current(&state, &store, 12));
        Ok(())
    }

    #[test]
    fn changed_composition_and_invalid_claims_restrict_instead_of_erasing_history() {
        let (state, grant) = fixture();
        let restricted = |alter: fn(&mut RuntimeDecisionState, &mut PersonalGrant)| {
            let mut next = state.clone();
            let mut stored = grant.clone();
            alter(&mut next, &mut stored);
            assert_eq!(
                GrantPolicy::new(&next).status(&next, &stored, 8, None),
                Status::Restricted
            );
        };
        restricted(|s, _| s.console.read_only = true);
        restricted(|s, _| s.console.require_app_auth = false);
        restricted(|s, _| s.trusted_oidc.shared_account_tokens = true);
        restricted(|s, _| s.trusted_oidc.jwks_json.clear());
        restricted(|s, _| s.trusted_oidc.discovery_json.clear());
        restricted(|s, _| s.trusted_oidc.require_verified_email = true);
        restricted(|s, _| s.auth.email_allowlist.clear());
        restricted(|_, g| g.audience.push('x'));
        restricted(|_, g| g.issuer.push('x'));
        restricted(|_, g| g.provider = AuthProvider::ServiceIdentity);
        restricted(|_, g| g.subject.clear());
        restricted(|_, g| g.permissions.clear());
        assert_eq!(
            GrantPolicy::new(&state).status(&state, &grant, 8, None),
            Status::Active
        );
    }

    #[test]
    fn custom_expiry_never_wraps_or_means_never() {
        for invalid in [
            Expiration::Duration { seconds: 0 },
            Expiration::Duration {
                seconds: MAX_TTL + 1,
            },
            Expiration::At { epoch_seconds: 42 },
            Expiration::At { epoch_seconds: 41 },
        ] {
            assert_eq!(invalid.deadline(42), Err(Refusal::Invalid));
        }
        assert_eq!(
            Expiration::Duration { seconds: 1 }.deadline(u64::MAX),
            Err(Refusal::Invalid)
        );
        assert_eq!(Expiration::Never {}.deadline(u64::MAX), Ok(None));
        assert_eq!(
            Expiration::At { epoch_seconds: 43 }.deadline(42),
            Ok(Some(43))
        );
    }
}
