//! The R3 protocol is local to Meta. IDs are immutable per hop. The
//! current ID is the compare token for a verdict, any ID in the lineage
//! addresses the chain for host cancellation. Absolute time, audience
//! membership, route availability and admission capacity are observations.
//! The private bridge consumes exactly one effect per accepted command.

#![allow(
    clippy::cmp_owned,
    reason = "The DSL emits owned string literals in generated guards"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine ApprovalChainMachine {
        version: 1,
        rust: "meerkat_meta" / "gating",
        state {
            lifecycle_phase: ApprovalPhase,
            current: String,
            lineage: Set<String>,
            deadline: u64,
        }
        init(Vacant) {
            current = "",
            lineage = EmptySet,
            deadline = 0,
        }
        terminal [Approved, Rejected, Withdrawn, Expired, Refused]
        phase ApprovalPhase {
            Vacant,
            Open,
            Approved,
            Rejected,
            Withdrawn,
            Expired,
            Refused,
        }
        input ApprovalInput {
            Admit { pending: String, deadline_ms: u64, now: u64, room: bool, notify: bool },
            Escalate { pending: String, successor: String, now: u64 },
            Decide { pending: String, approve: bool, actor_is_decider: bool, now: u64 },
            Withdraw { pending: String, now: u64 },
            Expire { now: u64 },
        }
        effect ApprovalEffect {
            Admitted { notify: bool },
            AtCapacity,
            Superseded { successor: String },
            Approved,
            Rejected,
            Withdrawn { pending: String },
            Expired,
        }
        disposition Admitted => local seam SurfaceResultAlignment,
        disposition AtCapacity => local seam SurfaceResultAlignment,
        disposition Superseded => local seam SurfaceResultAlignment,
        disposition Approved => local seam SurfaceResultAlignment,
        disposition Rejected => local seam SurfaceResultAlignment,
        disposition Withdrawn => local seam SurfaceResultAlignment,
        disposition Expired => local seam SurfaceResultAlignment,
        invariant unheld_has_no_identity {
            (self.lifecycle_phase != Phase::Vacant && self.lifecycle_phase != Phase::Refused)
                || (self.current == "" && self.lineage == EmptySet && self.deadline == 0)
        }
        invariant held_has_identity {
            self.lifecycle_phase == Phase::Vacant || self.lifecycle_phase == Phase::Refused
                || (self.current != "" && self.lineage.contains(self.current) && self.deadline > 0)
        }
        invariant no_empty_alias {
            !self.lineage.contains("")
        }
        invariant bounded_chain {
            // Import all recoverable v1/v2 links even in a chain longer
            // than the limit on new escalations. Such a chain can still end.
            self.lineage.len() <= 513
        }
        transition Hold {
            on input Admit { pending, deadline_ms, now, room, notify }
            guard { self.lifecycle_phase == Phase::Vacant && pending != "" && deadline_ms > now && room }
            update { self.current = pending; self.lineage.insert(pending); self.deadline = deadline_ms; }
            to Open
            emit Admitted { notify: notify }
        }
        transition RefuseAtCapacity {
            on input Admit { pending, deadline_ms, now, room, notify }
            guard { self.lifecycle_phase == Phase::Vacant && !room }
            to Refused
            emit AtCapacity
        }
        transition Supersede {
            on input Escalate { pending, successor, now }
            guard { self.lifecycle_phase == Phase::Open && pending == self.current && now < self.deadline
                && successor != "" && !self.lineage.contains(successor) && self.lineage.len() <= 63 }
            update { self.current = successor; self.lineage.insert(successor); }
            to Open
            emit Superseded { successor: successor }
        }
        transition Approve {
            on input Decide { pending, approve, actor_is_decider, now }
            guard { self.lifecycle_phase == Phase::Open && pending == self.current && approve && !actor_is_decider && now < self.deadline }
            to Approved
            emit Approved
        }
        transition Reject {
            on input Decide { pending, approve, actor_is_decider, now }
            guard { self.lifecycle_phase == Phase::Open && pending == self.current && !approve && now < self.deadline }
            to Rejected
            emit Rejected
        }
        transition WithdrawChain {
            on input Withdraw { pending, now }
            guard { self.lifecycle_phase == Phase::Open && self.lineage.contains(pending) && now < self.deadline }
            to Withdrawn
            emit Withdrawn { pending: self.current }
        }
        transition Timeout {
            on input Expire { now }
            guard { self.lifecycle_phase == Phase::Open && now >= self.deadline }
            to Expired
            emit Expired
        }
    }
}
