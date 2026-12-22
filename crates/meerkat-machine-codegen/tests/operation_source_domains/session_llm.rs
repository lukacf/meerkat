use super::*;

const RECORDS: [&str; 4] = [
    "SessionLlmCapabilitySurface",
    "SessionLlmIdentity",
    "SessionToolVisibilityState",
    "SessionToolVisibilityDelta",
];

// Split only top-level commas; records contain nested records, sets, functions,
// and sequences. This is intentionally independent of the field sampler.
fn split_top(text: &str) -> Vec<&str> {
    let (mut depth, mut quoted, mut escaped, mut start) = (0_i32, false, false, 0);
    let mut result = Vec::new();
    for (index, ch) in text.char_indices() {
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
        } else {
            match ch {
                '"' => quoted = true,
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth -= 1,
                '<' if text[index..].starts_with("<<") || text[..index].ends_with('<') => {
                    depth += 1;
                }
                '>' if text[index..].starts_with(">>") || text[..index].ends_with('>') => {
                    depth -= 1;
                }
                ',' if depth == 0 => {
                    result.push(text[start..index].trim());
                    start = index + 1;
                }
                _ => {}
            }
        }
    }
    result.push(text[start..].trim());
    result
}

fn samples<'a>(model: &'a str, name: &str, profile: &str) -> Vec<&'a str> {
    let line = operator(model, &format!("{name}Values{profile}"));
    let set = line.split_once(" == ").expect("definition").1;
    let body = set
        .strip_prefix('{')
        .expect("set")
        .strip_suffix('}')
        .expect("set");
    if body.trim().is_empty() {
        Vec::new()
    } else {
        split_top(body)
    }
}

#[test]
fn session_llm_generated_records_match_fields_and_rust_aliases() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
    let artifacts = meerkat_machine_codegen::render_typed_machine_artifacts(&schema)
        .expect("typed machine bundle");
    let model = artifacts.verification.model;
    let rust = artifacts.kernel;
    for name in RECORDS {
        let (_, binding) = schema
            .record_metadata()
            .iter()
            .find(|(id, _)| id.as_str() == name)
            .expect("typed record binding");
        let expected: BTreeSet<_> = binding
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        let deep_count = if name == "SessionToolVisibilityDelta" {
            3
        } else {
            2
        };
        for (profile, count) in [("Ci", 0), ("Deep", deep_count)] {
            let rows = samples(&model, name, profile);
            assert_eq!(rows.len(), count, "preserve bounded representative count");
            for row in rows {
                let fields = split_top(
                    row.strip_prefix('[')
                        .expect("record")
                        .strip_suffix(']')
                        .expect("record"),
                );
                let actual: BTreeSet<_> = fields
                    .iter()
                    .map(|field| field.split_once(" |-> ").expect("field").0)
                    .collect();
                assert_eq!(expected, actual);
            }
        }
        assert!(
            rust.contains(&format!(
                "pub type {name} = meerkat_machine_schema::catalog::dsl::meerkat_machine::{name};"
            )),
            "Rust output must use the actual record, not its former string newtype"
        );
    }
    let visibility = samples(&model, "SessionToolVisibilityState", "Deep");
    assert!(visibility[0].contains("active_requested_deferred_names |-> {}"));
    assert!(visibility[0].contains("requested_witnesses |-> [x \\in {} |-> None]"));
}

#[test]
fn session_llm_generated_helpers_and_malformed_shape_controls() {
    let model = meerkat_machine_codegen::render_typed_machine_artifacts(
        &meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine(),
    )
    .expect("typed machine bundle")
    .verification
    .model;
    let helper_names = [
        "meerkat_tool_visibility_filter_names",
        "meerkat_session_llm_filter_has_view_image_only",
        "meerkat_session_llm_filter_allows_view_image",
        "meerkat_session_llm_visibility_state_allows_view_image",
        "meerkat_session_llm_expected_next_visibility_revision",
        "meerkat_session_llm_expected_next_staged_visibility_revision",
        "meerkat_session_llm_visibility_reconfigure_plan_matches",
        "meerkat_session_llm_capability_base_filter_matches",
        "meerkat_session_llm_hydrated_capability_base_filter_matches",
        "meerkat_session_llm_profile_provenance_matches",
        "meerkat_session_llm_visibility_shape_matches",
        "meerkat_session_llm_visibility_delta_matches",
    ];
    // Preserve original dependency order of the actual generated helpers.
    let helpers = model
        .lines()
        .filter(|line| {
            helper_names
                .iter()
                .any(|name| line.starts_with(&format!("{name}(")))
        })
        .collect::<Vec<_>>();
    assert_eq!(helpers.len(), helper_names.len());
    let mut preamble = format!(
        "---- MODULE probe ----\nEXTENDS Naturals, FiniteSets, TLC\n{}\n{}\n",
        operator(&model, "None"),
        operator(&model, "Some(v)")
    );
    for name in RECORDS.into_iter().chain(["ToolFilter"]) {
        preamble.push_str(operator(&model, &format!("{name}ValuesDeep")));
        preamble.push('\n');
    }
    preamble.push_str(&helpers.join("\n"));
    preamble.push_str(
        r#"
AllFilter == CHOOSE f \in ToolFilterValuesDeep : f.tag = "All"
DenyImage == CHOOSE f \in ToolFilterValuesDeep : f.tag = "Deny" /\ f.names = {"view_image"}
VARIABLE step
Init == step = 0
Next == step' = step
Spec == Init /\ [][Next]_step
"#,
    );
    let positive = format!(
        r#"{preamble}
Checked ==
 /\ step = 0
 /\ Cardinality(SessionLlmCapabilitySurfaceValuesDeep) = 2
 /\ Cardinality(SessionLlmIdentityValuesDeep) = 2
 /\ Cardinality(SessionToolVisibilityStateValuesDeep) = 2
 /\ Cardinality(SessionToolVisibilityDeltaValuesDeep) = 3
 /\ \E d \in SessionToolVisibilityDeltaValuesDeep, v \in SessionToolVisibilityStateValuesDeep,
       c \in SessionLlmCapabilitySurfaceValuesDeep :
       /\ meerkat_session_llm_hydrated_capability_base_filter_matches(None, "Unresolved", AllFilter)
       /\ meerkat_session_llm_capability_base_filter_matches(c, AllFilter)
       /\ meerkat_session_llm_visibility_reconfigure_plan_matches(v, v, AllFilter, AllFilter, TRUE, TRUE, TRUE, 1, 1, 1, d)
 /\ \A c \in SessionLlmCapabilitySurfaceValuesDeep :
       /\ c.image_tool_results \in BOOLEAN
       /\ meerkat_session_llm_hydrated_capability_base_filter_matches(Some(c), "Resolved", IF c.image_tool_results THEN AllFilter ELSE DenyImage)
       /\ ~meerkat_session_llm_capability_base_filter_matches(c, IF c.image_tool_results THEN DenyImage ELSE AllFilter)
 /\ \A i \in SessionLlmIdentityValuesDeep :
       /\ meerkat_session_llm_profile_provenance_matches(i, Some(i.provider), Some(i.model), "Resolved")
       /\ ~meerkat_session_llm_profile_provenance_matches(i, Some(i.provider), Some("not-the-model"), "Resolved")
 /\ \A v \in SessionToolVisibilityStateValuesDeep :
       /\ v.active_requested_deferred_names \subseteq STRING
       /\ v.staged_requested_deferred_names \subseteq STRING
       /\ DOMAIN v.requested_witnesses \subseteq STRING
       /\ DOMAIN v.filter_witnesses \subseteq STRING
       /\ v.active_revision \in Nat /\ v.staged_revision \in Nat
       /\ meerkat_session_llm_visibility_shape_matches(v, v, v.capability_base_filter, v.capability_base_filter, v.active_revision, v.staged_revision, v.active_revision)
       /\ ~meerkat_session_llm_visibility_shape_matches(v, v, v.capability_base_filter, v.capability_base_filter, v.active_revision + 1, v.staged_revision, v.active_revision)
 /\ \A d \in SessionToolVisibilityDeltaValuesDeep :
       /\ d.committed_visible_set_changed \in BOOLEAN /\ d.revision_bumped \in BOOLEAN
       /\ meerkat_session_llm_visibility_delta_matches(d, d.previous_capability_base_filter, d.current_capability_base_filter, d.committed_visible_set_changed)
       /\ ~meerkat_session_llm_visibility_delta_matches(d, d.previous_capability_base_filter, d.current_capability_base_filter, ~d.committed_visible_set_changed)
====
"#
    );
    run_tlc_probe("session-llm-complete", &positive, None);

    // The old generated atom reaches the real helper through Resolved/Some;
    // no preceding malformed predicate masks the original field projection.
    let old = format!(
        r#"{preamble}
ASSUME meerkat_session_llm_hydrated_capability_base_filter_matches(Some("sessionllmcapabilitysurface_1"), "Resolved", AllFilter)
Checked == step = 0
====
"#
    );
    run_tlc_probe(
        "session-llm-old-string",
        &old,
        Some((
            "Attempted to select field \"image_tool_results\" from a non-record",
            &["sessionllmcapabilitysurface_1"],
        )),
    );

    for (name, field, call) in [
        (
            "SessionLlmCapabilitySurface",
            "image_tool_results",
            "meerkat_session_llm_capability_base_filter_matches(Broken, AllFilter)",
        ),
        (
            "SessionLlmIdentity",
            "provider",
            "meerkat_session_llm_profile_provenance_matches(Broken, Some(Good.provider), Some(Good.model), \"Resolved\")",
        ),
        (
            "SessionToolVisibilityState",
            "requested_witnesses",
            "meerkat_session_llm_visibility_shape_matches(Good, Broken, Good.capability_base_filter, Good.capability_base_filter, Good.active_revision, Good.staged_revision, Good.active_revision)",
        ),
        (
            "SessionToolVisibilityDelta",
            "revision_bumped",
            "meerkat_session_llm_visibility_delta_matches(Broken, Good.previous_capability_base_filter, Good.current_capability_base_filter, Good.committed_visible_set_changed)",
        ),
    ] {
        let good = samples(&model, name, "Deep")[0];
        let fields = split_top(
            good.strip_prefix('[')
                .expect("record")
                .strip_suffix(']')
                .expect("record"),
        );
        let broken = fields
            .into_iter()
            .filter(|item| item.split_once(" |-> ").expect("field").0 != field)
            .collect::<Vec<_>>()
            .join(", ");
        let negative = format!(
            "{preamble}\nGood == {good}\nBroken == [{broken}]\nASSUME {call}\nChecked == step = 0\n====\n"
        );
        run_tlc_probe(
            &format!("session-llm-missing-{field}"),
            &negative,
            Some((
                &format!("Attempted to select nonexistent field \"{field}\""),
                &["from the record"],
            )),
        );
    }
}
