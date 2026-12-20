//! One registration revision in the announcement store. All effects are
//! local to a transaction. The batch owner still settles sealed batches,
//! and a source cursor belongs to the collection it describes.

#![allow(
    clippy::assign_op_pattern,
    reason = "The DSL emits complete assignments for generated counters"
)]

use meerkat_machine_dsl::machine;

machine! {
    machine AnnouncementRegistrationMachine {
        version: 1,
        rust: "meerkat_meta" / "announcement_registration",
        state {
            registration_phase: RegistrationPhase,
            revision: u64,
            generation: u64,
            template: bool,
            source: bool,
        }
        init(Vacant) {
            revision = 0, generation = 0, template = false, source = false,
        }
        terminal []
        phase RegistrationPhase { Vacant, Active, Paused, Cancelled, Ended, EditActive, EditPaused }
        input RegistrationInput {
            ReconcileMissing { managed: bool, matching: bool, installed: bool },
            Subscribe,
            Declare,
            Collect,
            Observe { expected: u64 },
            Begin { expected: u64 },
            Maintain { selector: bool, delivery: bool },
            Reconfigure,
            ReplaceGeneration,
            Pause { via_parent: bool },
            Resume { via_parent: bool },
            Rebaseline,
            Cancel,
            Finish,
            SourceGone,
            MemberGone { before: bool },
            Prune { affected: bool, last: bool, home: bool },
            ParentPause { held: bool },
            ParentResume { held: bool },
            ParentCancel,
        }
        effect RegistrationEffect {
            KeepAbsent,
            ProposePut,
            Created,
            Stale,
            Current,
            Idle,
            WasCancelled,
            HasEnded,
            Missing,
            Edit,
            Repoint { reset_frontier: bool },
            Unchanged,
            Configured,
            Paused { cascade: bool, clear_parent_pause: bool },
            Renewed { cascade: bool, clear_parent_pause: bool },
            ResetCursor,
            Cancel { cascade: bool },
            EndSource,
            EndMember,
            Trim,
            Child { issue: bool, retain_pause: bool, forget: bool },
        }
        disposition KeepAbsent => local seam OwnerRealizationOnly,
        disposition ProposePut => local seam OwnerRealizationOnly,
        disposition Created => local seam OwnerRealizationOnly,
        disposition Stale => local seam SurfaceResultAlignment,
        disposition Current => local seam SurfaceResultAlignment,
        disposition Idle => local seam SurfaceResultAlignment,
        disposition WasCancelled => local seam SurfaceResultAlignment,
        disposition HasEnded => local seam SurfaceResultAlignment,
        disposition Missing => local seam SurfaceResultAlignment,
        disposition Edit => local seam OwnerRealizationPlusFeedback,
        disposition Repoint => local seam OwnerRealizationOnly,
        disposition Unchanged => local seam SurfaceResultAlignment,
        disposition Configured => local seam OwnerRealizationOnly,
        disposition Paused => local seam OwnerRealizationOnly,
        disposition Renewed => local seam OwnerRealizationOnly,
        disposition ResetCursor => local seam OwnerRealizationOnly,
        disposition Cancel => local seam OwnerRealizationOnly,
        disposition EndSource => local seam OwnerRealizationOnly,
        disposition EndMember => local seam OwnerRealizationOnly,
        disposition Trim => local seam OwnerRealizationOnly,
        disposition Child => local seam OwnerRealizationOnly,

        // Shared by recovery and phase-only observations. A pause keeps
        // a registration in the capture set without permitting delivery.
        helper registration_ready(phase: RegistrationPhase) -> bool {
            phase == Phase::Active
        }
        helper registration_paused(phase: RegistrationPhase) -> bool {
            phase == Phase::Paused
        }
        helper allowed_template_phase(phase: RegistrationPhase) -> bool {
            phase != Phase::Ended
        }
        helper retains_registration(phase: RegistrationPhase) -> bool {
            phase == Phase::Active || phase == Phase::Paused
        }

        // The installation belongs to one declaration. Retention may
        // discard a retired row, but cannot undo that installation.
        helper installed_here(managed: bool, matching: bool, installed: bool) -> bool {
            managed && matching && installed
        }

        invariant one_kind { !self.template || !self.source }
        invariant source_generation { self.source == (self.generation > 0) }
        invariant revision_witness { (self.revision == 0) == (self.registration_phase == Phase::Vacant) }
        invariant no_cancel_of_source { !self.source || self.registration_phase != Phase::Cancelled }
        invariant no_end_of_template { !self.template || allowed_template_phase(self.registration_phase) }

        // A fresh put never reopens a member. Only templates and sources
        // can start a new incarnation under the same name.
        transition PreserveInstallation {
            on input ReconcileMissing { managed, matching, installed }
            guard { self.registration_phase == Phase::Vacant }
            guard { installed_here(managed, matching, installed) }
            to Vacant
            emit KeepAbsent
        }
        transition ProposeInstallation {
            on input ReconcileMissing { managed, matching, installed }
            guard { self.registration_phase == Phase::Vacant }
            guard { !installed_here(managed, matching, installed) }
            to Vacant
            emit ProposePut
        }

        transition Subscribe {
            on input Subscribe
            guard { self.registration_phase == Phase::Vacant }
            guard { self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Active
            emit Created
        }
        transition Declare {
            on input Declare
            guard { self.registration_phase == Phase::Vacant }
            guard { self.revision < u64::MAX }
            update { self.template = true; self.revision = self.revision + 1; }
            to Active
            emit Created
        }
        transition Collect {
            on input Collect
            guard { self.registration_phase == Phase::Vacant }
            guard { self.revision < u64::MAX }
            update { self.source = true; self.generation = 1; self.revision = self.revision + 1; }
            to Active
            emit Created
        }
        transition RenewDeclaration {
            on input Declare
            guard { self.registration_phase == Phase::Cancelled }
            guard { self.template && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Active
            emit Created
        }
        transition RenewSource {
            on input Collect
            guard { self.registration_phase == Phase::Ended }
            guard { self.source && self.generation < u64::MAX && self.revision < u64::MAX }
            update { self.generation = self.generation + 1; self.revision = self.revision + 1; }
            to Active
            emit Created
        }
        transition MemberOccupied {
            per_phase [Active, Paused, Cancelled, Ended]
            on input Subscribe
            guard { !self.template && !self.source }
            to Active
            emit Stale
        }
        transition TemplateOccupied {
            per_phase [Active, Paused]
            on input Declare
            guard { self.template }
            to Active
            emit Stale
        }
        transition SourceOccupied {
            per_phase [Active, Paused]
            on input Collect
            guard { self.source }
            to Active
            emit Stale
        }
        // Work against an older revision cannot collect or expand this one.
        transition Current {
            on input Observe { expected }
            guard { registration_ready(self.registration_phase) }
            guard { expected == self.revision }
            to Active
            emit Current
        }
        transition Old {
            on input Observe { expected }
            guard { registration_ready(self.registration_phase) }
            guard { expected != self.revision }
            to Active
            emit Stale
        }
        transition Suspended {
            on input Observe { expected }
            guard { registration_paused(self.registration_phase) }
            to Paused
            emit Idle
        }
        transition ObserveCancelled {
            on input Observe { expected }
            guard { self.registration_phase == Phase::Cancelled }
            to Cancelled
            emit WasCancelled
        }
        transition ObserveEnded {
            on input Observe { expected }
            guard { self.registration_phase == Phase::Ended }
            to Ended
            emit HasEnded
        }
        // All ordinary edits pass the same terminal and revision gate.
        transition Missing {
            on input Begin { expected }
            guard { self.registration_phase == Phase::Vacant }
            to Vacant
            emit Missing
        }
        transition WasCancelled {
            on input Begin { expected }
            guard { self.registration_phase == Phase::Cancelled }
            to Cancelled
            emit WasCancelled
        }
        transition HasEnded {
            on input Begin { expected }
            guard { self.registration_phase == Phase::Ended }
            to Ended
            emit HasEnded
        }
        transition RevisionMismatch {
            per_phase [Active, Paused]
            on input Begin { expected }
            guard { expected != self.revision }
            to Active
            emit Stale
        }
        transition AcceptActive {
            on input Begin { expected }
            guard { self.registration_phase == Phase::Active }
            guard { expected == self.revision }
            to EditActive
            emit Edit
        }
        transition MaintainChildActive {
            on input Maintain { selector, delivery }
            guard { self.registration_phase == Phase::EditActive }
            guard { !self.template && !self.source && (selector || delivery) && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Active
            emit Repoint { reset_frontier: selector }
        }
        transition NoChildEditActive {
            on input Maintain { selector, delivery }
            guard { self.registration_phase == Phase::EditActive }
            guard { !self.template && !self.source && !selector && !delivery }
            to Active
            emit Unchanged
        }
        transition ChangeActive {
            on input Reconfigure
            guard { self.registration_phase == Phase::EditActive }
            guard { self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Active
            emit Configured
        }
        transition AcceptPaused {
            on input Begin { expected }
            guard { self.registration_phase == Phase::Paused }
            guard { expected == self.revision }
            to EditPaused
            emit Edit
        }
        transition MaintainChildPaused {
            on input Maintain { selector, delivery }
            guard { self.registration_phase == Phase::EditPaused }
            guard { !self.template && !self.source && (selector || delivery) && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Paused
            emit Repoint { reset_frontier: selector }
        }
        transition NoChildEditPaused {
            on input Maintain { selector, delivery }
            guard { self.registration_phase == Phase::EditPaused }
            guard { !self.template && !self.source && !selector && !delivery }
            to Paused
            emit Unchanged
        }
        transition ChangePaused {
            on input Reconfigure
            guard { self.registration_phase == Phase::EditPaused }
            guard { self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Paused
            emit Configured
        }
        transition RollSource {
            on input ReplaceGeneration
            guard { self.registration_phase == Phase::EditActive || self.registration_phase == Phase::EditPaused }
            guard { self.source && self.generation < u64::MAX && self.revision < u64::MAX }
            update { self.generation = self.generation + 1; self.revision = self.revision + 1; }
            to Active
            emit Created
        }
        // A direct member edit supersedes a parent pause. Clear it on
        // resume and on a fresh direct pause (an older active checkpoint
        // may still carry an obsolete hold). When the parent acts, its
        // Child instruction already owns the link in this transaction.
        transition PauseOnce {
            on input Pause { via_parent }
            guard { !via_parent || (!self.template && !self.source) }
            guard { self.registration_phase == Phase::EditActive }
            guard { self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Paused
            emit Paused { cascade: self.template, clear_parent_pause: !via_parent && !self.template && !self.source }
        }
        transition AlreadyPaused {
            on input Pause { via_parent }
            guard { !via_parent || (!self.template && !self.source) }
            guard { self.registration_phase == Phase::EditPaused }
            to Paused
            emit Unchanged
        }
        transition ResumeOnce {
            on input Resume { via_parent }
            guard { !via_parent || (!self.template && !self.source) }
            guard { self.registration_phase == Phase::EditPaused }
            guard { self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Active
            emit Renewed { cascade: self.template, clear_parent_pause: !via_parent && !self.template && !self.source }
        }
        transition AlreadyRunning {
            on input Resume { via_parent }
            guard { !via_parent || (!self.template && !self.source) }
            guard { self.registration_phase == Phase::EditActive }
            to Active
            emit Unchanged
        }
        transition Rebaseline {
            on input Rebaseline
            guard { self.registration_phase == Phase::EditActive || self.registration_phase == Phase::EditPaused }
            guard { self.source && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Active
            emit ResetCursor
        }
        transition Cancel {
            on input Cancel
            guard { self.registration_phase == Phase::EditActive || self.registration_phase == Phase::EditPaused }
            guard { !self.source && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Cancelled
            emit Cancel { cascade: self.template }
        }
        transition EndSource {
            on input Finish
            guard { self.registration_phase == Phase::EditActive || self.registration_phase == Phase::EditPaused }
            guard { self.source && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Ended
            emit EndSource
        }
        // The same owner consumes host and roster evidence on restart.
        transition LostSource {
            on input SourceGone
            guard { retains_registration(self.registration_phase) }
            guard { self.source && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Ended
            emit EndSource
        }
        transition AlreadyLostSource {
            on input SourceGone
            guard { self.registration_phase == Phase::Ended }
            guard { self.source }
            to Ended
            emit Unchanged
        }
        transition MemberGone {
            on input MemberGone { before }
            guard { retains_registration(self.registration_phase) }
            guard { !self.template && !self.source && before && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Ended
            emit EndMember
        }
        transition NewMember {
            per_phase [Active, Paused]
            on input MemberGone { before }
            guard { !self.template && !self.source && !before }
            to Active
            emit Unchanged
        }
        transition InactiveMember {
            per_phase [Ended, Cancelled]
            on input MemberGone { before }
            guard { !self.template && !self.source }
            to Ended
            emit Unchanged
        }
        transition DropAllMobs {
            on input Prune { affected, last, home }
            guard { retains_registration(self.registration_phase) }
            guard { !self.template && !self.source && affected && last && !home && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Ended
            emit EndMember
        }
        transition DropTemplate {
            on input Prune { affected, last, home }
            guard { retains_registration(self.registration_phase) }
            guard { self.template && (home || (affected && last)) && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Cancelled
            emit Cancel { cascade: self.template }
        }
        transition DropSomeMobs {
            per_phase [Active, Paused]
            on input Prune { affected, last, home }
            guard { !self.source && affected && !last && !home && self.revision < u64::MAX }
            update { self.revision = self.revision + 1; }
            to Active
            emit Trim
        }
        transition Unaffected {
            per_phase [Active, Paused]
            on input Prune { affected, last, home }
            guard { !self.source && !affected && !home }
            to Active
            emit Unchanged
        }
        transition AlreadyDropped {
            per_phase [Cancelled, Ended]
            on input Prune { affected, last, home }
            guard { !self.source }
            to Cancelled
            emit Unchanged
        }
        // A parent can wake only a child it paused. A changed child goes
        // through its own normal operation and revision check.
        transition TakePause {
            on input ParentPause { held }
            guard { self.registration_phase == Phase::Active }
            guard { !self.template && !self.source }
            to Active
            emit Child { issue: true, retain_pause: true, forget: false }
        }
        transition LeavePause {
            per_phase [Paused]
            on input ParentPause { held }
            guard { !self.template && !self.source }
            to Paused
            emit Child { issue: false, retain_pause: held, forget: false }
        }
        transition ReturnPause {
            on input ParentResume { held }
            guard { self.registration_phase == Phase::Paused }
            guard { !self.template && !self.source }
            to Paused
            emit Child { issue: held, retain_pause: false, forget: false }
        }
        transition RunningChild {
            on input ParentResume { held }
            guard { self.registration_phase == Phase::Active }
            guard { !self.template && !self.source }
            to Active
            emit Child { issue: false, retain_pause: false, forget: false }
        }
        transition CancelChild {
            per_phase [Active, Paused]
            on input ParentCancel
            guard { !self.template && !self.source }
            to Active
            emit Child { issue: true, retain_pause: false, forget: true }
        }
        transition MissingChildPause {
            per_phase [Vacant, Ended, Cancelled]
            on input ParentPause { held }
            guard { !self.template && !self.source }
            to Vacant
            emit Child { issue: false, retain_pause: false, forget: false }
        }
        transition MissingChildResume {
            per_phase [Vacant, Ended, Cancelled]
            on input ParentResume { held }
            guard { !self.template && !self.source }
            to Vacant
            emit Child { issue: false, retain_pause: false, forget: false }
        }
        transition MissingChildCancel {
            per_phase [Vacant, Ended, Cancelled]
            on input ParentCancel
            guard { !self.template && !self.source }
            to Vacant
            emit Child { issue: false, retain_pause: false, forget: true }
        }
    }
}

impl RegistrationPhase {
    pub(super) fn ready(self) -> bool {
        AnnouncementRegistrationMachineAuthority::registration_ready(&self)
    }
    pub(super) fn paused(self) -> bool {
        AnnouncementRegistrationMachineAuthority::registration_paused(&self)
    }
    pub(super) fn allowed_on_template(self) -> bool {
        AnnouncementRegistrationMachineAuthority::allowed_template_phase(&self)
    }
    pub(super) fn retains_registration(self) -> bool {
        AnnouncementRegistrationMachineAuthority::retains_registration(&self)
    }
}

pub(super) type Owner = AnnouncementRegistrationMachineAuthority;

impl Owner {
    pub(super) fn holds_installation(managed: bool, matching: bool, installed: bool) -> bool {
        Self::installed_here(&managed, &matching, &installed)
    }

    /// Each accepted command issues exactly one instruction. Only this
    /// module imports the generated mutator in production.
    pub(super) fn step(&mut self, input: RegistrationInput) -> Option<RegistrationEffect> {
        let [effect] = <[_; 1]>::try_from(self.apply(input).ok()?.into_effects()).ok()?;
        Some(effect)
    }
}
