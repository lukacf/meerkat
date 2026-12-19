//! Transaction adapter for the announcement registration owner. The
//! persisted record is the checkpoint. A rejected operation, an incomplete
//! cascade or a failed write cannot publish a new checkpoint.

mod machine;
use super::{
    declarations::RoleTemplate,
    sources::{AnnouncementSource, SourceChange, SourceState},
    types::{
        AnnouncementStoreError as Error, Result, Subscription, SubscriptionChange, SubscriptionEnd,
        SubscriptionState,
    },
};
pub(super) use machine::RegistrationEffect as Effect;
use machine::{
    AnnouncementRegistrationMachineState as State, Owner, RegistrationInput as Input,
    RegistrationPhase as Phase,
};

pub(super) fn inconsistent() -> Error {
    Error::Storage("inconsistent announcement registration or disposition".into())
}

pub(super) struct Decision {
    pub effect: Effect,
    phase: Phase,
    pub revision: u64,
    pub generation: u64,
}

impl Decision {
    pub fn subscription_state(&self) -> Result<SubscriptionState> {
        Ok(match self.phase {
            Phase::Active => SubscriptionState::Active,
            Phase::Paused => SubscriptionState::Paused,
            Phase::Cancelled => SubscriptionState::Cancelled,
            Phase::Ended => SubscriptionState::Ended,
            _ => return Err(inconsistent()),
        })
    }

    /// Only the parent effect can authorize a cascade. The original host
    /// request cannot be used as a command to a child.
    pub fn cascade(&self) -> Result<Cascade> {
        Ok(Cascade(match self.effect {
            Effect::Paused { cascade: true } => SubscriptionChange::Pause,
            Effect::Renewed { cascade: true } => SubscriptionChange::Resume,
            Effect::Cancel { cascade: true } => SubscriptionChange::Cancel,
            _ => return Err(inconsistent()),
        }))
    }

    pub fn source_state(&self) -> Result<SourceState> {
        Ok(match self.phase {
            Phase::Active => SourceState::Active,
            Phase::Paused => SourceState::Paused,
            Phase::Ended => SourceState::Ended,
            _ => return Err(inconsistent()),
        })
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

fn phase(value: SubscriptionState) -> Phase {
    match value {
        SubscriptionState::Active => Phase::Active,
        SubscriptionState::Paused => Phase::Paused,
        SubscriptionState::Cancelled => Phase::Cancelled,
        SubscriptionState::Ended => Phase::Ended,
    }
}

pub(super) fn retains_subscription(state: SubscriptionState) -> bool {
    phase(state).retains_registration()
}

impl Row<'_> {
    fn owner(self) -> Result<Owner> {
        let (registration_phase, revision, generation, template, source) = match self {
            Self::Member(Some(row)) => {
                let phase = phase(row.state);
                // Only an ended checkpoint carries member end evidence.
                if (phase == Phase::Ended) != row.ended.is_some() {
                    return Err(Error::Storage(format!(
                        "subscription {} has inconsistent end evidence",
                        row.id
                    )));
                }
                (phase, row.revision, 0, false, false)
            }
            Self::Template(Some(row)) => (phase(row.state), row.revision, 0, true, false),
            Self::Source(Some(row)) => {
                let phase = match row.state {
                    SourceState::Active => Phase::Active,
                    SourceState::Paused => Phase::Paused,
                    SourceState::Ended => Phase::Ended,
                };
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
        let state = owner.state();
        Ok(Decision {
            effect,
            phase: state.registration_phase,
            revision: state.revision,
            generation: state.generation,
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
        let input = match change {
            SubscriptionChange::Pause => Input::Pause,
            SubscriptionChange::Resume => Input::Resume,
            SubscriptionChange::Cancel => Input::Cancel,
        };
        self.command(Some(expected), input)
    }

    pub fn change_source(self, expected: u64, change: SourceChange) -> Result<Decision> {
        let input = match change {
            SourceChange::Pause => Input::Pause,
            SourceChange::Resume { rebaseline: true } => Input::Rebaseline,
            SourceChange::Resume { rebaseline: false } => Input::Resume,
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

/// A template's instruction for its children. Each member still decides
/// whether to accept it using its own pause provenance and checkpoint.
pub(super) struct Cascade(SubscriptionChange);

impl Cascade {
    pub fn child(&self, row: Option<&Subscription>, held: bool) -> Result<Child> {
        let input = match self.0 {
            SubscriptionChange::Pause => Input::ParentPause { held },
            SubscriptionChange::Resume => Input::ParentResume { held },
            SubscriptionChange::Cancel => Input::ParentCancel,
        };
        match Row::Member(row)
            .owner()?
            .step(input)
            .ok_or_else(inconsistent)?
        {
            Effect::Child {
                issue,
                retain_pause,
                forget,
            } => Ok(Child {
                change: issue.then_some(self.0),
                retain_pause,
                forget,
            }),
            _ => Err(inconsistent()),
        }
    }
}

pub(super) struct Child {
    pub change: Option<SubscriptionChange>,
    pub retain_pause: bool,
    pub forget: bool,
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
