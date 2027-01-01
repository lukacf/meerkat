//! A bounded undo contract for a fixed input sequence. Dispatch can refuse
//! only before a selected arm's updates. The last input can therefore write
//! freely. Every possible earlier write must be reversible at the given key.
//! No guards are evaluated here and no dispatch behavior changes.
use crate::ast::{ExprDef as E, MachineDef, TriggerKindDef, TypeDef, UndoPrefix, UpdateDef as U};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::BTreeSet;
use syn::{Error, Ident, Result};

fn writes<'a>(updates: &'a [U], key: &Ident, seen: &mut BTreeSet<&'a Ident>) -> bool {
    updates.iter().all(|u| match u {
        U::Conditional {
            then_updates,
            else_updates,
            ..
        } => writes(then_updates, key, seen) && writes(else_updates, key, seen),
        U::MapInsert {
            field,
            key: E::Binding(id),
            ..
        }
        | U::MapRemove {
            field,
            key: E::Binding(id),
        }
        | U::SetInsert {
            field,
            value: E::Binding(id),
        }
        | U::SetRemove {
            field,
            value: E::Binding(id),
        } if id == key => {
            seen.insert(field);
            true
        }
        // In particular a loop can shadow the key or touch other identities.
        _ => false,
    })
}

fn validate<'a>(def: &'a MachineDef, spec: &UndoPrefix) -> Result<Vec<&'a TypeDef>> {
    let fail = |why| Error::new(spec.marker.span(), why);
    if !def.shared_authority_state
        || def.phase_field_name() != Some(&spec.phase)
        || def.phase_projection.is_some()
        || spec.inputs.len() < 2
    {
        return Err(fail(
            "undo_prefix requires shared state, a stored phase and at least two inputs",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut key_type = None;
    let mut variants = BTreeSet::new();
    for (index, (variant, absent)) in spec.inputs.iter().enumerate() {
        let last = index + 1 == spec.inputs.len();
        let input = def
            .inputs
            .variants
            .iter()
            .find(|v| v.name == *variant)
            .ok_or_else(|| Error::new(variant.span(), "unknown undo_prefix input"))?;
        let ty = |name: &Ident| input.fields.iter().find(|f| f.name == *name).map(|f| &f.ty);
        let Some(key) = ty(&spec.key) else {
            return Err(fail("missing undo_prefix input key"));
        };
        if !variants.insert(variant)
            || key_type.replace(key).is_some_and(|prior| prior != key)
            || absent.as_ref().is_some_and(|field| {
                last || field == &spec.key || !matches!(ty(field), Some(TypeDef::Option(_)))
            })
        {
            return Err(fail(
                "invalid undo_prefix input, key type or absent binding",
            ));
        }
        let mut found = false;
        for t in def
            .transitions
            .iter()
            .filter(|t| t.trigger.kind == TriggerKindDef::Input && t.trigger.variant == *variant)
        {
            let guard = |expr: E| t.guards.iter().any(|g| g.expr == expr);
            let same_phase = |expr| {
                guard(E::Eq(
                    Box::new(expr),
                    Box::new(E::Phase(t.to_phase.clone())),
                ))
            };
            if !t.trigger.bindings.contains(&spec.key)
                || !(same_phase(E::Field(spec.phase.clone())) || same_phase(E::CurrentPhase))
            {
                return Err(Error::new(
                    t.span,
                    "undo_prefix requires a bound key and a phase self-loop",
                ));
            }
            if let Some(field) = absent {
                if !t.trigger.bindings.contains(field) {
                    return Err(Error::new(t.span, "missing undo_prefix absent binding"));
                }
                // Exclude only a direct required conjunct. Nested expressions,
                // guard labels and transition names cannot exclude an arm.
                if guard(E::Neq(
                    Box::new(E::Binding(field.clone())),
                    Box::new(E::None),
                )) {
                    continue;
                }
            }
            found = true;
            if !last && !writes(&t.updates, &spec.key, &mut seen) {
                return Err(Error::new(t.span, "unsupported undo_prefix write or key"));
            }
        }
        if !found {
            return Err(Error::new(
                variant.span(),
                "missing eligible undo_prefix transition",
            ));
        }
    }
    let mut values = Vec::new();
    for (fields, map) in [(&spec.sets, false), (&spec.maps, true)] {
        for name in fields {
            let ty = def
                .state_fields
                .iter()
                .find(|f| f.name == *name)
                .map(|f| &f.ty);
            if !seen.remove(name) {
                return Err(Error::new(
                    name.span(),
                    "unused or duplicate undo_prefix field",
                ));
            }
            match ty {
                Some(TypeDef::Set(k)) if !map && Some(k.as_ref()) == key_type => {}
                Some(TypeDef::Map(k, v)) if map && Some(k.as_ref()) == key_type => {
                    values.push(v.as_ref());
                }
                _ => {
                    return Err(Error::new(
                        name.span(),
                        "wrong undo_prefix collection or key type",
                    ));
                }
            }
        }
    }
    if let Some(field) = seen.into_iter().next() {
        return Err(Error::new(
            field.span(),
            format!("uncovered undo_prefix write to `{field}`"),
        ));
    }
    Ok(values)
}

pub(crate) fn generate(def: &MachineDef) -> Result<TokenStream> {
    let Some(spec) = &def.undo_prefix else {
        return Ok(TokenStream::new());
    };
    let types = validate(def, spec)?
        .into_iter()
        .map(crate::gen_state::gen_type);
    let UndoPrefix {
        marker,
        callback,
        key,
        phase,
        inputs,
        sets,
        maps,
    } = spec;
    let prepared = format_ident!("{}PreparedAuthority", def.name);
    let shape = inputs.iter().map(|(name, absent)| {
        let suffix = absent.as_ref().map(|field| quote!((#field)));
        quote!(#name #suffix)
    });
    // The consumer's literal pattern pins its eligibility checks, set names
    // and phase. The map list and types drive checkpoint save and restore.
    Ok(quote! {
        impl #prepared {
            #[allow(dead_code)]
            const #marker: bool = true;
        }
        #[allow(unused_macros)]
        macro_rules! #callback {
            ($consumer:ident) => {
                $consumer! { #phase, [#(#sets),*], [#(#shape),*], #key, #(#maps: #types,)* }
            };
        }
    })
}
