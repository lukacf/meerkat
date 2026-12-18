//! Host-side consumption of the portable service declaration emitted by Forge.
//!
//! Installation formats, accounts, grants and operator decisions never enter
//! the declaration. A host resolves the exact project and roster identity it
//! is about to build against its own approved adapters. All lookups are
//! read-only. Other members' adapters are never requested.

use super::{Admission, EmbeddedConnect, Id, PreparedRead, RegistrationError, ServiceAccess};
use meerkat_core::{SessionId, types::ToolName};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use toolkit_package::{DeclaredEffect, ExportRole};

// Forge v1, capability_requirements.py and blueprint-limits.json. Id also
// accepts paths and other Toolkit identifiers outside this wire vocabulary.
const MAX_MEMBERS: usize = 4096;
const MAX_PER_BUCKET: usize = 128;

fn name(s: &str, max: usize) -> bool {
    s.len() <= max
        && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Whether the supplied name has the shape of a fixed Forge roster identity.
pub fn valid_member_identity(s: &str) -> bool {
    s.len() <= 61
        && s.split_once(':').is_some_and(|(class, key)| {
            name(class, 40)
                && (name(key, 20)
                    || (!key.is_empty()
                        && !key.starts_with('0')
                        && key.bytes().all(|b| b.is_ascii_digit())))
        })
}

// Serde's default struct decoder accepts positional arrays too. The JSON
// contract requires objects, including each row, with unique field names.
pub(super) struct Object<T>(pub(super) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Fields<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Fields::<T>(std::marker::PhantomData))
    }
}

fn literal<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    T::deserialize(serde::de::value::StringDeserializer::new(
        String::deserialize(d)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    schema_version: u32,
    project: Id,
    needs: Vec<Object<Row>>,
    may_request: Vec<Object<Row>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    member: Id,
    #[serde(deserialize_with = "literal")]
    role: ExportRole,
    operation: Id,
    resource: Id,
    purpose: Id,
    #[serde(deserialize_with = "literal")]
    effect: DeclaredEffect,
    // Absent on a prerequisite. A present value must be the literal
    // "operator", even on a document supplied without the Forge compiler.
    #[serde(default, deserialize_with = "review")]
    review: bool,
}

fn review<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    if String::deserialize(d)? == "operator" {
        Ok(true)
    } else {
        Err(serde::de::Error::custom("operator review required"))
    }
}

/// A requested operation before installation or grant decisions. The effect
/// comes from the author. A host must verify it independently for each offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectorNeed<'a> {
    pub project: &'a Id,
    pub member: &'a Id,
    pub access: &'a ServiceAccess,
    pub purpose: &'a Id,
    pub effect: &'a DeclaredEffect,
    /// An optional request needs review. A prerequisite must be resolved
    /// before startup. Neither form grants access.
    pub optional: bool,
}

/// A proposal a member can make to its operator. This declaration is
/// never a grant and cannot install a writer in a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteRequest {
    pub member: Id,
    pub access: ServiceAccess,
    pub purpose: Id,
}

/// A declared read for host preflight. Inspection leaves live bindings unchecked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadRequirement<'a> {
    pub project: &'a Id,
    pub member: &'a Id,
    pub access: &'a ServiceAccess,
    pub purpose: &'a Id,
    /// True for requests that require operator review, false for startup
    /// prerequisites. This flag conveys no approval.
    pub operator_reviewed: bool,
}

/// An optional declaration with no destination adapter. It has no published
/// name, server or grant target. Configuring it requires a new preparation
/// of the original plan. This is diagnostic information only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnconfiguredRead {
    pub identity: Id,
    pub operation: Id,
    pub resource: Id,
    pub purpose: Id,
}

/// The complete scope of a read for the host to match against its own policy.
pub struct ReadIntent<'a> {
    pub project: &'a Id,
    pub member: &'a Id,
    pub session: &'a SessionId,
    pub access: &'a ServiceAccess,
    pub purpose: &'a Id,
}

/// The host is responsible for binding these identities to its trusted
/// runtime, checking the actual adapter's effect and current grant, and
/// refusing mismatched purposes. These callbacks must never install software
/// or create an approval as a side effect of reading a declaration.
pub trait ReadResolver {
    /// A stable, host-selected name for the member profile before a session
    /// exists. Portable Meta teams require it for each configured local
    /// optional operation. Returning None leaves no target in an explicitly
    /// partial plan and fails a strict plan.
    /// Standalone sessions can use the name on their prepared adapter.
    fn reviewed_tool_name(
        &self,
        _row: ReadRequirement<'_>,
    ) -> Option<meerkat_core::types::ToolName> {
        None
    }

    /// A current startup prerequisite. Missing bindings stop the build.
    fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>>;

    /// Supply a scoped provider for a name Core will hold back until
    /// granted. Its data revision identifies the binding, never approval.
    fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>>;
}

#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("invalid service requirements or wrong project")]
    InvalidDeclaration,
    #[error("embedded service requirements support read-only service operations")]
    UnsupportedOperation,
    #[error("host could not resolve a declared read for this member")]
    Unresolved,
    #[error(transparent)]
    Registration(#[from] RegistrationError),
}

struct Requirement {
    purpose: Id,
    effect: DeclaredEffect,
    admission: Admission,
}

impl Requirement {
    fn view<'a>(
        &'a self,
        project: &'a Id,
        member: &'a Id,
        access: &'a ServiceAccess,
    ) -> ReadRequirement<'a> {
        ReadRequirement {
            project,
            member,
            access,
            purpose: &self.purpose,
            operator_reviewed: matches!(self.admission, Admission::Optional { .. }),
        }
    }
}

#[derive(Default)]
struct Member {
    scopes: BTreeMap<ServiceAccess, Requirement>,
    request_count: usize,
}

/// Validated declarations indexed by exact roster identity. Share this across
/// builds of the same reviewed project. Each session resolves fresh adapters.
pub struct ReadPlan {
    project: Id,
    members: BTreeMap<Id, Member>,
}

impl ReadPlan {
    /// Parse the complete Forge v1 declaration before consulting any adapter.
    /// The host owns the expected project, roster and member policy.
    pub fn parse(project: &str, bytes: &[u8]) -> Result<Self, PlanError> {
        let Object(plan): Object<Declaration> =
            serde_json::from_slice(bytes).map_err(|_| PlanError::InvalidDeclaration)?;
        if plan.schema_version != 1
            || plan.project.as_str() != project
            || project.len() < 2
            || !name(project, 40)
            || project.contains('_')
        {
            return Err(PlanError::InvalidDeclaration);
        }

        let mut members = BTreeMap::<Id, Member>::new();
        for (requestable, rows) in [(false, plan.needs), (true, plan.may_request)] {
            for Object(row) in rows {
                let op = row.operation.as_str();
                if row.review != requestable
                    || row.role != ExportRole::ServiceConnector
                    || row.effect == DeclaredEffect::Unknown
                    || !valid_member_identity(row.member.as_str())
                    || !op.contains('.')
                    || !op.split('.').all(|part| name(part, 192))
                    || !name(row.resource.as_str(), 80)
                    || !name(row.purpose.as_str(), 80)
                {
                    return Err(PlanError::InvalidDeclaration);
                }
                let member = members.entry(row.member).or_default();
                let count = if requestable {
                    member.request_count
                } else {
                    member.scopes.len()
                };
                let access = ServiceAccess {
                    operation: row.operation,
                    resource: row.resource,
                };
                let requirement = Requirement {
                    purpose: row.purpose,
                    effect: row.effect,
                    admission: if requestable {
                        Admission::Optional {
                            reviewed_name: None,
                        }
                    } else {
                        Admission::Required
                    },
                };
                if count >= MAX_PER_BUCKET || member.scopes.insert(access, requirement).is_some() {
                    return Err(PlanError::InvalidDeclaration);
                }
                member.request_count += usize::from(requestable);
                if members.len() > MAX_MEMBERS {
                    return Err(PlanError::InvalidDeclaration);
                }
            }
        }
        // One operation has the same declared effect across resources,
        // members and buckets. Borrow the keys from the finished index.
        let mut effects = HashMap::new();
        for member in members.values() {
            for (access, row) in &member.scopes {
                if effects
                    .insert(&access.operation, &row.effect)
                    .is_some_and(|old| old != &row.effect)
                {
                    return Err(PlanError::InvalidDeclaration);
                }
            }
        }
        Ok(Self {
            project: plan.project,
            members,
        })
    }

    /// Exact identities with declarations, for matching against a trusted roster.
    pub fn members(&self) -> impl Iterator<Item = &str> {
        self.members.keys().map(Id::as_str)
    }

    /// Inspect all declared operations for software discovery, including
    /// writes. This does not widen the read-only adapter or permit execution.
    pub fn connector_needs(&self) -> impl Iterator<Item = ConnectorNeed<'_>> {
        self.members.iter().flat_map(move |(member, rows)| {
            rows.scopes.iter().map(move |(access, row)| ConnectorNeed {
                project: &self.project,
                member,
                access,
                purpose: &row.purpose,
                effect: &row.effect,
                optional: matches!(row.admission, Admission::Optional { .. }),
            })
        })
    }

    /// Separate operator-reviewed write proposals from the session read
    /// plan. A host must handle all returned proposals or refuse import.
    /// No mandatory action can be discarded to obtain a runnable plan.
    pub fn into_reads_and_write_requests(mut self) -> Result<(Self, Vec<WriteRequest>), PlanError> {
        let mut requests = Vec::new();
        for (member, rows) in &mut self.members {
            rows.scopes.retain(|access, row| {
                if row.effect == DeclaredEffect::Write
                    && matches!(row.admission, Admission::Optional { .. })
                {
                    requests.push(WriteRequest {
                        member: member.clone(),
                        access: access.clone(),
                        purpose: row.purpose.clone(),
                    });
                    rows.request_count -= 1;
                    false
                } else {
                    true
                }
            });
        }
        self.members.retain(|_, rows| !rows.scopes.is_empty());
        self.validate_reads()?;
        Ok((self, requests))
    }

    /// Inspect the whole plan before creating sessions, ordered by member,
    /// operation and resource. Reject any non-read before yielding a row.
    /// Hosts must still resolve each session with [`Self::for_member`].
    pub fn requirements(&self) -> Result<impl Iterator<Item = ReadRequirement<'_>>, PlanError> {
        self.validate_reads()?;
        Ok(self.members.iter().flat_map(move |(member, rows)| {
            rows.scopes
                .iter()
                .map(move |(access, row)| row.view(&self.project, member, access))
        }))
    }

    /// Move one optional scope to a native MCP profile instead of installing
    /// a second local adapter. The host must install the reviewed server, its
    /// native gate and its call policy together before starting the member.
    pub fn take_mcp_read(
        &mut self,
        project: &Id,
        member: &Id,
        read: &super::McpRead,
    ) -> Result<(), PlanError> {
        self.take_native_read(
            project,
            member,
            read,
            Admission::Optional {
                reviewed_name: None,
            },
        )
    }

    /// Move one required read to a host-authorized native MCP profile.
    /// Optional reads can never be consumed through this path. The host must
    /// install the pinned server, account and call policy for this member.
    pub fn take_startup_mcp_read(
        &mut self,
        project: &Id,
        member: &Id,
        read: &super::McpRead,
    ) -> Result<(), PlanError> {
        self.take_native_read(project, member, read, Admission::Required)
    }

    fn take_native_read(
        &mut self,
        project: &Id,
        member: &Id,
        read: &super::McpRead,
        expected: Admission,
    ) -> Result<(), PlanError> {
        let rows = self.members.get_mut(member).ok_or(PlanError::Unresolved)?;
        let row = rows.scopes.get(&read.access).ok_or(PlanError::Unresolved)?;
        if project != &self.project
            || row.purpose != read.purpose
            || row.effect != DeclaredEffect::Read
            || row.admission != expected
            || !super::valid_tool_name(&read.tool)
        {
            return Err(PlanError::Unresolved);
        }
        rows.scopes.remove(&read.access);
        if matches!(expected, Admission::Optional { .. }) {
            rows.request_count -= 1;
        }
        if rows.scopes.is_empty() {
            self.members.remove(member);
        }
        Ok(())
    }

    /// Bind each optional scope to one destination name before projecting
    /// the member gates. Session builds must publish exactly that name.
    /// A pin carries no approval and cannot be changed on the same plan.
    pub fn with_reviewed_names(self, resolver: &dyn ReadResolver) -> Result<Self, PlanError> {
        self.bind_names(resolver, false).map(|(plan, _)| plan)
    }

    /// Bind all available optional names and return absent optional scopes
    /// separately. Never downgrade a missing prerequisite, invalid adapter
    /// name or lost pin to an unconfigured read.
    pub fn with_available_names(
        self,
        resolver: &dyn ReadResolver,
    ) -> Result<(Self, Vec<UnconfiguredRead>), PlanError> {
        self.bind_names(resolver, true)
    }

    fn bind_names(
        mut self,
        resolver: &dyn ReadResolver,
        allow_missing: bool,
    ) -> Result<(Self, Vec<UnconfiguredRead>), PlanError> {
        self.validate_reads()?;
        let mut missing = Vec::new();
        for (member, rows) in &mut self.members {
            for (access, row) in &mut rows.scopes {
                let Admission::Optional { reviewed_name } = &row.admission else {
                    continue;
                };
                let Some(name) =
                    resolver.reviewed_tool_name(row.view(&self.project, member, access))
                else {
                    if !allow_missing || reviewed_name.is_some() {
                        return Err(PlanError::Unresolved);
                    }
                    rows.request_count -= 1;
                    missing.push(UnconfiguredRead {
                        identity: member.clone(),
                        operation: access.operation.clone(),
                        resource: access.resource.clone(),
                        purpose: row.purpose.clone(),
                    });
                    continue;
                };
                if !super::valid_tool_name(name.as_str()) {
                    return Err(PlanError::Unresolved);
                }
                if reviewed_name.as_ref().is_some_and(|old| old != &name) {
                    return Err(RegistrationError::ReviewedNameMismatch.into());
                }
                row.admission = Admission::Optional {
                    reviewed_name: Some(name),
                };
            }
            rows.scopes.retain(|_, row| {
                !matches!(
                    row.admission,
                    Admission::Optional {
                        reviewed_name: None
                    }
                )
            });
        }
        self.members.retain(|_, rows| !rows.scopes.is_empty());
        Ok((self, missing))
    }

    /// The destination names captured by [Self::with_reviewed_names], in
    /// requirement order. Unbound plans have no reviewed names.
    pub fn reviewed_tools(&self) -> impl Iterator<Item = (ReadRequirement<'_>, &ToolName)> {
        self.members.iter().flat_map(move |(member, rows)| {
            rows.scopes.iter().filter_map(move |(access, row)| {
                let Admission::Optional {
                    reviewed_name: Some(name),
                } = &row.admission
                else {
                    return None;
                };
                Some((row.view(&self.project, member, access), name))
            })
        })
    }

    /// Check the entire declaration before starting a read-only team.
    pub fn validate_reads(&self) -> Result<(), PlanError> {
        if self
            .members
            .values()
            .flat_map(|m| m.scopes.values())
            .any(|row| row.effect != DeclaredEffect::Read)
        {
            return Err(PlanError::UnsupportedOperation);
        }
        Ok(())
    }

    /// Resolve only this host-selected member for this session. A member
    /// without declarations keeps its existing tool chain unchanged.
    pub fn for_member(
        &self,
        session: SessionId,
        member: &str,
        resolver: &dyn ReadResolver,
    ) -> Result<Option<EmbeddedConnect>, PlanError> {
        let member = Id::new(member).map_err(|_| PlanError::InvalidDeclaration)?;
        let Some(rows) = self.members.get(&member) else {
            return Ok(None);
        };
        if rows
            .scopes
            .values()
            .any(|row| row.effect != DeclaredEffect::Read)
        {
            return Err(PlanError::UnsupportedOperation);
        }
        let mut operations = Vec::with_capacity(rows.scopes.len());
        for (access, row) in &rows.scopes {
            let intent = ReadIntent {
                project: &self.project,
                member: &member,
                session: &session,
                access,
                purpose: &row.purpose,
            };
            let owner = match row.admission {
                Admission::Optional { .. } => resolver.operator_reviewed(intent),
                Admission::Required => resolver.required(intent),
            }
            .ok_or(PlanError::Unresolved)?;
            operations.push((access.clone(), owner, row.admission.clone()));
        }
        Ok(Some(EmbeddedConnect::register(session, operations)?))
    }
}

impl EmbeddedConnect {
    /// Resolve one trusted member from a reviewed declaration. For several
    /// members, parse once with [`ReadPlan::parse`] and reuse the index.
    pub fn from_requirements(
        session: SessionId,
        project: &str,
        member: &str,
        bytes: &[u8],
        resolver: &dyn ReadResolver,
    ) -> Result<Option<Self>, PlanError> {
        ReadPlan::parse(project, bytes)?.for_member(session, member, resolver)
    }
}
