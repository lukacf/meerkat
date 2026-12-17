//! One keyed intent per approval root. A crash leaves the outcome
//! uncertain even if the caller did not yet observe publication. Closing
//! that uncertainty never instructs the adapter to send the same ID again.
#![allow(
    clippy::cmp_owned,
    reason = "The DSL emits owned string literals in generated guards"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine ApprovalNoticeMachine {
        version: 1,
        rust: "meerkat_meta" / "gating_notice",
        state {
            notice_phase: NoticePhase,
            effect_id: String,
        }
        init(Empty) { effect_id = "", }
        terminal [Acknowledged, Refused, Abandoned, Uncertain]
        phase NoticePhase {
            Empty,
            Reserved,
            Dispatching,
            Acknowledged,
            Refused,
            Abandoned,
            Uncertain,
        }
        input NoticeInput {
            Reserve { pending: String },
            Commit { pending: String, current: bool },
            Accept { pending: String },
            Refuse { pending: String },
            NoEntry { pending: String },
            Lost { pending: String },
        }
        effect NoticeEffect {
            Reserved,
            Publish,
            Accepted,
            Refused,
            Abandoned,
            Unknown,
        }
        disposition Reserved => local seam SurfaceResultAlignment,
        disposition Publish => local seam SurfaceResultAlignment,
        disposition Accepted => local seam SurfaceResultAlignment,
        disposition Refused => local seam SurfaceResultAlignment,
        disposition Abandoned => local seam SurfaceResultAlignment,
        disposition Unknown => local seam SurfaceResultAlignment,
        invariant effect_identity {
            (self.notice_phase == Phase::Empty && self.effect_id == "")
                || (self.notice_phase != Phase::Empty && self.effect_id != "")
        }
        transition Queue {
            on input Reserve { pending }
            guard { self.notice_phase == Phase::Empty && pending != "" }
            update { self.effect_id = pending; }
            to Reserved
            emit Reserved
        }
        transition Dispatch {
            on input Commit { pending, current }
            guard { self.notice_phase == Phase::Reserved && pending == self.effect_id && current }
            to Dispatching
            emit Publish
        }
        transition SkipStale {
            on input Commit { pending, current }
            guard { self.notice_phase == Phase::Reserved && pending == self.effect_id && !current }
            to Abandoned
            emit Abandoned
        }
        transition AdapterAccepted {
            on input Accept { pending }
            guard { self.notice_phase == Phase::Dispatching && pending == self.effect_id }
            to Acknowledged
            emit Accepted
        }
        transition AdapterRefused {
            on input Refuse { pending }
            guard { self.notice_phase == Phase::Dispatching && pending == self.effect_id }
            to Refused
            emit Refused
        }
        transition BeforeEntry {
            on input NoEntry { pending }
            guard { self.notice_phase == Phase::Dispatching && pending == self.effect_id }
            to Abandoned
            emit Abandoned
        }
        transition Interrupted {
            on input Lost { pending }
            guard { (self.notice_phase == Phase::Dispatching || self.notice_phase == Phase::Reserved)
                && pending == self.effect_id }
            to Uncertain
            emit Unknown
        }
    }
}
