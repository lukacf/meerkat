#!/usr/bin/env python3
"""Unit tests for the semver-breaks analyser.

The report fixtures are real `cargo-semver-checks` output (see
`scripts/fixtures/semver-breaks/README.md`), and the "correct changelog" case
runs against this repository's own committed 0.8.23 release notes, so a green
run here means the gate accepts a real declared release and rejects a real
undeclared one rather than a hand-built imitation of both.
"""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("check_semver_breaks.py")
SPEC = importlib.util.spec_from_file_location("check_semver_breaks", SCRIPT)
assert SPEC and SPEC.loader
gate = importlib.util.module_from_spec(SPEC)
# Register before exec: @dataclass resolves annotations through sys.modules.
sys.modules[SPEC.name] = gate
SPEC.loader.exec_module(gate)

FIXTURES = Path(__file__).with_name("fixtures") / "semver-breaks"
SQLITE_REPORT = (FIXTURES / "report-meerkat-sqlite-0.8.22.txt").read_text(encoding="utf-8")
CLEAN_REPORT = (FIXTURES / "report-clean-two-crates.txt").read_text(encoding="utf-8")
WORKSPACE_REPORT = (FIXTURES / "report-workspace-clean-0.8.23.txt").read_text(encoding="utf-8")
REPO_CHANGELOG = (Path(__file__).resolve().parent.parent / "CHANGELOG.md").read_text(
    encoding="utf-8"
)
# Raw evidence that the dedupe below is dropping real duplicate lines rather
# than the parser silently missing half the report.
SQLITE_REPORT_ITEM_LINES = [
    line
    for line in SQLITE_REPORT.splitlines()
    if line.startswith("  ") and line.rstrip().endswith(tuple("0123456789")) and " in /" in line
]


def section_for(changelog: str, version: str) -> "gate.Section":
    for section in gate.parse_changelog(changelog):
        if section.version == version:
            return section
    raise AssertionError(f"no `## [{version}]` section in changelog")


class ReportParsingTests(unittest.TestCase):
    def test_parses_every_real_lint_shape_once(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        # The tool prints every "Failed in:" line twice (once per feature
        # configuration it checked): 14 lines, 7 distinct breaks.
        self.assertEqual(len(SQLITE_REPORT_ITEM_LINES), 14)
        self.assertEqual(len(parsed.findings), 7)
        self.assertEqual({f.crate for f in parsed.findings}, {"meerkat-sqlite"})
        self.assertTrue(all(f.structural for f in parsed.findings))
        self.assertEqual(
            {(f.lint_id, f.symbols) for f in parsed.findings},
            {
                ("constructible_struct_adds_field", ("MaintenanceBridgeReport", "refused")),
                ("constructible_struct_adds_field", ("MaintenancePrepareReport", "refused")),
                (
                    "constructible_struct_adds_field",
                    ("SchemaDomain", "bridge_recoverable_versions"),
                ),
                ("derive_trait_impl_removed", ("MaintenanceBridgeReport", "Copy")),
                ("derive_trait_impl_removed", ("MaintenancePrepareReport", "Copy")),
                (
                    "enum_struct_variant_field_added",
                    ("bridgeable", "SqliteStoreError", "UnledgeredDomainObjects"),
                ),
                ("enum_variant_added", ("SqliteStoreError", "WalConversionContended")),
            },
        )

    def test_finding_granularity_is_finer_than_type_name(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        bridge = [f for f in parsed.findings if "MaintenanceBridgeReport" in f.symbols]
        self.assertEqual(len(bridge), 2)
        self.assertEqual(
            {f.lint_id for f in bridge},
            {"constructible_struct_adds_field", "derive_trait_impl_removed"},
        )

    def test_enum_struct_variant_field_missing_is_structural(self) -> None:
        symbols, structural = gate.extract_symbols(
            "enum_struct_variant_field_missing",
            "field handoff of variant GptLiveBrokerObservation::ClientDelegationFinal",
        )
        self.assertTrue(structural)
        self.assertEqual(symbols, ("handoff", "GptLiveBrokerObservation", "ClientDelegationFinal"))

    def test_strips_location_suffix(self) -> None:
        self.assertEqual(
            gate.strip_location("field MaintenanceBridgeReport.refused in /repo/a.rs:435"),
            "field MaintenanceBridgeReport.refused",
        )
        self.assertEqual(
            gate.strip_location("type X no longer derives Copy, in /repo/a.rs:425"),
            "type X no longer derives Copy",
        )
        self.assertEqual(
            gate.strip_location(
                "JobHealthSnapshot::is_degraded, previously in file /repo/types.rs:761"
            ),
            "JobHealthSnapshot::is_degraded",
        )
        self.assertEqual(
            gate.strip_location(
                "trait method meerkat_jobs::DetachedJobStore::count_pending_outbox_jobs "
                "in file /repo/store.rs:167"
            ),
            "trait method meerkat_jobs::DetachedJobStore::count_pending_outbox_jobs",
        )

    def test_extracts_every_message_shape_observed_in_the_0_8_24_report(self) -> None:
        cases = [
            (
                "enum_no_repr_variant_discriminant_changed",
                "variant AgentEvent::ToolExecutionStarted 19 -> 21",
                ("AgentEvent", "ToolExecutionStarted"),
            ),
            (
                "enum_variant_added",
                "MeerkatMachineInputVariant::ResolveInputPublicLifecycle moved from "
                "position 99 to 101",
                ("MeerkatMachineInputVariant", "ResolveInputPublicLifecycle"),
            ),
            (
                "enum_variant_missing",
                "variant RegistrationOutcome::ReboundOwnName, previously in file "
                "/home/runner/"
                "cargo-home/registry/src/index.crates.io-1949cf8c6b5b557f/"
                "meerkat-comms-0.8.23/src/inproc.rs:110",
                ("RegistrationOutcome", "ReboundOwnName"),
            ),
            (
                "inherent_method_missing",
                "JobHealthSnapshot::is_degraded, previously in file "
                "/home/runner/"
                "cargo-home/registry/src/index.crates.io-1949cf8c6b5b557f/"
                "meerkat-jobs-0.8.23/src/types.rs:761",
                ("JobHealthSnapshot", "is_degraded"),
            ),
            (
                "struct_pub_field_missing",
                "field delivery_backlog of struct JobHealthSummary, previously in file "
                "/home/runner/"
                "cargo-home/registry/src/index.crates.io-1949cf8c6b5b557f/"
                "meerkat-contracts-0.8.23/src/wire/jobs.rs:293",
                ("JobHealthSummary", "delivery_backlog"),
            ),
            (
                "trait_method_added",
                "trait method meerkat_jobs::DetachedJobStore::count_pending_outbox_jobs "
                "in file /home/runner/work/meerkat/"
                "crates/meerkat-jobs/src/store.rs:167",
                ("DetachedJobStore", "count_pending_outbox_jobs"),
            ),
        ]
        for lint_id, raw_item, expected in cases:
            with self.subTest(lint_id=lint_id):
                symbols, structural = gate.extract_symbols(
                    lint_id, gate.strip_location(raw_item)
                )
                self.assertTrue(structural)
                self.assertEqual(symbols, expected)

    def test_extracts_new_0_8_30_callable_and_type_shapes(self) -> None:
        cases = [
            (
                "auto_trait_impl_removed",
                "type LiveWebrtcAnswerAccepted is no longer Sync",
                ("LiveWebrtcAnswerAccepted", "Sync"),
            ),
            (
                "constructible_struct_adds_private_field",
                "field RealtimeSessionOpenProjection.owner_session_id",
                ("RealtimeSessionOpenProjection", "owner_session_id"),
            ),
            (
                "function_parameter_count_changed",
                "meerkat_rpc::handlers::live::handle_live_close now takes 6 parameters instead of 5",
                ("handle_live_close",),
            ),
            (
                "method_parameter_count_changed",
                "meerkat_rpc::session_runtime::SessionRuntime::truncate_live_output takes 6 parameters in /baseline.rs:1, but now takes 8 parameters",
                ("SessionRuntime", "truncate_live_output"),
            ),
            (
                "method_requires_different_generic_type_params",
                "meerkat::session_runtime::PendingPromotionCleanup::recover takes 1 generic types instead of 0",
                ("PendingPromotionCleanup", "recover"),
            ),
            (
                "partial_ord_enum_variants_reordered",
                "MeerkatMachineEffectVariant::Close moved from position 1 to 2",
                ("MeerkatMachineEffectVariant", "Close"),
            ),
            (
                "partial_ord_struct_fields_reordered",
                "SessionLlmCapabilitySurface.image_generation moved from position 9 to 10",
                ("SessionLlmCapabilitySurface", "image_generation"),
            ),
            (
                "struct_missing",
                "struct meerkat_live::host::LiveChannelId",
                ("LiveChannelId",),
            ),
            (
                "trait_method_parameter_count_changed",
                "LiveProjectionSink::truncate_assistant_transcript now takes 8 instead of 6 parameters",
                ("LiveProjectionSink", "truncate_assistant_transcript"),
            ),
        ]
        for lint_id, item, expected in cases:
            with self.subTest(lint_id=lint_id):
                symbols, structural = gate.extract_symbols(lint_id, item)
                self.assertTrue(structural)
                self.assertEqual(symbols, expected)

    def test_warning_header_does_not_inherit_previous_failure_lint(self) -> None:
        report = """\
    Checking crate v1.0.0 -> v1.0.1
--- failure trait_method_parameter_count_changed: changed ---
Failed in:
  LiveProjectionSink::truncate now takes 8 instead of 6 parameters, in /repo/a.rs:1
--- warning partial_ord_enum_variants_reordered: reordered ---
Failed in:
  Effect::Close moved from position 1 to 2, in /repo/b.rs:2
     Summary semver requires new major version
    Finished [ 0.1s] crate
"""
        parsed = gate.parse_report(report)
        self.assertEqual(
            [(finding.lint_id, finding.symbols) for finding in parsed.findings],
            [
                (
                    "trait_method_parameter_count_changed",
                    ("LiveProjectionSink", "truncate"),
                ),
                ("partial_ord_enum_variants_reordered", ("Effect", "Close")),
            ],
        )

    def test_observed_message_shapes_still_require_the_changed_member(self) -> None:
        cases = [
            (
                "enum_no_repr_variant_discriminant_changed",
                "variant AgentEvent::ToolExecutionStarted 19 -> 21",
            ),
            (
                "enum_variant_added",
                "MeerkatMachineInputVariant::ResolveInputPublicLifecycle moved from "
                "position 99 to 101",
            ),
            (
                "enum_variant_missing",
                "variant RegistrationOutcome::ReboundOwnName, previously in file "
                "/repo/inproc.rs:110",
            ),
            (
                "inherent_method_missing",
                "JobHealthSnapshot::is_degraded, previously in file /repo/types.rs:761",
            ),
            (
                "struct_pub_field_missing",
                "field delivery_backlog of struct JobHealthSummary, previously in file "
                "/repo/jobs.rs:293",
            ),
            (
                "trait_method_added",
                "trait method meerkat_jobs::DetachedJobStore::count_pending_outbox_jobs "
                "in file /repo/store.rs:167",
            ),
        ]
        for lint_id, raw_item in cases:
            with self.subTest(lint_id=lint_id):
                item = gate.strip_location(raw_item)
                symbols, structural = gate.extract_symbols(lint_id, item)
                self.assertTrue(structural)
                owner, member = symbols
                parsed = gate.ReportParse(
                    findings=[gate.Finding(lint_id, "crate", item, symbols, structural)]
                )
                section = gate.Section(
                    "## [9.9.9] - 2026-01-01",
                    "9.9.9",
                    " - 2026-01-01",
                    f"\n### Breaking\n\n- `{owner}` changed.\n",
                )
                errors = gate.check_named(parsed, section)
                self.assertEqual(len(errors), 1)
                self.assertIn(f"`{member}`", errors[0])

    def test_single_colon_variant_path_splits(self) -> None:
        symbols, structural = gate.extract_symbols(
            "enum_variant_added", "variant SqliteStoreError:WalConversionContended"
        )
        self.assertTrue(structural)
        self.assertEqual(symbols, ("SqliteStoreError", "WalConversionContended"))

    def test_module_path_prefix_is_not_required(self) -> None:
        symbols, _ = gate.extract_symbols(
            "enum_variant_added", "variant meerkat_sqlite::SqliteStoreError:Wal"
        )
        self.assertEqual(symbols, ("SqliteStoreError", "Wal"))

    def test_unknown_lint_falls_back_and_is_flagged(self) -> None:
        symbols, structural = gate.extract_symbols(
            "some_future_lint", "type Widget is now sealed by trait Sealed"
        )
        self.assertFalse(structural)
        self.assertEqual(symbols, ("Widget", "Sealed"))

    def test_v0_50_lint_shapes_are_structural(self) -> None:
        # Message shapes from the cargo-semver-checks v0.50.0 lint templates,
        # with the location suffix the parser strips.
        cases = {
            "enum_unit_variant_changed_kind": (
                "variant AgentEvent::Idle in crates/meerkat-core/src/event.rs:40",
                ("AgentEvent", "Idle"),
            ),
            "enum_variant_marked_non_exhaustive": (
                "variant MemberShutdownOutcome:UnregisterPending in "
                "crates/meerkat-mob/src/runtime/retirement_settlement.rs:257",
                ("MemberShutdownOutcome", "UnregisterPending"),
            ),
            "trait_missing": (
                "trait meerkat_core::SessionStore, previously in file "
                "crates/meerkat-core/src/session_store.rs:1315",
                ("SessionStore",),
            ),
            "type_method_marked_deprecated": (
                "method meerkat_rpc::session_runtime::SessionRuntime::set_callback_channel "
                "in crates/meerkat-rpc/src/session_runtime.rs:6303",
                ("SessionRuntime", "set_callback_channel"),
            ),
            "pub_module_level_const_missing": (
                "LIVE_CLOSE_DEFERRED_SETTLEMENT_ATTEMPTS in file "
                "crates/meerkat/src/session_runtime/live_orchestration.rs:41",
                ("LIVE_CLOSE_DEFERRED_SETTLEMENT_ATTEMPTS",),
            ),
            "struct_with_pub_fields_changed_type": (
                "struct meerkat_contracts::wire::LoginCancelParams became enum in file "
                "crates/meerkat-contracts/src/wire/connection.rs:346",
                ("LoginCancelParams",),
            ),
            "enum_missing": (
                "enum meerkat_mob_mcp::detached_delivery::OwnerRevivalDeferral, previously "
                "in file crates/meerkat-mob-mcp/src/detached_delivery.rs:68",
                ("OwnerRevivalDeferral",),
            ),
            "struct_pub_field_now_doc_hidden": (
                "field RelinkDelivery.runtime in file crates/meerkat-mob-mcp/src/fork_relink.rs:105",
                ("RelinkDelivery", "runtime"),
            ),
            "trait_method_missing": (
                "method runtime_adapter of trait MobSessionService, previously in file "
                "crates/meerkat-mob/src/runtime/session_service.rs:1433",
                ("MobSessionService", "runtime_adapter"),
            ),
            "trait_method_default_impl_removed": (
                "trait method meerkat_core::compact::Compactor::prepare_for_summarization "
                "in file crates/meerkat-core/src/compact.rs:515",
                ("Compactor", "prepare_for_summarization"),
            ),
            "enum_discriminants_undefined_non_unit_variant": (
                "enum DslRejectionKind in crates/meerkat-core/src/handles.rs:756",
                ("DslRejectionKind",),
            ),
            "enum_marked_non_exhaustive": (
                "enum TokenStoreError in crates/meerkat-core/src/auth/token_store.rs:607",
                ("TokenStoreError",),
            ),
            # The struct twin of enum_marked_non_exhaustive, expected on the
            # 0.9.9 report for WorkEvidenceRef. Names only the struct.
            "struct_marked_non_exhaustive": (
                "struct WorkEvidenceRef in crates/meerkat-workgraph/src/types.rs:695",
                ("WorkEvidenceRef",),
            ),
            "type_marked_deprecated": (
                "Struct PeersTool in crates/meerkat-tools/src/builtin/comms/tools.rs:115",
                ("PeersTool",),
            ),
            "function_marked_deprecated": (
                "function meerkat::mcp::standalone_router in crates/meerkat/src/mcp.rs:41",
                ("standalone_router",),
            ),
            "trait_method_marked_deprecated": (
                "method claim_executor in trait meerkat_core::approval::decision::DecisionStore "
                "in crates/meerkat-core/src/approval/decision/store.rs:198",
                ("DecisionStore", "claim_executor"),
            ),
        }
        for lint_id, (item, expected) in cases.items():
            with self.subTest(lint_id=lint_id):
                symbols, structural = gate.extract_symbols(lint_id, gate.strip_location(item))
                self.assertTrue(structural)
                self.assertEqual(symbols, expected)

    def test_enum_level_shapes_require_the_enum_name(self) -> None:
        # Both v0.51.0 templates name only the enum, first seen on the 0.9.0
        # readiness report: they are read in full, so they no longer fail
        # check_recognized, and the enum itself must be declared.
        report = """\
    Checking meerkat-core v0.8.52 -> v0.9.0 (assume patch change)
--- failure enum_discriminants_undefined_non_unit_variant: enum's variants no longer have defined discriminants due to non-unit variant ---
Failed in:
  enum DslRejectionKind in crates/meerkat-core/src/handles.rs:756
--- failure enum_marked_non_exhaustive: enum marked #[non_exhaustive] ---
Failed in:
  enum TokenStoreError in crates/meerkat-core/src/auth/token_store.rs:607
     Summary semver requires new major version: 2 major and 0 minor checks failed
    Finished [   0.100s] meerkat-core
"""
        parsed = gate.parse_report(report)
        self.assertEqual(
            [(f.lint_id, f.symbols, f.structural) for f in parsed.findings],
            [
                ("enum_discriminants_undefined_non_unit_variant", ("DslRejectionKind",), True),
                ("enum_marked_non_exhaustive", ("TokenStoreError",), True),
            ],
        )
        self.assertEqual(gate.check_recognized(parsed), [])

        def section(body: str) -> "gate.Section":
            return gate.Section(
                "## [9.9.9] - 2026-01-01", "9.9.9", " - 2026-01-01", f"\n### Breaking\n\n- {body}\n"
            )

        errors = gate.check_named(parsed, section("`TokenStoreError` is `#[non_exhaustive]`."))
        self.assertEqual(len(errors), 1)
        self.assertIn("missing: `DslRejectionKind`", errors[0])
        declared = "`TokenStoreError` is `#[non_exhaustive]`; `DslRejectionKind` gains a tuple variant."
        self.assertEqual(gate.check_named(parsed, section(declared)), [])

    def test_struct_marked_non_exhaustive_requires_the_struct_name(self) -> None:
        # The struct twin of the enum shape above (template "struct {{name}}
        # in <file>:<line>"): read in full, so it passes check_recognized, and
        # the struct itself must be declared.
        report = """\
    Checking meerkat-workgraph v0.9.8 -> v0.9.9 (assume patch change)
--- failure struct_marked_non_exhaustive: struct marked #[non_exhaustive] ---
Failed in:
  struct WorkEvidenceRef in crates/meerkat-workgraph/src/types.rs:695
     Summary semver requires new major version: 1 major and 0 minor checks failed
    Finished [   0.100s] meerkat-workgraph
"""
        parsed = gate.parse_report(report)
        self.assertEqual(
            [(f.lint_id, f.symbols, f.structural) for f in parsed.findings],
            [("struct_marked_non_exhaustive", ("WorkEvidenceRef",), True)],
        )
        self.assertEqual(gate.check_recognized(parsed), [])

        def section(body: str) -> "gate.Section":
            return gate.Section(
                "## [9.9.9] - 2026-01-01", "9.9.9", " - 2026-01-01", f"\n### Breaking\n\n- {body}\n"
            )

        errors = gate.check_named(parsed, section("`WorkItem` gains a method."))
        self.assertEqual(len(errors), 1)
        self.assertIn("missing: `WorkEvidenceRef`", errors[0])
        declared = "`WorkEvidenceRef` is now `#[non_exhaustive]`; build it with `WorkEvidenceRef::new`."
        self.assertEqual(gate.check_named(parsed, section(declared)), [])

    def test_variant_marked_non_exhaustive_requires_the_variant(self) -> None:
        # The v0.50.0 template names the enum and the variant with one colon,
        # as enum_variant_added does; read off a 0.9.4 branch report.
        report = """\
    Checking meerkat-llm-core v0.9.3 -> v0.9.3 (assume patch change)
--- failure enum_variant_marked_non_exhaustive: enum variant marked #[non_exhaustive] ---
Failed in:
  variant LlmDoneOutcome:Success in crates/meerkat-llm-core/src/types.rs:719
     Summary semver requires new major version: 1 major and 0 minor checks failed
    Finished [   0.100s] meerkat-llm-core
"""
        parsed = gate.parse_report(report)
        self.assertEqual(
            [(f.lint_id, f.symbols, f.structural) for f in parsed.findings],
            [("enum_variant_marked_non_exhaustive", ("LlmDoneOutcome", "Success"), True)],
        )
        self.assertEqual(gate.check_recognized(parsed), [])

        def section(body: str) -> "gate.Section":
            return gate.Section(
                "## [9.9.9] - 2026-01-01", "9.9.9", " - 2026-01-01", f"\n### Breaking\n\n- {body}\n"
            )

        errors = gate.check_named(parsed, section("`LlmDoneOutcome` gains a field."))
        self.assertEqual(len(errors), 1)
        self.assertIn("missing: `Success`", errors[0])
        declared = "`LlmDoneOutcome::Success` is `#[non_exhaustive]`."
        self.assertEqual(gate.check_named(parsed, section(declared)), [])

    def test_receiver_change_requires_method_and_both_receiver_types(self) -> None:
        lint = "method_receiver_type_changed"
        method = "MeerkatMachine::current_executor_attachment_witness"
        message = f"{method} now takes &Self, not &Arc<Self>"
        for prefix in ("meerkat_runtime::", "meerkat_runtime::meerkat_machine::"):
            item = gate.strip_location(f"{prefix}{message}, in crates/runtime/src/lib.rs:6668")
            symbols, structural = gate.extract_symbols(lint, item)
            self.assertTrue(structural)
            self.assertEqual(
                symbols,
                ("MeerkatMachine", "current_executor_attachment_witness", "&Self", "&Arc<Self>"),
            )
            parsed = gate.ReportParse(
                findings=[gate.Finding(lint, "runtime", item, symbols, structural)]
            )

            def errors(body: str) -> list[str]:
                section = gate.Section(
                    "## [9.9.9] - 2026-01-01", "9.9.9", " - 2026-01-01",
                    f"\n### Breaking\n\n- {body}\n",
                )
                return gate.check_named(parsed, section)

            self.assertEqual(errors(message), [])
            for symbol in symbols:
                self.assertTrue(errors(message.replace(symbol, "")), symbol)

        for malformed in (
            f"{method} now takes &Self",
            f"{method} now takes &Self, not &Self",
            f"{method} now takes &Self, not &Unknown<Self>",
            f"{message} with a new restriction",
            "unqualified now takes &Self, not &Arc<Self>",
        ):
            self.assertFalse(gate.extract_symbols(lint, malformed)[1], malformed)

    def test_unrecognized_shape_fails_closed_naming_the_lint(self) -> None:
        item = "type Widget is now sealed by trait Sealed"
        symbols, structural = gate.extract_symbols("some_future_lint", item)
        parsed = gate.ReportParse(
            findings=[gate.Finding("some_future_lint", "crate", item, symbols, structural)]
        )
        errors = gate.check_recognized(parsed)
        self.assertEqual(len(errors), 1)
        self.assertIn("[some_future_lint]", errors[0])
        # A known lint whose message shape changed fails the same way.
        changed = "variant shape nobody has seen"
        symbols, structural = gate.extract_symbols("enum_variant_added", changed)
        self.assertFalse(structural)
        parsed = gate.ReportParse(
            findings=[gate.Finding("enum_variant_added", "crate", changed, symbols, structural)]
        )
        self.assertIn("[enum_variant_added]", gate.check_recognized(parsed)[0])

    def test_deprecation_is_declared_under_deprecated_not_breaking(self) -> None:
        item = "method meerkat_rpc::session_runtime::SessionRuntime::set_callback_channel"
        symbols, structural = gate.extract_symbols("type_method_marked_deprecated", item)
        parsed = gate.ReportParse(
            findings=[
                gate.Finding("type_method_marked_deprecated", "meerkat-rpc", item, symbols, structural)
            ]
        )

        def section(body: str) -> "gate.Section":
            return gate.Section("## [Unreleased]", None, "", body)

        declared = section(
            "\n### Breaking\n\n- `Other` changed.\n\n### Deprecated\n\n"
            "- `SessionRuntime::set_callback_channel`.\n"
        )
        self.assertEqual(gate.check_named(parsed, declared), [])

        only_breaking = section(
            "\n### Breaking\n\n- `SessionRuntime::set_callback_channel` deprecated.\n"
        )
        errors = gate.check_named(parsed, only_breaking)
        self.assertEqual(len(errors), 1)
        self.assertIn("`### Deprecated`", errors[0])

        undeclared = section(
            "\n### Breaking\n\n- `Other` changed.\n\n### Deprecated\n\n- `Unrelated`.\n"
        )
        errors = gate.check_named(parsed, undeclared)
        self.assertEqual(len(errors), 1)
        self.assertIn("`set_callback_channel`", errors[0])
        self.assertIn("`### Deprecated`", errors[0])

    def test_struct_became_enum_must_be_declared(self) -> None:
        item = "struct meerkat_contracts::wire::LoginCancelParams became enum"
        symbols, structural = gate.extract_symbols("struct_with_pub_fields_changed_type", item)
        self.assertTrue(structural)
        parsed = gate.ReportParse(
            findings=[
                gate.Finding(
                    "struct_with_pub_fields_changed_type",
                    "meerkat-contracts",
                    item,
                    symbols,
                    structural,
                )
            ]
        )
        self.assertEqual(gate.check_recognized(parsed), [])

        def section(body: str) -> "gate.Section":
            return gate.Section("## [Unreleased]", None, "", body)

        undeclared = section("\n### Breaking\n\n- `WireLoginCancelled` changed.\n")
        errors = gate.check_named(parsed, undeclared)
        self.assertEqual(len(errors), 1)
        self.assertIn("LoginCancelParams", errors[0])

        declared = section(
            "\n### Breaking\n\n- `LoginCancelParams` changes from a struct to a target union.\n"
        )
        self.assertEqual(gate.check_named(parsed, declared), [])

        # A different message shape for the same lint is still unreadable and
        # fails closed, like any unknown lint.
        changed = "struct meerkat_contracts::wire::LoginCancelParams turned into something"
        symbols, structural = gate.extract_symbols("struct_with_pub_fields_changed_type", changed)
        self.assertFalse(structural)
        unreadable = gate.ReportParse(
            findings=[
                gate.Finding(
                    "struct_with_pub_fields_changed_type",
                    "meerkat-contracts",
                    changed,
                    symbols,
                    structural,
                )
            ]
        )
        errors = gate.check_recognized(unreadable)
        self.assertEqual(len(errors), 1)
        self.assertIn("[struct_with_pub_fields_changed_type]", errors[0])

    def test_real_breaks_still_require_breaking(self) -> None:
        item = "trait meerkat_core::SessionStore"
        symbols, structural = gate.extract_symbols("trait_missing", item)
        parsed = gate.ReportParse(
            findings=[gate.Finding("trait_missing", "meerkat-core", item, symbols, structural)]
        )
        under_deprecated = gate.Section(
            "## [Unreleased]", None, "", "\n### Deprecated\n\n- `SessionStore`.\n"
        )
        errors = gate.check_named(parsed, under_deprecated)
        self.assertEqual(len(errors), 1)
        self.assertIn("`### Breaking`", errors[0])

    def test_recognized_findings_pass_check_recognized(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        self.assertEqual(gate.check_recognized(parsed), [])

    def test_clean_report_has_no_findings_but_is_measured(self) -> None:
        parsed = gate.parse_report(CLEAN_REPORT)
        self.assertEqual(parsed.findings, [])
        self.assertEqual(parsed.finished_crates, ["meerkat", "meerkat-agent-build-authority"])
        self.assertEqual(parsed.summary_lines, 2)


class ObservedCallableShapeTests(unittest.TestCase):
    """Callable shapes from the 0.8.51 publication gate's real report."""

    FUNCTIONS = (
        "clear_tokens_and_publish_lifecycle_released_for_identity",
        "clear_tokens_and_publish_lifecycle_released",
    )
    DEPRECATED_REPORT = """\
    Checking meerkat-rpc v0.8.50 -> v0.8.50 (assume patch change)
--- failure type_method_marked_deprecated: type method #[deprecated] added ---
Failed in:
  method meerkat_rpc::session_runtime::SessionRuntime::set_callback_channel in crates/meerkat-rpc/src/session_runtime.rs:6397
     Summary semver requires new minor version: 0 major and 1 minor checks failed
    Finished [   0.190s] meerkat-rpc
"""

    def removed_report(self) -> "gate.ReportParse":
        # All six fully lowercase paths were reported, including public reexports.
        items = "\n".join(
            f"  function {prefix}::{name}"
            for name in self.FUNCTIONS
            for prefix in (
                "meerkat_core::auth::lifecycle",
                "meerkat_core::auth",
                "meerkat_core",
            )
        )
        return gate.parse_report(
            "    Checking meerkat-core v0.8.50 -> v0.8.51\n"
            "--- failure function_missing: public function removed ---\n"
            f"Failed in:\n{items}\n"
            "     Summary semver requires new major version\n"
            "    Finished [ 0.1s] meerkat-core\n"
        )

    def section(self, declaration: str, category: str = "Breaking") -> "gate.Section":
        return gate.Section(
            "## [0.8.51] - 2026-10-02", "0.8.51", " - 2026-10-02",
            f"\n### {category}\n\n- " + declaration + "\n",
        )

    def test_lowercase_removed_functions_have_exact_structural_names(self) -> None:
        findings = self.removed_report().findings
        self.assertEqual(len(findings), 6)
        self.assertEqual([f.symbols for f in findings], [(name,) for name in self.FUNCTIONS for _ in range(3)])
        self.assertTrue(all(f.structural for f in findings))

    def test_removed_functions_require_each_exact_name(self) -> None:
        parsed = self.removed_report()
        declared = ", ".join(f"`{name}`" for name in self.FUNCTIONS) + " removed."
        self.assertEqual(gate.check_named(parsed, self.section(declared)), [])
        for name in self.FUNCTIONS:
            with self.subTest(missing=name):
                # A longer identifier must not accidentally cover the removed one.
                errors = gate.check_named(parsed, self.section(declared.replace(f"`{name}`", f"`{name}_replacement`")))
                self.assertEqual(len(errors), 3)
                self.assertTrue(all(f"missing: `{name}`" in error for error in errors))

    def test_deprecated_method_keeps_owner_and_exact_method_name(self) -> None:
        findings = gate.parse_report(self.DEPRECATED_REPORT).findings
        self.assertEqual(len(findings), 1)
        self.assertEqual(findings[0].symbols, ("SessionRuntime", "set_callback_channel"))
        self.assertTrue(findings[0].structural)

    TYPE_DEPRECATED_REPORT = """\
    Checking meerkat-tools v0.9.1 -> v0.9.1 (assume patch change)
     Checked [   0.022s] 223 checks: 222 pass, 1 fail, 0 warn, 31 skip

--- failure type_marked_deprecated: #[deprecated] added on type ---

Description:
A type is now #[deprecated]. Downstream crates will get a compiler warning when using this type.
        ref: https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-deprecated-attribute
       impl: https://github.com/obi1kenobi/cargo-semver-checks/tree/v0.50.0/src/lints/type_marked_deprecated.ron

Failed in:
  Struct PeersTool in crates/meerkat-tools/src/builtin/comms/tools.rs:115
  Struct SendTool in crates/meerkat-tools/src/builtin/comms/tools.rs:72
  Struct CommsToolSet in crates/meerkat-tools/src/builtin/comms/tool_set.rs:15

     Summary semver requires new minor version: 0 major and 1 minor checks failed
    Finished [   0.282s] meerkat-tools
"""

    def test_deprecated_types_are_read_in_full(self) -> None:
        # The 0.9.2 integration report: three comms types newly #[deprecated].
        parsed = gate.parse_report(self.TYPE_DEPRECATED_REPORT)
        self.assertEqual(
            [(f.lint_id, f.symbols, f.structural) for f in parsed.findings],
            [
                ("type_marked_deprecated", ("PeersTool",), True),
                ("type_marked_deprecated", ("SendTool",), True),
                ("type_marked_deprecated", ("CommsToolSet",), True),
            ],
        )
        self.assertEqual(gate.check_recognized(parsed), [])

    def test_deprecated_types_are_declared_under_deprecated(self) -> None:
        parsed = gate.parse_report(self.TYPE_DEPRECATED_REPORT)
        declared = "`meerkat_tools::builtin::comms::{SendTool, PeersTool, CommsToolSet}`."
        self.assertEqual(gate.check_named(parsed, self.section(declared, "Deprecated")), [])
        only_breaking = gate.check_named(parsed, self.section(declared, "Breaking"))
        self.assertEqual(len(only_breaking), 1)
        self.assertIn("`### Deprecated`", only_breaking[0])
        self.assertIn("3 deprecation(s)", only_breaking[0])
        one_missing = gate.check_named(
            parsed, self.section("`SendTool` and `CommsToolSet`.", "Deprecated")
        )
        self.assertEqual(len(one_missing), 1)
        self.assertIn("missing: `PeersTool`", one_missing[0])

    FUNCTION_DEPRECATED_REPORT = """\
    Checking meerkat v0.9.1 -> v0.9.1 (assume patch change)
--- failure function_marked_deprecated: function #[deprecated] added ---

Description:
A function is now #[deprecated]. Downstream crates will get a compiler warning when using this function.
        ref: https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-deprecated-attribute
       impl: https://github.com/obi1kenobi/cargo-semver-checks/tree/v0.50.0/src/lints/function_marked_deprecated.ron

Failed in:
  function meerkat::mcp::standalone_router in crates/meerkat/src/mcp.rs:41
  function meerkat::resolve_configured_mcp_target in crates/meerkat/src/host_auth.rs:346
  function meerkat::resolve_configured_mcp_target_in_realm in crates/meerkat/src/host_auth.rs:368

     Summary semver requires new minor version: 0 major and 1 minor checks failed
    Finished [   0.791s] meerkat
"""

    def test_deprecated_functions_are_read_in_full(self) -> None:
        # The 0.9.2 integration report: three facade functions newly #[deprecated].
        parsed = gate.parse_report(self.FUNCTION_DEPRECATED_REPORT)
        self.assertEqual(
            [(f.lint_id, f.symbols, f.structural) for f in parsed.findings],
            [
                ("function_marked_deprecated", ("standalone_router",), True),
                ("function_marked_deprecated", ("resolve_configured_mcp_target",), True),
                ("function_marked_deprecated", ("resolve_configured_mcp_target_in_realm",), True),
            ],
        )
        self.assertEqual(gate.check_recognized(parsed), [])

    def test_deprecated_functions_need_their_exact_names(self) -> None:
        parsed = gate.parse_report(self.FUNCTION_DEPRECATED_REPORT)
        declared = (
            "`meerkat::mcp::standalone_router`. Use "
            "`meerkat::mcp::standalone_router_with_stdio_profile`.\n"
            "- `meerkat::resolve_configured_mcp_target` and "
            "`meerkat::resolve_configured_mcp_target_in_realm`. Use "
            "`meerkat::resolve_configured_mcp_target_in_realm_trusting`."
        )
        self.assertEqual(gate.check_named(parsed, self.section(declared, "Deprecated")), [])
        # Only the longer replacement names: they never cover the deprecated ones.
        replacements_only = (
            "Use `meerkat::mcp::standalone_router_with_stdio_profile` and "
            "`meerkat::resolve_configured_mcp_target_in_realm_trusting`."
        )
        errors = gate.check_named(parsed, self.section(replacements_only, "Deprecated"))
        self.assertEqual(len(errors), 3)
        self.assertTrue(any("missing: `standalone_router`" in error for error in errors))
        self.assertTrue(any("missing: `resolve_configured_mcp_target`" in error for error in errors))
        self.assertTrue(any("missing: `resolve_configured_mcp_target_in_realm`" in error for error in errors))

    def test_deprecated_method_cannot_be_declared_by_owner_alone(self) -> None:
        parsed = gate.parse_report(self.DEPRECATED_REPORT)
        for declaration in (
            "`SessionRuntime` changed.",
            "`SessionRuntime::set_callback_channel_v2` changed.",
        ):
            with self.subTest(declaration=declaration):
                errors = gate.check_named(parsed, self.section(declaration, "Deprecated"))
                self.assertEqual(len(errors), 1)
                self.assertIn("missing: `set_callback_channel`", errors[0])
        owner_missing = gate.check_named(parsed, self.section("`set_callback_channel` deprecated.", "Deprecated"))
        self.assertEqual(len(owner_missing), 1)
        self.assertIn("missing: `SessionRuntime`", owner_missing[0])
        self.assertEqual(
            gate.check_named(parsed, self.section("`SessionRuntime::set_callback_channel` deprecated.", "Deprecated")),
            [],
        )

    TRAIT_METHOD_DEPRECATED_REPORT = """\
    Checking meerkat-core v0.9.10 -> v0.9.10 (assume patch change)
--- failure trait_method_marked_deprecated: trait method #[deprecated] added ---

Description:
A trait method is now #[deprecated]. Downstream crates will get a compiler warning when using this method.
        ref: https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-deprecated-attribute
       impl: https://github.com/obi1kenobi/cargo-semver-checks/tree/v0.50.0/src/lints/trait_method_marked_deprecated.ron

Failed in:
  method claim_executor in trait meerkat_core::approval::decision::DecisionStore in crates/meerkat-core/src/approval/decision/store.rs:198

     Summary semver requires new minor version: 0 major and 1 minor checks failed
    Finished [   2.654s] meerkat-core
"""

    def test_deprecated_trait_methods_are_read_in_full(self) -> None:
        # Measuring the 0.9.11 notes against v0.9.10: the whole-store executor
        # claim of DecisionStore newly #[deprecated].
        parsed = gate.parse_report(self.TRAIT_METHOD_DEPRECATED_REPORT)
        self.assertEqual(
            [(f.lint_id, f.symbols, f.structural) for f in parsed.findings],
            [("trait_method_marked_deprecated", ("DecisionStore", "claim_executor"), True)],
        )
        self.assertEqual(gate.check_recognized(parsed), [])

    def test_deprecated_trait_method_named_under_deprecated_passes(self) -> None:
        parsed = gate.parse_report(self.TRAIT_METHOD_DEPRECATED_REPORT)
        declared = (
            "`meerkat-core`, `meerkat-runtime`: `DecisionStore::claim_executor` and "
            "`DurableDecisionService::claim_executor`, the whole-store executor claim."
        )
        self.assertEqual(gate.check_named(parsed, self.section(declared, "Deprecated")), [])

    def test_unnamed_deprecated_trait_method_still_fails(self) -> None:
        parsed = gate.parse_report(self.TRAIT_METHOD_DEPRECATED_REPORT)
        # The replacement alone, or the trait alone, does not name the method.
        for declaration in (
            "Use `DecisionStore::claim_executor_kind`.",
            "`DecisionStore` changed.",
        ):
            with self.subTest(declaration=declaration):
                errors = gate.check_named(parsed, self.section(declaration, "Deprecated"))
                self.assertEqual(len(errors), 1)
                self.assertIn("missing: `claim_executor`", errors[0])
        # The method without its trait is not enough either.
        owner_missing = gate.check_named(parsed, self.section("`claim_executor` deprecated.", "Deprecated"))
        self.assertEqual(len(owner_missing), 1)
        self.assertIn("missing: `DecisionStore`", owner_missing[0])
        # Named only under Breaking: a deprecation is declared under Deprecated.
        only_breaking = gate.check_named(
            parsed, self.section("`DecisionStore::claim_executor` deprecated.", "Breaking")
        )
        self.assertEqual(len(only_breaking), 1)
        self.assertIn("`### Deprecated`", only_breaking[0])
        self.assertIn("1 deprecation(s)", only_breaking[0])


class NamingTests(unittest.TestCase):
    """Hole A: reported breaks must be NAMED, not merely accompanied by a heading."""

    def test_enum_wildcard_declares_discriminant_and_partial_ord_movements_only(self) -> None:
        section = gate.Section(
            "## [9.9.9] - 2026-01-01",
            "9.9.9",
            " - 2026-01-01",
            "\n### Breaking\n\n- `GeneratedInput::*` changed ordinal position.\n",
        )
        covered = gate.ReportParse(
            findings=[
                gate.Finding(
                    "enum_no_repr_variant_discriminant_changed",
                    "generated",
                    "variant GeneratedInput::Existing 1 -> 2",
                    ("GeneratedInput", "Existing"),
                    True,
                ),
                gate.Finding(
                    "partial_ord_enum_variants_reordered",
                    "generated",
                    "GeneratedInput::Existing moved from position 1 to 2",
                    ("GeneratedInput", "Existing"),
                    True,
                ),
            ]
        )
        self.assertEqual(gate.check_named(covered, section), [])

        added = gate.ReportParse(
            findings=[
                gate.Finding(
                    "enum_variant_added",
                    "generated",
                    "variant GeneratedInput:NewVariant",
                    ("GeneratedInput", "NewVariant"),
                    True,
                )
            ]
        )
        errors = gate.check_named(added, section)
        self.assertEqual(len(errors), 1)
        self.assertIn("`NewVariant`", errors[0])

    def test_real_0_8_23_notes_name_every_reported_meerkat_sqlite_break(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        errors = gate.check_named(parsed, section_for(REPO_CHANGELOG, "0.8.23"))
        self.assertEqual(errors, [], "\n".join(errors))

    def test_omitting_copy_from_a_real_section_is_red(self) -> None:
        # The sharpest real 0.8.23 hole: the notes name MaintenanceBridgeReport
        # and its new `refused` field, but never name the lost `Copy` derive.
        parsed = gate.parse_report(SQLITE_REPORT)
        section = section_for(REPO_CHANGELOG, "0.8.23")
        without_copy = gate.Section(
            section.heading,
            section.label,
            section.suffix,
            section.body.replace("Copy", "Klone"),
        )
        errors = gate.check_named(parsed, without_copy)
        self.assertEqual(len(errors), 2, "\n".join(errors))
        for error in errors:
            self.assertIn("derive_trait_impl_removed", error)
            self.assertIn("`Copy`", error)
        self.assertTrue(any("MaintenanceBridgeReport" in e for e in errors))
        self.assertTrue(any("MaintenancePrepareReport" in e for e in errors))

    def test_missing_break_is_named_in_the_failure(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        section = section_for(REPO_CHANGELOG, "0.8.23")
        without_variant = gate.Section(
            section.heading,
            section.label,
            section.suffix,
            section.body.replace("WalConversionContended", "SomethingElse"),
        )
        errors = gate.check_named(parsed, without_variant)
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("WalConversionContended", errors[0])
        self.assertIn("enum_variant_added", errors[0])

    def test_breaking_heading_alone_does_not_declare_anything(self) -> None:
        # Exactly what the old gate accepted: the heading exists, names nothing.
        parsed = gate.parse_report(SQLITE_REPORT)
        section = gate.Section(
            "## [0.8.23] - 2026-08-16",
            "0.8.23",
            " - 2026-08-16",
            "\n### Breaking\n\n- Some things changed.\n",
        )
        errors = gate.check_named(parsed, section)
        self.assertEqual(len(errors), 7, "\n".join(errors))

    def test_declaration_outside_the_breaking_subsection_does_not_count(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        body = section_for(REPO_CHANGELOG, "0.8.23").body
        moved = body.replace("### Breaking", "### Fixed", 1)
        section = gate.Section("## [0.8.23] - 2026-08-16", "0.8.23", " - 2026-08-16", moved)
        errors = gate.check_named(parsed, section)
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("no `### Breaking` heading", errors[0])

    def test_break_named_under_another_heading_is_still_undeclared(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        real = section_for(REPO_CHANGELOG, "0.8.23").body
        # Keep the full real declarations, but file them under `### Added` and
        # leave a `### Breaking` heading that names nothing.
        moved = "\n### Breaking\n\n- Nothing to see here.\n\n### Added\n" + real
        section = gate.Section("## [0.8.23] - 2026-08-16", "0.8.23", " - 2026-08-16", moved)
        errors = gate.check_named(parsed, section)
        self.assertEqual(len(errors), 7, "\n".join(errors))

    def test_breaking_body_stops_at_the_next_subsection(self) -> None:
        section = gate.Section(
            "## [9.9.9] - 2026-01-01",
            "9.9.9",
            " - 2026-01-01",
            "\n### Breaking\n\n- Alpha\n\n### Added\n\n- Beta\n",
        )
        body = gate.breaking_body(section)
        self.assertIsNotNone(body)
        self.assertIn("Alpha", body or "")
        self.assertNotIn("Beta", body or "")

    def test_substring_of_a_longer_identifier_does_not_name_it(self) -> None:
        self.assertFalse(gate.names_symbol("`MaintenanceBridgeReportV2` changed", "MaintenanceBridgeReport"))
        self.assertTrue(gate.names_symbol("`MaintenanceBridgeReport` changed", "MaintenanceBridgeReport"))

    def test_a_finding_with_no_nameable_symbol_fails_closed(self) -> None:
        parsed = gate.ReportParse(
            findings=[
                gate.Finding(
                    lint_id="future_lint",
                    crate="meerkat-core",
                    item="function meerkat_core::do_thing changed",
                    symbols=(),
                    structural=False,
                )
            ],
            finished_crates=["meerkat-core"],
            summary_lines=1,
        )
        section = gate.Section(
            "## [9.9.9] - 2026-01-01", "9.9.9", " - 2026-01-01", "\n### Breaking\n\n- Everything.\n"
        )
        errors = gate.check_named(parsed, section)
        self.assertEqual(len(errors), 1)
        self.assertIn("no nameable symbol", errors[0])


CHANGELOG_PREAMBLE = "# Changelog\n\nBlah.\n\n"


def changelog(*sections: str) -> str:
    return CHANGELOG_PREAMBLE + "\n".join(sections)


UNRELEASED_EMPTY = "## [Unreleased]\n\n"
UNRELEASED_POPULATED = "## [Unreleased]\n\n### Breaking\n\n- Something broke.\n\n"
STAMPED_23 = "## [0.8.23] - 2026-08-16\n\n### Breaking\n\n- Something broke.\n\n"
STAMPED_22 = "## [0.8.22] - 2026-08-09\n\n### Added\n\n- A thing.\n\n"


class StampingTests(unittest.TestCase):
    """Hole B: the pending section must be declared AGAINST A VERSION."""

    def test_unreleased_notes_after_the_version_bump_are_red(self) -> None:
        # The real 0.8.23 state: version bumped to 0.8.23, ~420 lines of notes
        # still under `## [Unreleased]`, topmost stamped section still 0.8.22.
        errors = gate.check_stamped(
            gate.parse_changelog(changelog(UNRELEASED_POPULATED, STAMPED_22)), "0.8.23"
        )
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("Unreleased", errors[0])
        self.assertIn("0.8.23", errors[0])

    def test_unreleased_notes_before_the_version_bump_are_green(self) -> None:
        # Preflight runs before `cargo release` bumps: notes for the NEXT
        # release sit under [Unreleased] and the workspace version is still the
        # last stamped release. That is the healthy pre-bump state.
        self.assertEqual(
            gate.check_stamped(
                gate.parse_changelog(changelog(UNRELEASED_POPULATED, STAMPED_23, STAMPED_22)),
                "0.8.23",
            ),
            [],
        )

    def test_empty_unreleased_stub_above_a_stamped_release_is_green(self) -> None:
        # Deliberate preserved behaviour: stamping leaves an empty stub.
        self.assertEqual(
            gate.check_stamped(
                gate.parse_changelog(changelog(UNRELEASED_EMPTY, STAMPED_23, STAMPED_22)),
                "0.8.23",
            ),
            [],
        )

    def test_empty_stub_above_a_stale_stamped_release_is_red(self) -> None:
        errors = gate.check_stamped(
            gate.parse_changelog(changelog(UNRELEASED_EMPTY, STAMPED_22)), "0.8.23"
        )
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("0.8.22", errors[0])

    def test_stamped_section_without_a_date_is_red(self) -> None:
        errors = gate.check_stamped(
            gate.parse_changelog(changelog("## [0.8.23]\n\n- x\n\n", STAMPED_22)), "0.8.23"
        )
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("release date", errors[0])

    def test_repo_changelog_is_stamped_for_the_repo_version(self) -> None:
        root = Path(__file__).resolve().parent.parent
        version = gate.workspace_version(root)
        self.assertEqual(gate.check_stamped(gate.parse_changelog(REPO_CHANGELOG), version), [])


class NotesBaselineTests(unittest.TestCase):
    """Which release the pending notes are measured against.

    After v0.8.44 was tagged, every tree with notes under `## [Unreleased]`
    was measured against 0.8.43 (crates.io had not caught up) and failed for
    breaks the stamped 0.8.44 section already declared. Notes that follow the
    stamped workspace version are measured against that version instead.
    """

    def baseline(self, *sections: str, version: str = "0.8.23") -> str:
        return gate.notes_baseline(gate.parse_changelog(changelog(*sections)), version)

    def test_release_tree_is_measured_against_the_published_release(self) -> None:
        # The normal release path: the release commit stamps the notes and
        # leaves an empty stub. Unchanged.
        self.assertEqual(
            self.baseline(UNRELEASED_EMPTY, STAMPED_23, STAMPED_22), gate.NOTES_BASELINE_PUBLISHED
        )

    def test_stamped_pending_section_without_a_stub_is_the_release(self) -> None:
        self.assertEqual(self.baseline(STAMPED_23, STAMPED_22), gate.NOTES_BASELINE_PUBLISHED)

    def test_notes_after_the_stamped_workspace_version_follow_it(self) -> None:
        self.assertEqual(
            self.baseline(UNRELEASED_POPULATED, STAMPED_23, STAMPED_22),
            gate.NOTES_BASELINE_WORKSPACE,
        )

    def test_notes_left_unstamped_after_the_bump_stay_on_the_published_release(self) -> None:
        # The bump landed and the notes did not: still this release's notes,
        # which check_stamped rejects.
        sections = (UNRELEASED_POPULATED, STAMPED_22)
        self.assertEqual(self.baseline(*sections), gate.NOTES_BASELINE_PUBLISHED)
        self.assertNotEqual(
            gate.check_stamped(gate.parse_changelog(changelog(*sections)), "0.8.23"), []
        )

    def test_an_undated_heading_is_not_a_release_to_follow(self) -> None:
        self.assertEqual(
            self.baseline(UNRELEASED_POPULATED, "## [0.8.23]\n\n- x\n\n", STAMPED_22),
            gate.NOTES_BASELINE_PUBLISHED,
        )

    def test_changelog_with_only_an_unreleased_section_is_published(self) -> None:
        self.assertEqual(self.baseline(UNRELEASED_POPULATED), gate.NOTES_BASELINE_PUBLISHED)

    def run_cli(self, text: str, *extra: str) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "CHANGELOG.md"
            path.write_text(text, encoding="utf-8")
            return subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    "--changelog",
                    str(path),
                    "--version",
                    "0.8.23",
                    *extra,
                ],
                capture_output=True,
                text=True,
                check=False,
            )

    def test_cli_prints_the_notes_baseline(self) -> None:
        post = self.run_cli(
            changelog(UNRELEASED_POPULATED, STAMPED_23, STAMPED_22), "--notes-baseline"
        )
        self.assertEqual(post.returncode, 0, post.stderr)
        self.assertEqual(post.stdout.strip(), gate.NOTES_BASELINE_WORKSPACE)
        release = self.run_cli(
            changelog(UNRELEASED_EMPTY, STAMPED_23, STAMPED_22), "--notes-baseline"
        )
        self.assertEqual(release.returncode, 0, release.stderr)
        self.assertEqual(release.stdout.strip(), gate.NOTES_BASELINE_PUBLISHED)

    def test_cli_analysis_still_requires_a_report_and_exit_code(self) -> None:
        result = self.run_cli(changelog(UNRELEASED_EMPTY, STAMPED_23, STAMPED_22))
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn("--report and --tool-exit-code are required", result.stderr)

    # End to end (selection, then the analyser on the report a measurement
    # against the SELECTED baseline yields) lives in
    # scripts/test-semver-baseline.sh, where the selection runs in scratch
    # repositories; an analyser-only case here would pass on the pre-fix
    # selection too.


class MeasuredTests(unittest.TestCase):
    """A report the gate could not produce is not evidence of no breaks."""

    def test_clean_report_with_exit_zero_is_measured(self) -> None:
        parsed = gate.parse_report(CLEAN_REPORT)
        self.assertEqual(gate.check_measured(parsed, 0, None), [])

    def test_nonzero_exit_with_no_findings_is_red(self) -> None:
        parsed = gate.parse_report(CLEAN_REPORT)
        errors = gate.check_measured(parsed, 101, None)
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("could not measure", errors[0])

    def test_zero_exit_with_findings_is_red(self) -> None:
        parsed = gate.parse_report(SQLITE_REPORT)
        errors = gate.check_measured(parsed, 0, None)
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("disagree", errors[0])

    def test_truncated_report_is_red(self) -> None:
        truncated = "\n".join(CLEAN_REPORT.splitlines()[:4])
        parsed = gate.parse_report(truncated)
        errors = gate.check_measured(parsed, 101, None)
        self.assertTrue(any("did not complete" in e for e in errors), "\n".join(errors))

    def test_crate_the_report_never_reached_is_red(self) -> None:
        parsed = gate.parse_report(CLEAN_REPORT)
        scope = gate.CrateScope(checkable=["meerkat", "meerkat-core"])
        errors = gate.check_measured(parsed, 0, scope)
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("meerkat-core", errors[0])
        self.assertNotIn("meerkat,", errors[0])

    def test_a_published_crate_with_no_manifest_is_red(self) -> None:
        parsed = gate.parse_report(CLEAN_REPORT)
        scope = gate.CrateScope(checkable=["meerkat"], missing_manifest=["ghost-crate"])
        errors = gate.check_measured(parsed, 0, scope)
        self.assertEqual(len(errors), 1, "\n".join(errors))
        self.assertIn("ghost-crate", errors[0])


class CrateScopeTests(unittest.TestCase):
    """Which published crates cargo-semver-checks can look at, from manifests.

    Observed from a real `--workspace` run: proc-macro crates produce NO output
    at all, not even a skip line. Requiring them would red-gate every release.
    """

    @classmethod
    def setUpClass(cls) -> None:
        cls.root = Path(__file__).resolve().parent.parent
        release = subprocess.run(
            [str(cls.root / "scripts" / "release-rust-crates.sh")],
            capture_output=True,
            text=True,
            check=True,
        )
        cls.release_crates = [line for line in release.stdout.split() if line]
        cls.scope = gate.classify_crates(cls.root, cls.release_crates)

    def test_every_release_crate_is_classified_exactly_once(self) -> None:
        classified = (
            self.scope.checkable
            + self.scope.proc_macro
            + self.scope.no_lib_target
            + self.scope.missing_manifest
        )
        self.assertEqual(sorted(classified), sorted(self.release_crates))
        self.assertEqual(self.scope.missing_manifest, [])

    def test_proc_macro_crates_are_out_of_scope(self) -> None:
        # These two are absent from a real --workspace report; the gate must
        # not demand a `Finished` line for them.
        self.assertIn("meerkat-machine-derive", self.scope.proc_macro)
        self.assertIn("meerkat-machine-dsl", self.scope.proc_macro)
        self.assertNotIn("meerkat-machine-derive", self.scope.checkable)

    def test_bin_only_crate_is_out_of_scope(self) -> None:
        self.assertIn("rkat", self.scope.no_lib_target)
        self.assertNotIn("rkat", self.scope.checkable)

    def test_library_crates_are_in_scope(self) -> None:
        for name in ("meerkat", "meerkat-core", "meerkat-sqlite", "meerkat-machine-dsl-core"):
            self.assertIn(name, self.scope.checkable)

    def test_real_full_workspace_report_covers_exactly_the_checkable_crates(self) -> None:
        # The strongest coverage evidence available: a complete real
        # `cargo semver-checks check-release --workspace` run, recorded at
        # 0.8.23. Every crate the classifier calls checkable that existed then
        # produced a `Finished` line, and every crate it excludes produced
        # nothing at all.
        #
        # Crates published for the first time after the fixture have no line in
        # it. They are derived here, not hard-coded, named in the test output,
        # and at release time take the gate's first-publication path ("new
        # crate, no baseline", see FirstPublicationTests). Where the fixture's
        # tag is available locally, each must also be absent from it.
        parsed = gate.parse_report(WORKSPACE_REPORT)
        recorded = set(parsed.finished_crates)
        checkable = set(self.scope.checkable)
        newer = sorted(checkable - recorded)
        # A crate the fixture reached that is still published must still be
        # checkable: dropping it would be a classifier regression, not a new crate.
        reclassified = sorted(name for name in recorded - checkable if name in self.release_crates)
        self.assertEqual(reclassified, [], "published crates the fixture checked are no longer checkable")
        if newer:
            print(f"\nnote: crates newer than the 0.8.23 fixture (first publication at release): {', '.join(newer)}")
            tag = subprocess.run(
                ["git", "-C", str(self.root), "rev-parse", "-q", "--verify", "refs/tags/v0.8.23^{commit}"],
                capture_output=True,
                text=True,
            )
            if tag.returncode == 0:
                manifests = gate.workspace_manifests(self.root)
                for name in newer:
                    rel = Path(manifests[name]["__dir__"]).resolve().relative_to(self.root.resolve())
                    probe = subprocess.run(
                        ["git", "-C", str(self.root), "cat-file", "-e", f"v0.8.23:{rel.as_posix()}/Cargo.toml"],
                        capture_output=True,
                    )
                    self.assertNotEqual(probe.returncode, 0, f"{name} existed at v0.8.23 but the fixture never reached it")
        scope = gate.CrateScope(
            checkable=sorted(checkable & recorded),
            proc_macro=self.scope.proc_macro,
            no_lib_target=self.scope.no_lib_target,
            missing_manifest=self.scope.missing_manifest,
        )
        self.assertEqual(sorted(parsed.finished_crates), scope.checkable)
        self.assertEqual(gate.check_measured(parsed, 0, scope), [])
        for name in self.scope.proc_macro + self.scope.no_lib_target:
            self.assertNotIn(name, parsed.finished_crates)
            self.assertNotIn(name, parsed.checked_crates)


class FirstPublicationTests(unittest.TestCase):
    """A crate the baseline release did not publish: reported, not failed, not dropped.

    A synthetic workspace holds the two crates of the clean report plus a new
    library crate the report never reached. Declared as a first publication
    (what semver_changed_crates.py classifies for a crate absent from the
    baseline tag) the run passes and names it; undeclared, it fails closed.
    """

    NEW = "meerkat-synthetic-new"

    @classmethod
    def setUpClass(cls) -> None:
        cls.tmp = tempfile.TemporaryDirectory()
        root = Path(cls.tmp.name) / "repo"
        for name in ("meerkat", "meerkat-agent-build-authority", cls.NEW):
            crate = root / "crates" / name
            (crate / "src").mkdir(parents=True)
            (crate / "Cargo.toml").write_text(f'[package]\nname = "{name}"\nversion = "0.8.23"\n')
            (crate / "src" / "lib.rs").write_text("pub fn f() {}\n")
        (root / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/*"]\n\n[workspace.package]\nversion = "0.8.23"\n'
        )
        cls.root = root
        start = REPO_CHANGELOG.index("## [0.8.23]")
        end = REPO_CHANGELOG.index("## [0.8.22]")
        changelog = (
            "# Changelog\n\npolicy blurb\n\n"
            + REPO_CHANGELOG[start:end]
            + "## [0.8.22] - 2026-08-09\n\n- old\n\n"
            "[Unreleased]: https://github.com/lukacf/meerkat/compare/v0.8.22...HEAD\n"
            "[0.8.22]: https://github.com/lukacf/meerkat/compare/v0.8.21...v0.8.22\n"
        )
        cls.changelog = Path(cls.tmp.name) / "CHANGELOG.md"
        cls.changelog.write_text(changelog, encoding="utf-8")

    @classmethod
    def tearDownClass(cls) -> None:
        cls.tmp.cleanup()

    def run_gate(self, *extra: str) -> subprocess.CompletedProcess[str]:
        args = [
            sys.executable,
            str(SCRIPT),
            "--report",
            str(FIXTURES / "report-clean-two-crates.txt"),
            "--changelog",
            str(self.changelog),
            "--version",
            "0.8.23",
            "--tool-exit-code",
            "0",
            "--repo-root",
            str(self.root),
            "--baseline-tag",
            "v0.8.22",
        ]
        for name in ("meerkat", "meerkat-agent-build-authority", self.NEW):
            args += ["--release-crate", name]
        return subprocess.run(args + list(extra), capture_output=True, text=True, check=False)

    def test_declared_new_crate_is_reported_and_passes(self) -> None:
        result = self.run_gate("--first-publish-crate", self.NEW)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(
            f"new crate, no baseline in v0.8.22 (first publication, not measured, not a failure): {self.NEW}",
            result.stdout,
        )

    def test_undeclared_new_crate_fails_closed(self) -> None:
        result = self.run_gate()
        self.assertEqual(result.returncode, 1)
        self.assertIn("never reached these publishable crates", result.stderr)
        self.assertIn(self.NEW, result.stderr)


class CliAcceptanceTests(unittest.TestCase):
    """The three acceptance cases, end to end through the analyser CLI.

    The changelog under test is built from this repository's real 0.8.23
    release notes so the "correct" case is a real declared release rather than
    a fixture written to match the parser.
    """

    @classmethod
    def setUpClass(cls) -> None:
        start = REPO_CHANGELOG.index("## [0.8.23]")
        end = REPO_CHANGELOG.index("## [0.8.22]")
        cls.section = REPO_CHANGELOG[start:end]
        cls.head = "# Changelog\n\npolicy blurb\n\n"
        cls.tail = (
            "## [0.8.22] - 2026-08-09\n\n- old\n\n"
            "[Unreleased]: https://github.com/lukacf/meerkat/compare/v0.8.22...HEAD\n"
            "[0.8.22]: https://github.com/lukacf/meerkat/compare/v0.8.21...v0.8.22\n"
        )
        cls.tmp = tempfile.TemporaryDirectory()
        cls.report = str(FIXTURES / "report-meerkat-sqlite-0.8.22.txt")

    @classmethod
    def tearDownClass(cls) -> None:
        cls.tmp.cleanup()

    def run_gate(self, changelog_text: str) -> subprocess.CompletedProcess[str]:
        path = Path(self.tmp.name) / f"CHANGELOG-{self.id().rsplit('.', 1)[-1]}.md"
        path.write_text(changelog_text, encoding="utf-8")
        return subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "--report",
                self.report,
                "--changelog",
                str(path),
                "--version",
                "0.8.23",
                "--tool-exit-code",
                "1",
            ],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_c_correct_changelog_is_green(self) -> None:
        result = self.run_gate(self.head + "## [Unreleased]\n\n" + self.section + self.tail)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("7 public-API finding(s) detected, every break named", result.stdout)

    def test_a_omitted_break_is_red_and_names_the_missing_item(self) -> None:
        text = self.head + "## [Unreleased]\n\n" + self.section.replace("Copy", "Klone") + self.tail
        result = self.run_gate(text)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("MaintenanceBridgeReport no longer derives Copy", result.stderr)
        self.assertIn("missing: `Copy`", result.stderr)

    def test_b_unstamped_pending_section_is_red(self) -> None:
        body = self.section[self.section.index("\n") :]
        result = self.run_gate(self.head + "## [Unreleased]" + body + self.tail)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("would publish notes titled", result.stderr)

    def test_report_the_tool_could_not_produce_is_red(self) -> None:
        clean = Path(self.tmp.name) / "empty-report.txt"
        clean.write_text("error: failed to build rustdoc JSON\n", encoding="utf-8")
        changelog = Path(self.tmp.name) / "CHANGELOG-unmeasured.md"
        changelog.write_text(
            self.head + "## [Unreleased]\n\n" + self.section + self.tail, encoding="utf-8"
        )
        result = subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "--report",
                str(clean),
                "--changelog",
                str(changelog),
                "--version",
                "0.8.23",
                "--tool-exit-code",
                "101",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("could not measure", result.stderr)


class ChangelogStampTests(unittest.TestCase):
    """`stamp-changelog-release.py` must produce what this gate demands.

    The stamper and this analyser are a producer/consumer pair, so every case
    asserts the ROUND TRIP - stamp, then judge the output with the gate's own
    `check_stamped` - rather than each side's separate idea of the format. The
    input is this repository's real release notes re-headed as pending, so a
    green run means the stamper handles a real release section.
    """

    STAMPER = Path(__file__).with_name("stamp-changelog-release.py")

    @classmethod
    def setUpClass(cls) -> None:
        start = REPO_CHANGELOG.index("## [0.8.23]")
        end = REPO_CHANGELOG.index("## [0.8.22]")
        body = REPO_CHANGELOG[start:end].split("\n", 1)[1]
        cls.pending = "# Changelog\n\npolicy blurb\n\n## [Unreleased]\n" + body
        cls.tail = (
            "## [0.8.22] - 2026-08-09\n\n- old\n\n"
            "[Unreleased]: https://github.com/lukacf/meerkat/compare/v0.8.22...HEAD\n"
            "[0.8.22]: https://github.com/lukacf/meerkat/compare/v0.8.21...v0.8.22\n"
        )
        cls.tmp = tempfile.TemporaryDirectory()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.tmp.cleanup()

    def stamp(self, text: str, version: str, name: str = "") -> tuple:
        path = Path(self.tmp.name) / f"CHANGELOG-{name or self.id().rsplit('.', 1)[-1]}.md"
        path.write_text(text, encoding="utf-8")
        env = dict(os.environ, MEERKAT_RELEASE_DATE="2026-08-17")
        result = subprocess.run(
            [sys.executable, str(self.STAMPER), str(path), version],
            capture_output=True,
            text=True,
            check=False,
            env=env,
        )
        return result, path

    def test_stamped_notes_satisfy_the_break_gate(self) -> None:
        result, path = self.stamp(self.pending + self.tail, "0.8.24")
        self.assertEqual(result.returncode, 0, result.stderr)
        sections = gate.parse_changelog(path.read_text(encoding="utf-8"))
        self.assertEqual(gate.check_stamped(sections, "0.8.24"), [])
        # The green above must be BOUND to the version, or it proves nothing:
        # the same bytes have to be red for a different release.
        self.assertTrue(gate.check_stamped(sections, "0.8.23"))

    def test_the_stamp_leaves_an_empty_unreleased_stub(self) -> None:
        _, path = self.stamp(self.pending + self.tail, "0.8.24")
        sections = gate.parse_changelog(path.read_text(encoding="utf-8"))
        self.assertIsNone(sections[0].version)
        self.assertTrue(sections[0].is_empty, "stub must stay empty or it becomes the pending one")
        self.assertEqual(sections[1].version, "0.8.24")

    def test_the_stamp_advances_comparison_links(self) -> None:
        _, path = self.stamp(self.pending + self.tail, "0.8.24")
        text = path.read_text(encoding="utf-8")
        self.assertIn(
            "[Unreleased]: https://github.com/lukacf/meerkat/compare/v0.8.24...HEAD",
            text,
        )
        self.assertIn(
            "[0.8.24]: https://github.com/lukacf/meerkat/compare/v0.8.22...v0.8.24",
            text,
        )

    def test_restamping_the_same_version_is_a_noop(self) -> None:
        # The stamp leaves an EMPTY stub on top, so "already done" and "nobody
        # wrote notes" have the same shape. Re-running must not report missing
        # notes for work it just stamped, and must not stamp twice.
        first, path = self.stamp(self.pending + self.tail, "0.8.24", name="restamp")
        self.assertEqual(first.returncode, 0, first.stderr)
        again = subprocess.run(
            [sys.executable, str(self.STAMPER), str(path), "0.8.24"],
            capture_output=True,
            text=True,
            check=False,
            env=dict(os.environ, MEERKAT_RELEASE_DATE="2026-08-17"),
        )
        self.assertEqual(again.returncode, 0, again.stderr)
        text = path.read_text(encoding="utf-8")
        self.assertEqual(text.count("## [0.8.24]"), 1, "restamping duplicated the heading")

    def test_an_empty_pending_section_is_refused(self) -> None:
        result, _ = self.stamp("# C\n\n## [Unreleased]\n\n" + self.tail, "0.8.24")
        self.assertEqual(result.returncode, 1)
        self.assertIn("empty", result.stderr)

    def test_an_unrelated_stamped_version_is_not_mistaken_for_already_done(self) -> None:
        # An empty stub above SOMEONE ELSE'S release is missing notes, not a
        # completed stamp; accepting it would let a release ship the previous
        # release's notes as its own.
        result, _ = self.stamp("# C\n\n## [Unreleased]\n\n" + self.tail, "0.8.24", name="unrelated")
        self.assertEqual(result.returncode, 1)

    def test_a_duplicate_version_below_the_pending_section_is_refused(self) -> None:
        result, _ = self.stamp(
            self.pending + "## [0.8.24] - 2026-08-01\n\n- older attempt\n" + self.tail, "0.8.24"
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("twice", result.stderr)

    def test_a_malformed_release_date_is_refused(self) -> None:
        path = Path(self.tmp.name) / "CHANGELOG-baddate.md"
        path.write_text(self.pending + self.tail, encoding="utf-8")
        result = subprocess.run(
            [sys.executable, str(self.STAMPER), str(path), "0.8.24"],
            capture_output=True,
            text=True,
            check=False,
            env=dict(os.environ, MEERKAT_RELEASE_DATE="17-08-2026"),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("YYYY-MM-DD", result.stderr)

    def test_a_stale_unreleased_comparison_base_is_refused(self) -> None:
        stale = self.tail.replace("v0.8.22...HEAD", "v0.8.21...HEAD")
        result, _ = self.stamp(self.pending + stale, "0.8.24", name="stale-link")
        self.assertEqual(result.returncode, 1)
        self.assertIn("expected v0.8.22", result.stderr)

    def test_a_missing_previous_release_reference_is_refused(self) -> None:
        missing = self.tail.replace(
            "[0.8.22]: https://github.com/lukacf/meerkat/compare/v0.8.21...v0.8.22\n",
            "",
        )
        result, _ = self.stamp(self.pending + missing, "0.8.24", name="missing-link")
        self.assertEqual(result.returncode, 1)
        self.assertIn("previous release comparison reference", result.stderr)


class BaselineIdenticalCrates(unittest.TestCase):
    """Crates proven identical to the baseline count as reached without a rebuild."""

    def scope(self, names: list[str]) -> gate.CrateScope:
        scope = gate.CrateScope()
        scope.checkable = list(names)
        return scope

    def test_unchanged_crates_satisfy_coverage(self) -> None:
        parsed = gate.parse_report(CLEAN_REPORT)
        scope = self.scope(parsed.finished_crates + ["meerkat-unchanged"])
        self.assertEqual(
            gate.check_measured(parsed, 0, scope),
            [
                "the report never reached these publishable crates (no `Finished` "
                "line and not baseline-identical): meerkat-unchanged"
            ],
        )
        self.assertEqual(gate.check_measured(parsed, 0, scope, ["meerkat-unchanged"]), [])

    def test_skipped_tool_requires_every_crate_to_be_identical(self) -> None:
        parsed = gate.parse_report("")
        scope = self.scope(["meerkat-a", "meerkat-b"])
        errors = gate.check_measured(parsed, 0, scope, ["meerkat-a"], tool_skipped=True)
        self.assertTrue(any("meerkat-b" in error for error in errors))
        self.assertEqual(
            gate.check_measured(parsed, 0, scope, ["meerkat-a", "meerkat-b"], tool_skipped=True),
            [],
        )

    def test_skipped_tool_with_results_or_failure_disagrees(self) -> None:
        parsed = gate.parse_report(CLEAN_REPORT)
        scope = self.scope(parsed.finished_crates)
        errors = gate.check_measured(parsed, 0, scope, parsed.finished_crates, tool_skipped=True)
        self.assertTrue(any("driver and report disagree" in error for error in errors))
        errors = gate.check_measured(gate.parse_report(""), 101, self.scope([]), [], tool_skipped=True)
        self.assertTrue(any("exit code is 101" in error for error in errors))


class RustdocBuildIsolationTests(unittest.TestCase):
    def test_source_checkouts_have_isolated_reusable_rustdoc_builds(self) -> None:
        """Exercise the producer's real argv/copy path without invoking Rust."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            tools = root / "bin"
            tools.mkdir()
            target = root / "shared target"
            calls = root / "calls.jsonl"

            def executable(path: Path, body: str) -> None:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(f"#!{sys.executable}\n" + body, encoding="utf-8")
                path.chmod(0o755)

            executable(tools / "rustc", "print('rustc fixture\\ncommit-hash: fixture')\n")
            executable(tools / "git", "print('fixture-commit')\n")
            cargo = '''import json, os, sys
from pathlib import Path
args = sys.argv[1:]
if args == ["metadata", "--no-deps", "--format-version", "1"]:
    print(json.dumps({"target_directory": os.environ["CARGO_TARGET_DIR"], "packages": [
        {"name": name, "version": "0.8.50", "targets": [{"name": name.replace("-", "_"), "kind": ["lib"]}],
         "features": {"public": [], "unstable": [], "__internal": []}}
        for name in ("meerkat-core", "meerkat-models")]}))
elif args and args[0] == "doc":
    with open(os.environ["TEST_DOC_CALLS"], "a") as log:
        log.write(json.dumps({"args": args, "bootstrap": os.environ.get("RUSTC_BOOTSTRAP"),
                             "flags": os.environ.get("RUSTDOCFLAGS")}) + "\\n")
    out = Path(args[args.index("--target-dir") + 1]) / "doc"
    out.mkdir(parents=True, exist_ok=True)
    for name in ("meerkat_core", "meerkat_models"):
        (out / (name + ".json")).write_text(json.dumps({"format_version": 1, "source": str(Path.cwd())}))
else:
    sys.exit("unexpected cargo invocation: " + repr(args))
'''
            candidate, baseline = root / "candidate", root / "baseline"
            for source in (candidate, baseline):
                executable(source / "scripts" / "repo-cargo", cargo)
            env = dict(os.environ, PATH=f"{tools}{os.pathsep}{os.environ['PATH']}",
                       PYTHON=sys.executable, CARGO_TARGET_DIR=str(target), TEST_DOC_CALLS=str(calls))
            producer = SCRIPT.with_name("semver-rustdoc-json.sh")
            for index, source in enumerate((candidate, baseline, candidate)):
                out = root / f"json-{index}"
                with tempfile.TemporaryFile(mode="w+") as log:
                    result = subprocess.run(
                        ["bash", str(producer), "--source-root", str(source), "--out", str(out),
                         "--crate", "meerkat-core", "--crate", "meerkat-models", "--crate", "absent-crate"],
                        env=env, stdout=log, stderr=subprocess.STDOUT, text=True, timeout=30,
                    )
                    log.seek(0)
                    self.assertEqual(result.returncode, 0, log.read())
                for name in ("meerkat-core", "meerkat-models"):
                    self.assertEqual(json.loads((out / f"{name}.json").read_text())["source"],
                                     str(source.resolve()))
                manifest = json.loads((out / "manifest.json").read_text())
                self.assertEqual(set(manifest["crates"]), {"meerkat-core", "meerkat-models"})
                self.assertEqual(manifest["skipped"], {"absent-crate": "not a workspace member"})
                self.assertTrue(all(c["features"] == ["public"] for c in manifest["crates"].values()))

            builds = [json.loads(line) for line in calls.read_text().splitlines()]
            self.assertEqual(len(builds), 3, "one unified doc invocation per source")
            roots = []
            for build in builds:
                args = build["args"]
                self.assertEqual(args[:4], ["doc", "--no-deps", "--lib", "--target-dir"])
                # Bare names: Cargo gives `crate/feature` to a dependency named
                # `crate` first, such as a crate's own path dev-dependency.
                self.assertEqual(args[5:], ["-p", "meerkat-core", "--features", "public",
                                           "-p", "meerkat-models", "--features", "public"])
                self.assertEqual(build["bootstrap"], "1")
                self.assertEqual(build["flags"], "-Z unstable-options --output-format json "
                                 "--document-private-items --document-hidden-items --cap-lints allow")
                roots.append(Path(args[4]))
                self.assertTrue(roots[-1].is_relative_to(target))
            self.assertNotEqual(roots[0], roots[1], "candidate and baseline must not share build output")
            self.assertEqual(roots[0], roots[2], "same source checkout must retain warm build output")
            self.assertNotEqual(roots[0], target / "semver-rustdoc", "do not reuse contaminated legacy output")


if __name__ == "__main__":
    unittest.main(verbosity=2)
