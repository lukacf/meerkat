#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusivity_mob_samples_preserve_every_other_config_setting() {
        for schema in meerkat_machine_schema::canonical_machine_schemas() {
            let names = ExclusivityNames::new(
                &schema,
                &render_machine_semantic_model(&schema).expect("model"),
            );
            for deep in [false, true] {
                let canonical = render_machine_ci_cfg(&schema, deep).expect("canonical config");
                let expected = instrument_exclusivity_cfg(&schema, &canonical, &names)
                    .expect("instrument config");
                let actual =
                    render_machine_exclusivity_cfg(&schema, deep).expect("companion config");
                if schema.machine.as_str() == "MobMachine" && !deep {
                    let mut restored = actual;
                    let deep_config = render_machine_ci_cfg(&schema, true).expect("typed samples");
                    for line in [
                        "  AgentIdentityValues = {\"agentidentity_1\"}\n",
                        "  AgentRuntimeIdValues = {\"agentruntimeid_1\"}\n",
                    ] {
                        assert_eq!(restored.matches(line).count(), 1);
                        let (domain, _) = line.split_once(" = ").expect("assignment");
                        let sample = line.split_once('{').expect("set").1.trim_end_matches("}\n");
                        assert!(
                            deep_config
                                .lines()
                                .any(|entry| entry.starts_with(domain) && entry.contains(sample))
                        );
                        restored = restored.replace(line, &format!("{domain} = {{}}\n"));
                    }
                    assert_eq!(
                        restored, expected,
                        "all original constraints/invariants survive"
                    );
                } else {
                    assert_eq!(actual, expected, "{} deep={deep}", schema.machine);
                }
            }
        }
    }

    #[test]
    fn exclusivity_config_rejects_missing_or_duplicate_instrumentation_anchors() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_schedule_lifecycle_machine();
        let names = ExclusivityNames::new(
            &schema,
            &render_machine_semantic_model(&schema).expect("model"),
        );
        let cfg = render_machine_ci_cfg(&schema, false).expect("config");
        assert!(instrument_exclusivity_cfg(&schema, &cfg, &names).is_ok());
        for anchor in ["SPECIFICATION Spec\n", "INVARIANTS\n"] {
            assert!(instrument_exclusivity_cfg(&schema, &cfg.replace(anchor, ""), &names).is_err());
            assert!(
                instrument_exclusivity_cfg(&schema, &format!("{cfg}{anchor}"), &names).is_err()
            );
        }
    }

    #[test]
    fn exclusivity_next_rejects_a_binding_without_a_payload_type() {
        let mut schema = meerkat_machine_schema::catalog::dsl::dsl_schedule_lifecycle_machine();
        let bindings = match &mut schema.transitions[0].on {
            TriggerMatch::Input { bindings, .. } => Some(bindings),
            _ => None,
        }
        .expect("input fixture");
        bindings.push(
            meerkat_machine_schema::identity::FieldId::parse("missing_payload_type").expect("id"),
        );
        let compiler = MachineTlaCompiler::new(&schema);
        assert!(
            compiler
                .render_next(&mut String::new(), "Next", None, "TerminalStutter")
                .is_err()
        );
    }

    /// A populated witness map literal renders as a TLC function in both the
    /// witness-literal path and the expression path, never as the `None`
    /// fallback (#1811).
    #[test]
    fn a_witness_map_literal_renders_as_a_tlc_function() {
        let machines = meerkat_machine_schema::canonical_machine_schemas();
        let compositions = meerkat_machine_schema::canonical_composition_schemas();
        let composition = compositions
            .iter()
            .find(|candidate| candidate.name.as_str() == "job_runtime_delivery")
            .expect("job_runtime_delivery composition");
        let compiler =
            CompositionTlaCompiler::new(composition, &machines).expect("composition compiler");
        let literal = Expr::MapLiteral(vec![
            (
                Expr::String("alpha".into()),
                Expr::String("member-a".into()),
            ),
            (Expr::String("beta".into()), Expr::U64(2)),
        ]);
        assert_eq!(
            compiler.render_literal_expr(&literal),
            "(\"alpha\" :> \"member-a\" @@ \"beta\" :> 2)"
        );
        assert_eq!(
            crate::render::render_expr_for_tests(&literal),
            "(\"alpha\" :> \"member-a\" @@ \"beta\" :> 2)"
        );
    }

    /// Every quantified Next disjunct leads with its transition's source-phase
    /// guard, so TLC rejects the whole disjunct in other phases instead of
    /// enumerating each parameter tuple per state (#1499 measured 464 s
    /// unhoisted against 158 s hoisted on work_graph_lifecycle ci, identical
    /// state counts).
    #[test]
    fn quantified_next_disjuncts_lead_with_the_source_phase_guard() {
        let model =
            render_machine_semantic_model(&meerkat_machine()).expect("render MeerkatMachine model");
        let next = model
            .split_once("\nNext ==\n")
            .map(|(_, rest)| rest.split("\n\n").next().unwrap_or(""))
            .expect("Next block");
        let quantified = next
            .lines()
            .filter(|line| line.contains("\\E "))
            .collect::<Vec<_>>();
        assert!(
            !quantified.is_empty(),
            "MeerkatMachine has quantified transitions"
        );
        for line in &quantified {
            assert!(
                line.starts_with("    \\/ (phase = "),
                "quantified Next disjunct without a leading phase guard: {line}"
            );
        }
        assert!(
            next.contains("    \\/ (phase = \"Running\") /\\ \\E run_id \\in RunIdValues : RequestCancelAfterBoundary(run_id)"),
            "the guard is the transition's own source phase"
        );
    }

    fn next_disjunct_for<'a>(model: &'a str, action: &str) -> &'a str {
        let next = model
            .split_once("\nNext ==\n")
            .map(|(_, rest)| rest.split("\n\n").next().unwrap_or(""))
            .expect("Next block");
        next.lines()
            .find(|line| line.contains(&format!(" {action}(")))
            .expect("Next disjunct for the action")
    }

    /// A declared domain, not a binding name, decides an input field's TLC
    /// domain: additional values extend the default unsigned range, a state
    /// binding explores exactly the state field, and an undeclared
    /// `expected_revision` gets the plain default (the old name match is gone).
    #[test]
    fn declared_input_field_domains_decide_the_rendered_domain() {
        use meerkat_machine_schema::catalog::dsl::dsl_workgraph_lifecycle_machine;
        use meerkat_machine_schema::identity::{FieldId, InputVariantId};
        use meerkat_machine_schema::{InputFieldDomain, InputFieldDomainKind};

        let shipped = dsl_workgraph_lifecycle_machine();
        let model = render_machine_semantic_model(&shipped).expect("render workgraph model");
        assert!(
            next_disjunct_for(&model, "UpdateOpen")
                .contains("\\E expected_revision \\in {revision} : "),
            "a state-bound declaration explores exactly the state field"
        );

        let mut sampled = shipped.clone();
        sampled.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse("CreateOpen").expect("input slug"),
            field: FieldId::parse("unresolved_blocker_count").expect("field slug"),
            domain: InputFieldDomainKind::AdditionalValues([3, 8].into_iter().collect()),
        });
        let model = render_machine_semantic_model(&sampled).expect("render sampled model");
        assert!(
            next_disjunct_for(&model, "CreateOpen")
                .contains("\\E arg_unresolved_blocker_count \\in (0..2 \\cup {3, 8}) : "),
            "additional values extend the default unsigned domain"
        );

        let mut undeclared = shipped;
        undeclared.input_field_domains.clear();
        let model = render_machine_semantic_model(&undeclared).expect("render undeclared model");
        assert!(
            next_disjunct_for(&model, "UpdateOpen").contains("\\E expected_revision \\in 0..2 : "),
            "without a declaration the binding name no longer selects a domain"
        );
    }

    /// A `CiValues` declaration ranges the field over a model constant: the
    /// CI config assigns it exactly the declared values, the Deep config those
    /// and the default unsigned domain.
    #[test]
    fn ci_values_narrow_the_ci_profile_alone() {
        use meerkat_machine_schema::catalog::dsl::dsl_workgraph_lifecycle_machine;
        use meerkat_machine_schema::identity::{FieldId, InputVariantId};
        use meerkat_machine_schema::{InputFieldDomain, InputFieldDomainKind};

        let mut sampled = dsl_workgraph_lifecycle_machine();
        sampled.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse("CreateOpen").expect("input slug"),
            field: FieldId::parse("unresolved_blocker_count").expect("field slug"),
            domain: InputFieldDomainKind::CiValues([0, 5].into_iter().collect()),
        });
        let constant = "InputSamples_CreateOpen_unresolved_blocker_count";
        let model = render_machine_semantic_model(&sampled).expect("render sampled model");
        assert!(
            next_disjunct_for(&model, "CreateOpen").contains(&format!(
                "\\E arg_unresolved_blocker_count \\in {constant} : "
            )),
            "the field ranges over its samples constant"
        );
        let constants_line = model
            .lines()
            .find(|line| line.starts_with("CONSTANTS "))
            .expect("model constants");
        assert!(
            constants_line.contains(constant),
            "the model declares the samples constant: {constants_line}"
        );
        assert!(
            next_disjunct_for(&model, "UpdateOpen")
                .contains("\\E expected_revision \\in {revision} : "),
            "the machine's other declarations are unchanged"
        );

        let ci = render_machine_ci_cfg(&sampled, false).expect("valid CI CFG");
        assert!(
            ci.contains(&format!("\n  {constant} = {{0, 5}}\n")),
            "the CI config assigns exactly the declared values:\n{ci}"
        );
        let deep = render_machine_ci_cfg(&sampled, true).expect("valid Deep CFG");
        assert!(
            deep.contains(&format!("\n  {constant} = {{0, 1, 2, 5}}\n")),
            "the Deep config keeps the default domain beside the declared values:\n{deep}"
        );
        assert_eq!(
            broad_input_samples(&[0, 5].into_iter().collect::<BTreeSet<u64>>()),
            [0, 1, 2, 5].into_iter().collect::<BTreeSet<u64>>(),
            "outside the CI profile the field keeps the default domain beside its values"
        );
    }

    /// A `CiSamples` declaration ranges a field of any type over a model
    /// constant that each profile's config assigns through an operator of
    /// the model: the CI profile the declared values, the Deep profile the
    /// field type's whole domain. DurableDecisionMachine's carried
    /// presentation is the shipped case; Present declares nothing, so it
    /// keeps every link a presentation's link can serve.
    #[test]
    fn ci_samples_narrow_the_ci_profile_alone_for_a_field_of_any_type() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_durable_decision_machine();
        let model = render_machine_semantic_model(&schema).expect("render DurableDecisionMachine");
        let ci = render_machine_ci_cfg(&schema, false).expect("valid CI CFG");
        let deep = render_machine_ci_cfg(&schema, true).expect("valid Deep CFG");
        let next = model
            .split_once("\nNext ==\n")
            .map(|(_, rest)| rest.split("\n\n").next().unwrap_or(""))
            .expect("Next block");
        let constants_line = model
            .lines()
            .find(|line| line.starts_with("CONSTANTS "))
            .expect("model constants");
        let decide = next
            .lines()
            .filter(|line| line.contains(": Decide"))
            .collect::<Vec<_>>();
        assert!(!decide.is_empty(), "Decide has Next disjuncts");
        for (field, ci_values, deep_domain) in [
            (
                "carried_audience",
                "{Some(\"alpha\")}",
                "OptionDecisionPartyValues",
            ),
            (
                "carried_digest",
                "{Some(\"alpha\")}",
                "OptionDecisionDigestValues",
            ),
            ("carried_complete", "{FALSE}", "BOOLEAN"),
            (
                "carried_link_served_digest",
                "{Some(\"alpha\")}",
                "OptionDecisionDigestValues",
            ),
        ] {
            let constant = format!("InputSamples_Decide_{field}");
            for line in &decide {
                assert!(
                    line.contains(&format!("\\E {field} \\in {constant} : ")),
                    "Decide.{field} ranges over {constant}: {line}"
                );
            }
            assert!(
                constants_line.contains(&constant),
                "the model declares {constant}: {constants_line}"
            );
            assert!(
                model.contains(&format!("\n{constant}Ci == {ci_values}\n")),
                "the model defines the CI samples of Decide.{field}"
            );
            assert!(
                model.contains(&format!("\n{constant}Deep == {deep_domain}\n")),
                "the model defines the Deep domain of Decide.{field}"
            );
            assert!(
                ci.contains(&format!("\n  {constant} <- {constant}Ci\n")),
                "the CI config samples Decide.{field}:\n{ci}"
            );
            assert!(
                deep.contains(&format!("\n  {constant} <- {constant}Deep\n")),
                "the Deep config keeps the whole domain of Decide.{field}:\n{deep}"
            );
        }
        let present = next
            .lines()
            .filter(|line| line.contains(": Present"))
            .collect::<Vec<_>>();
        assert!(!present.is_empty(), "Present has Next disjuncts");
        for line in present {
            assert!(
                line.contains("\\E link_served_digest \\in OptionDecisionDigestValues : "),
                "Present keeps every served link: {line}"
            );
        }
    }

    /// SessionDocumentMachine's CI bound: under a step bound of 5 the CI
    /// profile explores the samples it declares, in every Next disjunct of
    /// the input's transitions; the Deep profile keeps `0..2` for each of
    /// them and its step bound of 8.
    #[test]
    fn session_document_narrows_its_ci_samples_only() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_session_document_machine();
        let model = render_machine_semantic_model(&schema).expect("render SessionDocumentMachine");
        let ci = render_machine_ci_cfg(&schema, false).expect("valid CI CFG");
        let deep = render_machine_ci_cfg(&schema, true).expect("valid Deep CFG");
        let next = model
            .split_once("\nNext ==\n")
            .map(|(_, rest)| rest.split("\n\n").next().unwrap_or(""))
            .expect("Next block");
        for (input, field, ci_values) in [
            ("ClassifyDurableTail", "dangling_tool_use_count", "{0}"),
            ("ClassifyDurableTail", "orphan_tool_result_count", "{0}"),
            ("RecoverSessionInstructionState", "target_generation", "{2}"),
            ("RecoverSessionInstructionState", "entry_sequence", "{0}"),
            ("RecoverSessionInstructionEffective", "generation", "{0}"),
            (
                "RecoverSessionInstructionEffective",
                "last_entry_sequence",
                "{0, 1}",
            ),
            ("SetSessionInstruction", "body_bytes", "{1}"),
        ] {
            let constant = format!("InputSamples_{input}_{field}");
            let disjuncts = next
                .lines()
                .filter(|line| line.contains(&format!(": {input}")))
                .collect::<Vec<_>>();
            assert!(!disjuncts.is_empty(), "{input} has Next disjuncts");
            for line in disjuncts {
                assert!(
                    line.contains(&format!("\\E {field} \\in {constant} : ")),
                    "{input}.{field} ranges over {constant}: {line}"
                );
            }
            assert!(
                ci.contains(&format!("\n  {constant} = {ci_values}\n")),
                "the CI config samples {input}.{field} as {ci_values}:\n{ci}"
            );
            assert!(
                deep.contains(&format!("\n  {constant} = {{0, 1, 2}}\n")),
                "the Deep config keeps 0..2 for {input}.{field}:\n{deep}"
            );
        }
        assert!(
            model.contains("\nCiStateConstraint == /\\ model_step_count <= 5 "),
            "the CI step bound is 5"
        );
        assert!(
            model.contains("\nDeepStateConstraint == /\\ model_step_count <= 8 "),
            "the Deep step bound stays 8"
        );
    }

    #[test]
    fn substituted_compound_values_are_delimited_and_atoms_are_not() {
        for atom in [
            "x",
            "packet.payload.run_id",
            "Some(run_id)",
            "MapSet(m, k, v)",
            "m[k]",
            "f(a)[b](c)",
            "(a + 1)",
            "\"a(b\"",
            "42",
        ] {
            assert_eq!(tla_delimited(atom), atom, "{atom} is already an operand");
        }
        for compound in [
            "IF c THEN a ELSE b",
            "x + 1",
            "s \\cup {x}",
            "(a) + (b)",
            "f(a) = b",
            "~x",
        ] {
            assert_eq!(
                tla_delimited(compound),
                format!("({compound})"),
                "{compound} must be delimited before splicing"
            );
        }
    }

    /// A field assigned by a conditional update earlier in the same block is
    /// read through its pending value, a bare `IF c THEN a ELSE b`. Spliced
    /// unparenthesized into a later expression, TLA+ precedence captured the
    /// surrounding operator. Shipped instance: the meerkat_mob_seam
    /// `TurnRunFailed` payload unwraps the conditionally updated
    /// `terminal_cause_kind` as `IF "value" \in DOMAIN v THEN v["value"] ELSE
    /// None`; with `v` bare, `["value"]` applied to v's ELSE branch only, so
    /// the THEN branch emitted the Option record instead of its value.
    #[test]
    fn a_conditionally_updated_field_read_later_in_the_block_splices_as_one_operand() {
        let model = render_composition_semantic_model(&meerkat_mob_seam_composition())
            .expect("render meerkat_mob_seam model");
        assert!(
            model.contains(
                "terminal_cause_kind |-> (IF \"value\" \\in DOMAIN (IF (IF (meerkat_terminal_cause_kind = None)"
            ),
            "the TurnRunFailed unwrap must test the whole conditional value"
        );
        assert!(
            !model.contains("ELSE meerkat_terminal_cause_kind[\"value\"]"),
            "no index may bind to one branch of a spliced conditional"
        );
    }

    /// A set insert or remove of a field that a conditional update already
    /// changed earlier in the same block takes the field's pending value, a
    /// bare `IF c THEN a ELSE b`, as its left operand. Spliced unparenthesized,
    /// the ELSE branch captured the set operator, so the THEN branch lost the
    /// second update. Shipped instance: MobMachine's topology convergence
    /// removes both absent identities from `pending_respawn_topology`; the
    /// model removed only `a_identity` when both were absent.
    #[test]
    fn a_set_update_after_a_conditional_update_takes_the_whole_conditional() {
        let model = render_machine_semantic_model(&mob_machine()).expect("render MobMachine model");
        assert!(
            model.contains(
                "((IF ((a_identity \\in DOMAIN identity_to_runtime) = FALSE) THEN (pending_respawn_topology \\ {a_identity}) ELSE pending_respawn_topology) \\ {b_identity})"
            ),
            "the second removal must apply to the whole conditional value"
        );
        assert!(
            !model.contains("ELSE pending_respawn_topology \\ {b_identity}"),
            "no set operator may bind to one branch of a spliced conditional"
        );
    }

    /// Every update kind that reads a field's pending value must splice it so
    /// no operator after it can bind into one branch of a pending conditional
    /// (`IF c THEN a ELSE b`, left by an earlier conditional update in the
    /// same block): each occurrence must close an operand, followed only by
    /// `)`, `,` or the end of the value. The match is exhaustive, so a new
    /// `Update` kind must be classified here.
    #[test]
    fn every_update_kind_splices_a_pending_conditional_as_one_operand() {
        use meerkat_machine_schema::identity::FieldId;
        const PENDING: &str = "IF c THEN a ELSE b";
        let field = || FieldId::parse("f").expect("field slug");
        let x = || Expr::Binding("x".to_owned());
        let samples = vec![
            Update::Increment {
                field: field(),
                amount: 1,
            },
            Update::Decrement {
                field: field(),
                amount: 1,
            },
            Update::MapInsert {
                field: field(),
                key: x(),
                value: x(),
            },
            Update::MapIncrement {
                field: field(),
                key: x(),
                amount: 1,
            },
            Update::MapDecrement {
                field: field(),
                key: x(),
                amount: 1,
            },
            Update::MapRemove {
                field: field(),
                key: x(),
            },
            Update::SetInsert {
                field: field(),
                value: x(),
            },
            Update::SetRemove {
                field: field(),
                value: x(),
            },
            Update::SeqAppend {
                field: field(),
                value: x(),
            },
            Update::SeqPrepend {
                field: field(),
                values: x(),
            },
            Update::SeqPopFront { field: field() },
            Update::SeqRemoveValue {
                field: field(),
                value: x(),
            },
            Update::SeqRemoveAll {
                field: field(),
                values: x(),
            },
            Update::Conditional {
                condition: Expr::Binding("d".to_owned()),
                then_updates: vec![Update::SetInsert {
                    field: field(),
                    value: x(),
                }],
                else_updates: vec![Update::SetRemove {
                    field: field(),
                    value: x(),
                }],
            },
            Update::ForEach {
                binding: "y".to_owned(),
                over: x(),
                updates: vec![Update::SetInsert {
                    field: field(),
                    value: Expr::Binding("y".to_owned()),
                }],
            },
        ];
        let schema = mob_machine();
        for update in &samples {
            // Exhaustive: classify every kind. `Assign` does not read the
            // field's pending value, so it cannot splice it.
            match update {
                Update::Assign { .. } => continue,
                Update::Increment { .. }
                | Update::Decrement { .. }
                | Update::MapInsert { .. }
                | Update::MapIncrement { .. }
                | Update::MapDecrement { .. }
                | Update::MapRemove { .. }
                | Update::SetInsert { .. }
                | Update::SetRemove { .. }
                | Update::SeqAppend { .. }
                | Update::SeqPrepend { .. }
                | Update::SeqPopFront { .. }
                | Update::SeqRemoveValue { .. }
                | Update::SeqRemoveAll { .. }
                | Update::Conditional { .. }
                | Update::ForEach { .. } => {}
            }
            let mut compiler = MachineTlaCompiler::new(&schema);
            let mut env = BTreeMap::from([("f".to_owned(), PENDING.to_owned())]);
            let binding_types =
                BTreeMap::from([("x".to_owned(), TypeRef::Set(Box::new(TypeRef::U64)))]);
            compiler.apply_update("Probe", &mut env, &BTreeMap::new(), &binding_types, update);
            let rendered = env.get("f").expect("the update writes f");
            assert!(
                rendered.contains(PENDING),
                "{update:?} must read the pending value: {rendered}"
            );
            for (at, _) in rendered.match_indices(PENDING) {
                let after = rendered[at + PENDING.len()..].chars().next();
                assert!(
                    matches!(after, None | Some(')' | ',')),
                    "{update:?} lets {after:?} bind into the pending conditional: {rendered}"
                );
            }
        }
    }

    /// A `for` loop lowers to one fold per touched field, and each fold must
    /// read the other fields as they were BEFORE the loop, as the sequential
    /// kernel does within an iteration. Writing each fold back into the env
    /// while lowering handed later folds an earlier field's post-loop value:
    /// the causal-tail batch then looked up already-removed cursors and left
    /// orphaned queued rows, which the generated outbox invariant caught. So
    /// no fold of a loop may take another fold of the same loop as an
    /// argument.
    #[test]
    fn a_for_each_fold_reads_the_other_fields_before_the_loop() {
        let model =
            render_machine_semantic_model(&meerkat_machine()).expect("render MeerkatMachine model");
        let mut checked = 0;
        for line in model.lines() {
            let Some(eq) = line.find("' = ") else {
                continue;
            };
            let rhs = &line[eq + 4..];
            let Some(open) = rhs.find('(') else {
                continue;
            };
            let head = &rhs[..open];
            let Some(pos) = head.find("_ForEach") else {
                continue;
            };
            let digits: String = head[pos + "_ForEach".len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            let same_loop = format!("{}_ForEach{digits}_", &head[..pos]);
            assert!(
                !rhs[open..].contains(&same_loop),
                "a for-loop fold takes another fold of the same loop as an argument: {line}"
            );
            checked += 1;
        }
        assert!(
            checked > 0,
            "the MeerkatMachine model has for-loop folds to check"
        );
    }
    use meerkat_machine_schema::RustTypeAtom;
    use meerkat_machine_schema::catalog::dsl::{
        dsl_meerkat_machine as meerkat_machine, dsl_mob_machine as mob_machine,
    };
    use meerkat_machine_schema::catalog::meerkat_mob_seam_composition;
    use meerkat_machine_schema::identity::{
        EffectVariantId, MachineId, MachineInstanceId, TransitionId,
    };

    fn string_domain_values(assignment: &str) -> BTreeSet<String> {
        assignment
            .trim_start_matches('{')
            .trim_end_matches('}')
            .split(", ")
            .filter(|value| !value.is_empty())
            .map(|value| value.trim_matches('"').to_owned())
            .collect()
    }

    fn cfg_string_domain_values(cfg: &str, domain: &str) -> BTreeSet<String> {
        let prefix = format!("  {domain} = ");
        cfg.lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .map(string_domain_values)
            .unwrap_or_default()
    }

    fn default_string_domain_values(sample_cardinality: usize) -> BTreeSet<String> {
        string_domain_values(&render_default_domain_assignment(
            &TypeRef::String,
            sample_cardinality,
            &BTreeMap::new(),
            &NamedBindings::default(),
            false,
        ))
    }

    fn assert_session_id_string_overlap(cfg: &str, profile: &str) {
        let session_ids = cfg_string_domain_values(cfg, "SessionIdValues");
        let strings = cfg_string_domain_values(cfg, "StringValues");
        assert!(
            !session_ids.is_empty() && !strings.is_empty(),
            "{profile} must sample both bridged domains"
        );
        assert!(
            !session_ids.is_disjoint(&strings),
            "{profile} must make the SessionId/string equality branch satisfiable"
        );
        assert!(
            strings
                .iter()
                .any(|candidate| !session_ids.contains(candidate)),
            "{profile} must retain a non-matching string candidate for the rejection branch"
        );
    }

    #[test]
    fn conjunctive_bool_specialization_is_literal_only_and_conservative() {
        let expr = Expr::And(vec![
            Expr::Binding("required_true".to_owned()),
            Expr::Not(Box::new(Expr::Binding("required_false".to_owned()))),
            Expr::Eq(
                Box::new(Expr::Binding("equal_true".to_owned())),
                Box::new(Expr::Bool(true)),
            ),
            Expr::Neq(
                Box::new(Expr::Bool(true)),
                Box::new(Expr::Binding("not_equal_true".to_owned())),
            ),
            Expr::Or(vec![
                Expr::Binding("under_disjunction".to_owned()),
                Expr::Binding("alternative".to_owned()),
            ]),
            Expr::Binding("conflicting".to_owned()),
            Expr::Not(Box::new(Expr::Binding("conflicting".to_owned()))),
        ]);
        let mut requirements = BTreeMap::new();

        collect_conjunctive_bool_requirements(&expr, &mut requirements);

        assert_eq!(requirements.get("required_true"), Some(&Some(true)));
        assert_eq!(requirements.get("required_false"), Some(&Some(false)));
        assert_eq!(requirements.get("equal_true"), Some(&Some(true)));
        assert_eq!(requirements.get("not_equal_true"), Some(&Some(false)));
        assert!(!requirements.contains_key("under_disjunction"));
        assert!(!requirements.contains_key("alternative"));
        assert_eq!(requirements.get("conflicting"), Some(&None));
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    fn composition_semantic_model_fails_closed_on_undeclared_route_source_machine() {
        let mut schema = meerkat_mob_seam_composition();
        let route = schema
            .routes
            .first_mut()
            .expect("seam composition has at least one route");
        // Repoint the route source at an instance id that is not declared in
        // the composition. The CASE builder used to map this to an
        // `"unknown_machine"` sentinel; generation must now fail closed.
        route.from_machine =
            MachineInstanceId::parse("undeclared_source_instance").expect("valid slug");

        let result = render_composition_semantic_model(&schema);
        assert!(
            matches!(
                result,
                Err(CompositionTlaError::UnknownRouteSourceMachine { .. })
            ),
            "expected UnknownRouteSourceMachine, got {result:?}"
        );
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    fn composition_semantic_model_fails_closed_on_undeclared_route_effect() {
        let mut schema = meerkat_mob_seam_composition();
        let route = schema
            .routes
            .first_mut()
            .expect("seam composition has at least one route");
        // Keep the (declared) source machine but reference an effect variant
        // that the source machine does not declare.
        route.effect_variant =
            EffectVariantId::parse("UndeclaredEffectVariant").expect("valid slug");

        let result = render_composition_semantic_model(&schema);
        assert!(
            matches!(result, Err(CompositionTlaError::UnknownRouteEffect { .. })),
            "expected UnknownRouteEffect, got {result:?}"
        );
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    fn composition_semantic_model_fails_closed_on_undeclared_witness_transition() {
        let mut schema = meerkat_mob_seam_composition();
        schema
            .witnesses
            .first_mut()
            .expect("seam composition has at least one witness")
            .expected_transitions
            .first_mut()
            .expect("seam witness has at least one expected transition")
            .transition = TransitionId::parse("UndeclaredWitnessTransition").expect("valid slug");

        let result = render_composition_semantic_model(&schema);
        assert!(
            matches!(
                result,
                Err(CompositionTlaError::UnknownWitnessTransition { .. })
            ),
            "expected UnknownWitnessTransition, got {result:?}"
        );
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    fn composition_semantic_model_renders_for_valid_schema() {
        // Sanity: the fail-closed gate does not reject a currently-valid
        // composition. (Byte-identity of the output is enforced separately by
        // `make machine-check-drift`.)
        let schema = meerkat_mob_seam_composition();
        let result = render_composition_semantic_model(&schema);
        assert!(
            result.is_ok(),
            "valid composition should render: {result:?}"
        );
    }

    #[test]
    #[should_panic(
        expected = "composition named-type `AgentRuntimeId` binding must agree across machine schemas"
    )]
    fn composition_named_binding_merge_rejects_divergent_domain_shapes() {
        let mut meerkat = meerkat_machine();
        meerkat.machine = MachineId::parse("CompositionMergeLeft").expect("test machine id");
        let mut mob = mob_machine();
        mob.machine = MachineId::parse("CompositionMergeRight").expect("test machine id");
        let binding = mob
            .named_types
            .iter_mut()
            .find(|binding| binding.name.as_str() == "AgentRuntimeId")
            .expect("MobMachine AgentRuntimeId binding");
        binding.rust = RustTypeAtom::U64;

        let _ = collect_composition_named_bindings([&meerkat, &mob]);
    }

    #[test]
    fn composition_named_binding_merge_allows_machine_local_type_path_twins() {
        let meerkat = meerkat_machine();
        let mob = mob_machine();

        let bindings = collect_composition_named_bindings([&meerkat, &mob]);

        assert!(
            matches!(
                bindings.get("PeerAddress"),
                Some(RustTypeAtom::TypePath(path))
                    if path == "crate::catalog::dsl::meerkat_machine::PeerAddress"
            ),
            "path-only TypePath twins should not block composition-domain binding merge"
        );
    }

    #[test]
    fn mob_generation_native_helper_declares_and_assigns_u64_boundary() {
        let schema = mob_machine();
        assert!(machine_uses_u64_max(&schema));

        let model = render_machine_semantic_model(&schema).expect("render MobMachine model");
        let constants_line = model
            .lines()
            .find(|line| line.starts_with("CONSTANTS "))
            .expect("MobMachine model constants");
        assert!(constants_line.contains(TLA_RUST_U64_MAX_CONSTANT));

        for deep in [false, true] {
            let cfg = render_machine_ci_cfg(&schema, deep).expect("valid machine CFG");
            assert!(
                cfg.contains(&format!(
                    "  {TLA_RUST_U64_MAX_CONSTANT} = {TLC_SAFE_RUST_U64_MAX_VALUE}"
                )),
                "{} config must assign the boundary",
                if deep { "deep" } else { "ci" }
            );
        }
    }

    #[test]
    fn meerkat_deep_cfg_samples_the_native_session_id_string_bridge() {
        let schema = meerkat_machine();
        assert!(machine_uses_session_id_string_bridge(&schema));

        let deep_cfg = render_machine_ci_cfg(&schema, true).expect("valid deep CFG");
        assert_session_id_string_overlap(&deep_cfg, "MeerkatMachine Deep config");
        assert_eq!(
            cfg_string_domain_values(&deep_cfg, "StringValues").len(),
            default_string_domain_values(default_sample_cardinality(true)).len(),
            "bridge reachability must substitute a Deep string sample, not add one"
        );

        let ci_cfg = render_machine_ci_cfg(&schema, false).expect("valid CI CFG");
        assert!(
            cfg_string_domain_values(&ci_cfg, "SessionIdValues").is_empty()
                && cfg_string_domain_values(&ci_cfg, "StringValues").is_empty(),
            "the step-limit-one CI profile must remain uninflated"
        );
    }

    #[test]
    fn session_bridge_keeps_required_string_literals_local_to_their_input_fields() {
        let artifacts =
            render_machine_verification_artifacts(&meerkat_machine()).expect("render Meerkat");
        for (model, next) in [
            (&artifacts.model, "Next"),
            (&artifacts.exclusivity_model, "ExclusivityNext"),
        ] {
            let branches = model
                .split_once(&format!("\n{next} ==\n"))
                .expect("next relation")
                .1
                .split_once("\n\n")
                .expect("end of next relation")
                .0;
            let extended = r#"\E replacement_channel_id \in (StringValues \cup {""}) : "#;
            // Include the ambiguous siblings of each non-ambiguous resolution.
            let mut count = 0;
            for branch in branches.lines() {
                let resolution = branch.contains("ResolveLiveContextAppend")
                    || branch.contains("ResolveLiveDelegationResultDelivery");
                assert_eq!(branch.contains(extended), resolution, "{branch}");
                if resolution {
                    assert!(branch.contains(r"\E channel_id \in StringValues : "));
                    count += 1;
                }
            }
            assert_eq!(count, 21);
            assert_eq!(
                branches.matches(r#"(StringValues \cup {""})"#).count(),
                count
            );
        }
    }

    #[test]
    fn mob_deep_cfg_does_not_inflate_unrelated_string_domains() {
        let schema = mob_machine();
        assert!(!machine_uses_session_id_string_bridge(&schema));

        let deep_cfg = render_machine_ci_cfg(&schema, true).expect("valid deep CFG");
        let session_ids = cfg_string_domain_values(&deep_cfg, "SessionIdValues");
        let strings = cfg_string_domain_values(&deep_cfg, "StringValues");
        assert!(
            session_ids.is_disjoint(&strings),
            "a machine without the native bridge must retain independent domains"
        );
    }

    #[test]
    fn mob_identity_classifier_uses_a_typed_tlc_lifecycle_representative() {
        let schema = mob_machine();
        assert_eq!(
            schema
                .tlc_representative_inputs
                .iter()
                .map(|input| input.as_str())
                .collect::<Vec<_>>(),
            vec!["ClassifyIdentityReconciliation"],
            "the schema must explicitly own the TLC-only classifier abstraction"
        );

        let model = render_machine_semantic_model(&schema).expect("render MobMachine model");
        assert!(
            model.contains(
                "TlcRepresentativeDomain(values) == IF values = {} THEN {} ELSE {CHOOSE value \\in values : TRUE}"
            ),
            "the representative domain must remain typed and nonempty-aware"
        );
        assert!(
            model.contains(
                "\\E intent \\in TlcRepresentativeDomain(IdentityAuthorityConditionValues) : \\E lease \\in TlcRepresentativeDomain(IdentityLeaseConditionValues)"
            ),
            "MobMachine lifecycle Next must sample one typed identity-classifier tuple"
        );
        assert!(
            !model.contains(
                "\\E intent \\in IdentityAuthorityConditionValues : \\E lease \\in IdentityLeaseConditionValues : \\E external_binding_required \\in BOOLEAN"
            ),
            "MobMachine lifecycle Next must not reintroduce the exhaustive classifier cartesian product"
        );

        let composition = render_composition_semantic_model(&meerkat_mob_seam_composition())
            .expect("render Meerkat/Mob composition");
        assert!(
            composition.contains(
                "\\E arg_intent \\in TlcRepresentativeDomain(IdentityAuthorityConditionValues) : \\E arg_lease \\in TlcRepresentativeDomain(IdentityLeaseConditionValues)"
            ),
            "composition lifecycle exploration must honor the same schema-owned abstraction"
        );
    }

    #[test]
    fn meerkat_mob_composition_deep_cfg_samples_the_included_native_bridge() {
        let schema = meerkat_mob_seam_composition();
        let deep_cfg = render_composition_ci_cfg(&schema, true);

        assert_session_id_string_overlap(&deep_cfg, "Meerkat/Mob composition Deep config");
        let string_cardinality = schema
            .deep_domain_overrides
            .get("StringValues")
            .copied()
            .unwrap_or(schema.deep_domain_cardinality);
        assert_eq!(
            cfg_string_domain_values(&deep_cfg, "StringValues").len(),
            default_string_domain_values(string_cardinality).len(),
            "composition bridge reachability must substitute a string sample, not add one"
        );

        let ci_cfg = render_composition_ci_cfg(&schema, false);
        assert!(
            cfg_string_domain_values(&ci_cfg, "SessionIdValues")
                .is_disjoint(&cfg_string_domain_values(&ci_cfg, "StringValues")),
            "the composition CI profile must remain unchanged"
        );
    }

    #[test]
    fn runtime_delivery_recipient_insert_has_identical_local_map_semantics_in_tla() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_runtime_delivery_machine();
        let model = render_machine_semantic_model(&schema).expect("render recipient model");
        let definition = "runtime_delivery_recipient_outcomes_after_set(current, recipient, outcome) ==\n    MapSet(current, recipient, outcome)\n";
        assert!(model.contains(definition));
        assert!(
            model
                .matches("runtime_delivery_recipient_outcomes_after_set(")
                .count()
                > 1,
            "the generated settlement must call the formally defined insert"
        );
        let composition = render_composition_semantic_model(
            &meerkat_machine_schema::catalog::job_runtime_delivery_composition(),
        )
        .expect("render embedded recipient model");
        assert!(
            composition.contains(&format!("runtime_delivery__{definition}")),
            "embedded delivery machines require their scoped helper definition too"
        );
    }

    #[test]
    fn session_document_instruction_natives_have_the_rust_semantics_in_tla() {
        // The DSL authority, the kernel oracle and the Core mirror give these
        // natives one meaning, pinned here as the generated TLA renders it:
        // a slot map with one slot set (insert or replace), the body bytes of
        // a slot set's Active slots (a slot the bytes map does not name
        // counts nothing), and the entries of a slot map whose slot is
        // Active.
        let schema = meerkat_machine_schema::catalog::dsl::dsl_session_document_machine();
        let model = render_machine_semantic_model(&schema).expect("render model");
        let slot_after_set = r"session_document_instruction_slot_after_set(current, slot, value) ==
    MapSet(current, slot, value)
";
        let active_bytes = r#"session_document_instruction_active_bytes(slot_effect, slot_bytes) ==
    LET RECURSIVE SessionDocumentInstructionActiveBytesOver(_)
        SessionDocumentInstructionActiveBytesOver(instruction_slots) ==
            IF instruction_slots = {} THEN 0
            ELSE LET instruction_slot == CHOOSE candidate_slot \in instruction_slots : TRUE
                 IN (IF slot_effect[instruction_slot] = "Active" /\ instruction_slot \in DOMAIN slot_bytes
                     THEN slot_bytes[instruction_slot] ELSE 0)
                    + SessionDocumentInstructionActiveBytesOver(instruction_slots \ {instruction_slot})
    IN SessionDocumentInstructionActiveBytesOver(DOMAIN slot_effect)
"#;
        let active_slots = r#"session_document_instruction_active_slots(slot_effect, slot_values) ==
    [instruction_slot \in {candidate_slot \in DOMAIN slot_values :
            candidate_slot \in DOMAIN slot_effect /\ slot_effect[candidate_slot] = "Active"}
        |-> slot_values[instruction_slot]]
"#;
        let retired_after = r"session_document_activation_retired_after(activation_rows, activation_retired) ==
    [activation_key \in DOMAIN activation_rows |->
        LET retired_count == IF activation_key \in DOMAIN activation_retired THEN activation_retired[activation_key] ELSE 0
            superseded_count == IF activation_rows[activation_key] > 0 THEN activation_rows[activation_key] - 1 ELSE 0
        IN IF retired_count >= superseded_count THEN retired_count ELSE superseded_count]
";
        for (native, definition) in [
            (
                "session_document_instruction_slot_after_set",
                slot_after_set,
            ),
            ("session_document_instruction_active_bytes", active_bytes),
            ("session_document_instruction_active_slots", active_slots),
            ("session_document_activation_retired_after", retired_after),
        ] {
            assert!(
                model.contains(definition),
                "the generated model must define {native} with its Rust semantics"
            );
            assert!(
                model.matches(&format!("{native}(")).count() > 1,
                "the generated arms must call the formally defined {native}"
            );
        }
    }

    #[test]
    fn mob_machine_instruction_snapshot_natives_have_the_rust_semantics_in_tla() {
        // The DSL authority, the kernel oracle and the generated TLA give
        // the operator-instruction natives one meaning: the widest member
        // snapshot the records allow, the shared records (every slot that
        // is not member-targeted) plus the most one name holds of its own,
        // alone or with what another name's records pass to its forks, in
        // records and in Active body bytes; and, with a write applied, the
        // widest snapshot of the maps the write leaves.
        let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
        let model = render_machine_semantic_model(&schema).expect("render model");
        let widest_slots = r#"mob_machine_instruction_widest_snapshot_slots(target_kind, target_member) ==
    LET member_slots == {candidate_slot \in DOMAIN target_kind : target_kind[candidate_slot] \in {"Member", "MemberAndForks"} /\ candidate_slot \in DOMAIN target_member}
        instruction_fork_slots == {candidate_slot \in member_slots : target_kind[candidate_slot] = "MemberAndForks"}
        instruction_member_names == {target_member[named_slot] : named_slot \in member_slots}
        InstructionOwnOf(named_member) == Cardinality({own_slot \in member_slots : target_member[own_slot] = named_member})
        InstructionForForksOf(named_member) == Cardinality({own_slot \in instruction_fork_slots : target_member[own_slot] = named_member})
        instruction_snapshots == {InstructionOwnOf(named_member) : named_member \in instruction_member_names} \cup {InstructionOwnOf(name_pair[1]) + InstructionForForksOf(name_pair[2]) : name_pair \in {candidate_pair \in instruction_member_names \X instruction_member_names : candidate_pair[1] # candidate_pair[2]}}
        widest_own == IF instruction_snapshots = {} THEN 0 ELSE CHOOSE snapshot_size \in instruction_snapshots : \A other_size \in instruction_snapshots : snapshot_size >= other_size
    IN Cardinality(DOMAIN target_kind \ member_slots) + widest_own
"#;
        let widest_bytes = r#"mob_machine_instruction_widest_snapshot_active_bytes(slot_effect, slot_bytes, target_kind, target_member) ==
    LET member_slots == {candidate_slot \in DOMAIN slot_effect : candidate_slot \in DOMAIN target_kind /\ target_kind[candidate_slot] \in {"Member", "MemberAndForks"} /\ candidate_slot \in DOMAIN target_member}
        instruction_fork_slots == {candidate_slot \in member_slots : target_kind[candidate_slot] = "MemberAndForks"}
        instruction_member_names == {target_member[named_slot] : named_slot \in member_slots}
        ActiveBytesOf(instruction_slots) == session_document_instruction_active_bytes([instruction_slot \in instruction_slots |-> slot_effect[instruction_slot]], slot_bytes)
        InstructionOwnOf(named_member) == ActiveBytesOf({own_slot \in member_slots : target_member[own_slot] = named_member})
        InstructionForForksOf(named_member) == ActiveBytesOf({own_slot \in instruction_fork_slots : target_member[own_slot] = named_member})
        instruction_snapshots == {InstructionOwnOf(named_member) : named_member \in instruction_member_names} \cup {InstructionOwnOf(name_pair[1]) + InstructionForForksOf(name_pair[2]) : name_pair \in {candidate_pair \in instruction_member_names \X instruction_member_names : candidate_pair[1] # candidate_pair[2]}}
        widest_own == IF instruction_snapshots = {} THEN 0 ELSE CHOOSE snapshot_size \in instruction_snapshots : \A other_size \in instruction_snapshots : snapshot_size >= other_size
    IN ActiveBytesOf(DOMAIN slot_effect \ member_slots) + widest_own
"#;
        let write_slots = r"mob_machine_instruction_write_snapshot_slots(target_kind, target_member, slot, kind, member) ==
    LET kind_after == MapSet(target_kind, slot, kind)
        member_after == IF member = None THEN [other_slot \in DOMAIN target_member \ {slot} |-> target_member[other_slot]] ELSE MapSet(target_member, slot, member.value)
    IN mob_machine_instruction_widest_snapshot_slots(kind_after, member_after)
";
        let write_bytes = r#"mob_machine_instruction_write_snapshot_active_bytes(slot_effect, slot_bytes, target_kind, target_member, slot, body_bytes, kind, member) ==
    LET effect_after == MapSet(slot_effect, slot, "Active")
        bytes_after == MapSet(slot_bytes, slot, body_bytes)
        kind_after == MapSet(target_kind, slot, kind)
        member_after == IF member = None THEN [other_slot \in DOMAIN target_member \ {slot} |-> target_member[other_slot]] ELSE MapSet(target_member, slot, member.value)
    IN mob_machine_instruction_widest_snapshot_active_bytes(effect_after, bytes_after, kind_after, member_after)
"#;

        for (native, definition) in [
            (
                "mob_machine_instruction_widest_snapshot_slots",
                widest_slots,
            ),
            (
                "mob_machine_instruction_widest_snapshot_active_bytes",
                widest_bytes,
            ),
            ("mob_machine_instruction_write_snapshot_slots", write_slots),
            (
                "mob_machine_instruction_write_snapshot_active_bytes",
                write_bytes,
            ),
        ] {
            assert!(
                model.contains(definition),
                "the generated model must define {native} with its Rust semantics"
            );
            assert!(
                model.matches(&format!("{native}(")).count() > 1,
                "the generated arms must call the formally defined {native}"
            );
        }
    }

    #[test]
    fn meerkat_session_id_native_helper_matches_typed_option_contract() {
        let model =
            render_machine_semantic_model(&meerkat_machine()).expect("render MeerkatMachine model");
        let expected = r"meerkat_machine_session_id_matches_string(current, candidate) ==
    current # None /\ current.value = candidate
";

        assert!(
            model.contains(expected),
            "MeerkatMachine TLA session identity operator must preserve the Rust typed-option/string comparison contract"
        );
    }

    #[test]
    fn mob_placed_helpers_are_defined_in_the_tla_model() {
        let model = render_machine_semantic_model(&mob_machine()).expect("render MobMachine model");

        for operator in [
            "mob_machine_finalized_placed_kickoff_recovery_well_formed(",
            "mob_machine_placed_completion_obligation_well_formed(",
            "mob_machine_placed_completion_custody_admits(",
            "mob_machine_adaptive_lifecycle_drained(",
            "mob_machine_adaptive_run_custody_drained(",
            "mob_machine_placed_kickoff_obligation_well_formed(",
            "mob_machine_placed_kickoff_correlation_available(",
            "mob_machine_placed_kickoff_custody_absent_for_identity(",
            "mob_machine_placed_kickoff_custody_absent_for_host(",
            "mob_machine_remote_turn_input_id_available_to_kickoff(",
            "mob_machine_placed_carrier_binding_active(",
            "mob_machine_placed_carrier_binding_confirmed_revoked(",
            "mob_machine_host_binding_generation_tombstone(",
        ] {
            assert!(
                model
                    .lines()
                    .any(|line| line.starts_with(operator) && line.contains(" ==")),
                "MobMachine TLA model must define operator {operator}"
            );
        }
    }

    #[test]
    fn mob_symbolic_binding_helper_follows_its_native_constructor() {
        let model = render_machine_semantic_model(&mob_machine()).expect("Mob model");
        let constructor = "mob_machine_host_binding_generation_tombstone(";
        let helper = "mob_machine_placed_carrier_binding_confirmed_revoked(";
        let constructor_definition = model
            .lines()
            .position(|line| line.starts_with(constructor))
            .expect("constructor definition");
        let helper_definition = model
            .lines()
            .position(|line| line.starts_with(helper))
            .expect("helper definition");
        assert!(constructor_definition < helper_definition);
        assert_eq!(
            model
                .lines()
                .filter(|line| line.starts_with(constructor))
                .count(),
            1
        );
    }

    /// The two peer id invariants call a native predicate each. The Rust
    /// natives read each endpoint once; the model keeps the pairwise
    /// statement, so TLC checks the property as it was stated before.
    #[test]
    fn mob_peer_id_invariant_natives_are_stated_pairwise_in_the_tla_model() {
        let model = render_machine_semantic_model(&mob_machine()).expect("render MobMachine model");
        let body_after = |definition: &str| {
            let mut lines = model.lines().skip_while(|line| *line != definition);
            assert_eq!(lines.next(), Some(definition), "the model defines it");
            lines
                .take_while(|line| line.starts_with("    "))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            body_after(
                "mob_machine_member_peer_id_ownership_is_global(current_endpoints, prior_endpoints) =="
            ),
            [
                "    /\\ \\A agent_identity \\in DOMAIN current_endpoints : mob_machine_member_peer_id_available_for_identity(current_endpoints, prior_endpoints, agent_identity, current_endpoints[agent_identity])",
                "    /\\ \\A agent_identity \\in DOMAIN prior_endpoints : \\A prior_endpoint \\in prior_endpoints[agent_identity] : mob_machine_member_peer_id_available_for_identity(current_endpoints, prior_endpoints, agent_identity, prior_endpoint)",
            ]
        );
        assert_eq!(
            body_after("mob_machine_live_member_peer_ids_are_unique(current_endpoints) =="),
            [
                "    \\A agent_identity \\in DOMAIN current_endpoints : \\A other_identity \\in DOMAIN current_endpoints : agent_identity = other_identity \\/ current_endpoints[agent_identity].peer_id /= current_endpoints[other_identity].peer_id",
            ]
        );
        for invariant in [
            "member_peer_id_ownership_is_global_across_generations == mob_machine_member_peer_id_ownership_is_global(member_peer_endpoints, member_prior_peer_endpoints)",
            "live_member_peer_ids_are_unique == mob_machine_live_member_peer_ids_are_unique(member_peer_endpoints)",
        ] {
            assert!(
                model.lines().any(|line| line == invariant),
                "the model states the invariant as one call: {invariant}"
            );
        }
    }

    #[test]
    fn mob_placed_kickoff_correlation_tla_helper_covers_every_shared_input_namespace() {
        let model = render_machine_semantic_model(&mob_machine()).expect("render MobMachine model");
        let expected = r"mob_machine_placed_kickoff_correlation_available(pending_kickoffs, resolved_kickoffs, retained_kickoffs, pending_turns, committed_turns, resolved_turns, pending_completions, resolved_completions, candidate) ==
    /\ \A row \in pending_kickoffs \cup resolved_kickoffs : /\ row.agent_identity # candidate.agent_identity /\ \lnot (/\ row.host_id = candidate.host_id /\ row.generation = candidate.generation /\ row.fence_token = candidate.fence_token /\ row.input_id = candidate.input_id)
    /\ \A identity \in DOMAIN retained_kickoffs : retained_kickoffs[identity].agent_identity # candidate.agent_identity
    /\ \A row \in pending_turns \cup committed_turns \cup resolved_turns : \lnot (/\ row.agent_identity = candidate.agent_identity /\ row.host_id = candidate.host_id /\ row.generation = candidate.generation /\ row.fence_token = candidate.fence_token /\ row.input_id = candidate.input_id)
    /\ \A row \in pending_completions \cup resolved_completions : \lnot (/\ row.agent_identity = candidate.agent_identity /\ row.host_id = candidate.host_id /\ row.generation = candidate.generation /\ row.fence_token = candidate.fence_token /\ row.input_id = candidate.input_id)
";

        assert!(
            model.contains(expected),
            "MobMachine TLA kickoff-correlation helper must reject collisions across kickoff, remote-turn, and placed-completion custody"
        );
    }

    #[test]
    fn mob_placed_kickoff_recovery_tla_helper_does_not_shadow_machine_phase() {
        let model = render_machine_semantic_model(&mob_machine()).expect("render MobMachine model");
        assert!(
            model.contains(
                r#"Cardinality({ kickoff_phase \in {"Started", "CallbackPending", "Failed", "Cancelled"} :"#
            ),
            "kickoff recovery helper must bind a helper-local identifier"
        );
        assert!(
            !model.contains(
                r#"Cardinality({ phase \in {"Started", "CallbackPending", "Failed", "Cancelled"} :"#
            ),
            "TLA forbids the helper-local binder from shadowing the machine's phase variable"
        );
    }

    #[test]
    fn mob_adaptive_run_custody_native_helper_matches_rust_contract() {
        let model = render_machine_semantic_model(&mob_machine()).expect("render MobMachine model");
        let expected = r#"mob_machine_adaptive_run_custody_drained(adaptive_run_id, active_layer, active_members, layer_run, layer_phases, layer_dispositions) ==
    /\ adaptive_run_id \notin DOMAIN active_layer
    /\ (IF adaptive_run_id \in DOMAIN active_members THEN active_members[adaptive_run_id] ELSE 0) = 0
    /\ \A layer_id \in DOMAIN layer_run :
           \/ layer_run[layer_id] # adaptive_run_id
           \/ /\ layer_id \in DOMAIN layer_dispositions
              /\ layer_id \in DOMAIN layer_phases
              /\ layer_phases[layer_id] \in {"Completed", "SetupFailed", "RunFailed", "ResultInvalid", "Canceled"}
"#;

        assert!(
            model.contains(expected),
            "MobMachine TLA adaptive-run custody operator must preserve the Rust absence, zero-active-member, and terminal-layer contract"
        );
    }

    /// Every conjunct of the option-order ASSUME table states what Rust's
    /// `Option` order computes, so a TLC run that accepts the ASSUMEs proves
    /// `OptionLt` / `OptionLe` right. The table covers both operators over
    /// None/None, None/Some, Some/None and Some/Some below, equal and above.
    #[test]
    #[allow(clippy::panic)]
    fn the_option_order_assume_table_is_rusts_option_order() {
        use std::cmp::Ordering;

        fn operand(text: &str) -> Option<u64> {
            if text == "None" {
                return None;
            }
            let value = text
                .strip_prefix("Some(")
                .and_then(|rest| rest.strip_suffix(')'))
                .unwrap_or_else(|| panic!("unexpected operand {text}"));
            Some(
                value
                    .parse()
                    .unwrap_or_else(|_| panic!("unexpected operand {text}")),
            )
        }

        // TLC evaluates every disjunct of an action-level `\/`, so a `\/` in
        // either definition would read a `None` record's `value` inside a
        // guard; the ASSUMEs alone cannot see that.
        for line in TLA_OPTION_ORDER_DEFINITIONS
            .lines()
            .filter(|line| line.starts_with("OptionL"))
        {
            assert!(!line.contains("\\/"), "{line} branches with a disjunction");
        }

        let mut covered = BTreeSet::new();
        for line in TLA_OPTION_ORDER_DEFINITIONS.lines() {
            let Some(table) = line.strip_prefix("ASSUME ") else {
                continue;
            };
            for conjunct in table.split(" /\\ ") {
                let (expected, call) = match conjunct.strip_prefix('~') {
                    Some(call) => (false, call),
                    None => (true, conjunct),
                };
                let (operator, operands) = call.split_once('(').expect("an operator call");
                let (left, right) = operands
                    .strip_suffix(')')
                    .and_then(|operands| operands.split_once(", "))
                    .expect("two operands");
                let (left, right) = (operand(left), operand(right));
                let rust = match operator {
                    "OptionLt" => left < right,
                    "OptionLe" => left <= right,
                    other => panic!("unexpected operator {other}"),
                };
                assert_eq!(
                    expected, rust,
                    "{conjunct} disagrees with Rust's Option order"
                );
                covered.insert((operator, left.is_some(), right.is_some(), left.cmp(&right)));
            }
        }
        for operator in ["OptionLt", "OptionLe"] {
            for case in [
                (false, false, Ordering::Equal),
                (false, true, Ordering::Less),
                (true, false, Ordering::Greater),
                (true, true, Ordering::Less),
                (true, true, Ordering::Equal),
                (true, true, Ordering::Greater),
            ] {
                assert!(
                    covered.contains(&(operator, case.0, case.1, case.2)),
                    "the ASSUME table misses {operator} over {case:?}"
                );
            }
        }
    }

    /// An ordering comparison with an option operand renders through
    /// `OptionLt` / `OptionLe` (`>` and `>=` with the operands swapped) for
    /// every way an operand is an option, on either side; a plain ordering
    /// keeps its TLA+ operator and leaves the module without the definitions.
    #[test]
    fn an_ordering_with_an_option_operand_renders_in_rusts_option_order() {
        let mut schema = mob_machine();
        schema.helpers.push(HelperSchema {
            name: "maybe_epoch".into(),
            params: Vec::new(),
            returns: TypeRef::Option(Box::new(TypeRef::U64)),
            body: Expr::None,
        });
        let field = |name: &str| {
            Box::new(Expr::Field(
                meerkat_machine_schema::identity::FieldId::parse(name).expect("field id"),
            ))
        };
        let binding = |name: &str| Box::new(Expr::Binding(name.to_owned()));
        let binding_types = BTreeMap::from([
            ("agent_identity".to_owned(), TypeRef::String),
            ("maybe".to_owned(), TypeRef::Option(Box::new(TypeRef::U64))),
            ("n".to_owned(), TypeRef::U64),
            ("run_id".to_owned(), TypeRef::String),
        ]);
        let options = [
            ("a None literal", Expr::None),
            ("a Some literal", Expr::Some(Box::new(Expr::U64(3)))),
            ("an option binding", Expr::Binding("maybe".to_owned())),
            ("an option field", *field("supervisor_authority_epoch")),
            (
                "the get_copied lowering",
                Expr::IfElse {
                    condition: Box::new(Expr::MapContainsKey {
                        map: field("member_last_observed_at_ms"),
                        key: binding("agent_identity"),
                    }),
                    then_expr: Box::new(Expr::Some(Box::new(Expr::MapGet {
                        map: field("member_last_observed_at_ms"),
                        key: binding("agent_identity"),
                    }))),
                    else_expr: Box::new(Expr::None),
                },
            ),
            (
                "a read of a map with option values",
                Expr::MapGet {
                    map: field("run_last_granted_frame"),
                    key: binding("run_id"),
                },
            ),
            (
                "a helper returning an option",
                Expr::Call {
                    helper: "maybe_epoch".to_owned(),
                    args: Vec::new(),
                },
            ),
        ];
        let other = Expr::Some(binding("n"));
        for (shape, option) in &options {
            let compiler = MachineTlaCompiler::new(&schema);
            let render = |expr: &Expr| {
                compiler.render_expr_with_types(
                    expr,
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                    &binding_types,
                )
            };
            let (a, b) = (render(option), render(&other));
            let pair = || (Box::new(option.clone()), Box::new(other.clone()));
            let swapped = || (Box::new(other.clone()), Box::new(option.clone()));
            for (expr, expected) in [
                (Expr::Lt(pair().0, pair().1), format!("OptionLt({a}, {b})")),
                (Expr::Lte(pair().0, pair().1), format!("OptionLe({a}, {b})")),
                (Expr::Gt(pair().0, pair().1), format!("OptionLt({b}, {a})")),
                (Expr::Gte(pair().0, pair().1), format!("OptionLe({b}, {a})")),
                (
                    Expr::Lt(swapped().0, swapped().1),
                    format!("OptionLt({b}, {a})"),
                ),
                (
                    Expr::Gte(swapped().0, swapped().1),
                    format!("OptionLe({a}, {b})"),
                ),
            ] {
                assert_eq!(render(&expr), expected, "{shape}: {expr:?}");
            }
            assert!(compiler.option_order_used.get(), "{shape} marks the module");
        }

        let compiler = MachineTlaCompiler::new(&schema);
        let render = |expr: Expr| {
            compiler.render_expr_with_types(
                &expr,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &binding_types,
            )
        };
        let one = || Box::new(Expr::U64(1));
        assert_eq!(render(Expr::Lt(binding("n"), one())), "(n < 1)");
        assert_eq!(render(Expr::Lte(binding("n"), one())), "(n <= 1)");
        assert_eq!(render(Expr::Gt(binding("n"), one())), "(n > 1)");
        assert_eq!(render(Expr::Gte(binding("n"), one())), "(n >= 1)");
        assert!(
            !compiler.option_order_used.get(),
            "a plain ordering needs no option-order definitions"
        );
    }

    /// A machine or composition module defines `OptionLt` / `OptionLe` if
    /// and only if it calls them, so the definitions land only beside an
    /// option ordering.
    #[test]
    fn a_module_defines_the_option_order_operators_iff_it_calls_them() {
        let calls_operators = |module: &str, model: &str| {
            let defined = model.matches(TLA_OPTION_ORDER_DEFINITIONS).count();
            assert!(
                defined <= 1,
                "{module} defines the operators {defined} times"
            );
            let body = model.replacen(TLA_OPTION_ORDER_DEFINITIONS, "", 1);
            let called = body.contains("OptionLt(") || body.contains("OptionLe(");
            assert_eq!(
                defined == 1,
                called,
                "{module}: defined {defined} time(s), called: {called}"
            );
            called
        };
        let mut callers = Vec::new();
        for machine in canonical_machine_schemas() {
            let model = render_machine_semantic_model(&machine).expect("render machine model");
            if calls_operators(machine.machine.as_str(), &model) {
                callers.push(machine.machine.as_str().to_owned());
            }
        }
        for composition in meerkat_machine_schema::canonical_composition_schemas() {
            // meerkat_mob_seam takes about 45 s to render. Its MobMachine part
            // goes through the same per-instance compilers as
            // adaptive_mob_bundle's two MobMachine instances below, and
            // machine-check-drift holds its regenerated model.
            if composition.name.as_str() == "meerkat_mob_seam" {
                continue;
            }
            let model =
                render_composition_semantic_model(&composition).expect("render composition model");
            if calls_operators(composition.name.as_str(), &model) {
                callers.push(composition.name.as_str().to_owned());
            }
        }
        for caller in ["MobMachine", "adaptive_mob_bundle"] {
            assert!(
                callers.iter().any(|candidate| candidate == caller),
                "{caller} orders options (MobMachine's member progress guards): {callers:?}"
            );
        }
    }

    /// The option-ordering contract: every ordering comparison in a
    /// canonical machine whose operand is option-shaped renders through
    /// `OptionLt` / `OptionLe`, never as a plain comparison TLC cannot
    /// evaluate. The walk decides "option-shaped" from the schema's declared
    /// types (state fields, trigger bindings, helper parameters and returns,
    /// map value types, `Some` / `None` literals), independently of the
    /// renderer's own inference, so a new guard cannot bring the class back
    /// through a shape the renderer misses.
    #[test]
    fn every_canonical_option_ordering_renders_in_rusts_option_order() {
        struct Walk<'a> {
            schema: &'a MachineSchema,
            compiler: MachineTlaCompiler<'a>,
            checked: usize,
            plain: Vec<String>,
        }

        impl Walk<'_> {
            fn declared<'t>(
                &'t self,
                expr: &Expr,
                bindings: &'t BTreeMap<String, TypeRef>,
            ) -> Option<&'t TypeRef> {
                match expr {
                    Expr::Field(field) => self
                        .schema
                        .state
                        .fields
                        .iter()
                        .find(|candidate| candidate.name == *field)
                        .map(|candidate| &candidate.ty),
                    Expr::Binding(name) => bindings.get(name),
                    Expr::Call { helper, .. } => self
                        .schema
                        .helpers
                        .iter()
                        .chain(self.schema.derived.iter())
                        .find(|candidate| candidate.name == *helper)
                        .map(|candidate| &candidate.returns),
                    Expr::MapGet { map, .. } | Expr::MapValue { map, .. } => {
                        match self.declared(map, bindings)? {
                            TypeRef::Map(_, value) => Some(value.as_ref()),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }

            fn option_shaped(&self, expr: &Expr, bindings: &BTreeMap<String, TypeRef>) -> bool {
                match expr {
                    Expr::Some(_) | Expr::None => true,
                    Expr::IfElse {
                        then_expr,
                        else_expr,
                        ..
                    } => {
                        self.option_shaped(then_expr, bindings)
                            || self.option_shaped(else_expr, bindings)
                    }
                    other => matches!(self.declared(other, bindings), Some(TypeRef::Option(_))),
                }
            }

            fn walk(&mut self, site: &str, expr: &Expr, bindings: &BTreeMap<String, TypeRef>) {
                match expr {
                    Expr::Lt(left, right)
                    | Expr::Lte(left, right)
                    | Expr::Gt(left, right)
                    | Expr::Gte(left, right) => {
                        if self.option_shaped(left, bindings) || self.option_shaped(right, bindings)
                        {
                            self.checked += 1;
                            let rendered = self.compiler.render_expr_with_types(
                                expr,
                                &BTreeMap::new(),
                                &BTreeMap::new(),
                                bindings,
                            );
                            if !rendered.starts_with("OptionLt(")
                                && !rendered.starts_with("OptionLe(")
                            {
                                self.plain
                                    .push(format!("{} {site}: {rendered}", self.schema.machine));
                            }
                        }
                        self.walk(site, left, bindings);
                        self.walk(site, right, bindings);
                    }
                    Expr::Bool(_)
                    | Expr::U64(_)
                    | Expr::U64Max
                    | Expr::String(_)
                    | Expr::NamedVariant { .. }
                    | Expr::EmptySet
                    | Expr::EmptyMap
                    | Expr::CurrentPhase
                    | Expr::Phase(_)
                    | Expr::Field(_)
                    | Expr::Binding(_)
                    | Expr::Variant(_)
                    | Expr::None => {}
                    Expr::FieldAccess { base, .. } => self.walk(site, base, bindings),
                    Expr::EnumVariantIs { value, .. }
                    | Expr::EnumStringSetPayload { value, .. } => self.walk(site, value, bindings),
                    Expr::SeqLiteral(items) | Expr::And(items) | Expr::Or(items) => {
                        for item in items {
                            self.walk(site, item, bindings);
                        }
                    }
                    Expr::IfElse {
                        condition,
                        then_expr,
                        else_expr,
                    } => {
                        self.walk(site, condition, bindings);
                        self.walk(site, then_expr, bindings);
                        self.walk(site, else_expr, bindings);
                    }
                    Expr::Not(inner)
                    | Expr::SeqElements(inner)
                    | Expr::Len(inner)
                    | Expr::Head(inner)
                    | Expr::MapKeys(inner)
                    | Expr::Some(inner) => self.walk(site, inner, bindings),
                    Expr::Eq(left, right)
                    | Expr::Neq(left, right)
                    | Expr::Add(left, right)
                    | Expr::Sub(left, right) => {
                        self.walk(site, left, bindings);
                        self.walk(site, right, bindings);
                    }
                    Expr::Contains { collection, value } | Expr::Count { collection, value } => {
                        self.walk(site, collection, bindings);
                        self.walk(site, value, bindings);
                    }
                    Expr::MapContainsKey { map, key }
                    | Expr::MapGet { map, key }
                    | Expr::MapValue { map, key } => {
                        self.walk(site, map, bindings);
                        self.walk(site, key, bindings);
                    }
                    Expr::SeqStartsWith { seq, prefix } => {
                        self.walk(site, seq, bindings);
                        self.walk(site, prefix, bindings);
                    }
                    Expr::MapLiteral(entries) => {
                        for (key, value) in entries {
                            self.walk(site, key, bindings);
                            self.walk(site, value, bindings);
                        }
                    }
                    Expr::Call { args, .. } => {
                        for arg in args {
                            self.walk(site, arg, bindings);
                        }
                    }
                    Expr::Quantified { over, body, .. } => {
                        self.walk(site, over, bindings);
                        self.walk(site, body, bindings);
                    }
                }
            }

            fn walk_updates(
                &mut self,
                site: &str,
                updates: &[Update],
                bindings: &BTreeMap<String, TypeRef>,
            ) {
                for update in updates {
                    match update {
                        Update::Assign { expr, .. } => self.walk(site, expr, bindings),
                        Update::Increment { .. }
                        | Update::Decrement { .. }
                        | Update::SeqPopFront { .. } => {}
                        Update::MapInsert { key, value, .. } => {
                            self.walk(site, key, bindings);
                            self.walk(site, value, bindings);
                        }
                        Update::MapIncrement { key, .. }
                        | Update::MapDecrement { key, .. }
                        | Update::MapRemove { key, .. } => self.walk(site, key, bindings),
                        Update::SetInsert { value, .. }
                        | Update::SetRemove { value, .. }
                        | Update::SeqAppend { value, .. }
                        | Update::SeqRemoveValue { value, .. } => self.walk(site, value, bindings),
                        Update::SeqPrepend { values, .. } | Update::SeqRemoveAll { values, .. } => {
                            self.walk(site, values, bindings)
                        }
                        Update::Conditional {
                            condition,
                            then_updates,
                            else_updates,
                        } => {
                            self.walk(site, condition, bindings);
                            self.walk_updates(site, then_updates, bindings);
                            self.walk_updates(site, else_updates, bindings);
                        }
                        Update::ForEach { over, updates, .. } => {
                            self.walk(site, over, bindings);
                            self.walk_updates(site, updates, bindings);
                        }
                    }
                }
            }
        }

        let mut checked = 0;
        let mut plain = Vec::new();
        for schema in canonical_machine_schemas() {
            let mut walk = Walk {
                schema: &schema,
                compiler: MachineTlaCompiler::new(&schema),
                checked: 0,
                plain: Vec::new(),
            };
            let none = BTreeMap::new();
            for transition in &schema.transitions {
                let bindings = walk.compiler.binding_type_map(transition);
                let site = transition.name.as_str();
                for guard in &transition.guards {
                    walk.walk(site, &guard.expr, &bindings);
                }
                walk.walk_updates(site, &transition.updates, &bindings);
                for emit in &transition.emit {
                    for expr in emit.fields.values() {
                        walk.walk(site, expr, &bindings);
                    }
                }
            }
            for invariant in &schema.invariants {
                walk.walk(&invariant.name, &invariant.expr, &none);
            }
            for helper in schema.helpers.iter().chain(schema.derived.iter()) {
                let params = helper
                    .params
                    .iter()
                    .map(|param| (param.name.as_str().to_owned(), param.ty.clone()))
                    .collect::<BTreeMap<_, _>>();
                walk.walk(&helper.name, &helper.body, &params);
            }
            checked += walk.checked;
            plain.extend(walk.plain);
        }
        assert!(
            plain.is_empty(),
            "option orderings rendered as plain comparisons (TLC cannot order option records):\n{}",
            plain.join("\n")
        );
        // MobMachine's seven member-progress guards order options: the walk
        // must find them, or the contract passes vacuously.
        assert!(checked >= 7, "the walk found {checked} option orderings");
    }
}
