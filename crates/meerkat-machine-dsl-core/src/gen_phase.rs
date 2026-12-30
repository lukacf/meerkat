use proc_macro2::TokenStream;
use quote::quote;

use crate::ast::MachineDef;
use crate::gen_state::state_struct_name;

/// Generate the phase enum and phase() projection method.
pub fn generate(def: &MachineDef) -> TokenStream {
    let phase_name = &def.phase_enum.name;
    let variants: Vec<_> = def.phase_enum.variants.iter().collect();

    let terminals = &def.terminal_phases;
    let terminal_query = if terminals.is_empty() {
        quote! { false }
    } else {
        quote! { matches!(self, #(Self::#terminals)|*) }
    };
    let phase_method = if let Some(phase_field) = def.phase_field_name() {
        quote! {
            pub fn phase(&self) -> #phase_name {
                self.#phase_field
            }
        }
    } else if let Some(proj) = &def.phase_projection {
        let arms: Vec<_> = proj
            .rules
            .iter()
            .map(|rule| {
                let phase = &rule.phase;
                if let Some(cond) = &rule.condition {
                    let cond_tokens = crate::gen_dispatch::gen_expr(
                        cond,
                        crate::gen_dispatch::FieldPrefix::DirectSelf,
                    );
                    quote! {
                        if #cond_tokens { return #phase_name::#phase; }
                    }
                } else {
                    // Fallback — no condition
                    quote! {
                        return #phase_name::#phase;
                    }
                }
            })
            .collect();
        quote! {
            pub fn phase(&self) -> #phase_name {
                // Validation guarantees the final projection rule is an
                // unconditional fallback, so the last arm is an unconditional
                // `return` and this method is total by construction (no
                // panicking `unreachable!` fallback needed).
                #(#arms)*
            }
        }
    } else {
        // No projection and not stored — should be caught by validation
        quote! {
            pub fn phase(&self) -> #phase_name {
                unreachable!("no phase projection defined")
            }
        }
    };

    let state_name = state_struct_name(def);

    quote! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #phase_name {
            #(#variants),*
        }

        impl #phase_name {
            /// Every phase, in declaration order.
            pub const DECLARED_PHASES: &'static [Self] = &[#(Self::#variants),*];

            /// Membership in the machine's declared terminal set. This is a
            /// projection, never an authorization to accept or reject an input.
            pub const fn is_declared_terminal(self) -> bool {
                #terminal_query
            }
        }

        impl #state_name {
            #phase_method
        }
    }
}
