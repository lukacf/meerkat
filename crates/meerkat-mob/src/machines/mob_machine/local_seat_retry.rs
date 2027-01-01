//! A local seat retry can fail after authorization or opening its spawn.
//! Restore those writes on a typed refusal without retaining a second
//! reference to the entire prepared state for every singleton attempt.

use super::{
    AgentIdentity, MobMachineAuthority, MobMachineInput, MobMachinePreparedAuthority,
    MobMachineState, MobMachineTransition, MobMachineTransitionError, MobPhase, SpawnExecPhase,
};

// The generator checks the local prefix writes and supplies their exact
// fields. Optional values need both levels of Option: a missing key differs
// from an existing key with no digest.
macro_rules! checkpoint {
    (lifecycle_phase, [spawn_exec_entry_custody, spawn_exec_created_custody],
     [AuthorizeSpawnProfile, BeginSpawnExec(placement), CommitDormantSeat], agent_identity,
     $($field:ident : $value:ty),+ $(,)?) => {
        struct SeatCheckpoint {
            phase: MobPhase,
            entry: bool,
            created: bool,
            $($field: Option<$value>,)+
        }

        impl SeatCheckpoint {
            fn save(state: &MobMachineState, id: &AgentIdentity) -> Self {
                Self {
                    phase: state.lifecycle_phase,
                    entry: state.spawn_exec_entry_custody.contains(id),
                    created: state.spawn_exec_created_custody.contains(id),
                    $($field: state.$field.get(id).cloned(),)+
                }
            }

            fn unchanged(&self, state: &MobMachineState, id: &AgentIdentity) -> bool {
                self.phase == state.lifecycle_phase
                    && self.entry == state.spawn_exec_entry_custody.contains(id)
                    && self.created == state.spawn_exec_created_custody.contains(id)
                    $(&& self.$field.as_ref() == state.$field.get(id))+
            }

            fn restore(self, authority: &mut MobMachineAuthority, id: &AgentIdentity) {
                if self.unchanged(authority.state(), id) {
                    return;
                }
                let state = std::sync::Arc::make_mut(&mut authority.state);
                state.lifecycle_phase = self.phase;
                if self.entry {
                    state.spawn_exec_entry_custody.insert(id.clone());
                } else {
                    state.spawn_exec_entry_custody.remove(id);
                }
                if self.created {
                    state.spawn_exec_created_custody.insert(id.clone());
                } else {
                    state.spawn_exec_created_custody.remove(id);
                }
                $(match self.$field {
                    Some(old) => { state.$field.insert(id.clone(), old); }
                    None => { state.$field.remove(id); }
                })+
            }
        }
    }
}
local_seat_undo_maps!(checkpoint);

fn local_identity(inputs: &[MobMachineInput; 3]) -> Option<&AgentIdentity> {
    use MobMachineInput::{AuthorizeSpawnProfile, BeginSpawnExec, CommitDormantSeat};
    let [
        AuthorizeSpawnProfile {
            agent_identity: id, ..
        },
        BeginSpawnExec {
            agent_identity: opening,
            placement: None,
            ..
        },
        CommitDormantSeat {
            agent_identity: seat,
            ..
        },
    ] = inputs
    else {
        return None;
    };
    (id == opening && id == seat).then_some(id)
}

impl MobMachinePreparedAuthority {
    /// Retry one staged seat. The terminal seat write has no subsequent
    /// fallible input. Every other shape keeps the full batch checkpoint.
    pub(crate) fn apply_local_seat_retry(
        &mut self,
        inputs: &[MobMachineInput; 3],
    ) -> Result<Vec<MobMachineTransition>, MobMachineTransitionError> {
        let Some(id) = local_identity(inputs).filter(|_| Self::LOCAL_SEAT_UNDO_SUPPORTED) else {
            return self.apply_batch(inputs.iter().cloned());
        };

        // Snapshot the current preparation, including earlier successes.
        // Dispatch the normal scalar guards and validate at the batch boundary.
        let checkpoint = SeatCheckpoint::save(self.state(), id);
        let mut transitions = Vec::with_capacity(inputs.len());
        for input in inputs {
            match self
                .authority
                .apply_without_invariant_validation(input.clone(), None)
            {
                Ok(transition) => transitions.push(transition),
                Err(error) => {
                    checkpoint.restore(&mut self.authority, id);
                    return Err(error);
                }
            }
        }
        self.authority.validate_debug_invariants();
        Ok(transitions)
    }
}
