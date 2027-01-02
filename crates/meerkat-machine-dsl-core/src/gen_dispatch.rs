use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::Ident;

use crate::ast::*;
use crate::gen_state::state_struct_name;

/// Controls how `self.field` references are generated.
#[derive(Clone, Copy)]
pub(crate) enum FieldPrefix<'a> {
    /// `self.state.field` — inside authority methods
    AuthorityState(Option<&'a Ident>),
    /// `self.field` — inside state struct methods (e.g., phase())
    DirectSelf,
    /// The unique mutable state borrowed for a transition's updates.
    MutableState,
}

impl FieldPrefix<'_> {
    fn receiver(self) -> TokenStream {
        match self {
            Self::AuthorityState(_) => quote! { self.state },
            Self::DirectSelf => quote! { self },
            Self::MutableState => {
                let binding =
                    format_ident!("__machine_state", span = proc_macro2::Span::mixed_site());
                quote! { #binding }
            }
        }
    }
}

fn guard_prefix<'a>(def: &'a MachineDef, t: &TransitionDef) -> FieldPrefix<'a> {
    let configured = match t.trigger.kind {
        TriggerKindDef::Input => &def.batch_guard,
        TriggerKindDef::Signal => &def.signal_guard,
    };
    let helper = configured
        .as_ref()
        .and_then(|(variant, helper, _)| (t.trigger.variant == *variant).then_some(helper));
    FieldPrefix::AuthorityState(helper)
}

fn guard_binding() -> Ident {
    format_ident!("__batch_guard", span = proc_macro2::Span::mixed_site())
}

fn guard_index_binding() -> Ident {
    format_ident!("__batch_index", span = proc_macro2::Span::mixed_site())
}

/// Generate the sealed dispatch function (apply/apply_signal).
pub fn generate(def: &MachineDef) -> TokenStream {
    let state_name = state_struct_name(def);
    // Large value-only machines can share the immutable pre-transition state
    // across a fork, its prepared base and a rollback checkpoint. Keep the
    // state and snapshot APIs owned, and never share authority owner tokens.
    let storage = if def.shared_authority_state {
        quote! { std::sync::Arc<#state_name> }
    } else {
        quote! { #state_name }
    };
    let store = |state: TokenStream| {
        if def.shared_authority_state {
            quote! { std::sync::Arc::new(#state) }
        } else {
            state
        }
    };
    let default_state = store(quote! { #state_name::default() });
    let (recovered_field, snapshot_state) = if def.shared_authority_state {
        (
            quote! { state: std::sync::Arc::new(state) },
            quote! { self.state().clone() },
        )
    } else {
        (quote! { state }, quote! { self.state.clone() })
    };
    let restored_state = store(quote! { snapshot.state });
    let input_name = &def.inputs.name;
    let input_variant_name = format_ident!("{}Variant", input_name);
    let phase_name = &def.phase_enum.name;
    let effect_name = &def.effects.name;
    let machine_name = &def.name;

    let transition_name = format_ident!("{}Transition", machine_name);
    let error_name = format_ident!("{}TransitionError", machine_name);
    let trigger_name = format_ident!("{}TransitionTrigger", machine_name);
    let authority_name = format_ident!("{}Authority", machine_name);
    let authority_snapshot_name = format_ident!("{}AuthoritySnapshot", machine_name);
    let prepared_authority_name = format_ident!("{}PreparedAuthority", machine_name);
    let prepared_commit_error_name = format_ident!("{}PreparedCommitError", machine_name);
    let prepared_commit_effect_error_name =
        format_ident!("{}PreparedCommitEffectError", machine_name);
    let batch = guard_binding();
    let (batch_init, batch_argument, batch_param, observe_input, no_batch) =
        if let Some((_, _, index)) = &def.batch_guard {
            let local = guard_index_binding();
            (
                quote! { let mut #batch = #index::new(&checkpoint); },
                quote! { , Some(&mut #batch) },
                quote! { , mut #batch: Option<&mut #index<'_>> },
                quote! { if let Some(#local) = #batch.as_deref_mut() { #local.observe(&input); } },
                quote! { , None },
            )
        } else {
            Default::default()
        };
    let mutator_trait = format_ident!("{}Mutator", machine_name);

    let input_transitions: Vec<_> = def
        .transitions
        .iter()
        .filter(|t| matches!(t.trigger.kind, TriggerKindDef::Input))
        .collect();
    let signal_transitions: Vec<_> = def
        .transitions
        .iter()
        .filter(|t| matches!(t.trigger.kind, TriggerKindDef::Signal))
        .collect();

    let (input_arms, input_methods) = gen_input_match_arms_and_methods(
        def,
        &input_transitions,
        input_name,
        &error_name,
        &input_variant_name,
        effect_name,
        quote! { #trigger_name::Input },
    );

    let has_signals = !def.signals.variants.is_empty() && !signal_transitions.is_empty();
    let signal_name = &def.signals.name;
    let signal_variant_name = format_ident!("{}Variant", signal_name);
    let (signal_arms, signal_methods) = if has_signals {
        gen_signal_match_arms_and_methods(
            def,
            &signal_transitions,
            signal_name,
            &error_name,
            &signal_variant_name,
            effect_name,
            quote! { #trigger_name::Signal },
        )
    } else {
        (TokenStream::new(), TokenStream::new())
    };
    let signal_trigger_variant = if def.signals.variants.is_empty() {
        TokenStream::new()
    } else {
        quote! { Signal(#signal_variant_name), }
    };
    let signal_trigger_display = if def.signals.variants.is_empty() {
        TokenStream::new()
    } else {
        quote! {
            Self::Signal(variant) => write!(f, "signal::{variant}"),
        }
    };

    let invariant_checks: Vec<_> = def
        .invariants
        .iter()
        .map(|inv| {
            let inv_name_str = inv.name.to_string();
            let check = gen_expr(&inv.expr, FieldPrefix::AuthorityState(None));
            quote! {
                debug_assert!(#check, "invariant '{}' violated", #inv_name_str);
            }
        })
        .collect();
    let recovered_state_validations: Vec<_> = def
        .invariants
        .iter()
        .map(|inv| {
            let inv_name_str = inv.name.to_string();
            let check = gen_expr(&inv.expr, FieldPrefix::AuthorityState(None));
            quote! {
                if !(#check) {
                    return Err(#error_name::RecoveredStateInvariantRejected {
                        phase: self.state.phase(),
                        invariant: #inv_name_str,
                    });
                }
            }
        })
        .collect();

    let debug_invariant_validation = quote! {
        fn validate_debug_invariants(&self) {
            #(#invariant_checks)*
        }
    };

    let helpers: Vec<_> = def.helpers.iter().map(gen_helper).collect();

    let (
        cache_field,
        cache_empty,
        drop_input_cache,
        cache_before,
        cache_after,
        reset_cache,
        reset_live,
        reset_prepared,
    ) = if let Some((_, _, index)) = &def.signal_guard {
        let pending = format_ident!("__signal_pending", span = proc_macro2::Span::mixed_site());
        (
            quote! { signal_guard: Option<Box<#index>>, },
            quote! { signal_guard: None, },
            quote! { if self.signal_guard.is_some() && !#index::keep_input(&input) { self.signal_guard = None; } },
            quote! {
                let mut #batch = self.signal_guard.take();
                let #pending = #index::prepare(&mut #batch, self.state(), &signal);
            },
            quote! { self.signal_guard = #index::finish(#batch, self.state(), #pending); },
            quote! { self.signal_guard = None; },
            quote! { live.signal_guard = None; },
            quote! { self.authority.signal_guard = None; },
        )
    } else {
        Default::default()
    };
    let signal_method = if has_signals {
        quote! {
            pub fn apply_signal(&mut self, signal: #signal_name) -> Result<#transition_name, #error_name> {
                let from_phase = self.state.phase();
                #cache_before
                let signal_variant = signal.variant();
                let mut effects = Vec::new();

                match signal {
                    #signal_arms
                    #[allow(unreachable_patterns)]
                    _ => return Err(#error_name::NoMatchingTransition {
                        phase: from_phase,
                        trigger: #trigger_name::Signal(signal_variant),
                    }),
                }

                let to_phase = self.state.phase();
                #(#invariant_checks)*
                #cache_after
                Ok(#transition_name {
                    from_phase,
                    to_phase,
                    effects,
                    _origin: sealed::TransitionOrigin,
                })
            }
        }
    } else {
        TokenStream::new()
    };
    let prepared_signal_method = if has_signals {
        quote! {
            pub fn apply_signal(&mut self, signal: #signal_name) -> Result<#transition_name, #error_name> {
                self.authority.apply_signal(signal)
            }
        }
    } else {
        TokenStream::new()
    };

    quote! {
        // Type alias so DSL expressions can use `Phase::Variant`
        use #phase_name as Phase;

        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct #transition_name {
            pub from_phase: #phase_name,
            pub to_phase: #phase_name,
            effects: Vec<#effect_name>,
            _origin: sealed::TransitionOrigin,
        }

        impl #transition_name {
            pub fn effects(&self) -> &[#effect_name] {
                &self.effects
            }

            pub fn into_effects(self) -> Vec<#effect_name> {
                self.effects
            }
        }

        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum #error_name {
            /// No transition is declared for this `(phase, trigger)` pair at
            /// all — the trigger variant is semantically out of scope for
            /// the current phase. Shell callers should treat this as a hard
            /// error: firing the wrong input for the current phase is a
            /// programming mistake.
            NoMatchingTransition { phase: #phase_name, trigger: #trigger_name },
            /// A transition is declared for this `(phase, trigger)` pair
            /// but every candidate transition's guard(s) evaluated false.
            /// Typed signal that the input was *rejected on state*, not
            /// *unrecognised*. Shell callers that fire idempotently (e.g.,
            /// a realtime dispatcher firing `ProductTurnCommitted` on every
            /// observed `TurnCommitted` event, expecting the DSL to drop
            /// duplicates) should treat this as a successful no-op rather
            /// than an error.
            GuardRejected { phase: #phase_name, trigger: #trigger_name },
            /// A guard read a state map under a key the map does not hold.
            /// Every executor treats such a read as an error, never as a
            /// default (TLC reports it on any reachable evaluation), so
            /// this means the shell drove an input against unseeded state.
            AbsentMapKey { phase: #phase_name, trigger: #trigger_name, field: &'static str },
            /// A recovered authority state violated a generated invariant
            /// before any transition was attempted.
            RecoveredStateInvariantRejected { phase: #phase_name, invariant: &'static str },
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum #trigger_name {
            Input(#input_variant_name),
            #signal_trigger_variant
        }

        impl std::fmt::Display for #trigger_name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    Self::Input(variant) => write!(f, "input::{variant}"),
                    #signal_trigger_display
                }
            }
        }

        impl std::fmt::Display for #error_name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    Self::NoMatchingTransition { phase, trigger } => {
                        write!(f, "no matching transition from phase {:?} for {}", phase, trigger)
                    }
                    Self::GuardRejected { phase, trigger } => {
                        write!(f, "guard rejected transition from phase {:?} for {}", phase, trigger)
                    }
                    Self::AbsentMapKey { phase, trigger, field } => {
                        write!(
                            f,
                            "guard read absent key of '{}' from phase {:?} for {}",
                            field,
                            phase,
                            trigger
                        )
                    }
                    Self::RecoveredStateInvariantRejected { phase, invariant } => {
                        write!(
                            f,
                            "recovered authority state violated invariant '{}' in phase {:?}",
                            invariant,
                            phase
                        )
                    }
                }
            }
        }

        impl std::error::Error for #error_name {}

        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum #prepared_commit_error_name {
            /// A generated prepared-authority commit was attempted after the
            /// live authority moved away from the prepared base state.
            BaseChanged { current_phase: #phase_name, base_phase: #phase_name },
        }

        impl std::fmt::Display for #prepared_commit_error_name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    Self::BaseChanged { current_phase, base_phase } => {
                        write!(
                            f,
                            "prepared authority base changed before commit (base {:?}, current {:?})",
                            base_phase,
                            current_phase
                        )
                    }
                }
            }
        }

        impl std::error::Error for #prepared_commit_error_name {}

        #[derive(Debug)]
        pub enum #prepared_commit_effect_error_name<E> {
            Commit(#prepared_commit_error_name),
            Effect(E),
        }

        impl<E: std::fmt::Display> std::fmt::Display for #prepared_commit_effect_error_name<E> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    Self::Commit(error) => write!(f, "{error}"),
                    Self::Effect(error) => write!(f, "{error}"),
                }
            }
        }

        impl<E: std::error::Error + 'static> std::error::Error for #prepared_commit_effect_error_name<E> {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                match self {
                    Self::Commit(error) => Some(error),
                    Self::Effect(error) => Some(error),
                }
            }
        }

        mod sealed {
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct TransitionOrigin;

            pub trait Sealed {}
        }

        pub trait #mutator_trait: sealed::Sealed {
            fn apply(&mut self, input: #input_name) -> Result<#transition_name, #error_name>;
        }

        pub struct #authority_name {
            state: #storage,
            #cache_field
            authority_owner_token: std::sync::Arc<dyn std::any::Any + Send + Sync>,
        }

        pub struct #prepared_authority_name {
            base_state: #storage,
            authority: #authority_name,
        }

        #[derive(Clone, Debug)]
        pub struct #authority_snapshot_name {
            state: #state_name,
        }

        impl #authority_snapshot_name {
            pub fn state(&self) -> &#state_name {
                &self.state
            }
        }

        impl sealed::Sealed for #authority_name {}
        impl sealed::Sealed for #prepared_authority_name {}

        impl #prepared_authority_name {
            pub fn state(&self) -> &#state_name {
                self.authority.state()
            }

            #prepared_signal_method

            /// Apply a group of inputs as one prepared-authority transaction.
            ///
            /// Every input guard observes the state produced by the preceding
            /// input, while generated whole-state invariants are validated once
            /// at the atomic batch boundary. A rejected input restores the
            /// prepared authority to its pre-batch state.
            pub fn apply_batch<I>(
                &mut self,
                inputs: I,
            ) -> Result<Vec<#transition_name>, #error_name>
            where
                I: IntoIterator<Item = #input_name>,
            {
                let checkpoint = self.authority.state.clone();
                #batch_init
                let mut transitions = Vec::new();
                for input in inputs {
                    match self.authority.apply_without_invariant_validation(input #batch_argument) {
                        Ok(transition) => transitions.push(transition),
                        Err(error) => {
                            #reset_prepared
                            self.authority.state = checkpoint;
                            return Err(error);
                        }
                    }
                }
                self.authority.validate_debug_invariants();
                Ok(transitions)
            }

            /// Run independent guarded inputs in order on this prepared state.
            /// Each refusal leaves earlier successes in place and later inputs
            /// still run. The caller must handle every outcome or discard the
            /// entire prepared step. Use apply_batch for rollback on refusal.
            /// As in apply_batch, check whole-state invariants at the boundary.
            #[must_use]
            pub(crate) fn apply_independent<I>(
                &mut self,
                inputs: I,
            ) -> Vec<Result<#transition_name, #error_name>>
            where
                I: IntoIterator<Item = #input_name>,
            {
                let outcomes = inputs.into_iter()
                    .map(|input| self.authority.apply_without_invariant_validation(input #no_batch))
                    .collect();
                self.authority.validate_debug_invariants();
                outcomes
            }

            fn validate_commit_base(
                &self,
                live: &#authority_name,
            ) -> Result<(), #prepared_commit_error_name> {
                if live.state != self.base_state {
                    return Err(#prepared_commit_error_name::BaseChanged {
                        current_phase: live.state.phase(),
                        base_phase: self.base_state.phase(),
                    });
                }
                Ok(())
            }

            fn commit_into_unchecked(self, live: &mut #authority_name) {
                #reset_live
                live.state = self.authority.state;
            }

            fn commit_into(
                self,
                live: &mut #authority_name,
            ) -> Result<(), #prepared_commit_error_name> {
                self.validate_commit_base(live)?;
                self.commit_into_unchecked(live);
                Ok(())
            }
        }

        impl #mutator_trait for #prepared_authority_name {
            fn apply(&mut self, input: #input_name) -> Result<#transition_name, #error_name> {
                self.authority.apply(input)
            }
        }

        impl #authority_name {
            pub fn new() -> Self {
                Self {
                    state: #default_state,
                    #cache_empty
                    authority_owner_token: std::sync::Arc::new(()),
                }
            }

            pub fn state(&self) -> &#state_name {
                &self.state
            }

            pub fn recover_from_state(state: #state_name) -> Result<Self, #error_name> {
                let authority = Self {
                    #recovered_field,
                    #cache_empty
                    authority_owner_token: std::sync::Arc::new(()),
                };
                authority.validate_recovered_state()?;
                Ok(authority)
            }

            fn validate_recovered_state(&self) -> Result<(), #error_name> {
                #(#recovered_state_validations)*
                Ok(())
            }

            #debug_invariant_validation

            fn apply_without_invariant_validation(
                &mut self,
                input: #input_name #batch_param,
            ) -> Result<#transition_name, #error_name> {
                #drop_input_cache
                #observe_input
                let from_phase = self.state.phase();
                let input_variant = input.variant();
                #[allow(unused_mut)]
                let mut effects = Vec::new();

                match input {
                    #input_arms
                    #[allow(unreachable_patterns)]
                    _ => return Err(#error_name::NoMatchingTransition {
                        phase: from_phase,
                        trigger: #trigger_name::Input(input_variant),
                    }),
                }

                let to_phase = self.state.phase();
                Ok(#transition_name {
                    from_phase,
                    to_phase,
                    effects,
                    _origin: sealed::TransitionOrigin,
                })
            }

            pub fn fork(&self) -> Self {
                Self {
                    state: self.state.clone(),
                    #cache_empty
                    authority_owner_token: std::sync::Arc::new(()),
                }
            }

            pub fn prepare_authority(&self) -> #prepared_authority_name {
                #prepared_authority_name {
                    base_state: self.state.clone(),
                    authority: self.fork(),
                }
            }

            pub fn commit_prepared_authority(
                &mut self,
                prepared: #prepared_authority_name,
            ) -> Result<(), #prepared_commit_error_name> {
                prepared.commit_into(self)
            }

            pub async fn commit_prepared_authority_after<T, E, F, Fut>(
                &mut self,
                prepared: #prepared_authority_name,
                effect: F,
            ) -> Result<T, #prepared_commit_effect_error_name<E>>
            where
                F: FnOnce() -> Fut,
                Fut: std::future::Future<Output = Result<T, E>>,
            {
                prepared
                    .validate_commit_base(self)
                    .map_err(#prepared_commit_effect_error_name::Commit)?;
                let result = effect()
                    .await
                    .map_err(#prepared_commit_effect_error_name::Effect)?;
                prepared.commit_into_unchecked(self);
                Ok(result)
            }

            pub fn generated_authority_owner_token(
                &self,
            ) -> std::sync::Arc<dyn std::any::Any + Send + Sync> {
                std::sync::Arc::clone(&self.authority_owner_token)
            }

            pub fn snapshot(&self) -> #authority_snapshot_name {
                #authority_snapshot_name {
                    state: #snapshot_state,
                }
            }

            pub fn restore_snapshot(&mut self, snapshot: #authority_snapshot_name) {
                #reset_cache
                self.state = #restored_state;
            }

            #(#helpers)*

            #input_methods

            #signal_methods

            #signal_method
        }

        impl #mutator_trait for #authority_name {
            fn apply(&mut self, input: #input_name) -> Result<#transition_name, #error_name> {
                let transition = self.apply_without_invariant_validation(input #no_batch)?;
                self.validate_debug_invariants();
                Ok(transition)
            }
        }
    }
}

fn gen_input_match_arms_and_methods(
    def: &MachineDef,
    transitions: &[&TransitionDef],
    enum_name: &Ident,
    error_name: &Ident,
    variant_enum_name: &Ident,
    effect_name: &Ident,
    trigger_ctor: TokenStream,
) -> (TokenStream, TokenStream) {
    let mut groups: Vec<(&Ident, Vec<&&TransitionDef>)> = Vec::new();
    for t in transitions {
        let variant = &t.trigger.variant;
        if let Some(group) = groups.iter_mut().find(|(v, _)| *v == variant) {
            group.1.push(t);
        } else {
            groups.push((variant, vec![t]));
        }
    }

    let mut arms = Vec::new();
    let mut methods = Vec::new();
    for (variant, transitions) in groups {
        let method_name = format_ident!("apply_input_{}", variant.to_string().to_lowercase());
        let (index_arg, index_param) = match &def.batch_guard {
            Some((target, _, index)) if variant == target => {
                let batch = guard_binding();
                (
                    quote! { , #batch.as_deref() },
                    quote! { , #batch: Option<&#index<'_>> },
                )
            }
            _ => Default::default(),
        };
        let bindings: Vec<_> = transitions[0].trigger.bindings.iter().collect();
        let binding_pattern = if bindings.is_empty() {
            quote! {}
        } else {
            quote! { { #(#bindings),* } }
        };
        let call_args = if bindings.is_empty() {
            quote! {}
        } else {
            quote! { , #(#bindings),* }
        };
        arms.push(quote! {
            #enum_name::#variant #binding_pattern => {
                self.#method_name(from_phase, &mut effects #call_args #index_arg)?;
            }
        });

        let Some(variant_def) = def
            .inputs
            .variants
            .iter()
            .find(|candidate| candidate.name == *variant)
        else {
            let message = format!("validated input variant '{variant}' should exist");
            return (quote! { compile_error!(#message); }, quote! {});
        };
        let mut params = Vec::new();
        for binding in &bindings {
            let Some(field) = variant_def
                .fields
                .iter()
                .find(|candidate| candidate.name == **binding)
            else {
                let message = format!(
                    "validated input binding '{binding}' should exist on variant '{variant}'"
                );
                return (quote! { compile_error!(#message); }, quote! {});
            };
            let ty = crate::gen_state::gen_type(&field.ty);
            params.push(quote! { #binding: #ty });
        }
        let method_params = if params.is_empty() {
            quote! {}
        } else {
            quote! { , #(#params),* }
        };
        let trigger = quote! { #trigger_ctor(#variant_enum_name::#variant) };
        let body = gen_transition_chain(def, &transitions, error_name, trigger);
        methods.push(quote! {
            #[allow(non_snake_case, clippy::ptr_arg, clippy::too_many_arguments)]
            fn #method_name(
                &mut self,
                from_phase: Phase,
                effects: &mut Vec<#effect_name>
                #method_params #index_param
            ) -> Result<(), #error_name> {
                #body
                Ok(())
            }
        });
    }

    (quote! { #(#arms)* }, quote! { #(#methods)* })
}

fn gen_signal_match_arms_and_methods(
    def: &MachineDef,
    transitions: &[&TransitionDef],
    enum_name: &Ident,
    error_name: &Ident,
    variant_enum_name: &Ident,
    effect_name: &Ident,
    trigger_ctor: TokenStream,
) -> (TokenStream, TokenStream) {
    let mut groups: Vec<(&Ident, Vec<&&TransitionDef>)> = Vec::new();
    for t in transitions {
        let variant = &t.trigger.variant;
        if let Some(group) = groups.iter_mut().find(|(v, _)| *v == variant) {
            group.1.push(t);
        } else {
            groups.push((variant, vec![t]));
        }
    }

    let mut arms = Vec::new();
    let mut methods = Vec::new();
    for (variant, transitions) in groups {
        let method_name = format_ident!("apply_signal_{}", variant.to_string().to_lowercase());
        let (index_arg, index_param) = match &def.signal_guard {
            Some((target, _, index)) if variant == target => {
                let batch = guard_binding();
                (
                    quote! { , #batch.as_deref() },
                    quote! { , #batch: Option<&#index> },
                )
            }
            _ => Default::default(),
        };
        let bindings: Vec<_> = transitions[0].trigger.bindings.iter().collect();
        let binding_pattern = if bindings.is_empty() {
            quote! {}
        } else {
            quote! { { #(#bindings),* } }
        };
        let call_args = if bindings.is_empty() {
            quote! {}
        } else {
            quote! { , #(#bindings),* }
        };
        arms.push(quote! {
            #enum_name::#variant #binding_pattern => {
                self.#method_name(from_phase, &mut effects #call_args #index_arg)?;
            }
        });

        let Some(variant_def) = def
            .signals
            .variants
            .iter()
            .find(|candidate| candidate.name == *variant)
        else {
            let message = format!("validated signal variant '{variant}' should exist");
            return (quote! { compile_error!(#message); }, quote! {});
        };
        let mut params = Vec::new();
        for binding in &bindings {
            let Some(field) = variant_def
                .fields
                .iter()
                .find(|candidate| candidate.name == **binding)
            else {
                let message = format!(
                    "validated signal binding '{binding}' should exist on variant '{variant}'"
                );
                return (quote! { compile_error!(#message); }, quote! {});
            };
            let ty = crate::gen_state::gen_type(&field.ty);
            params.push(quote! { #binding: #ty });
        }
        let method_params = if params.is_empty() {
            quote! {}
        } else {
            quote! { , #(#params),* }
        };
        let trigger = quote! { #trigger_ctor(#variant_enum_name::#variant) };
        let body = gen_transition_chain(def, &transitions, error_name, trigger);
        methods.push(quote! {
            #[allow(non_snake_case, clippy::ptr_arg, clippy::too_many_arguments)]
            fn #method_name(
                &mut self,
                from_phase: Phase,
                effects: &mut Vec<#effect_name>
                #method_params #index_param
            ) -> Result<(), #error_name> {
                #body
                Ok(())
            }
        });
    }

    (quote! { #(#arms)* }, quote! { #(#methods)* })
}

fn gen_transition_chain(
    def: &MachineDef,
    transitions: &[&&TransitionDef],
    error_name: &Ident,
    trigger: TokenStream,
) -> TokenStream {
    let strict = transitions.iter().any(|t| {
        t.guards
            .iter()
            .any(|g| crate::strict_reads::contains_map_value(&g.expr))
    });
    if strict {
        gen_strict_transition_chain(def, transitions, error_name, trigger)
    } else {
        gen_transition_chain_inner(def, transitions, error_name, trigger)
    }
}

/// A debug-only check over the original pre-state, before any arm updates it.
/// Unguarded arms are enabled too, matching the schema/TLA interpretation.
/// Keep names in the diagnostic, but allocate only on an assertion failure.
fn gen_exclusivity_check(
    def: &MachineDef,
    transitions: &[&&TransitionDef],
    conditions: &[TokenStream],
    trigger: &TokenStream,
) -> TokenStream {
    if !cfg!(feature = "transition-exclusivity-checks") || transitions.len() < 2 {
        return TokenStream::new();
    }
    let machine = def.name.to_string();
    let names = transitions.iter().map(|t| t.name.to_string());
    let enabled = format_ident!(
        "__enabled_transitions",
        span = proc_macro2::Span::mixed_site()
    );
    quote! {
        #[cfg(debug_assertions)]
        {
            let #enabled = [#((#conditions, #names)),*];
            debug_assert!(
                #enabled.iter().filter(|(enabled, _)| *enabled).count() <= 1,
                "ambiguous transitions in {} for {} at {:?}: {:?}",
                #machine, #trigger, from_phase,
                #enabled.iter().filter_map(|(enabled, name)| enabled.then_some(*name))
                    .collect::<::std::vec::Vec<_>>()
            );
        }
    }
}

/// A chain with strict map reads (#1811). Each arm's condition is bound
/// first (guards are pure), and a strict arm misses when its lazy
/// definedness predicate fails, recording the absent field. With no arm
/// matching, the input is refused with `AbsentMapKey` if an arm hit an
/// absent key, else `GuardRejected`: the same refusal TLA+ and the protocol
/// authorities produce, never a default.
fn gen_strict_transition_chain(
    def: &MachineDef,
    transitions: &[&&TransitionDef],
    error_name: &Ident,
    trigger: TokenStream,
) -> TokenStream {
    let mut bindings = Vec::new();
    let mut conditions = Vec::new();
    let mut arms = Vec::new();
    let mut has_unguarded = false;
    for (i, t) in transitions.iter().enumerate() {
        let arm = quote::format_ident!("__arm_{}", i);
        let body = gen_transition_body(def, t);
        if t.has_guards() {
            let guard_exprs: Vec<_> = t
                .guards
                .iter()
                .map(|g| gen_expr(&g.expr, guard_prefix(def, t)))
                .collect();
            let combined = quote! { #(#guard_exprs)&&* };
            let conjunction = ExprDef::And(t.guards.iter().map(|g| g.expr.clone()).collect());
            let cond = match crate::strict_reads::definedness(&conjunction) {
                Some(defined) => {
                    let defined = gen_expr(&defined, FieldPrefix::AuthorityState(None));
                    let field = crate::strict_reads::first_map_value_field(&conjunction)
                        .unwrap_or_else(|| "map".to_string());
                    quote! {
                        if #defined {
                            (#combined)
                        } else {
                            if __absent_field.is_none() {
                                __absent_field = ::core::option::Option::Some(#field);
                            }
                            false
                        }
                    }
                }
                None => combined,
            };
            bindings.push(quote! { let #arm: bool = #cond; });
            conditions.push(quote! { #arm });
            if i == 0 {
                arms.push(quote! { if #arm { #body } });
            } else {
                arms.push(quote! { else if #arm { #body } });
            }
        } else {
            conditions.push(quote! { true });
            has_unguarded = true;
            arms.push(quote! { else { #body } });
        }
    }
    if !has_unguarded {
        arms.push(quote! { else {
            return ::core::result::Result::Err(match __absent_field {
                ::core::option::Option::Some(field) => #error_name::AbsentMapKey {
                    phase: from_phase,
                    trigger: #trigger,
                    field,
                },
                ::core::option::Option::None => #error_name::GuardRejected {
                    phase: from_phase,
                    trigger: #trigger,
                },
            });
        } });
    }
    let exclusivity = gen_exclusivity_check(def, transitions, &conditions, &trigger);
    quote! {
        let __absent_map_key = |field: &'static str| #error_name::AbsentMapKey {
            phase: from_phase,
            trigger: #trigger,
            field,
        };
        let mut __absent_field: ::core::option::Option<&'static str> = ::core::option::Option::None;
        #(#bindings)*
        #exclusivity
        #(#arms)*
    }
}

fn gen_transition_chain_inner(
    def: &MachineDef,
    transitions: &[&&TransitionDef],
    error_name: &Ident,
    trigger: TokenStream,
) -> TokenStream {
    if transitions.len() == 1 {
        let t = transitions[0];
        if t.has_guards() {
            let guard_exprs: Vec<_> = t
                .guards
                .iter()
                .map(|g| gen_expr(&g.expr, guard_prefix(def, t)))
                .collect();
            let combined = quote! { #(#guard_exprs)&&* };
            let body = gen_transition_body(def, t);
            quote! {
                if #combined {
                    #body
                } else {
                    return Err(#error_name::GuardRejected {
                        phase: from_phase,
                        trigger: #trigger,
                    });
                }
            }
        } else {
            gen_transition_body(def, t)
        }
    } else {
        let mut bindings = Vec::new();
        let mut conditions = Vec::new();
        let mut arms = Vec::new();
        for (i, t) in transitions.iter().enumerate() {
            let body = gen_transition_body(def, t);
            if t.has_guards() {
                let guard_exprs: Vec<_> = t
                    .guards
                    .iter()
                    .map(|g| gen_expr(&g.expr, guard_prefix(def, t)))
                    .collect();
                let combined = quote! { #(#guard_exprs)&&* };
                let condition = if cfg!(feature = "transition-exclusivity-checks") {
                    let arm = format_ident!("__arm_{}", i, span = proc_macro2::Span::mixed_site());
                    bindings.push(quote! {
                        #[cfg(debug_assertions)]
                        let #arm: bool = #combined;
                    });
                    conditions.push(quote! { #arm });
                    // Opt-in debug builds evaluate each arm once. Release
                    // and ordinary builds retain lazy first-match guards.
                    quote! {
                        {
                            #[cfg(debug_assertions)]
                            { #arm }
                            #[cfg(not(debug_assertions))]
                            { (#combined) }
                        }
                    }
                } else {
                    combined
                };
                if i == 0 {
                    arms.push(quote! { if #condition { #body } });
                } else {
                    arms.push(quote! { else if #condition { #body } });
                }
            } else {
                conditions.push(quote! { true });
                arms.push(quote! { else { #body } });
            }
        }
        let last_has_guard = transitions.last().is_none_or(|t| t.has_guards());
        if last_has_guard {
            arms.push(quote! { else {
                return Err(#error_name::GuardRejected {
                    phase: from_phase,
                    trigger: #trigger,
                });
            } });
        }
        let exclusivity = gen_exclusivity_check(def, transitions, &conditions, &trigger);
        quote! {
            #(#bindings)*
            #exclusivity
            #(#arms)*
        }
    }
}

fn gen_transition_body(def: &MachineDef, t: &TransitionDef) -> TokenStream {
    let mut stmts = Vec::new();
    // Only a selected arm can detach a shared version. Borrow once before
    // its first update, preserving the order of reads and writes.
    let prefix = if def.shared_authority_state && !t.updates.is_empty() {
        let binding = FieldPrefix::MutableState.receiver();
        stmts.push(quote! { let #binding = std::sync::Arc::make_mut(&mut self.state); });
        FieldPrefix::MutableState
    } else {
        FieldPrefix::AuthorityState(None)
    };
    for update in &t.updates {
        stmts.push(gen_update(update, prefix));
    }

    if let Some(phase_field) = def.phase_field_name() {
        let phase_enum = &def.phase_enum.name;
        let to_phase = &t.to_phase;
        if def.shared_authority_state && t.updates.is_empty() {
            // A pure probe is a self-loop. An empty update that changes
            // phase is still a write and must isolate the new state.
            stmts.push(quote! {
                if self.state.#phase_field != #phase_enum::#to_phase {
                    std::sync::Arc::make_mut(&mut self.state).#phase_field = #phase_enum::#to_phase;
                }
            });
        } else {
            let state = prefix.receiver();
            stmts.push(quote! { #state.#phase_field = #phase_enum::#to_phase; });
        }
    }

    let effect_name = &def.effects.name;
    for effect in &t.effects {
        let variant = &effect.variant;
        if effect.fields.is_empty() {
            stmts.push(quote! { effects.push(#effect_name::#variant); });
        } else {
            let field_assigns: Vec<_> = effect
                .fields
                .iter()
                .map(|(name, value)| {
                    let val = gen_expr(value, prefix);
                    // Clone to avoid move issues with String/Vec bindings
                    quote! { #name: (#val).clone() }
                })
                .collect();
            stmts.push(quote! { effects.push(#effect_name::#variant { #(#field_assigns),* }); });
        }
    }

    quote! { #(#stmts)* }
}

/// The receiver of a collection read (`contains`, `get`, `len`, the keys, a
/// quantifier's domain). A read needs its collection by reference only. A
/// binding lowers to a clone wherever its value is used, and a clone of the
/// receiver copied the whole map or set at every read: inside a helper's
/// quantifier that is once per element, so a guard over a table of n rows
/// cost n squared copies of row text for each input.
fn gen_receiver(expr: &ExprDef, prefix: FieldPrefix<'_>) -> TokenStream {
    match expr {
        ExprDef::Binding(name) => quote! { #name },
        other => gen_expr(other, prefix),
    }
}

/// The iterator a quantifier ranges over. The keys of a map are walked in
/// place, in the order the collected key set would have: collecting them
/// first copied every key for each evaluation of the quantifier.
fn gen_quantifier_domain(over: &ExprDef, prefix: FieldPrefix<'_>) -> TokenStream {
    match over {
        ExprDef::MapKeys(map) => {
            let map = gen_receiver(map, prefix);
            quote! { #map.keys() }
        }
        other => {
            let collection = gen_receiver(other, prefix);
            quote! { #collection.iter() }
        }
    }
}

/// Whether two maps hold the same keys, compared in place. A map walks its
/// keys in order, so the two walks are equal exactly when the key sets are.
/// Collecting each side into a set first copied every key of both maps for
/// one comparison; an invariant that says a row is whole compares the keys of
/// eight maps, and every transition of a debug build checks it.
fn gen_key_sets_equal(
    left: &ExprDef,
    right: &ExprDef,
    prefix: FieldPrefix<'_>,
) -> Option<TokenStream> {
    let (ExprDef::MapKeys(left), ExprDef::MapKeys(right)) = (left, right) else {
        return None;
    };
    let left = gen_receiver(left, prefix);
    let right = gen_receiver(right, prefix);
    Some(quote! { (#left.keys().eq(#right.keys())) })
}

/// Generate Rust expression from an ExprDef.
pub(crate) fn gen_expr(expr: &ExprDef, prefix: FieldPrefix<'_>) -> TokenStream {
    match expr {
        ExprDef::Bool(v) => quote! { #v },
        ExprDef::U64(v) => quote! { #v },
        ExprDef::U64Max => quote! { u64::MAX },
        ExprDef::StringLit(s) => quote! { #s.to_string() },
        ExprDef::None => quote! { None },
        ExprDef::Some(inner) => {
            let e = gen_expr(inner, prefix);
            quote! { Some(#e) }
        }
        ExprDef::EmptySeq => quote! { Vec::new() },
        ExprDef::EmptySet => quote! { std::collections::BTreeSet::new() },
        ExprDef::EmptyMap => quote! { std::collections::BTreeMap::new() },
        ExprDef::Field(name) => {
            let state = prefix.receiver();
            quote! { #state.#name }
        }
        ExprDef::Binding(name) => quote! { #name.clone() },
        ExprDef::CurrentPhase => {
            let state = prefix.receiver();
            quote! { #state.phase() }
        }
        ExprDef::Phase(variant) => {
            quote! { Phase::#variant }
        }
        ExprDef::NamedVariant { enum_name, variant } => {
            quote! { #enum_name::#variant }
        }
        ExprDef::FieldAccess { base, field } => {
            let base = gen_receiver(base, prefix);
            quote! { #base.#field.clone() }
        }
        ExprDef::EnumVariantIs {
            value,
            enum_name,
            variant,
            data_variant,
        } => {
            let value = gen_expr(value, prefix);
            if *data_variant {
                // Braced rest pattern matches both tuple and struct payload
                // variants, so `is_data_variant` is payload-shape agnostic.
                quote! { matches!(#value, #enum_name::#variant { .. }) }
            } else {
                quote! { matches!(#value, #enum_name::#variant) }
            }
        }
        ExprDef::EnumStringSetPayload {
            value,
            enum_name,
            variant,
            ..
        } => {
            let value = gen_expr(value, prefix);
            quote! {
                match #value {
                    #enum_name::#variant(payload) => payload.clone(),
                    _ => std::collections::BTreeSet::new(),
                }
            }
        }
        ExprDef::Not(inner) => {
            let e = gen_expr(inner, prefix);
            quote! { !(#e) }
        }
        ExprDef::And(exprs) => {
            let parts: Vec<_> = exprs.iter().map(|e| gen_expr(e, prefix)).collect();
            quote! { (#(#parts)&&*) }
        }
        ExprDef::Or(exprs) => {
            let parts: Vec<_> = exprs.iter().map(|e| gen_expr(e, prefix)).collect();
            quote! { (#(#parts)||*) }
        }
        ExprDef::Eq(l, r) => {
            if let Some(equal) = gen_key_sets_equal(l, r, prefix) {
                return equal;
            }
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left == #right) }
        }
        ExprDef::Neq(l, r) => {
            if let Some(equal) = gen_key_sets_equal(l, r, prefix) {
                return quote! { (!#equal) };
            }
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left != #right) }
        }
        ExprDef::Gt(l, r) => {
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left > #right) }
        }
        ExprDef::Gte(l, r) => {
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left >= #right) }
        }
        ExprDef::Lt(l, r) => {
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left < #right) }
        }
        ExprDef::Lte(l, r) => {
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left <= #right) }
        }
        ExprDef::Add(l, r) => {
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left + #right) }
        }
        ExprDef::Sub(l, r) => {
            let left = gen_expr(l, prefix);
            let right = gen_expr(r, prefix);
            quote! { (#left - #right) }
        }
        ExprDef::Contains { collection, value } => {
            let val = gen_expr(value, prefix);
            // A key set holds a value exactly when its map holds the key.
            if let ExprDef::MapKeys(map) = collection.as_ref() {
                let map = gen_receiver(map, prefix);
                return quote! { #map.contains_key(&#val) };
            }
            let coll = gen_receiver(collection, prefix);
            quote! { #coll.contains(&#val) }
        }
        ExprDef::MapContainsKey { map, key } => {
            let m = gen_receiver(map, prefix);
            let k = gen_expr(key, prefix);
            quote! { #m.contains_key(&#k) }
        }
        ExprDef::Len(inner) => {
            // A key set is as long as its map.
            let e = match inner.as_ref() {
                ExprDef::MapKeys(map) => gen_receiver(map, prefix),
                other => gen_receiver(other, prefix),
            };
            quote! { #e.len() as u64 }
        }
        ExprDef::Count { collection, value } => {
            let collection = gen_receiver(collection, prefix);
            let value = gen_expr(value, prefix);
            quote! { #collection.iter().filter(|candidate| *candidate == &#value).count() as u64 }
        }
        ExprDef::MapGet { map, key } => {
            let m = gen_receiver(map, prefix);
            let k = gen_expr(key, prefix);
            quote! { #m.get(&#k) }
        }
        ExprDef::MapGetCopied { map, key } => {
            let m = gen_receiver(map, prefix);
            let k = gen_expr(key, prefix);
            quote! { #m.get(&#k).copied() }
        }
        ExprDef::MapGetCloned { map, key } => {
            let m = gen_receiver(map, prefix);
            let k = gen_expr(key, prefix);
            quote! { #m.get(&#k).cloned() }
        }
        // Strict read (#1811), only produced in transition guards: an absent
        // key returns from the dispatch method through the
        // `__absent_map_key` closure that `gen_transition_chain` binds.
        ExprDef::MapValue { map, key } => {
            let field = match map.as_ref() {
                ExprDef::Field(name) => name.to_string(),
                _ => "map".to_string(),
            };
            let m = gen_receiver(map, prefix);
            let k = gen_expr(key, prefix);
            quote! {
                match #m.get(&#k).cloned() {
                    ::core::option::Option::Some(value) => value,
                    ::core::option::Option::None => {
                        return ::core::result::Result::Err(__absent_map_key(#field));
                    }
                }
            }
        }
        ExprDef::MapKeys(inner) => {
            let e = gen_receiver(inner, prefix);
            quote! { #e.keys().cloned().collect::<std::collections::BTreeSet<_>>() }
        }
        ExprDef::IsSome(inner) => {
            let e = gen_receiver(inner, prefix);
            quote! { #e.is_some() }
        }
        ExprDef::IsNone(inner) => {
            let e = gen_receiver(inner, prefix);
            quote! { #e.is_none() }
        }
        ExprDef::ForAll {
            binding,
            over,
            body,
        } => {
            let domain = gen_quantifier_domain(over, prefix);
            let body_e = gen_expr(body, prefix);
            quote! { #domain.all(|#binding| #body_e) }
        }
        ExprDef::Exists {
            binding,
            over,
            body,
        } => {
            let domain = gen_quantifier_domain(over, prefix);
            let body_e = gen_expr(body, prefix);
            quote! { #domain.any(|#binding| #body_e) }
        }
        ExprDef::Call { helper, args } => {
            // A helper takes every parameter by reference, so a binding is
            // lent as it stands; any other argument is a value to lend.
            let arg_exprs: Vec<_> = args
                .iter()
                .map(|a| {
                    let e = gen_receiver(a, prefix);
                    quote! { &#e }
                })
                .collect();
            if let FieldPrefix::AuthorityState(Some(indexed)) = prefix
                && helper == indexed
            {
                let batch = guard_binding();
                let local = guard_index_binding();
                quote! {
                    match #batch {
                        Some(#local) => #local.#helper(#(#arg_exprs),*),
                        None => Self::#helper(#(#arg_exprs),*),
                    }
                }
            } else {
                quote! { Self::#helper(#(#arg_exprs),*) }
            }
        }
        ExprDef::IfElse {
            condition,
            then_expr,
            else_expr,
        } => {
            let cond = gen_expr(condition, prefix);
            let then_e = gen_expr(then_expr, prefix);
            let else_e = gen_expr(else_expr, prefix);
            quote! { if #cond { #then_e } else { #else_e } }
        }
    }
}

/// Convenience alias for authority-context expressions.
#[allow(dead_code)]
pub(crate) fn gen_guard_expr(expr: &ExprDef) -> TokenStream {
    gen_expr(expr, FieldPrefix::AuthorityState(None))
}

fn gen_update(update: &UpdateDef, prefix: FieldPrefix<'_>) -> TokenStream {
    let state = prefix.receiver();
    match update {
        UpdateDef::Assign { field, value } => {
            let val = gen_expr(value, prefix);
            // Reading another state field must leave its value in the state.
            let val = if matches!(value, ExprDef::Field(_)) {
                quote! { ::core::clone::Clone::clone(&(#val)) }
            } else {
                val
            };
            quote! { #state.#field = #val; }
        }
        UpdateDef::Increment { field, amount } => {
            let amt = gen_expr(amount, prefix);
            quote! { #state.#field += #amt; }
        }
        UpdateDef::Decrement { field, amount } => {
            let amt = gen_expr(amount, prefix);
            quote! { #state.#field -= #amt; }
        }
        UpdateDef::SetInsert { field, value } => {
            let val = gen_expr(value, prefix);
            quote! { #state.#field.insert(#val); }
        }
        // Removal only borrows the key. Trigger and for-each bindings
        // already own it, even when later updates or effects use it again.
        UpdateDef::SetRemove { field, value } => {
            let val = gen_receiver(value, prefix);
            quote! { #state.#field.remove(&#val); }
        }
        UpdateDef::MapInsert { field, key, value } => {
            let k = gen_expr(key, prefix);
            let v = gen_expr(value, prefix);
            quote! { #state.#field.insert(#k, #v); }
        }
        UpdateDef::MapRemove { field, key } => {
            let k = gen_receiver(key, prefix);
            quote! { #state.#field.remove(&#k); }
        }
        UpdateDef::MapIncrement { field, key, amount } => {
            let k = gen_expr(key, prefix);
            let amt = gen_expr(amount, prefix);
            quote! {
                {
                    let entry = #state.#field.entry(#k).or_insert(0);
                    *entry = entry.saturating_add(#amt);
                }
            }
        }
        UpdateDef::MapDecrement { field, key, amount } => {
            let k = gen_expr(key, prefix);
            let amt = gen_expr(amount, prefix);
            quote! {
                {
                    let entry = #state.#field.entry(#k).or_insert(0);
                    *entry = entry.saturating_sub(#amt);
                }
            }
        }
        UpdateDef::Conditional {
            condition,
            then_updates,
            else_updates,
        } => {
            let cond = gen_expr(condition, prefix);
            let then_stmts: Vec<_> = then_updates.iter().map(|u| gen_update(u, prefix)).collect();
            let else_stmts: Vec<_> = else_updates.iter().map(|u| gen_update(u, prefix)).collect();
            if else_stmts.is_empty() {
                quote! { if #cond { #(#then_stmts)* } }
            } else {
                quote! { if #cond { #(#then_stmts)* } else { #(#else_stmts)* } }
            }
        }
        UpdateDef::ForEach {
            binding,
            over,
            updates,
        } => {
            // Collect first: the body mutates state the collection may borrow.
            let over_e = gen_expr(over, prefix);
            let stmts: Vec<_> = updates.iter().map(|u| gen_update(u, prefix)).collect();
            quote! {
                for #binding in #over_e.iter().cloned().collect::<::std::vec::Vec<_>>() {
                    #(#stmts)*
                }
            }
        }
    }
}

fn gen_helper(helper: &HelperDef) -> TokenStream {
    let name = &helper.name;
    let return_ty = crate::gen_state::gen_type(&helper.return_ty);
    let body = gen_expr(&helper.body, FieldPrefix::AuthorityState(None));

    let params: Vec<_> = helper
        .params
        .iter()
        .map(|p| {
            let pname = &p.name;
            // A sequence parameter borrows as a slice (`&[T]`, not `&Vec<T>`):
            // callers pass `&vec`, which coerces, and clippy's `ptr_arg`
            // rejects `&Vec<T>` parameters.
            if let crate::ast::TypeDef::Seq(inner) = &p.ty {
                let inner_ty = crate::gen_state::gen_type(inner);
                return quote! { #pname: &[#inner_ty] };
            }
            let pty = crate::gen_state::gen_type(&p.ty);
            quote! { #pname: &#pty }
        })
        .collect();

    if params.is_empty() {
        return quote! {
            fn #name(&self) -> #return_ty {
                #body
            }
        };
    }

    // A `String` parameter stays `&String`: `chain.contains(entry)` needs it.
    let string_param = helper
        .params
        .iter()
        .any(|p| matches!(p.ty, crate::ast::TypeDef::String))
        .then(|| quote! { #[allow(clippy::ptr_arg)] });
    let wide_signature = (params.len() > 7).then(|| {
        quote! { #[allow(clippy::too_many_arguments, reason = "one parameter per declared DSL operand")] }
    });
    quote! {
        #string_param
        #wide_signature
        fn #name(#(#params),*) -> #return_ty {
            #body
        }
    }
}
