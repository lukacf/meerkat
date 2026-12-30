//! Transaction adapter for the announcement registration owner. The
//! persisted record is the checkpoint. A rejected operation, an incomplete
//! cascade or a failed write cannot publish a new checkpoint.

mod machine;
use super::{
    declarations::{DeclarationStatus, RoleTemplate, role_child_id, role_template_candidate},
    sources::{AnnouncementSource, SourceChange, SourceState},
    store::{DeclarationMark, RoleChild, RoleChildStatus},
    types::{
        AnnouncementStoreError as Error, Result, Subscription, SubscriptionChange, SubscriptionEnd,
        SubscriptionId, SubscriptionState,
    },
};
pub(super) use machine::RegistrationEffect as Effect;
use machine::{
    AnnouncementRegistrationMachineState as State, Owner, RegistrationInput as Input,
    RegistrationPhase as Phase,
};

/// The caller supplies this fact through the store method, never through
/// an operation id, subscription id or any field of the wire request.
#[derive(Clone, Copy)]
pub(super) enum DirectPut {
    Runtime,
    Declaration,
}

impl DirectPut {
    /// Check the current issuer even on replay. A receipt alone cannot
    /// attest to a declaration after retention removed the installation.
    /// Caller replays still answer the original throughout retention.
    pub fn installation(
        self,
        replay: bool,
        read: impl FnOnce() -> Result<Option<MemberRecord>>,
    ) -> Result<InstallationBy<'static>> {
        match self {
            Self::Runtime => Ok(InstallationBy::Independent),
            Self::Declaration => {
                if let Some(member) = read()? {
                    member.check_declaration()?;
                } else if replay {
                    return Err(Error::OperationReused);
                }
                Ok(InstallationBy::Declared)
            }
        }
    }
}

/// Creation takes an explicit issuer. Only a role template can install
/// its member as a child.
pub(super) enum InstallationBy<'a> {
    Independent,
    Declared,
    Template(&'a RoleTemplate),
}

/// A compatibility read from a database written before issuer receipts.
pub(super) enum LegacyBinding {
    RoleLink,
    Independent,
    Declared,
}

impl LegacyBinding {
    fn issuer(self, child: &RoleChild) -> Issuer {
        match self {
            Self::RoleLink => Issuer::Template(child.template_id.clone()),
            Self::Independent => Issuer::Independent,
            Self::Declared => Issuer::Declared,
        }
    }

    /// Before recording a new role refusal, retain any earlier direct
    /// installation just as we retain the prior role link.
    pub fn with_declaration(self, mark: Option<&DeclarationMark>) -> Self {
        match self {
            Self::Independent if mark.is_some_and(|mark| mark.managed && !mark.template) => {
                Self::Declared
            }
            other => other,
        }
    }
}

pub(super) fn inconsistent() -> Error {
    Error::Storage("inconsistent announcement registration or disposition".into())
}

#[must_use]
pub(super) struct Decision {
    effect: Effect,
    state: State,
    template: Option<SubscriptionId>,
}

impl Decision {
    pub fn effect(&self) -> &Effect {
        &self.effect
    }
    pub fn revision(&self) -> u64 {
        self.state.revision
    }
    pub fn generation(&self) -> u64 {
        self.state.generation
    }

    pub fn subscription_state(&self) -> Result<SubscriptionState> {
        if self.state.source {
            return Err(inconsistent());
        }
        SubscriptionState::from_registration_phase(self.state.registration_phase)
    }

    /// Installation is a fact of the original creation. The same id may
    /// be proposed by a role and an independent subscription, even for
    /// the same member. Only a successful creation binds a child.
    pub fn install(
        self,
        subscription: Subscription,
        role: InstallationBy<'_>,
    ) -> Result<MemberRecord> {
        if self.effect != Effect::Created
            || self.state.template
            || self.state.source
            || subscription.revision != self.revision()
            || subscription.state != self.subscription_state()?
        {
            return Err(inconsistent());
        }
        let issuer = match role {
            InstallationBy::Independent => Issuer::Independent,
            InstallationBy::Declared => Issuer::Declared,
            InstallationBy::Template(template) => {
                if role_child_id(&template.id, &subscription.member)? != subscription.id {
                    return Err(inconsistent());
                }
                Issuer::Template(template.id.clone())
            }
        };
        Ok(MemberRecord {
            subscription,
            issued_by: issuer,
        })
    }

    /// Only the parent effect can authorize a cascade. The original host
    /// request cannot be used as a command to a child.
    pub fn into_cascade(self) -> Result<Cascade> {
        let change = match self.effect {
            Effect::Paused {
                cascade: true,
                clear_parent_pause: false,
            } => SubscriptionChange::Pause,
            Effect::Renewed {
                cascade: true,
                clear_parent_pause: false,
            } => SubscriptionChange::Resume,
            Effect::Cancel { cascade: true } => SubscriptionChange::Cancel,
            _ => return Err(inconsistent()),
        };
        Ok(Cascade {
            template: self.template.ok_or_else(inconsistent)?,
            change,
        })
    }

    pub fn source_state(&self) -> Result<SourceState> {
        if !self.state.source {
            return Err(inconsistent());
        }
        SourceState::from_registration_phase(self.state.registration_phase)
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Issuer {
    Independent,
    Declared,
    Template(SubscriptionId),
    // Only the absence of the field can select the previous format.
    #[default]
    #[serde(skip)]
    PriorFormat,
}

impl Issuer {
    fn prior_format(&self) -> bool {
        matches!(self, Self::PriorFormat)
    }
}

/// Private storage envelope. The issuer is immutable for the lifetime
/// of the subscription. It disappears when retention removes the row.
/// Public subscriptions and operation receipts retain their wire shape.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct MemberRecord {
    #[serde(flatten)]
    pub(super) subscription: Subscription,
    #[serde(default, skip_serializing_if = "Issuer::prior_format")]
    issued_by: Issuer,
}

impl MemberRecord {
    pub fn state(&self) -> SubscriptionState {
        self.subscription.state
    }

    /// A direct edit can supersede a template hold. Locate at most one
    /// candidate for the issued effect. Before issuer receipts, the role
    /// child key only locates the link. The link must still establish the
    /// installation through `linked_to` before any write.
    pub fn pause_link(&self, decision: &Decision) -> Option<SubscriptionId> {
        match decision.effect() {
            Effect::Paused {
                clear_parent_pause: true,
                ..
            }
            | Effect::Renewed {
                clear_parent_pause: true,
                ..
            } => {}
            _ => return None,
        }
        match &self.issued_by {
            Issuer::Independent | Issuer::Declared => None,
            Issuer::Template(template) => Some(template.clone()),
            Issuer::PriorFormat => {
                role_template_candidate(&self.subscription.id, &self.subscription.member)
            }
        }
    }

    /// An old declaration mark belongs to the installation that earned
    /// it. It cannot authorize a change to a new occupant of the slot.
    pub fn check_declaration(&self) -> Result<()> {
        match self.issued_by {
            Issuer::Declared | Issuer::PriorFormat => Ok(()),
            Issuer::Independent | Issuer::Template(_) => Err(Error::SubscriptionIdTaken {
                subscription_id: self.subscription.id.clone(),
            }),
        }
    }

    /// A pending request can name an occupied id. Recover only the
    /// registration installed for this particular child. An unrelated
    /// occupant is still present when the transaction tries a fresh put.
    pub fn linked_to(
        &mut self,
        child: &RoleChild,
        legacy: impl FnOnce() -> Result<LegacyBinding>,
    ) -> Result<bool> {
        if self.issued_by.prior_format() {
            self.issued_by = legacy()?.issuer(child);
        }
        Ok(self.child_owner(child)?.is_some())
    }

    /// A direct edit reads the link without rewriting the installation.
    /// A legacy role refusal rules out this template, but says nothing
    /// about whether a direct declaration installed the subscription.
    pub fn pause_belongs_to(
        &self,
        child: &RoleChild,
        legacy: impl FnOnce() -> Result<LegacyBinding>,
    ) -> Result<bool> {
        let owner = if self.issued_by.prior_format() {
            self.child_owner_for(child, &legacy()?.issuer(child))?
        } else {
            self.child_owner(child)?
        };
        Ok(owner.is_some() && child.paused_by_template)
    }

    fn child_owner(&self, child: &RoleChild) -> Result<Option<Owner>> {
        self.child_owner_for(child, &self.issued_by)
    }

    fn child_owner_for(&self, child: &RoleChild, issuer: &Issuer) -> Result<Option<Owner>> {
        if child.subscription_id != self.subscription.id {
            return Err(inconsistent());
        }
        match issuer {
            Issuer::Template(template)
                if *template == child.template_id && child.member == self.subscription.member =>
            {
                Row::Member(Some(&self.subscription)).owner().map(Some)
            }
            Issuer::Template(_) | Issuer::Independent | Issuer::Declared => Ok(None),
            Issuer::PriorFormat => Err(inconsistent()),
        }
    }
}

/// The row that this transaction read. Idempotent operation replay is a
/// read of an earlier receipt and never enters here.
#[derive(Clone, Copy)]
pub(super) enum Row<'a> {
    Member(Option<&'a Subscription>),
    Template(Option<&'a RoleTemplate>),
    Source(Option<&'a AnnouncementSource>),
}

// One exhaustive mapping for each durable shape. Writeback, recovery
// and the index all use the same pairs. Vacant has no stored row.
macro_rules! checkpoint_states {
    ($record:ident => $($variant:ident),+) => {
        impl $record {
            fn registration_phase(self) -> Phase {
                match self { $(Self::$variant => Phase::$variant,)+ }
            }

            fn from_registration_phase(phase: Phase) -> Result<Self> {
                match phase {
                    $(Phase::$variant => Ok(Self::$variant),)+
                    _ => Err(inconsistent()),
                }
            }

            fn indexed_labels(include: fn(Phase) -> bool) -> Vec<&'static str> {
                [$(Self::$variant),+].into_iter()
                    .filter(|state| include(state.registration_phase()))
                    .map(Self::as_str)
                    .collect()
            }
        }
    };
}

checkpoint_states!(SubscriptionState => Active, Paused, Cancelled, Ended);
checkpoint_states!(SourceState => Active, Paused, Ended);

pub(super) fn delivery_ready(state: SubscriptionState) -> bool {
    state.registration_phase().ready()
}

pub(super) fn retains_subscription(state: SubscriptionState) -> bool {
    state.registration_phase().retains_registration()
}

/// Phase-only projections, for the indexed reads inside a transaction.
/// An index cannot establish a revision, end cause or permission to edit.
pub(super) enum Index {
    Retained,
    Retired,
    Ready,
    Paused,
    RetiredSources,
    RetiredTemplates,
}

impl Index {
    pub fn labels(self) -> Vec<&'static str> {
        match self {
            Self::Retained => SubscriptionState::indexed_labels(Phase::retains_registration),
            Self::Retired => {
                SubscriptionState::indexed_labels(|phase| !phase.retains_registration())
            }
            Self::Ready => SubscriptionState::indexed_labels(Phase::ready),
            Self::Paused => SubscriptionState::indexed_labels(Phase::paused),
            Self::RetiredSources => {
                SourceState::indexed_labels(|phase| !phase.retains_registration())
            }
            Self::RetiredTemplates => SubscriptionState::indexed_labels(|phase| {
                phase.allowed_on_template() && !phase.retains_registration()
            }),
        }
    }
}

impl Row<'_> {
    fn owner(self) -> Result<Owner> {
        let (registration_phase, revision, generation, template, source) = match self {
            Self::Member(Some(row)) => {
                let phase = row.state.registration_phase();
                // Only an ended checkpoint carries member end evidence.
                if (phase == Phase::Ended) != row.ended.is_some() {
                    return Err(Error::Storage(format!(
                        "subscription {} has inconsistent end evidence",
                        row.id
                    )));
                }
                (phase, row.revision, 0, false, false)
            }
            Self::Template(Some(row)) => {
                (row.state.registration_phase(), row.revision, 0, true, false)
            }
            Self::Source(Some(row)) => {
                let phase = row.state.registration_phase();
                (phase, row.revision, row.generation, false, true)
            }
            Self::Member(None) | Self::Template(None) | Self::Source(None) => {
                return Ok(Owner::new());
            }
        };
        Owner::recover_from_state(State {
            registration_phase,
            revision,
            generation,
            template,
            source,
        })
        .map_err(|_| inconsistent())
    }

    fn refusal(self, effect: Effect) -> Error {
        match (self, effect) {
            (Self::Member(Some(row)), cause @ (Effect::WasCancelled | Effect::HasEnded)) => {
                match Retirement::from_effect(row, cause) {
                    Ok(end) => end.refusal(),
                    Err(error) => error,
                }
            }
            (Self::Template(Some(_)), Effect::WasCancelled) => Error::SubscriptionCancelled,
            (Self::Source(Some(_)), Effect::HasEnded) => Error::SourceEnded,
            (Self::Source(Some(_)), Effect::Idle) => Error::SourcePaused,
            (Self::Member(Some(row)), Effect::Stale) => Error::StaleRevision {
                current: row.revision,
            },
            (Self::Template(Some(row)), Effect::Stale) => Error::StaleRevision {
                current: row.revision,
            },
            (Self::Source(Some(row)), Effect::Stale) => Error::SourceStaleRevision {
                revision: row.revision,
                generation: row.generation,
                cursor: row.cursor.clone(),
            },
            (Self::Source(None), Effect::Missing) => Error::UnknownSource,
            (Self::Template(None) | Self::Member(None), Effect::Missing) => {
                Error::UnknownSubscription
            }
            _ => inconsistent(),
        }
    }

    fn command(self, expected: Option<u64>, input: Input) -> Result<Decision> {
        let mut owner = self.owner()?;
        if let Some(expected) = expected {
            match owner
                .step(Input::Begin { expected })
                .ok_or_else(inconsistent)?
            {
                Effect::Edit => {}
                refusal => return Err(self.refusal(refusal)),
            }
        }
        let effect = owner.step(input).ok_or_else(inconsistent)?;
        if let Effect::Stale = effect {
            return Err(self.refusal(effect));
        }
        Ok(Decision {
            effect,
            state: owner.state().clone(),
            template: match self {
                Self::Template(Some(template)) => Some(template.id.clone()),
                _ => None,
            },
        })
    }

    pub fn put(self, expected: Option<u64>, replace_generation: bool) -> Result<Decision> {
        let input = match (expected, self) {
            (None, Self::Member(_)) => Input::Subscribe,
            (None, Self::Template(_)) => Input::Declare,
            (None, Self::Source(_)) => Input::Collect,
            (Some(_), Self::Source(_)) if replace_generation => Input::ReplaceGeneration,
            (Some(_), _) => Input::Reconfigure,
        };
        self.command(expected, input)
    }

    pub fn change(self, expected: u64, change: SubscriptionChange) -> Result<Decision> {
        self.change_via(expected, change, None)
    }

    pub fn change_via(
        self,
        expected: u64,
        change: SubscriptionChange,
        parent: Option<&Child>,
    ) -> Result<Decision> {
        if parent.is_some_and(|instruction| instruction.change() != Some(change)) {
            return Err(inconsistent());
        }
        let via_parent = parent.is_some();
        let input = match change {
            SubscriptionChange::Pause => Input::Pause { via_parent },
            SubscriptionChange::Resume => Input::Resume { via_parent },
            SubscriptionChange::Cancel => Input::Cancel,
        };
        self.command(Some(expected), input)
    }

    pub fn change_source(self, expected: u64, change: SourceChange) -> Result<Decision> {
        let input = match change {
            SourceChange::Pause => Input::Pause { via_parent: false },
            SourceChange::Resume { rebaseline: true } => Input::Rebaseline,
            SourceChange::Resume { rebaseline: false } => Input::Resume { via_parent: false },
            SourceChange::End => Input::Finish,
        };
        self.command(Some(expected), input)
    }

    pub fn source_gone(self) -> Result<Decision> {
        self.command(None, Input::SourceGone)
    }

    pub fn maintain_child(self, expected: u64, selector: bool, delivery: bool) -> Result<Decision> {
        self.command(Some(expected), Input::Maintain { selector, delivery })
    }

    pub fn lost_member(self, before: bool) -> Result<Decision> {
        self.command(None, Input::MemberGone { before })
    }

    pub fn prune(self, affected: bool, last: bool, home: bool) -> Result<Decision> {
        self.command(
            None,
            Input::Prune {
                affected,
                last,
                home,
            },
        )
    }

    /// A declaration can be reconciled only from a valid checkpoint.
    pub fn is_live(self) -> Result<bool> {
        Ok(self
            .owner()?
            .state()
            .registration_phase
            .retains_registration())
    }

    /// The caller may skip a stale expansion or failure report. A corrupt
    /// checkpoint is always a read failure.
    pub fn current(self, expected: u64) -> Result<bool> {
        match self
            .owner()?
            .step(Input::Observe { expected })
            .ok_or_else(inconsistent)?
        {
            Effect::Current => Ok(true),
            Effect::Idle | Effect::Stale | Effect::WasCancelled | Effect::HasEnded => Ok(false),
            _ => Err(inconsistent()),
        }
    }

    pub fn require_current(self, expected: u64) -> Result<()> {
        match self
            .owner()?
            .step(Input::Observe { expected })
            .ok_or_else(inconsistent)?
        {
            Effect::Current => Ok(()),
            refusal => Err(self.refusal(refusal)),
        }
    }
}

/// Only an issued template instruction can construct a cascade.
#[must_use]
pub(super) struct Cascade {
    template: SubscriptionId,
    change: SubscriptionChange,
}

impl Cascade {
    pub fn template(&self) -> &SubscriptionId {
        &self.template
    }

    pub fn child(&self, child: &RoleChild, row: Option<&MemberRecord>) -> Result<Child> {
        if self.template != child.template_id {
            return Err(inconsistent());
        }
        let held = child.paused_by_template;
        let input = match self.change {
            SubscriptionChange::Pause => Input::ParentPause { held },
            SubscriptionChange::Resume => Input::ParentResume { held },
            SubscriptionChange::Cancel => Input::ParentCancel,
        };
        let mut owner = match row {
            Some(stored) => stored.child_owner(child)?.ok_or_else(inconsistent)?,
            None => Owner::new(),
        };
        match owner.step(input).ok_or_else(inconsistent)? {
            Effect::Child {
                issue,
                retain_pause,
                forget,
            } => Ok(Child {
                change: issue.then_some(self.change),
                retain_pause,
                forget,
            }),
            _ => Err(inconsistent()),
        }
    }
}

#[must_use]
pub(super) struct Child {
    change: Option<SubscriptionChange>,
    retain_pause: bool,
    forget: bool,
}

impl Child {
    pub fn change(&self) -> Option<SubscriptionChange> {
        self.change
    }
    pub fn retain_pause(&self) -> bool {
        self.retain_pause
    }
    pub fn forget(&self) -> bool {
        self.forget
    }
}

/// The durable declaration mark and the role-child link record which
/// installation has already taken place. Neither a changed declaration
/// nor a pending proposal attests to that installation.
pub(super) struct Installation {
    managed: bool,
    matching: bool,
    installed: bool,
}

impl Installation {
    pub fn declared(before: Option<&DeclarationMark>, digest: &str) -> Self {
        Self {
            managed: before.is_some_and(|mark| mark.managed),
            matching: before.is_some_and(|mark| mark.digest == digest),
            installed: before.is_some_and(|mark| {
                matches!(
                    mark.status,
                    DeclarationStatus::Applied | DeclarationStatus::Suppressed
                )
            }),
        }
    }

    pub fn held(&self) -> bool {
        Owner::holds_installation(self.managed, self.matching, self.installed)
    }

    /// The caller has observed an empty slot. An unavailable read
    /// must never reach this command. A proposal still has to pass
    /// Subscribe against the row in the write transaction.
    pub fn keep_absent(&self) -> Result<bool> {
        match Owner::new().step(Input::ReconcileMissing {
            managed: self.managed,
            matching: self.matching,
            installed: self.installed,
        }) {
            Some(Effect::KeepAbsent) => Ok(true),
            Some(Effect::ProposePut) => Ok(false),
            _ => Err(inconsistent()),
        }
    }
}

/// A pending child has yet to install this template's selection. Replacing
/// the template explicitly resets or removes a suppressed link.
pub(super) fn child_held(child: &RoleChild, state: Option<SubscriptionState>) -> Result<bool> {
    let installation = Installation {
        managed: true,
        matching: true,
        installed: match child.status {
            RoleChildStatus::Pending => false,
            RoleChildStatus::Applied | RoleChildStatus::Left | RoleChildStatus::Suppressed => true,
        },
    };
    match state {
        None => installation.keep_absent(),
        Some(state) if !state.is_live() => Ok(installation.held()),
        Some(_) => Ok(child.status == RoleChildStatus::Suppressed),
    }
}

/// Interest in a sealed batch is a projection of its registrations.
/// An inactive child carries no right to wake one.
pub(super) enum Interest<'a> {
    Active,
    Paused,
    Gone(Retirement<'a>),
}

/// Only a confirmed member end or cancellation can retire a declaration.
/// An unreadable checkpoint cannot be converted into either.
#[derive(Clone, Copy, Debug)]
pub(super) struct Retirement<'a>(Reason<'a>);

#[derive(Clone, Copy, Debug)]
enum Reason<'a> {
    Cancelled,
    Ended(&'a SubscriptionEnd),
}

impl<'a> Retirement<'a> {
    fn from_effect(row: &'a Subscription, effect: Effect) -> Result<Self> {
        match effect {
            Effect::WasCancelled => Ok(Self(Reason::Cancelled)),
            Effect::HasEnded => row
                .ended
                .as_ref()
                .map(|end| Self(Reason::Ended(end)))
                .ok_or_else(inconsistent),
            _ => Err(inconsistent()),
        }
    }

    pub fn state(self) -> SubscriptionState {
        match self.0 {
            Reason::Cancelled => SubscriptionState::Cancelled,
            Reason::Ended(_) => SubscriptionState::Ended,
        }
    }

    pub fn refusal(self) -> Error {
        match self.0 {
            Reason::Cancelled => Error::SubscriptionCancelled,
            Reason::Ended(end) => Error::SubscriptionEnded { end: end.clone() },
        }
    }
}

pub(super) fn retirement(row: &Subscription) -> Result<Option<Retirement<'_>>> {
    Ok(match interest(row)? {
        Interest::Gone(end) => Some(end),
        Interest::Active | Interest::Paused => None,
    })
}

pub(super) fn interest(row: &Subscription) -> Result<Interest<'_>> {
    let mut owner = Row::Member(Some(row)).owner()?;
    match owner
        .step(Input::Observe {
            expected: row.revision,
        })
        .ok_or_else(inconsistent)?
    {
        Effect::Current => Ok(Interest::Active),
        Effect::Idle => Ok(Interest::Paused),
        end @ (Effect::HasEnded | Effect::WasCancelled) => {
            Retirement::from_effect(row, end).map(Interest::Gone)
        }
        _ => Err(inconsistent()),
    }
}
