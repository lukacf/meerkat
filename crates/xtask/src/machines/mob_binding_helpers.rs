//! Finite conformance of the generated binding helpers to their former native
//! TLA definitions. This checks helper semantics, not retirement reachability.
#![allow(clippy::expect_used)]

use super::*;
use tempfile::tempdir;

const ACTIVE: &str = "mob_machine_placed_carrier_binding_active";
const REVOKED: &str = "mob_machine_placed_carrier_binding_confirmed_revoked";
const TOMBSTONE: &str = "mob_machine_host_binding_generation_tombstone";
const LEGACY: &str = include_str!("mob_binding_helpers_legacy.tla");

fn operator(model: &str, name: &str) -> String {
    let lines: Vec<_> = model.lines().collect();
    let starts: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with(&format!("{name}(")))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(starts.len(), 1, "one definition of {name}");
    let start = starts[0];
    let end = lines[start + 1..]
        .iter()
        .position(|line| !line.starts_with(' '))
        .map_or(lines.len(), |offset| start + 1 + offset);
    lines[start..end].join("\n")
}

fn conformance_model(generated: &str) -> String {
    let mut names = [ACTIVE, REVOKED, TOMBSTONE];
    names.sort_by_key(|name| {
        generated
            .find(&format!("\n{name}("))
            .expect("generated helper declaration")
    });
    // Preserve production declaration order: this also refuses a helper
    // emitted before the constructor it calls.
    let operators = names.map(|name| operator(generated, name)).join("\n");
    format!(
        r#"---- MODULE model ----
EXTENDS Naturals, FiniteSets, TLC
None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]
{operators}
{LEGACY}
PartialMaps(keys, values) == UNION {{ [domain -> values] : domain \in SUBSET keys }}
Placements == PartialMaps({{"member.a"}}, {{"host.a", "host.b"}})
Generations == PartialMaps({{"member.a"}}, {{0, 1, 2}})
Phases == PartialMaps({{"host.a", "host.b"}}, {{"Requested", "Bound"}})
HostGenerations == PartialMaps({{"host.a", "host.b"}}, {{0, 1, 2}})
Revocations == SUBSET [host_id : {{"host.a", "host.b"}}, binding_generation : {{0, 1, 2}}]
VARIABLE tick
Init == tick = 0
Next == tick' = 1 - tick
ActiveEquivalent ==
    \A p \in Placements, g \in Generations, h \in Phases, hg \in HostGenerations :
        {ACTIVE}(p, g, h, hg, "member.a") = LegacyActive(p, g, h, hg, "member.a")
RevokedEquivalent ==
    \A p \in Placements, g \in Generations, h \in Phases, r \in Revocations :
        {REVOKED}(p, g, h, r, "member.a") = LegacyRevoked(p, g, h, r, "member.a")
Exclusive ==
    \A p \in Placements, g \in Generations, h \in Phases, hg \in HostGenerations, r \in Revocations :
        ~({ACTIVE}(p, g, h, hg, "member.a") /\ {REVOKED}(p, g, h, r, "member.a"))
DifferentPlacementCanOverlap ==
    LET pa == [id \in {{"member.a"}} |-> "host.a"]
        pb == [id \in {{"member.a"}} |-> "host.b"]
        g == [id \in {{"member.a"}} |-> 1]
        h == [host \in {{"host.a", "host.b"}} |-> IF host = "host.a" THEN "Bound" ELSE "Requested"]
        hg == [host \in {{"host.a"}} |-> 1]
        r == {{[host_id |-> "host.b", binding_generation |-> 1]}}
    IN {ACTIVE}(pa, g, h, hg, "member.a") /\ {REVOKED}(pb, g, h, r, "member.a")
====
"#
    )
}

#[test]
fn mob_binding_helpers_tlc_controls() {
    if env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let generated = render_machine_semantic_model(&schema).expect("render Mob model");
    let original = conformance_model(&generated);
    let budget = TlcRunBudget::resolve(Some(4), Some(180)).expect("budget");
    for (name, body, expected) in [
        ("positive", original.clone(), None),
        // Replacing a production helper with FALSE loses real positive cases;
        // matching names alone cannot pass this conformance check.
        (
            "missing-active",
            original.replace(
                &operator(&generated, ACTIVE),
                &format!("{ACTIVE}(p, g, h, hg, id) == FALSE"),
            ),
            Some("ActiveEquivalent"),
        ),
        (
            "missing-revoked",
            original.replace(
                &operator(&generated, REVOKED),
                &format!("{REVOKED}(p, g, h, r, id) == FALSE"),
            ),
            Some("RevokedEquivalent"),
        ),
    ] {
        let dir = tempdir().expect("helper conformance");
        fs::write(dir.path().join("model.tla"), body).expect("model");
        fs::write(dir.path().join("binding-helpers.cfg"), "INIT Init\nNEXT Next\nINVARIANTS\n  ActiveEquivalent\n  RevokedEquivalent\n  Exclusive\n  DifferentPlacementCanOverlap\n").expect("config");
        let capture = run_tlc_capture(
            dir.path(),
            name,
            "binding-helpers.cfg",
            VerifyProfile::Ci,
            budget,
            true,
        );
        match expected {
            None => assert!(
                capture.result.is_ok(),
                "{}\n{:?}",
                capture.output,
                capture.result
            ),
            Some(invariant) => {
                assert!(capture.result.is_err(), "{name} must fail");
                assert!(
                    capture
                        .output
                        .contains(&format!("Invariant {invariant} is violated"))
                        || capture
                            .output
                            .contains(&format!("The invariant of {invariant} is equal to FALSE")),
                    "{name}\n{}",
                    capture.output
                );
            }
        }
        println!("{name}\n{}", capture.output);
    }
}
