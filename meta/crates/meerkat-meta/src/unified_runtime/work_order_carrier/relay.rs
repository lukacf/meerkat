//! One carrier pass for one sending half. Core owns the orders and
//! the exchange declaration. This machine owns only the next relay I/O,
//! the feedback it needs, and the observation the pass may publish.
//! No decision survives a pass. Recovery reads the same two orders again.

#![allow(
    clippy::assign_op_pattern,
    reason = "The DSL emits complete assignments for generated counters"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine OrderRelayMachine {
        version: 1,
        rust: "meerkat_meta" / "order_relay",
        state {
            lifecycle_phase: RelayPhase,
            sending_offer: bool,
            recall: bool,
            expired: bool,
            found: bool,
            recall_tried: bool,
            recall_refused: bool,
            recall_facts_unavailable: bool,
            receiver_ended: bool,
            successor: bool,
            remaining_handovers: u64,
            cut: bool,
        }
        init(Start) {
            sending_offer = false,
            recall = false,
            expired = false,
            found = false,
            recall_tried = false,
            recall_refused = false,
            recall_facts_unavailable = false,
            receiver_ended = false,
            successor = false,
            remaining_handovers = 0,
            cut = false,
        }
        terminal [Settled]
        phase RelayPhase {
            Start, Looking, Reading, Recalling, CheckingSeats, Withdrawing,
            CheckingHolder, Severing, Writing, Settled,
        }
        input RelayInput {
            Offer { recall: bool, expired: bool },
            Acceptance { handovers: u64 },
            Outside,
            Present,
            Missing,
            Offered,
            Written,
            Refused { facts_unavailable: bool },
            Seats { receiving_ended: bool, sending_ended: bool },
            Accepted,
            Closed { handed_on: bool },
            Lapsed,
            Severed { seat: bool, accepted: bool },
            Declined,
            Withdrawn,
            Expired,
            Holder { ended: bool },
            NoRoster,
            Blocked,
        }
        effect RelayEffect {
            Find,
            Complete { carried: bool },
            Inspect,
            SeverLost,
            HonorUnsent,
            ExpireUnsent,
            Publish,
            TakeBack,
            Refresh,
            ReadSeats,
            WithdrawSeat { receiving: bool },
            DeclineSeat { receiving: bool },
            Backlog { offer: bool, carried: bool, chain_exhausted: bool, await_roster: bool },
            Accept,
            Decline,
            Honor,
            DeclineWithdrawal,
            DeclineExpired,
            Follow,
            Close { successor: bool },
            Sever,
            HolderGone,
            ReadHolder,
            SeverHolder,
        }
        disposition Find => local seam OwnerRealizationPlusFeedback,
        disposition Complete => local seam SurfaceResultAlignment,
        disposition Inspect => local seam OwnerRealizationPlusFeedback,
        disposition SeverLost => local seam OwnerRealizationPlusFeedback,
        disposition HonorUnsent => local seam OwnerRealizationPlusFeedback,
        disposition ExpireUnsent => local seam OwnerRealizationPlusFeedback,
        disposition Publish => local seam OwnerRealizationPlusFeedback,
        disposition TakeBack => local seam OwnerRealizationPlusFeedback,
        disposition Refresh => local seam OwnerRealizationPlusFeedback,
        disposition ReadSeats => local seam OwnerRealizationPlusFeedback,
        disposition WithdrawSeat => local seam OwnerRealizationPlusFeedback,
        disposition DeclineSeat => local seam OwnerRealizationPlusFeedback,
        disposition Backlog => local seam SurfaceResultAlignment,
        disposition Accept => local seam OwnerRealizationPlusFeedback,
        disposition Decline => local seam OwnerRealizationPlusFeedback,
        disposition Honor => local seam OwnerRealizationPlusFeedback,
        disposition DeclineWithdrawal => local seam OwnerRealizationPlusFeedback,
        disposition DeclineExpired => local seam OwnerRealizationPlusFeedback,
        disposition Follow => local seam OwnerRealizationPlusFeedback,
        disposition Close => local seam OwnerRealizationPlusFeedback,
        disposition Sever => local seam OwnerRealizationPlusFeedback,
        disposition HolderGone => local seam OwnerRealizationPlusFeedback,
        disposition ReadHolder => local seam OwnerRealizationPlusFeedback,
        disposition SeverHolder => local seam OwnerRealizationPlusFeedback,

        invariant only_a_refused_recall_can_retain_a_missing_observation {
            !self.recall_facts_unavailable || self.recall_refused
        }
        invariant recall_requires_a_paired_offer {
            !self.recall_tried || (self.sending_offer && self.found && self.recall)
        }
        invariant no_recall_refusal_without_a_try {
            !self.recall_refused || self.recall_tried
        }
        invariant successor_requires_a_paired_acceptance {
            !self.successor || (self.found && !self.sending_offer)
        }
        invariant sever_requires_a_paired_acceptance {
            !self.cut || (self.found && !self.sending_offer)
        }
        invariant no_unilateral_decline {
            self.lifecycle_phase != Phase::Withdrawing || (self.sending_offer && self.found)
        }

        transition BeginOffer {
            on input Offer { recall, expired }
            guard { self.lifecycle_phase == Phase::Start }
            update {
                self.sending_offer = true;
                self.recall = recall;
                self.expired = expired;
            }
            to Looking
            emit Find
        }
        transition BeginAcceptance {
            on input Acceptance { handovers }
            guard { self.lifecycle_phase == Phase::Start }
            update { self.remaining_handovers = handovers; }
            to Looking
            emit Find
        }
        transition OutsideRow {
            on input Outside
            guard { self.lifecycle_phase == Phase::Looking }
            to Settled
            emit Complete { carried: self.sending_offer && self.found }
        }
        transition Pair {
            on input Present
            guard { self.lifecycle_phase == Phase::Looking }
            update {
                self.found = true;
            }
            to Reading
            emit Inspect
        }

        // The same four choices apply when replaying a pass after restart.
        transition LostHalf {
            on input Missing
            guard { self.lifecycle_phase == Phase::Looking && !self.sending_offer }
            to Writing
            emit SeverLost
        }
        transition RecalledBeforeSending {
            on input Missing
            guard { self.lifecycle_phase == Phase::Looking && self.sending_offer && self.recall }
            to Writing
            emit HonorUnsent
        }
        transition ExpiredBeforeSending {
            on input Missing
            guard { self.lifecycle_phase == Phase::Looking && self.sending_offer && !self.recall && self.expired }
            to Writing
            emit ExpireUnsent
        }
        transition NewOffer {
            on input Missing
            guard { self.lifecycle_phase == Phase::Looking && self.sending_offer && !self.recall && !self.expired }
            to Writing
            emit Publish
        }

        // After a refused recall the other side may already have decided.
        transition Recall {
            on input Offered
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer && self.recall && !self.recall_tried }
            update {
                self.recall_tried = true;
            }
            to Recalling
            emit TakeBack
        }
        transition RecallApplied {
            on input Written
            guard { self.lifecycle_phase == Phase::Recalling }
            to Reading
            emit Refresh
        }
        transition RecallRefused {
            on input Refused { facts_unavailable }
            guard { self.lifecycle_phase == Phase::Recalling }
            update {
                self.recall_refused = true;
                self.recall_facts_unavailable = facts_unavailable;
            }
            to Reading
            emit Refresh
        }
        transition PairOffered {
            on input Offered
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer && (!self.recall || self.recall_tried) }
            to CheckingSeats
            emit ReadSeats
        }
        transition VacatedOffer {
            on input Seats { receiving_ended, sending_ended }
            guard { self.lifecycle_phase == Phase::CheckingSeats && (receiving_ended || sending_ended) }
            update {
                self.receiver_ended = receiving_ended;
            }
            to Withdrawing
            emit WithdrawSeat { receiving: receiving_ended }
        }
        transition WithdrawnForSeat {
            on input Written
            guard { self.lifecycle_phase == Phase::Withdrawing }
            to Writing
            emit DeclineSeat { receiving: self.receiver_ended }
        }
        transition OpenOffer {
            on input Seats { receiving_ended, sending_ended }
            guard { self.lifecycle_phase == Phase::CheckingSeats && !receiving_ended && !sending_ended && !self.recall_refused }
            to Settled
            emit Complete { carried: self.sending_offer && self.found }
        }
        transition OutstandingRecall {
            on input Seats { receiving_ended, sending_ended }
            guard { self.lifecycle_phase == Phase::CheckingSeats && !receiving_ended && !sending_ended && self.recall_refused }
            to Settled
            emit Backlog { offer: self.sending_offer && !self.found, carried: self.sending_offer && self.found, chain_exhausted: false, await_roster: self.recall_facts_unavailable }
        }

        // An accept must be brought back before any subsequent close.
        transition AcceptedOffer {
            on input Accepted
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer }
            to Writing
            emit Accept
        }
        transition AlreadyClosed {
            on input Closed { handed_on }
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer }
            to Writing
            emit Accept
        }
        transition AlreadyLapsed {
            on input Lapsed
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer }
            to Writing
            emit Accept
        }
        transition AcceptedThenSevered {
            on input Severed { seat, accepted }
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer && accepted }
            to Writing
            emit Accept
        }
        transition RefusedOffer {
            on input Declined
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer }
            to Writing
            emit Decline
        }
        transition Honored {
            on input Withdrawn
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer && self.recall }
            to Writing
            emit Honor
        }
        transition WithdrawnOffer {
            on input Withdrawn
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer && !self.recall }
            to Writing
            emit DeclineWithdrawal
        }
        transition TimeRanOut {
            on input Expired
            guard { self.lifecycle_phase == Phase::Reading && self.sending_offer }
            to Writing
            emit DeclineExpired
        }

        // Only the original receiving half can be severed here.
        transition FollowHandOver {
            on input Closed { handed_on }
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer && handed_on }
            guard { self.remaining_handovers > 0 }
            update {
                self.remaining_handovers = self.remaining_handovers - 1;
                self.successor = true;
            }
            to Reading
            emit Follow
        }
        transition ChainExhausted {
            on input Closed { handed_on }
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer && handed_on }
            guard { self.remaining_handovers == 0 }
            to Settled
            emit Backlog { offer: false, carried: false, chain_exhausted: true, await_roster: false }
        }
        transition ClosedWork {
            on input Closed { handed_on }
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer && !handed_on }
            to Writing
            emit Close { successor: self.successor }
        }
        transition SeveredForSeat {
            on input Severed { seat, accepted }
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer && seat }
            to Writing
            emit Sever
        }
        transition OtherSever {
            on input Severed { seat, accepted }
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer && !seat }
            to Writing
            emit HolderGone
        }
        transition LapsedWork {
            on input Lapsed
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer }
            to Writing
            emit HolderGone
        }
        transition HeldBySuccessor {
            on input Accepted
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer && self.successor }
            to Settled
            emit Complete { carried: self.sending_offer && self.found }
        }
        transition CheckHolder {
            on input Accepted
            guard { self.lifecycle_phase == Phase::Reading && !self.sending_offer && !self.successor && !self.cut }
            to CheckingHolder
            emit ReadHolder
        }
        transition Held {
            on input Holder { ended }
            guard { self.lifecycle_phase == Phase::CheckingHolder && !ended }
            to Settled
            emit Complete { carried: self.sending_offer && self.found }
        }
        transition EndHeld {
            on input Holder { ended }
            guard { self.lifecycle_phase == Phase::CheckingHolder && ended }
            update {
                self.cut = true;
            }
            to Severing
            emit SeverHolder
        }
        transition VerifySever {
            on input Written
            guard { self.lifecycle_phase == Phase::Severing }
            to Reading
            emit Refresh
        }

        // A stored pair alone says nothing about whether a seat ended.
        transition NoRoster {
            on input NoRoster
            guard { (self.lifecycle_phase == Phase::CheckingSeats || self.lifecycle_phase == Phase::CheckingHolder) }
            to Settled
            emit Complete { carried: self.sending_offer && self.found }
        }

        // Only the final feedback can report success. A new pass reads both orders again.
        transition Wrote {
            on input Written
            guard { self.lifecycle_phase == Phase::Writing }
            to Settled
            emit Complete { carried: self.sending_offer && self.found }
        }
        transition RefusedWrite {
            on input Refused { facts_unavailable }
            guard { (self.lifecycle_phase == Phase::Writing || self.lifecycle_phase == Phase::Severing || self.lifecycle_phase == Phase::Withdrawing) }
            to Settled
            emit Backlog { offer: self.sending_offer && !self.found, carried: self.sending_offer && self.found, chain_exhausted: false, await_roster: facts_unavailable }
        }
        transition CouldNotProceed {
            on input Blocked
            guard { self.lifecycle_phase != Phase::Start && self.lifecycle_phase != Phase::Settled }
            to Settled
            emit Backlog { offer: self.sending_offer && !self.found, carried: self.sending_offer && self.found, chain_exhausted: false, await_roster: false }
        }
    }
}
