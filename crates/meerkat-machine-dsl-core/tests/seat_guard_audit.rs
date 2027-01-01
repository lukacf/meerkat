//! Workspace-only test for the Mob catalog's batch peer index.
//! Run against the real DSL parser without depending on the schema crate.
#![allow(clippy::expect_used)]

#[allow(dead_code)]
mod ast {
    include!("../src/ast.rs");
}
mod parse {
    include!("../src/parse.rs");

    pub(super) fn update(source: &str) -> UpdateDef {
        syn::parse::Parser::parse_str(parse_single_update, source).expect("fixture update")
    }
}

use ast::{ExprDef as E, MachineDef, TransitionDef, TriggerKindDef, UpdateDef as U};
use proc_macro2::{Delimiter, TokenTree};
use syn::{Expr, ImplItem, Item, Stmt, parse::Parser, parse_quote};

const SEAT: &str = "CommitDormantSeat";
const HELPER: &str = "mob_machine_member_peer_id_available_for_identity";
const CURRENT: &str = "member_peer_endpoints";
const PASS: [&str; 3] = [
    "AuthorizeSpawnProfile",
    "BeginSpawnExec",
    "ResolveMemberHostPreparation",
];

fn catalog_body() -> syn::File {
    // Archived tests run in a different checkout from the builder.
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")
        .expect("CARGO_MANIFEST_DIR is set for test processes");
    let catalog = std::path::PathBuf::from(manifest)
        .join("../..")
        .join("crates/meerkat-machine-schema/src/catalog/dsl/mob_machine.rs");
    let source = std::fs::read_to_string(catalog).expect("workspace Mob catalog");
    // Only the two Rust binding literals are supplied by the invoking crate.
    let source = source
        .replace("$rust_crate", "\"meerkat-mob\"")
        .replace("$rust_module", "\"machines::mob_machine\"");
    let file = syn::parse_file(&source).expect("catalog Rust");
    let declaration = file
        .items
        .into_iter()
        .find_map(|item| match item {
            Item::Macro(item)
                if item
                    .ident
                    .as_ref()
                    .is_some_and(|name| name == "mob_catalog_machine_dsl") =>
            {
                Some(item.mac.tokens)
            }
            _ => None,
        })
        .expect("Mob catalog macro");
    let mut bodies = declaration.into_iter().filter_map(|token| match token {
        TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => Some(group.stream()),
        _ => None,
    });
    let body =
        syn::parse2::<syn::File>(bodies.next().expect("macro body")).expect("catalog expansion");
    assert!(bodies.next().is_none(), "review additional macro arms");
    body
}

fn catalog() -> (MachineDef, syn::Block) {
    let body = catalog_body();
    let mut machine = None;
    let mut observer = None;
    for item in body.items {
        match item {
            Item::Macro(item)
                if item
                    .mac
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident == "machine") =>
            {
                assert!(machine.is_none());
                machine = Some(parse::parse_machine(item.mac.tokens).expect("MobMachine DSL"));
            }
            Item::Impl(item) if matches!(&*item.self_ty, syn::Type::Path(ty) if ty.path.segments.last().is_some_and(|s| s.ident == "SeatPeerOwners")) => {
                for method in item.items {
                    if let ImplItem::Fn(method) = method
                        && method.sig.ident == "observe"
                    {
                        assert!(observer.is_none());
                        observer = Some(method.block);
                    }
                }
            }
            _ => {}
        }
    }
    (
        machine.expect("MobMachine"),
        observer.expect("SeatPeerOwners::observe"),
    )
}

// Check the Rust observer and the DSL against the same allowlist. Any
// additional input that leaves the index active needs a write audit too.
fn observer_contract(block: &syn::Block) -> Result<(), &'static str> {
    let prefix: syn::Block = parse_quote!({
        if self.disabled {
            return;
        }
        if let Some((peer, owner)) = self.pending.take() {
            self.additions.insert(peer, owner);
        }
    });
    if block.stmts.len() != 3 || !block.stmts.starts_with(&prefix.stmts) {
        return Err("pending promotion or disabled check");
    }
    let Some(Stmt::Expr(Expr::Match(actual), _)) = block.stmts.last() else {
        return Err("missing observer dispatch");
    };
    let variants = PASS.map(|name| syn::Ident::new(name, proc_macro2::Span::call_site()));
    let mut expected: syn::ExprMatch = parse_quote! {
        match input {
            #(MobMachineInput::#variants { .. } |)*
            MobMachineInput::CommitDormantSeat { member_peer_endpoint: None, .. } => {}
            MobMachineInput::CommitDormantSeat { agent_identity, member_peer_endpoint: Some(endpoint), .. } => {}
            _ => self.disabled = true,
        }
    };
    // Compare the full match including patterns, guards, and the catch-all.
    // The index construction strategy inside the candidate arm may change.
    let Some(arm) = actual.arms.get(1) else {
        return Err("observer allowlist or fallback");
    };
    expected.arms[1].body.clone_from(&arm.body);
    if actual != &expected {
        return Err("observer allowlist or fallback");
    }
    let Expr::Block(candidate) = &*actual.arms[1].body else {
        return Err("missing candidate block");
    };
    let pending: Stmt =
        parse_quote!(self.pending = Some((endpoint.peer_id.clone(), agent_identity.clone())););
    if candidate.block.stmts.last() != Some(&pending) {
        return Err("pending peer and owner");
    }
    Ok(())
}

// An extra call in any guard would also be redirected by the generator.
fn uses_index(e: &E) -> bool {
    match e {
        E::Call { helper, args } => helper == HELPER || args.iter().any(uses_index),
        E::And(items) | E::Or(items) => items.iter().any(uses_index),
        E::Not(a)
        | E::Len(a)
        | E::MapKeys(a)
        | E::Some(a)
        | E::IsSome(a)
        | E::IsNone(a)
        | E::FieldAccess { base: a, .. }
        | E::EnumVariantIs { value: a, .. }
        | E::EnumStringSetPayload { value: a, .. } => uses_index(a),
        E::Eq(a, b)
        | E::Neq(a, b)
        | E::Gt(a, b)
        | E::Gte(a, b)
        | E::Lt(a, b)
        | E::Lte(a, b)
        | E::Add(a, b)
        | E::Sub(a, b)
        | E::MapContainsKey { map: a, key: b }
        | E::MapGet { map: a, key: b }
        | E::MapGetCopied { map: a, key: b }
        | E::MapGetCloned { map: a, key: b }
        | E::MapValue { map: a, key: b }
        | E::Contains {
            collection: a,
            value: b,
        }
        | E::Count {
            collection: a,
            value: b,
        }
        | E::ForAll {
            over: a, body: b, ..
        }
        | E::Exists {
            over: a, body: b, ..
        } => uses_index(a) || uses_index(b),
        E::IfElse {
            condition,
            then_expr,
            else_expr,
        } => uses_index(condition) || uses_index(then_expr) || uses_index(else_expr),
        E::Bool(_)
        | E::U64(_)
        | E::U64Max
        | E::StringLit(_)
        | E::None
        | E::EmptySeq
        | E::EmptySet
        | E::EmptyMap
        | E::Field(_)
        | E::Binding(_)
        | E::CurrentPhase
        | E::Phase(_)
        | E::NamedVariant { .. } => false,
    }
}

fn writes_current(update: &U) -> bool {
    writes_field(update, CURRENT)
}

fn writes_field(update: &U, target: &str) -> bool {
    match update {
        U::Assign { field, .. }
        | U::Increment { field, .. }
        | U::Decrement { field, .. }
        | U::SetInsert { field, .. }
        | U::SetRemove { field, .. }
        | U::MapInsert { field, .. }
        | U::MapIncrement { field, .. }
        | U::MapDecrement { field, .. }
        | U::MapRemove { field, .. } => field == target,
        U::Conditional {
            then_updates,
            else_updates,
            ..
        } => then_updates
            .iter()
            .chain(else_updates)
            .any(|u| writes_field(u, target)),
        U::ForEach { updates, .. } => updates.iter().any(|u| writes_field(u, target)),
    }
}

fn expr(source: &str) -> E {
    parse::parse_expr
        .parse_str(source)
        .expect("contract DSL expression")
}

fn check_arm(arm: &TransitionDef) -> Result<(), &'static str> {
    let mut writes = arm.updates.iter().filter(|u| writes_current(u));
    if arm.trigger.variant != SEAT {
        return if writes.next().is_none() {
            Ok(())
        } else {
            Err("untracked endpoint write")
        };
    }
    let absent = expr("self.member_peer_endpoints.contains_key(agent_identity) == false");
    if !arm.guards.iter().any(|g| g.expr == absent) {
        return Err("missing endpoint absence guard");
    }
    let availability = expr("member_peer_endpoint == None || mob_machine_member_peer_id_available_for_identity(
        self.member_peer_endpoints, self.member_prior_peer_endpoints, agent_identity, member_peer_endpoint.get(\"value\"))");
    if !arm
        .guards
        .iter()
        .filter(|g| uses_index(&g.expr))
        .map(|g| &g.expr)
        .eq([&availability])
    {
        return Err("unexpected indexed guard or arguments");
    }
    let Some(U::Conditional {
        condition,
        then_updates,
        else_updates,
    }) = writes.next()
    else {
        return Err("missing conditional insertion");
    };
    if writes.next().is_some()
        || condition != &expr("member_peer_endpoint != None")
        || else_updates.iter().any(writes_current)
    {
        return Err("additional or wrongly conditional endpoint write");
    }
    let mut inserts = then_updates.iter().filter(|u| writes_current(u));
    if !matches!(inserts.next(), Some(U::MapInsert {field, key, value})
        if field == CURRENT && key == &expr("agent_identity") && value == &expr("member_peer_endpoint.get(\"value\")"))
        || inserts.next().is_some()
    {
        return Err("expected one direct insertion of the candidate endpoint");
    }
    Ok(())
}

fn audit(machine: &MachineDef) -> Result<[usize; 4], String> {
    if machine.name != "MobMachine"
        || !matches!(&machine.batch_guard,
        Some((variant, helper, index)) if variant == SEAT && helper == HELPER && index == "SeatPeerOwners")
    {
        return Err("batch guard declaration".into());
    }
    let mut counts = [0; 4];
    for arm in &machine.transitions {
        if arm.trigger.kind != TriggerKindDef::Input {
            continue;
        }
        if let Some(i) = PASS
            .into_iter()
            .chain([SEAT])
            .position(|variant| arm.trigger.variant == variant)
        {
            counts[i] += 1;
            check_arm(arm).map_err(|why| format!("{} {why}", arm.name))?;
        }
    }
    if counts.contains(&0) || counts[3] != 1 {
        return Err(format!("missing input or additional seat arm {counts:?}"));
    }
    Ok(counts)
}

#[test]
fn catalog_preserves_batch_peer_ownership() {
    let (machine, observer) = catalog();
    observer_contract(&observer).expect("observer contract");
    let counts = audit(&machine).expect("batch peer guard contract");
    println!("DSL declarations for {PASS:?} and {SEAT} = {counts:?}");
}

#[test]
fn observer_changes_require_review() {
    let (_, mut observer) = catalog();
    let Some(Stmt::Expr(Expr::Match(dispatch), _)) = observer.stmts.last_mut() else {
        unreachable!()
    };
    let original = dispatch.arms.clone();
    dispatch
        .arms
        .insert(0, parse_quote!(MobMachineInput::Stop => {}));
    assert_eq!(
        observer_contract(&observer),
        Err("observer allowlist or fallback")
    );
    let Some(Stmt::Expr(Expr::Match(dispatch), _)) = observer.stmts.last_mut() else {
        unreachable!()
    };
    dispatch.arms = original;
    dispatch.arms[1].body = parse_quote!({
        self.pending = None;
    });
    assert_eq!(observer_contract(&observer), Err("pending peer and owner"));
    observer.stmts.remove(1);
    assert_eq!(
        observer_contract(&observer),
        Err("pending promotion or disabled check")
    );
}

#[test]
fn nested_replacements_are_detected_even_if_cardinality_is_unchanged() {
    let (mut machine, _) = catalog();
    for variant in PASS {
        let arm = machine
            .transitions
            .iter_mut()
            .find(|t| t.trigger.variant == variant)
            .expect("allowed input");
        for write in [
            "self.member_peer_endpoints = self.member_peer_endpoints",
            "if flag {} else { for endpoint in endpoints {
                self.member_peer_endpoints.insert(agent_identity, endpoint);
            }}",
        ] {
            arm.updates.push(parse::update(write));
            assert_eq!(check_arm(arm), Err("untracked endpoint write"));
            arm.updates.pop();
        }
    }
    let (_, helper, _) = machine.batch_guard.as_mut().expect("batch declaration");
    *helper = parse_quote!(misspelled_helper);
    assert_eq!(audit(&machine), Err("batch guard declaration".into()));
}

#[test]
fn seat_guard_and_insertion_changes_are_detected() {
    let (mut machine, _) = catalog();
    let seat = machine
        .transitions
        .iter_mut()
        .find(|t| t.trigger.variant == SEAT)
        .expect("seat transition");
    let guards = seat.guards.clone();
    let absent = expr("self.member_peer_endpoints.contains_key(agent_identity) == false");
    seat.guards.retain(|g| g.expr != absent);
    assert_eq!(check_arm(seat), Err("missing endpoint absence guard"));
    seat.guards = guards.clone();
    let available = seat
        .guards
        .iter_mut()
        .find(|g| uses_index(&g.expr))
        .expect("availability guard");
    let mut extra = available.clone();
    available.expr = expr("member_peer_endpoint == None || mob_machine_member_peer_id_available_for_identity(
        self.other_endpoints, self.member_prior_peer_endpoints, agent_identity, member_peer_endpoint.get(\"value\"))");
    assert_eq!(
        check_arm(seat),
        Err("unexpected indexed guard or arguments")
    );
    seat.guards = guards.clone();
    extra.expr = E::ForAll {
        binding: parse_quote!(agent_identity),
        over: Box::new(expr("names")),
        body: Box::new(extra.expr),
    };
    seat.guards.push(extra);
    assert_eq!(
        check_arm(seat),
        Err("unexpected indexed guard or arguments")
    );
    seat.guards = guards;

    let position = seat
        .updates
        .iter()
        .position(writes_current)
        .expect("seat write");
    let original = seat.updates.remove(position);
    assert_eq!(check_arm(seat), Err("missing conditional insertion"));
    let insert =
        r#"self.member_peer_endpoints.insert(agent_identity, member_peer_endpoint.get("value"));"#;
    let bad_condition = "additional or wrongly conditional endpoint write";
    let bad_insert = "expected one direct insertion of the candidate endpoint";
    for (write, expected) in [
        (format!("if member_peer_endpoint == None {{ {insert} }}"), bad_condition),
        (format!("if member_peer_endpoint != None {{ {insert} }} else {{ {insert} }}"), bad_condition),
        (format!("if member_peer_endpoint != None {{ {insert} {insert} }}"), bad_insert),
        (format!("if member_peer_endpoint != None {{ {} }}", insert.replace("agent_identity", "other_identity")), bad_insert),
        ("if member_peer_endpoint != None { self.member_peer_endpoints.insert(agent_identity, other_endpoint); }".into(), bad_insert),
    ] {
        seat.updates.push(parse::update(&write));
        assert_eq!(check_arm(seat), Err(expected));
        seat.updates.pop();
    }
    seat.updates.insert(position, original);
    assert_eq!(check_arm(seat), Ok(()));
}

const RECOVERY_SIGNAL: &str = "RecoverSpawnedMemberPeerEndpoint";
const RECOVERY_PASS: [&str; 5] = [
    "RecoverRosterMember",
    "RecoverMemberSeatBegan",
    "RecoverMemberSessionBinding",
    "RecoverMemberSeatSession",
    "RecoverRosterWiring",
];
const RECOVERY_INPUT: &str = "SetExternalMemberRebindCapability";

fn recovery_arm(arm: &TransitionDef) -> Result<(), &'static str> {
    if arm
        .updates
        .iter()
        .any(|u| writes_field(u, "member_prior_peer_endpoints"))
    {
        return Err("unexpected prior endpoint write");
    }
    let fresh = arm.name == "RecoverSpawnedMemberPeerEndpointFreshRunning";
    let writes: Vec<_> = arm.updates.iter().filter(|u| writes_current(u)).collect();
    let indexed: Vec<_> = arm.guards.iter().filter(|g| uses_index(&g.expr)).collect();
    if !fresh {
        return if writes.is_empty() && indexed.is_empty() {
            Ok(())
        } else {
            Err("unexpected endpoint write or indexed check")
        };
    }
    if arm.trigger.variant != RECOVERY_SIGNAL
        || !matches!(writes.as_slice(), [U::MapInsert {field, key, value}]
            if field == CURRENT && key == &expr("agent_identity") && value == &expr("peer_endpoint"))
    {
        return Err("fresh recovery must insert exactly its own endpoint");
    }
    if !arm.guards.iter().any(|g| g.expr == expr("self.member_peer_endpoints.contains_key(agent_identity) == false"))
        || indexed.len() != 1
        || indexed[0].expr != expr("mob_machine_member_peer_id_available_for_identity(
          self.member_peer_endpoints, self.member_prior_peer_endpoints, agent_identity, peer_endpoint)")
    {
        return Err("unexpected recovery guard");
    }
    Ok(())
}

#[test]
fn recovery_index_only_spans_append_only_operations() {
    let (machine, _) = catalog();
    assert!(matches!(&machine.signal_guard,Some((target, helper, index))
         if target == RECOVERY_SIGNAL && helper == HELPER && index == "ReplayedPeerOwners"));
    let mut counts = [0; 7];
    for arm in &machine.transitions {
        let slot = match arm.trigger.kind {
            TriggerKindDef::Input if arm.trigger.variant == RECOVERY_INPUT => Some(6),
            TriggerKindDef::Signal => RECOVERY_PASS
                .into_iter()
                .chain([RECOVERY_SIGNAL])
                .position(|variant| arm.trigger.variant == variant),
            _ => None,
        };
        if let Some(i) = slot {
            counts[i] += 1;
            recovery_arm(arm).expect("review endpoint writes across replay");
        }
    }
    assert_eq!(counts, [2, 2, 6, 2, 2, 2, 1]);
    assert!(
        machine
            .transitions
            .iter()
            .any(|t| t.name == "RecoverSpawnedMemberPeerEndpointFreshRunning")
    );
    let input = syn::Ident::new(RECOVERY_INPUT, proc_macro2::Span::call_site());
    let variants = RECOVERY_PASS.map(|s| syn::Ident::new(s, proc_macro2::Span::call_site()));
    let target = syn::Ident::new(RECOVERY_SIGNAL, proc_macro2::Span::call_site());
    let mut found = 0;
    for item in catalog_body().items {
        let Item::Impl(item) = item else {
            continue;
        };
        if !matches!(&*item.self_ty,syn::Type::Path(ty) if ty.path.is_ident("ReplayedPeerOwners")) {
            continue;
        }
        for method in item.items {
            let ImplItem::Fn(m) = method else {
                continue;
            };
            if m.sig.ident == "keep_input" {
                let expected: syn::Block =
                    parse_quote!({ matches!(input, MobMachineInput::#input { .. }) });
                assert_eq!(m.block, expected);
                found += 1;
            }
            if m.sig.ident == "prepare" {
                let [Stmt::Expr(Expr::Match(actual), None)] = m.block.stmts.as_slice() else {
                    unreachable!("replay dispatch must be a single match")
                };
                let mut expected: syn::ExprMatch = parse_quote! {
                    match signal {
                        #(MobMachineSignal::#variants { .. })|* => None,
                        MobMachineSignal::#target { agent_identity, .. } => {}
                        _ => { *cache = None; None }
                    }
                };
                expected.arms[1].body.clone_from(&actual.arms[1].body);
                assert_eq!(actual, &expected);
                found += 1;
            }
        }
    }
    assert_eq!(found, 2);
    println!("Recovery guard audit {counts:?}");
}

#[test]
fn recovery_replacements_and_changed_guards_are_detected() {
    let (mut machine, _) = catalog();
    for name in RECOVERY_PASS
        .into_iter()
        .chain([RECOVERY_INPUT, RECOVERY_SIGNAL])
    {
        let t = machine
            .transitions
            .iter_mut()
            .find(|t| t.trigger.variant == name)
            .expect("allowed replay event");
        t.updates.push(parse::update(
            "if flag {} else { for endpoint in endpoints {
            self.member_peer_endpoints.insert(agent_identity, endpoint);
        }}",
        ));
        assert!(recovery_arm(t).is_err());
        t.updates.pop();
        t.updates.push(parse::update(
            "if flag { self.member_prior_peer_endpoints.remove(agent_identity); }",
        ));
        assert!(recovery_arm(t).is_err());
        t.updates.pop();
    }
    let fresh = machine
        .transitions
        .iter_mut()
        .find(|t| t.name == "RecoverSpawnedMemberPeerEndpointFreshRunning")
        .expect("fresh arm");
    fresh.guards.retain(|g| !uses_index(&g.expr));
    assert_eq!(recovery_arm(fresh), Err("unexpected recovery guard"));
}
