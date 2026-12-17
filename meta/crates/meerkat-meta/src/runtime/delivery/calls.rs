//! Physical resources for the adapter-call machine. The resource index
//! holds payloads, waiters and locks. Only generated effects may install,
//! withdraw or remove a call, or attest a drain.
use super::machine::*;
use super::*;

pub(in crate::runtime) struct Calls {
    owner: AdapterCallsMachineAuthority,
    resources: BTreeMap<u64, Flight>,
}

impl std::fmt::Debug for Calls {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.owner.state(), fmt)
    }
}

impl Default for Calls {
    fn default() -> Self {
        Self {
            owner: AdapterCallsMachineAuthority::new(),
            resources: BTreeMap::new(),
        }
    }
}

// Every accepted command prescribes exactly one effect.
fn command(owner: &mut AdapterCallsMachineAuthority, input: CallInput) -> Option<CallEffect> {
    let effects = owner.apply(input).ok()?.into_effects();
    let [effect] = <[_; 1]>::try_from(effects).ok()?;
    Some(effect)
}

impl Calls {
    pub(super) fn outstanding(&self) -> usize {
        self.owner.state().in_flight.len()
    }

    pub(super) fn accepting(&self) -> bool {
        self.owner.state().lifecycle_phase == Intake::Open
    }

    pub(super) fn matching(&self, route: &str, key: &str) -> Option<&Flight> {
        self.resources.iter().find_map(|(call, flight)| {
            (flight.request.resolution.route_id == route
                && flight.request.idempotency_key.as_deref() == Some(key)
                && !self.owner.state().withdrawn.contains(call))
            .then_some(flight)
        })
    }

    pub(super) fn start(
        &mut self,
        call: u64,
        request: &Arc<DeliverySendRequest>,
    ) -> Result<(), DeliverySendError> {
        let Some(CallEffect::Invoke) = command(&mut self.owner, CallInput::Start { call }) else {
            return Err(DeliverySendError::DispatchBusy);
        };
        self.resources.insert(
            call,
            Flight {
                request: Arc::clone(request),
                answer: watch::channel(None).0,
                shutdown_claims: Vec::new(),
            },
        );
        Ok(())
    }

    // A host can forget an address more than once. Only the transition
    // revoking the address wakes the joiners. Neither path drops the call.
    pub(super) fn withdraw(&mut self, mob: &meerkat_mob::MobId) {
        for (&call, flight) in &self.resources {
            if flight.request.mob_id.as_ref() == Some(mob)
                && let Some(CallEffect::WakeWithWithdrawal) =
                    command(&mut self.owner, CallInput::Withdraw { call })
            {
                flight
                    .answer
                    .send_replace(Some(Err(DeliverySendError::MobRetired)));
            }
        }
    }

    pub(super) fn finish(
        &mut self,
        dispatch: &Dispatch,
        entered: bool,
        closed: bool,
    ) -> Option<(Flight, CallEffect)> {
        let call = dispatch.sequence;
        let effect = command(
            &mut self.owner,
            CallInput::Finish {
                call,
                entered,
                closed,
            },
        )?;
        let flight = self.resources.remove(&call)?;
        Some((flight, effect))
    }

    pub(super) fn close(
        &mut self,
        claims: &[Arc<crate::state_dir_claim::StateDirClaim>],
    ) -> Vec<watch::Receiver<Option<SharedAnswer>>> {
        let Some(CallEffect::HoldClaims) = command(&mut self.owner, CallInput::Close) else {
            return Vec::new();
        };
        self.resources
            .values_mut()
            .map(|flight| {
                if flight.shutdown_claims.is_empty() {
                    flight.shutdown_claims.extend_from_slice(claims);
                }
                flight.answer.subscribe()
            })
            .collect()
    }

    pub(in crate::runtime) fn shutdown_snapshot(&mut self) -> DeliverySettlement {
        // A standalone module handle can shut down directly. Hosted calls
        // have already taken their share of the host's directory claims.
        if self.accepting() {
            drop(self.close(&[]));
        }
        match command(&mut self.owner, CallInput::Snapshot) {
            Some(CallEffect::Drained) => DeliverySettlement::Drained,
            Some(CallEffect::Outstanding { count }) => DeliverySettlement::Outstanding { count },
            Some(CallEffect::MissingCloseEvidence) => DeliverySettlement::UnsettledClose,
            _ => DeliverySettlement::Unknown,
        }
    }
}
