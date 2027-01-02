#!/usr/bin/env python3
"""Unit tests for scripts/published_crates_standalone.py (no cargo, no network).

The census and the guard run cargo; what they decide from cargo's output is
pure and pinned here: comment stripping, the guard's findings, the test-name
listing parser, the manifest's workspace-only selection and name parity.
Also the census workflow's jobs (scripts/published_crates_standalone_jobs.py):
every release crate is tested by exactly one job.
"""

from __future__ import annotations

import contextlib
import hashlib
import importlib.util
import io
import json
import os
import pathlib
import re
import shlex
import shutil
import sys
import tarfile
import tempfile
import time
import unittest
import unittest.mock

SCRIPT = pathlib.Path(__file__).resolve().parent / "published_crates_standalone.py"
spec = importlib.util.spec_from_file_location("published_crates_standalone", SCRIPT)
assert spec is not None and spec.loader is not None
pcs = importlib.util.module_from_spec(spec)
sys.modules["published_crates_standalone"] = pcs
spec.loader.exec_module(pcs)


def kinds(findings):
    return [kind for kind, _line, _excerpt in findings]


class FloorNormalization(unittest.TestCase):
    """The published-floor check's manifests: what `cargo package` would
    write for a product crate built against crates.io."""

    def setUp(self):
        self.root = pathlib.Path("/repo")
        self.crate = self.root / "connect" / "crates" / "app"
        self.kept = {(self.root / "connect" / "crates" / "lib").resolve(): "../lib"}

    def normalize(self, name, spec, workspace_deps=None):
        return pcs.normalized_dependency(name, spec, workspace_deps or {}, self.kept, self.crate, self.root)

    def test_workspace_inheritance_merges_features_and_drops_paths_outside_the_product(self):
        spec = self.normalize("meerkat", {"workspace": True, "features": ["b"]},
                              {"meerkat": {"version": "=0.9.6", "path": "crates/meerkat", "features": ["a"]}})
        self.assertEqual(spec, {"version": "=0.9.6", "features": ["a", "b"]})

    def test_a_product_crate_keeps_its_scratch_path(self):
        spec = self.normalize("lib", {"version": "=0.9.4", "path": "../lib"})
        self.assertEqual(spec, {"version": "=0.9.4", "path": "../lib"})

    def test_a_path_dependency_without_a_version_cannot_be_published(self):
        with self.assertRaises(pcs.UsageError):
            self.normalize("tool", {"path": "../../../crates/tool"})

    def test_an_undeclared_workspace_dependency_is_refused(self):
        with self.assertRaises(pcs.UsageError):
            self.normalize("missing", {"workspace": True})


class FloorSurface(unittest.TestCase):
    def metadata(self, *packages):
        return {"packages": [{"name": name, "targets": [{"kind": [kind]} for kind in kinds]} for name, kinds in packages]}

    def test_libraries_and_binaries_of_the_members_only(self):
        metadata = self.metadata(("app", ["bin", "test"]), ("lib", ["lib", "test"]), ("dep", ["lib"]))
        self.assertEqual(pcs.surface_flags(metadata, {"app", "lib"}), ["--lib", "--bins"])

    def test_no_bins_flag_without_a_binary(self):
        metadata = self.metadata(("lib", ["lib", "example"]))
        self.assertEqual(pcs.surface_flags(metadata, {"lib"}), ["--lib"])

    def test_nothing_to_check_is_a_usage_error(self):
        with self.assertRaises(pcs.UsageError):
            pcs.surface_flags(self.metadata(("only-tests", ["test"])), {"only-tests"})


class FloorResolveProblem(unittest.TestCase):
    def test_an_unmet_requirement_is_named(self):
        stderr = "error: failed to select a version for the requirement `meerkat = \"=0.9.6\"`\ncandidate versions found which didn't match: 0.9.5\n"
        self.assertEqual(pcs.resolve_problem(stderr), 'meerkat = "=0.9.6"')

    def test_an_unpublished_crate_is_named(self):
        stderr = ("    Updating crates.io index\n"
                  "error: no matching package named `meerkat-machine-codegen` found\n"
                  "location searched: crates.io index\n"
                  "required by package `toolkit-catalog v0.9.4 (/ws/toolkit-catalog)`\n")
        self.assertEqual(pcs.resolve_problem(stderr), "meerkat-machine-codegen is not on crates.io")

    def test_any_other_error_reports_cargos_first_error_line(self):
        stderr = "warning: x\nerror: failed to parse manifest\n\nCaused by:\n  bad\n"
        self.assertEqual(pcs.resolve_problem(stderr), "failed to parse manifest")


# A cargo stand-in for the floor stages: `metadata --no-deps` lists a Meta
# product (meta-extension-state, meerkat-meta) and a Core crate; `package`
# writes each selected crate's archive into CARGO_TARGET_DIR/package;
# `metadata` in the scratch workspace rewrites its lock and lists meerkat-core
# from crates.io (or fails as FLOOR_STUB_RESOLVE_ERROR says); `build` and
# `check` succeed. Every call is logged with its working directory.
# FLOOR_STUB_PAD (`crate=bytes`) adds that many incompressible bytes under the
# crate's tests/fixtures, so its archive is at least that large.
# `tree` prints FLOOR_STUB_TREE, or fails as FLOOR_STUB_TREE_ERROR says.
FLOOR_CARGO_STUB = r'''
import io, json, os, pathlib, sys, tarfile
args, cwd = sys.argv[1:], pathlib.Path.cwd()
with open(os.environ["FLOOR_STUB_LOG"], "a") as log:
    log.write(json.dumps({"args": args, "cwd": str(cwd), "parent": os.getppid()}) + "\n")
root = pathlib.Path(os.environ["FLOOR_STUB_ROOT"])
pad = dict(item.split("=") for item in os.environ.get("FLOOR_STUB_PAD", "").split(",") if item)
crates = {"meta-extension-state": root / "meta/crates/meta-extension-state",
          "meerkat-meta": root / "meta/crates/meerkat-meta", "meerkat-core": root / "crates/meerkat-core"}
for item in os.environ.get("FLOOR_STUB_EXTRA_MEMBERS", "").split(","):
    if item:
        crates[item.split("=")[0]] = root / item.split("=")[1]
def package(name, path, source=None, kinds=("lib",)):
    return {"id": f"{name} 0.8.31", "name": name, "version": "0.8.31", "source": source,
            "manifest_path": str(path / "Cargo.toml"), "targets": [{"kind": [kind]} for kind in kinds]}
if args[:2] == ["metadata", "--no-deps"]:
    packages = [package(name, path) for name, path in crates.items()]
    print(json.dumps({"packages": packages, "workspace_members": [p["id"] for p in packages]}))
elif args[:1] == ["tree"]:
    error = os.environ.get("FLOOR_STUB_TREE_ERROR")
    if error:
        print(error, file=sys.stderr)
        sys.exit(101)
    sys.stdout.write(os.environ.get("FLOOR_STUB_TREE", ""))
elif args[:3] == ["package", "--list", "-p"]:
    if args[3] == os.environ.get("GUARD_LIST_ERROR"):
        sys.exit("listing unavailable")
    print("src/lib.rs")
elif args[:1] == ["package"]:
    target = pathlib.Path(os.environ["CARGO_TARGET_DIR"]) / "package"
    target.mkdir(parents=True, exist_ok=True)
    for index, word in enumerate(args):
        if args[index - 1] == "-p":
            body = f"[package]\nname = \"{word}\"\nversion = \"0.8.31\"\n".encode()
            with tarfile.open(target / f"{word}-0.8.31.crate", "w:gz") as archive:
                info = tarfile.TarInfo(f"{word}-0.8.31/Cargo.toml")
                info.size = len(body)
                archive.addfile(info, io.BytesIO(body))
                if word in pad:
                    filler = os.urandom(int(pad[word]))
                    info = tarfile.TarInfo(f"{word}-0.8.31/tests/fixtures/recorded.bin")
                    info.size = len(filler)
                    archive.addfile(info, io.BytesIO(filler))
elif args[:1] == ["metadata"]:
    error = os.environ.get("FLOOR_STUB_RESOLVE_ERROR")
    if error:
        print(error, file=sys.stderr)
        sys.exit(101)
    (cwd / "Cargo.lock").write_text("# resolved by the stub\nmeerkat-core 0.8.31 registry\n")
    registry = "registry+https://github.com/rust-lang/crates.io-index"
    print(json.dumps({"packages": [
        package("meta-extension-state", cwd / "meta-extension-state-0.8.31"),
        package("meerkat-meta", cwd / "meerkat-meta-0.8.31", kinds=("lib", "bin")),
        package("meerkat-core", root / "registry/meerkat-core", source=registry)]}))
elif args[:1] in (["build"], ["check"]):
    if "FLOOR_STUB_UNITS" in os.environ:
        out = pathlib.Path(os.environ["CARGO_TARGET_DIR"]) / "cargo-timings"
        out.mkdir()
        (out / "cargo-timing.html").write_text("const UNIT_DATA = " + os.environ["FLOOR_STUB_UNITS"])
    sys.exit(int(os.environ.get("FLOOR_STUB_BUILD_RC", "0")))
else:
    print(f"floor cargo stub: unexpected command {args}", file=sys.stderr)
    sys.exit(2)
'''


class FloorFixture:
    """A repository with a Meta product and the cargo stand-in above (no
    network)."""

    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="floor-no-build-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.root = self.tmp / "repo"
        for relative, text in {
            "ci/products.json": json.dumps({"products": [
                {"name": "core", "root": ""},
                {"name": "meta", "root": "meta", "publish_order": ["meta-extension-state", "meerkat-meta"]}]}),
            ".cargo/config.toml": '[env]\nLIBSQLITE3_FLAGS = "-DSQLITE_ENABLE_FTS5"\n',
            "Cargo.lock": "# the repository lock, the seed\n",
            "meta/crates/meta-extension-state/Cargo.toml": "[package]\nname = \"meta-extension-state\"\n",
            "meta/crates/meerkat-meta/Cargo.toml": "[package]\nname = \"meerkat-meta\"\n",
            "crates/meerkat-core/Cargo.toml": "[package]\nname = \"meerkat-core\"\n",
        }.items():
            (self.root / relative).parent.mkdir(parents=True, exist_ok=True)
            (self.root / relative).write_text(text)
        stub = self.tmp / "cargo"
        stub.write_text(f"#!{sys.executable}\n" + FLOOR_CARGO_STUB)
        stub.chmod(0o755)
        self.log = self.tmp / "calls.jsonl"
        self.env = {"CARGO_BIN": str(stub), "FLOOR_STUB_LOG": str(self.log), "FLOOR_STUB_ROOT": str(self.root)}

    def files(self):
        return {path.relative_to(self.tmp): (path.stat().st_mtime_ns, path.read_bytes())
                for path in sorted(self.tmp.rglob("*")) if path.is_file() and path != self.log}

    def run_floor(self, name, *, resolve_only, resolve_error=None, pad="", mode="release"):
        out = self.tmp / name
        env = dict(self.env, FLOOR_STUB_RESOLVE_ERROR=resolve_error or "", FLOOR_STUB_PAD=pad)
        with unittest.mock.patch.dict(os.environ, env), \
                contextlib.redirect_stdout(io.StringIO()) as stdout:
            status = pcs.floor(self.root, "meta", out, mode, False, resolve_only=resolve_only)
        calls = [json.loads(line) for line in self.log.read_text().splitlines()]
        self.log.write_text("")
        return status, json.loads((out / "floor.json").read_text()), calls, stdout.getvalue(), out


class FloorNoBuild(FloorFixture, unittest.TestCase):
    """`floor --no-build` packages, unpacks and resolves, records the
    resolved lock's digest, builds nothing, publishes nothing and writes only
    under --out (a cargo stand-in, no network)."""

    def test_no_build_resolves_records_the_lock_and_builds_nothing(self):
        status, report, calls, stdout, out = self.run_floor("out", resolve_only=True)
        self.assertEqual(status, 0)
        self.assertEqual((report["stage"], report["problems"]), ("resolve", []))
        self.assertEqual(report["registry_dependencies"], ["meerkat-core 0.8.31"])
        lock = (out / "ws" / "Cargo.lock").read_bytes()
        self.assertTrue(lock.startswith(b"# resolved by the stub"))
        self.assertEqual(report["lock_sha256"], hashlib.sha256(lock).hexdigest())
        self.assertEqual([call["args"][0] for call in calls], ["metadata", "package", "metadata"])
        self.assertIn("--no-verify", calls[1]["args"])
        self.assertFalse([call for call in calls
                          if {"build", "check", "publish", "install", "login", "yank", "owner"} & set(call["args"])])
        self.assertIn("resolution only, nothing built", stdout)

    def test_no_build_writes_nothing_outside_its_output_dir(self):
        before = self.files()
        self.run_floor("out", resolve_only=True)
        after = self.files()
        written = {path for path in after if path.parts[0] == "out"}
        self.assertTrue(written)
        self.assertEqual({path: value for path, value in after.items() if path not in written}, before)

    def test_a_full_floor_resolves_to_the_same_lock_and_then_builds(self):
        _, resolved, _, _, _ = self.run_floor("resolve", resolve_only=True)
        status, built, calls, stdout, _ = self.run_floor("build", resolve_only=False)
        self.assertEqual(status, 0)
        self.assertEqual((built["stage"], built["problems"]), ("build", []))
        self.assertEqual(built["lock_sha256"], resolved["lock_sha256"])
        self.assertEqual([c["args"] for c in calls if c["args"][0] == "build"],
                         [["build", "--workspace", "--lib", "--bins", "--timings"]])
        self.assertIn("releasable against published dependencies", stdout)

    def test_pr_floor_still_checks_without_timings(self):
        status, _, calls, stdout, _ = self.run_floor("out", resolve_only=False, mode="pr")
        self.assertEqual(status, 0)
        self.assertEqual(calls[-1]["args"], ["check", "--workspace", "--lib", "--bins"])
        self.assertNotIn("floor cargo", stdout)

    def test_missing_timings_preserve_a_build_failure(self):
        self.env["FLOOR_STUB_BUILD_RC"] = "101"
        status, report, _, stdout, _ = self.run_floor("out", resolve_only=False)
        self.assertEqual((status, report["stage"]), (1, "build"))
        self.assertIn("floor cargo timings unavailable", stdout)
        self.assertTrue(report["problems"])

    def test_cpu_seconds_are_for_the_build_children_and_can_exceed_wall_time(self):
        # A concurrent build can consume more CPU seconds than elapsed seconds.
        before = (5.0, 10.0, 2.0)
        after = (9.0, 16.0, 3.0)
        with unittest.mock.patch.object(pcs, "floor_build_clock", side_effect=[before, after]):
            status, built, calls, stdout, _ = self.run_floor("build", resolve_only=False)
        self.assertEqual(status, 0)
        self.assertEqual(sum(call["args"][0] == "build" for call in calls), 1)
        marker = "floor cargo process (seconds) "
        row, = [json.loads(line[len(marker):]) for line in stdout.splitlines() if line.startswith(marker)]
        self.assertEqual(row, {"elapsed": 4, "children_user": 6, "children_system": 1})
        self.assertNotIn("children_user", built)

    def test_clock_is_unused_for_resolution_and_pr_checks(self):
        with unittest.mock.patch.object(pcs, "floor_build_clock") as clock:
            self.run_floor("resolve", resolve_only=True)
            self.run_floor("check", resolve_only=False, mode="pr")
            clock.assert_not_called()

    def test_missing_or_regressing_counters_do_not_invent_a_duration(self):
        with unittest.mock.patch.object(pcs.os, "times", side_effect=OSError):
            self.assertIsNone(pcs.floor_build_clock())
        start = (5, 10, 2)
        for i, end in enumerate((None, (4, 10, 2), (7, 9, 3), (7, 10, 1))):
            with unittest.mock.patch.object(pcs, "floor_build_clock", side_effect=[start, end]):
                rc, _, _, stdout, _ = self.run_floor(f"out{i}", resolve_only=False)
            self.assertEqual(rc, 0)
            self.assertNotIn("floor cargo process (seconds)", stdout)

    def test_failed_build_never_reports_completed_process_times(self):
        self.env["FLOOR_STUB_BUILD_RC"] = "101"
        with unittest.mock.patch.object(pcs, "floor_build_clock", return_value=(1, 2, 3)):
            status, report, _, stdout, _ = self.run_floor("failed", resolve_only=False)
        self.assertEqual(status, 1)
        self.assertTrue(report["problems"])
        self.assertNotIn("floor cargo process (seconds)", stdout)

    def test_only_a_successful_build_prints_the_resolution_and_unit_selection(self):
        unit = {"name": "meerkat-meta", "version": "1", "target": "", "duration": 2, "features": ["x"]}
        self.env["FLOOR_STUB_UNITS"] = json.dumps([unit])
        status, built, _, stdout, _ = self.run_floor("built", resolve_only=False)
        self.assertEqual(status, 0)
        marker = "floor cargo inputs "
        inputs, = [json.loads(line[len(marker):]) for line in stdout.splitlines() if line.startswith(marker)]
        self.assertEqual(inputs, {
            "resolved_lock_sha256": built["lock_sha256"], "unit_count": 1,
            "unit_selection_sha256": hashlib.sha256(b'[["meerkat-meta","1","",["x"]]]').hexdigest(),
        })
        self.assertNotIn("unit_selection_sha256", built)
        self.env["FLOOR_STUB_BUILD_RC"] = "101"
        status, _, _, stdout, _ = self.run_floor("failed", resolve_only=False)
        self.assertEqual(status, 1)
        self.assertNotIn(marker, stdout)
        self.assertIn("floor cargo unit (seconds)", stdout)

    def test_unit_selection_ignores_schedule_but_keeps_feature_variants_and_counts(self):
        lib = {"name": "a", "version": "1", "target": "", "features": ["x", "y"]}
        other = dict(lib, features=[])
        digest = pcs.floor_unit_selection([lib, other])
        self.assertIsNotNone(digest)
        self.assertEqual(digest, pcs.floor_unit_selection([other, dict(lib, features=["y", "x"], start=42)]))
        for changed in (dict(lib, name="b"), dict(lib, version="2"), dict(lib, target="bin"),
                        dict(lib, features=["x"])):
            self.assertNotEqual(digest, pcs.floor_unit_selection([changed, other]))
        self.assertNotEqual(digest, pcs.floor_unit_selection([lib, other, other]))
        for bad in ([], [None], [lib, {}], [dict(lib, features="x")], [dict(lib, features=[None])]):
            self.assertIsNone(pcs.floor_unit_selection(bad))

    def test_incomplete_feature_data_keeps_lock_and_existing_unit_timing(self):
        path = self.tmp / "cargo-timings" / "cargo-timing.html"
        path.parent.mkdir()
        units = [{"name": "meerkat-meta", "version": "1", "target": "", "duration": 90}]
        path.write_text("const UNIT_DATA = " + json.dumps(units))
        with contextlib.redirect_stdout(io.StringIO()) as stdout:
            pcs.report_floor_timings(self.tmp, {"meerkat-meta"}, resolved_lock_sha256="a" * 64)
        inputs, timing = stdout.getvalue().splitlines()
        self.assertEqual(json.loads(inputs.removeprefix("floor cargo inputs ")), {
            "resolved_lock_sha256": "a" * 64, "unit_count": 1, "unit_selection_sha256": None,
        })
        self.assertEqual(json.loads(timing.removeprefix("floor cargo unit (seconds) "))["duration"], 90)

    def test_timings_keep_repeated_units_and_slow_dependencies(self):
        path = self.tmp / "cargo-timings" / "cargo-timing.html"
        path.parent.mkdir()
        units = [
            {"name": "meerkat-meta", "target": "", "duration": 90, "start": 1},
            {"name": "meerkat-meta", "target": "bin", "duration": 2, "start": 91},
            {"name": "slow", "duration": 30},
            {"name": "fast", "duration": 1},
        ]
        path.write_text("<script>const UNIT_DATA = " + json.dumps(units) + ";</script>")
        with contextlib.redirect_stdout(io.StringIO()) as stdout:
            pcs.report_floor_timings(self.tmp, {"meerkat-meta"})
        rows = [json.loads(line.removeprefix("floor cargo unit (seconds) ")) for line in stdout.getvalue().splitlines()]
        self.assertEqual([(row["name"], row["duration"]) for row in rows],
                         [("meerkat-meta", 90), ("meerkat-meta", 2), ("slow", 30)])
        for malformed in ("", "const UNIT_DATA = [", "const UNIT_DATA = [{}]"):
            path.write_text(malformed)
            with contextlib.redirect_stdout(io.StringIO()) as stdout:
                pcs.report_floor_timings(self.tmp, {"meerkat-meta"})
            self.assertIn("floor cargo timings unavailable", stdout.getvalue())

    def test_floor_cpu_samples_are_host_wide_and_bounded_to_the_unit(self):
        path = self.tmp / "cargo-timings" / "cargo-timing.html"
        path.parent.mkdir()
        unit = {"name": "meerkat-meta", "start": 2, "duration": 31}
        for samples, expected in [
            ([[1, 75], [2, 25], [3, 50], [33, 100]], {"samples": 2, "mean_pct": 37.5}),
            ([[1, 75]], None), ([], None), (None, None), (["bad"], None),
            ([[2, 101]], None), ([[2, True]], None),
        ]:
            with self.subTest(samples=samples), contextlib.redirect_stdout(io.StringIO()) as stdout:
                path.write_text("<td>4 (jobs=4 ncpu=4)</td>const UNIT_DATA = " + json.dumps([unit])
                                + "; const CPU_USAGE = " + json.dumps(samples) + ";")
                pcs.report_floor_timings(self.tmp, {"meerkat-meta"})
                row = json.loads(stdout.getvalue().removeprefix("floor cargo unit (seconds) "))
                self.assertEqual(row["name"], "meerkat-meta")
                self.assertEqual(row.get("host_cpu"), expected)
                self.assertEqual((row["jobs"], row["ncpu"]), (4, 4))

    def test_no_build_names_a_declaration_crates_io_cannot_resolve(self):
        error = "error: failed to select a version for the requirement `meerkat-core = \"=0.8.31\"`"
        status, report, calls, _, _ = self.run_floor("out", resolve_only=True, resolve_error=error)
        self.assertEqual(status, 1)
        self.assertEqual(report["stage"], "resolve")
        self.assertIn('meerkat-core = "=0.8.31"', report["problems"][0])
        self.assertNotIn("lock_sha256", report)
        self.assertEqual([call["args"][0] for call in calls], ["metadata", "package", "metadata"])


class FloorNeeds(FloorFixture, unittest.TestCase):
    """`floor-needs` reads, from cargo's dependency tree of a checkout, the
    in-repo crates outside a product that the product's crates depend on: the
    crates its floor check resolves from crates.io, before any is published
    (a cargo stand-in, no network)."""

    # What `cargo tree --prefix none` prints for two root packages: a line a
    # package, `(*)` on a repeated subtree, a blank line between the roots.
    TREE = (
        "meta-extension-state v0.8.31 (/repo/meta/crates/meta-extension-state)\n"
        "serde v1.0.0\n"
        "\n"
        "meerkat-meta v0.8.31 (/repo/meta/crates/meerkat-meta)\n"
        "meerkat-core v0.8.31 (/repo/crates/meerkat-core)\n"
        "serde v1.0.0 (*)\n"
        "meerkat-mob v0.8.31 (/repo/crates/meerkat-mob)\n"
        "meerkat-core v0.8.31 (/repo/crates/meerkat-core) (*)\n"
        "meta-extension-state v0.8.31 (/repo/meta/crates/meta-extension-state) (*)\n"
    )
    # Members the tree above does not name: a Core crate Meta does not depend
    # on and another product's crate.
    MEMBERS = "meerkat-mob=crates/meerkat-mob,rkat=crates/meerkat-cli,meerkat-connect=connect/crates/meerkat-connect"

    def run_needs(self, *extra, tree=TREE, error=""):
        env = dict(self.env, FLOOR_STUB_TREE=tree, FLOOR_STUB_TREE_ERROR=error, FLOOR_STUB_EXTRA_MEMBERS=self.MEMBERS)
        with unittest.mock.patch.dict(os.environ, env), \
                contextlib.redirect_stdout(io.StringIO()) as stdout, \
                contextlib.redirect_stderr(io.StringIO()) as stderr:
            status = pcs.main(["floor-needs", "--product", "meta", "--root", str(self.root), *extra])
        calls = [json.loads(line) for line in self.log.read_text().splitlines()]
        self.log.write_text("")
        return status, stdout.getvalue(), stderr.getvalue(), calls

    def report(self, *crates):
        path = self.tmp / "floor.json"
        path.write_text(json.dumps({"stage": "build", "registry_dependencies": [f"{name} 0.8.31" for name in crates]}))
        return str(path)

    def test_the_tree_names_the_in_repo_crates_outside_the_product(self):
        status, stdout, stderr, calls = self.run_needs()
        self.assertEqual((status, stderr), (0, ""))
        # Not serde (no crate of this repository), not Meta's own crates, not
        # the members the tree does not name.
        self.assertEqual(stdout, "meerkat-core\nmeerkat-mob\n")
        self.assertEqual([call["args"][0] for call in calls], ["metadata", "tree"])
        # Asked the way a floor check resolves: the publishing crates as
        # roots, every feature, every target, development dependencies too.
        self.assertEqual(calls[1]["args"],
                         ["tree", "--locked", "--all-features", "--target", "all", "--edges", "normal,build,dev",
                          "--prefix", "none", "-p", "meta-extension-state", "-p", "meerkat-meta"])
        self.assertEqual({call["cwd"] for call in calls}, {str(self.root)})

    def test_a_product_without_a_publish_order_asks_for_all_its_crates(self):
        products = self.root / "ci/products.json"
        for order, roots in ((["meerkat-meta"], ["meerkat-meta"]), (None, ["meta-extension-state", "meerkat-meta"])):
            with self.subTest(publish_order=order):
                meta = {"name": "meta", "root": "meta", **({"publish_order": order} if order else {})}
                products.write_text(json.dumps({"products": [{"name": "core", "root": ""}, meta]}))
                status, _, _, calls = self.run_needs()
                self.assertEqual(status, 0)
                self.assertEqual(calls[1]["args"][9:], [word for name in roots for word in ("-p", name)])

    def test_a_tree_cargo_cannot_print_is_a_usage_error(self):
        error = "error: the lock file Cargo.lock needs to be updated but --locked was passed to prevent this"
        status, stdout, stderr, _ = self.run_needs(error=error)
        self.assertEqual((status, stdout), (2, ""))
        self.assertIn("the lock file Cargo.lock needs to be updated", stderr)

    def test_a_tree_without_an_in_repo_dependency_is_a_usage_error(self):
        tree = "meta-extension-state v0.8.31 (/repo/x)\n\nmeerkat-meta v0.8.31 (/repo/y)\nserde v1.0.0\n"
        status, stdout, stderr, _ = self.run_needs(tree=tree)
        self.assertEqual((status, stdout), (2, ""))
        self.assertIn("names no in-repo crate outside meta/", stderr)

    def test_the_verdict_passes_when_the_resolution_lists_the_same_crates(self):
        status, stdout, stderr, _ = self.run_needs("--covers-report", self.report("meerkat-mob", "meerkat-core"))
        self.assertEqual((status, stderr), (0, ""))
        self.assertEqual(stdout, "meta: the dependency tree names the 2 crates the floor resolution lists\n")

    def test_the_verdict_passes_and_says_so_when_only_the_tree_names_a_crate(self):
        """The record is the default-feature resolution: it leaves out a
        product crate's own optional dependency that no default feature
        enables. The lock holds that crate, so the tree is right to name it."""
        status, stdout, stderr, _ = self.run_needs("--covers-report", self.report("meerkat-core"))
        self.assertEqual((status, stderr), (0, ""))
        self.assertEqual(stdout.splitlines(), [
            "meta: the dependency tree names the 1 crates the floor resolution lists, and 1 it does not list",
            "  only the dependency tree names: meerkat-mob"])

    def test_the_verdict_fails_when_the_resolution_lists_a_crate_the_tree_does_not_name(self):
        """A wait that reads the tree did not read that crate (a dependency's
        optional dependency that only a weak dependency feature refers to)."""
        status, stdout, _, _ = self.run_needs("--covers-report", self.report("meerkat-core", "meerkat-mob", "rkat"))
        self.assertEqual(status, 1)
        self.assertEqual(stdout.splitlines(), [
            "meta: the floor resolution lists crates the dependency tree does not name",
            "  only the floor resolution lists: rkat"])

    def test_the_failing_verdict_names_both_differences(self):
        status, stdout, _, _ = self.run_needs("--covers-report", self.report("meerkat-core", "rkat"))
        self.assertEqual(status, 1)
        self.assertEqual(stdout.splitlines(), [
            "meta: the floor resolution lists crates the dependency tree does not name",
            "  only the floor resolution lists: rkat",
            "  only the dependency tree names: meerkat-mob"])

    def test_a_report_without_a_resolution_is_a_usage_error(self):
        path = self.tmp / "floor.json"
        path.write_text(json.dumps({"stage": "package", "problems": ["too large"]}))
        status, stdout, stderr, _ = self.run_needs("--covers-report", str(path))
        self.assertEqual((status, stdout), (2, ""))
        self.assertIn("cannot read the resolution", stderr)


def crate_archive(directory, crate, files, version="0.9.12", compresslevel=9):
    """A crate file as `cargo package` writes it: gzip, every member under
    `<crate>-<version>/`."""
    path = directory / f"{crate}-{version}.crate"
    with tarfile.open(path, "w:gz", compresslevel=compresslevel) as archive:
        for name, body in files.items():
            info = tarfile.TarInfo(f"{crate}-{version}/{name}")
            info.size = len(body)
            archive.addfile(info, io.BytesIO(body))
    return path


class PackageSize(unittest.TestCase):
    """A crate file crates.io would refuse for its size fails before any
    publication, and the failure says what weighs most."""

    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="package-size-"))
        self.addCleanup(shutil.rmtree, self.tmp)

    def test_the_limit_is_the_registrys_and_the_allowed_maximum_leaves_room(self):
        self.assertEqual(pcs.REGISTRY_MAX_CRATE_BYTES, 10_485_760)
        self.assertEqual(pcs.REGISTRY_MAX_CRATE_BYTES, 10 * 1024 * 1024)
        self.assertEqual(pcs.ALLOWED_MAX_CRATE_BYTES, 9_961_472)
        self.assertEqual(pcs.ALLOWED_MAX_CRATE_BYTES, 19 * 512 * 1024)
        self.assertLess(pcs.ALLOWED_MAX_CRATE_BYTES, pcs.REGISTRY_MAX_CRATE_BYTES)

    def test_a_crate_file_at_the_allowed_maximum_passes_and_one_byte_above_fails(self):
        archive = crate_archive(self.tmp, "demo", {"src/lib.rs": os.urandom(2048)})
        size = archive.stat().st_size
        with unittest.mock.patch.object(pcs, "ALLOWED_MAX_CRATE_BYTES", size):
            self.assertEqual(pcs.package_size_problems({"demo": archive}), [])
        with unittest.mock.patch.object(pcs, "ALLOWED_MAX_CRATE_BYTES", size - 1):
            problems = pcs.package_size_problems({"demo": archive})
        self.assertTrue(problems[0].startswith(f"demo: demo-0.9.12.crate is {size} bytes, 1 above the allowed maximum of {size - 1} bytes"),
                        problems[0])

    def test_the_real_limits_pass_a_crate_file_of_the_allowed_size_and_fail_a_larger_one(self):
        at_most = self.tmp / "fits-0.9.12.crate"
        with at_most.open("wb") as handle:
            handle.truncate(pcs.ALLOWED_MAX_CRATE_BYTES)
        self.assertEqual(pcs.package_size_problems({"fits": at_most}), [])
        # 10 MiB of incompressible fixture: the archive is larger than that.
        heavy = crate_archive(self.tmp, "heavy", {"tests/fixtures/recorded.bin": os.urandom(10 * 1024 * 1024),
                                                 "src/lib.rs": b"pub fn f() {}\n"}, compresslevel=1)
        size = heavy.stat().st_size
        self.assertGreater(size, pcs.REGISTRY_MAX_CRATE_BYTES)
        problems = pcs.package_size_problems({"fits": at_most, "heavy": heavy})
        self.assertIn(f"heavy: heavy-0.9.12.crate is {size} bytes", problems[0])
        self.assertIn("above the allowed maximum of 9961472 bytes (9.5 MiB)", problems[0])
        self.assertIn("crates.io refuses a crate file above 10485760 bytes (10 MiB)", problems[0])
        self.assertEqual(problems[1].split()[0], "tests/")
        self.assertFalse([line for line in problems if line.startswith("fits")])

    def test_the_failure_names_the_heaviest_top_level_entries_first(self):
        files = {
            "Cargo.toml": b"[package]\nname = \"demo\"\n",
            "src/lib.rs": os.urandom(3000),
            "src/bin/tool.rs": os.urandom(500),
            "tests/fixtures/recorded.bin": os.urandom(6000),
            "tests/suite.rs": b"x" * 100,
            # Large on disk, small in the archive: ranked by what it costs there.
            "console-dist/app.js": b"a" * 50_000,
        }
        archive = crate_archive(self.tmp, "demo", files)
        with unittest.mock.patch.object(pcs, "ALLOWED_MAX_CRATE_BYTES", 1):
            headline, *entries = pcs.package_size_problems({"demo": archive})
        self.assertIn("demo: demo-0.9.12.crate", headline)
        self.assertEqual([line.split()[0] for line in entries], ["tests/", "src/", "console-dist/", "Cargo.toml"])
        self.assertIn("6100 unpacked", entries[0])
        self.assertIn("3500 unpacked", entries[1])
        self.assertIn("50000 unpacked", entries[2])
        self.assertEqual(pcs.largest_entries(archive)[0][:2], ("tests/", 6100))

    def test_only_the_heaviest_entries_are_listed(self):
        files = {f"dir{index:02}/file.bin": os.urandom(100 + index) for index in range(pcs.LARGEST_ENTRIES_SHOWN + 4)}
        entries = pcs.largest_entries(crate_archive(self.tmp, "demo", files))
        self.assertEqual(len(entries), pcs.LARGEST_ENTRIES_SHOWN)
        self.assertEqual(entries[0][0], f"dir{pcs.LARGEST_ENTRIES_SHOWN + 3:02}/")

    def test_each_crate_has_exactly_one_archive(self):
        crate_archive(self.tmp, "demo", {"Cargo.toml": b""})
        crate_archive(self.tmp, "demo-extra", {"Cargo.toml": b""})
        self.assertEqual(pcs.packaged_archives(self.tmp, ["demo"]), {"demo": self.tmp / "demo-0.9.12.crate"})
        with self.assertRaises(pcs.UsageError):
            pcs.packaged_archives(self.tmp, ["demo", "missing"])
        crate_archive(self.tmp, "demo", {"Cargo.toml": b""}, version="0.9.13")
        with self.assertRaises(pcs.UsageError):
            pcs.packaged_archives(self.tmp, ["demo"])

    def test_a_census_that_packages_an_oversized_crate_fails(self):
        too_large = pcs.OversizedPackage(["demo: demo-0.9.12.crate is 2 bytes, 1 above the allowed maximum"])
        with unittest.mock.patch.object(pcs, "release_crates", return_value=["demo"]), \
                unittest.mock.patch.object(pcs, "census", side_effect=too_large), \
                contextlib.redirect_stderr(io.StringIO()) as stderr:
            self.assertEqual(pcs.main(["census", "--out", str(self.tmp / "census")]), 1)
        self.assertIn("FAIL demo: demo-0.9.12.crate is 2 bytes", stderr.getvalue())


class PackageSizeCommand(unittest.TestCase):
    """`package-size` weighs the archives another step packaged: every crate
    the product publishes, and nothing for a product that publishes none."""

    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="package-size-command-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.root = self.tmp / "repo"
        (self.root / "ci").mkdir(parents=True)
        (self.root / "ci" / "products.json").write_text(json.dumps({"products": [
            {"name": "core", "root": "", "publish_order": "scripts/release-rust-crates.sh"},
            {"name": "meta", "root": "meta", "publish_order": ["meta-extension-state", "meerkat-meta"]},
            {"name": "connect", "root": "connect", "publish_order": []}]}))
        self.packages = self.tmp / "target" / "package"
        self.packages.mkdir(parents=True)

    def run_command(self, product, directory=None):
        with contextlib.redirect_stdout(io.StringIO()) as stdout, contextlib.redirect_stderr(io.StringIO()) as stderr:
            status = pcs.package_size(self.root, product, directory or self.packages)
        return status, stdout.getvalue(), stderr.getvalue()

    def test_every_published_crate_within_the_allowed_size_passes(self):
        small = crate_archive(self.packages, "meta-extension-state", {"src/lib.rs": b"pub fn f() {}\n"})
        large = crate_archive(self.packages, "meerkat-meta", {"src/lib.rs": os.urandom(4096)})
        status, stdout, stderr = self.run_command("meta")
        self.assertEqual((status, stderr), (0, ""))
        self.assertIn(f"{small.stat().st_size} bytes", stdout)
        self.assertIn(f"{large.stat().st_size} bytes", stdout)

    def test_an_oversized_crate_fails_and_is_named(self):
        crate_archive(self.packages, "meta-extension-state", {"src/lib.rs": b"pub fn f() {}\n"})
        large = crate_archive(self.packages, "meerkat-meta", {"src/lib.rs": b"pub fn f() {}\n",
                                                             "tests/fixtures/recorded.bin": os.urandom(4096)})
        with unittest.mock.patch.object(pcs, "ALLOWED_MAX_CRATE_BYTES", 2000):
            status, _, stderr = self.run_command("meta")
        self.assertEqual(status, 1)
        self.assertIn(f"FAIL meerkat-meta: meerkat-meta-0.9.12.crate is {large.stat().st_size} bytes", stderr)
        self.assertIn("tests/", stderr)
        self.assertNotIn("FAIL meta-extension-state", stderr)

    def test_a_missing_archive_is_not_a_pass(self):
        crate_archive(self.packages, "meta-extension-state", {"src/lib.rs": b""})
        with self.assertRaises(pcs.UsageError):
            self.run_command("meta")
        with unittest.mock.patch.object(pcs, "ROOT", self.root), contextlib.redirect_stderr(io.StringIO()) as stderr:
            status = pcs.main(["package-size", "--product", "meta", "--package-dir", str(self.packages)])
        self.assertEqual(status, 2)
        self.assertIn("expected one archive for meerkat-meta", stderr.getvalue())

    def test_a_product_that_publishes_no_crate_has_nothing_to_weigh(self):
        status, stdout, _ = self.run_command("connect", self.tmp / "never-packaged")
        self.assertEqual(status, 0)
        self.assertIn("connect publishes no crate", stdout)


class FloorPackageSize(FloorFixture, unittest.TestCase):
    """The floor check weighs the crates it packages, before it unpacks,
    resolves or builds anything."""

    def test_an_oversized_package_fails_the_floor_before_resolution(self):
        with unittest.mock.patch.object(pcs, "ALLOWED_MAX_CRATE_BYTES", 2000):
            status, report, calls, stdout, out = self.run_floor("out", resolve_only=False, pad="meerkat-meta=4096")
        self.assertEqual(status, 1)
        self.assertEqual(report["stage"], "package")
        size = (out / "target" / "package" / "meerkat-meta-0.8.31.crate").stat().st_size
        self.assertTrue(report["problems"][0].startswith(f"meerkat-meta: meerkat-meta-0.8.31.crate is {size} bytes"),
                        report["problems"][0])
        self.assertEqual(report["problems"][1].split()[0], "tests/")
        self.assertEqual([call["args"][0] for call in calls], ["metadata", "package"])
        self.assertFalse((out / "ws").exists())
        self.assertIn("not releasable (package)", stdout)
        self.assertIn("meerkat-meta: meerkat-meta-0.8.31.crate", stdout)

    def test_the_floor_report_records_the_packaged_sizes(self):
        status, report, _, _, out = self.run_floor("out", resolve_only=True, pad="meerkat-meta=4096")
        self.assertEqual(status, 0)
        packages = out / "target" / "package"
        self.assertEqual(report["package_bytes"], {
            "meta-extension-state": (packages / "meta-extension-state-0.8.31.crate").stat().st_size,
            "meerkat-meta": (packages / "meerkat-meta-0.8.31.crate").stat().st_size})
        self.assertGreater(report["package_bytes"]["meerkat-meta"], 4096)


class PullRequestLaneWeighsThePackages(unittest.TestCase):
    """ci.yml's published-floor job: its floor step is advisory on a pull
    request, so the size check is a step of its own that is not, over the
    archives the floor step packaged."""

    def job(self):
        text = (SCRIPT.parent.parent / ".github" / "workflows" / "ci.yml").read_text()
        body = text.split("\n  published-floor:\n", 1)[1]
        end = [index for index, line in enumerate(body.splitlines()) if line.startswith("  ") and not line.startswith("   ")]
        return "\n".join(body.splitlines()[: end[0]] if end else body.splitlines())

    def steps(self):
        return ("\n" + self.job()).split("\n      - ")[1:]

    def test_a_required_step_weighs_what_the_floor_step_packaged(self):
        steps = self.steps()
        floor = [index for index, step in enumerate(steps) if "published_crates_standalone.py floor " in step]
        size = [index for index, step in enumerate(steps) if "published_crates_standalone.py package-size " in step]
        self.assertEqual((len(floor), len(size)), (1, 1))
        self.assertGreater(size[0], floor[0])
        self.assertIn('--out "${RUNNER_TEMP}/floor-${PRODUCT}"', steps[floor[0]])
        self.assertIn('package-size --product "${PRODUCT}" --package-dir "${RUNNER_TEMP}/floor-${PRODUCT}/target/package"',
                      steps[size[0]])
        self.assertIn("continue-on-error:", steps[floor[0]])
        self.assertNotIn("continue-on-error", steps[size[0]])
        self.assertNotIn("\n        if:", steps[size[0]])
        self.assertEqual(self.job().count("cargo package"), 0)


class Guard(FloorFixture, unittest.TestCase):
    # Release order differs from both metadata order and lexical order.
    CRATES = ["meerkat-meta", "meta-extension-state", "meerkat-core"]

    def setUp(self):
        super().setUp()
        (self.root / pcs.MANIFEST).write_text("")
        for path, source in {
            "meta/crates/meerkat-meta": '#[path = "../../outside.rs"] mod outside;',
            "meta/crates/meta-extension-state": "pub fn local() {}",
            "crates/meerkat-core": "fn repo_root() {}",
        }.items():
            (self.root / path / "src").mkdir()
            (self.root / path / "src/lib.rs").write_text(source)

    def run_guard(self, cpus, error=""):
        self.log.write_text("")
        # Spawned workers need to import the script even under python -m unittest.
        with (
            unittest.mock.patch.object(sys, "path", [str(SCRIPT.parent), *sys.path]),
            unittest.mock.patch.dict(os.environ, self.env, GUARD_LIST_ERROR=error),
            unittest.mock.patch.object(os, "cpu_count", return_value=cpus),
            unittest.mock.patch.object(pcs, "ROOT", self.root),
            unittest.mock.patch.object(pcs, "release_crates", return_value=self.CRATES),
            contextlib.redirect_stdout(io.StringIO()) as stdout,
            contextlib.redirect_stderr(io.StringIO()) as stderr,
        ):
            status = pcs.main(["guard"])
        return status, stdout.getvalue(), stderr.getvalue()

    def test_serial_and_parallel_report_every_crate_in_release_order(self):
        for cpus in (1, 2):
            with self.subTest(cpus=cpus):
                status, stdout, stderr = self.run_guard(cpus)
                self.assertEqual(status, 1)
                self.assertEqual([line.split() for line in stdout.splitlines()], [
                    ["meerkat-meta", "FAIL"], ["meta-extension-state", "OK"], ["meerkat-core", "FAIL"],
                ])
                self.assertEqual(stderr.splitlines(), [
                    'FAIL meerkat-meta: src/lib.rs:1: path-escape: #[path = "../../outside.rs"]',
                    "FAIL meerkat-core: src/lib.rs:1: root-helper: fn repo_root(",
                ])
                calls = [json.loads(line) for line in self.log.read_text().splitlines()]
                listings = [c for c in calls if c["args"][:2] == ["package", "--list"]]
                self.assertCountEqual([c["args"][3] for c in listings], self.CRATES)
                parents = {c["parent"] for c in listings}
                if cpus == 1:
                    self.assertEqual(parents, {os.getpid()})
                else:
                    self.assertNotIn(os.getpid(), parents)
                    self.assertLessEqual(len(parents), cpus)

    def test_worker_listing_error_is_a_usage_error(self):
        status, _, stderr = self.run_guard(2, error="meta-extension-state")
        self.assertEqual(status, 2)
        self.assertIn("cargo package --list -p meta-extension-state failed:\nlisting unavailable", stderr)


class StripComments(unittest.TestCase):
    def test_comments_blanked_strings_kept_and_lines_preserved(self):
        src = (
            '//! #[path = "a.rs"] mod x;\n'
            'let s = "// not a comment"; /* block\n'
            ' #[path = "b.rs"] */ let c = \'"\';\n'
            'let r = r#"x // y "#; #[path = "c.rs"] mod y;\n'
        )
        out = pcs.strip_comments(src)
        self.assertEqual(out.count("\n"), src.count("\n"))
        self.assertNotIn('#[path = "a.rs"]', out)
        self.assertNotIn('#[path = "b.rs"]', out)
        self.assertIn('"// not a comment"', out)
        self.assertIn('r#"x // y "#', out)
        self.assertIn('#[path = "c.rs"]', out)

    def test_nested_block_comment(self):
        out = pcs.strip_comments("a /* x /* y */ z */ b")
        self.assertEqual(out.split(), ["a", "b"])


class ScanSource(unittest.TestCase):
    PACKAGED = {"src/lib.rs", "src/help.rs", "embedded/skill.md", "tests/support/mod.rs", "tests/a.rs"}

    def scan(self, relative, text):
        return pcs.scan_source(self.PACKAGED, relative, pcs.strip_comments(text))

    def test_include_of_a_packaged_file_is_clean(self):
        self.assertEqual(self.scan("src/help.rs", 'include_str!("../embedded/skill.md")'), [])

    def test_include_leaving_the_package_is_an_escape(self):
        self.assertEqual(kinds(self.scan("src/help.rs", 'include_str!("../../docs/x.md")')), ["include-escape"])

    def test_include_of_an_unpackaged_file_inside_the_root_is_an_escape(self):
        self.assertEqual(kinds(self.scan("src/help.rs", 'include_bytes!("../tests/fixtures/x.bin")')), ["include-escape"])

    def test_include_from_manifest_dir(self):
        ok = 'include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/embedded/skill.md"))'
        bad = 'include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../x.md"))'
        self.assertEqual(kinds(self.scan("src/lib.rs", ok)), [])
        self.assertEqual(kinds(self.scan("src/lib.rs", bad)), ["include-escape"])

    def test_path_attribute(self):
        self.assertEqual(self.scan("tests/a.rs", '#[path = "support/mod.rs"] mod support;'), [])
        self.assertEqual(
            kinds(self.scan("tests/a.rs", '#[path = "../../../tests/fixtures/live/support.rs"] mod s;')),
            ["path-escape"],
        )

    def test_path_attribute_in_a_doc_comment_is_not_a_finding(self):
        self.assertEqual(self.scan("tests/a.rs", '//! declare `#[path = "../../x.rs"] mod x;`\n'), [])

    def test_manifest_dir_walked_up(self):
        parent = 'let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();'
        dotdot = 'let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("../other/src/x.rs");'
        own = 'let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/handles");'
        self.assertEqual(kinds(self.scan("tests/a.rs", parent)), ["manifest-dir-walk"])
        self.assertEqual(kinds(self.scan("tests/a.rs", dotdot)), ["manifest-dir-walk"])
        self.assertEqual(self.scan("tests/a.rs", own), [])

    def test_manifest_dir_statement_ends_at_semicolon(self):
        text = 'let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");\nlet up = own.parent();'
        self.assertEqual(self.scan("tests/a.rs", text), [])

    def test_manifest_dir_joined_with_a_constant_walks_where_the_constant_does(self):
        use = 'fn t() { let f = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE); }\n'
        up = 'const FIXTURE: &str =\n    "../../crates/other/tests/fixtures/x.json";\n' + use
        own = 'const FIXTURE: &str = "tests/fixtures/x.json";\n' + use
        unused = 'const OTHER: &str = "../../x.json";\n' + use
        self.assertEqual(kinds(self.scan("src/lib.rs", up)), ["manifest-dir-walk"])
        self.assertEqual(self.scan("src/lib.rs", own), [])
        self.assertEqual(self.scan("src/lib.rs", unused), [])

    def test_root_helper_and_skip_when_missing(self):
        self.assertEqual(kinds(self.scan("tests/a.rs", "fn workspace_root() -> PathBuf { todo!() }")), ["root-helper"])
        self.assertEqual(
            kinds(self.scan("tests/a.rs", 'eprintln!("Skipping: rkat binary not found (build it)");')),
            ["skip-when-missing"],
        )
        self.assertEqual(self.scan("tests/a.rs", 'eprintln!("Skipping: Nushell not installed");'), [])


    def test_code_the_package_compiles_out_is_not_scanned(self):
        walk = 'let r = Path::new(env!("CARGO_MANIFEST_DIR")).join("../other/fixtures");'
        text = (
            '#[cfg(not(target_arch = "wasm32"))]\n'
            '#[cfg(feature = "workspace-tests")]\n'
            "fn stage() -> Result<PathBuf, Box<dyn Error>> {\n"
            "    let s = \"}\"; let c = '}'; let raw = r#\"}\"#;\n"
            f"    {walk}\n"
            "}\n"
            '#[cfg(all(test, feature = "workspace-tests"))]\n'
            "#[tokio::test]\n"
            f"async fn gated_test() {{ {walk} }}\n"
            '#[cfg(any(feature = "workspace-tests", all(unix, feature = "workspace-tests")))]\n'
            f"mod gated {{ fn up() {{ {walk} }} }}\n"
            '#[cfg(feature = "workspace-tests")]\n'
            "use other::{a, b};\n"
            f"fn kept() {{ {walk} }}\n"
        )
        findings = self.scan("src/lib.rs", text)
        self.assertEqual([(kind, line) for kind, line, _ in findings], [("manifest-dir-walk", 14)])

    def test_a_cfg_that_does_not_need_the_feature_keeps_the_code(self):
        walk = 'let r = Path::new(env!("CARGO_MANIFEST_DIR")).parent();'
        for cfg in (
            'not(feature = "workspace-tests")',
            'any(test, feature = "workspace-tests")',
            'feature = "workspace-tests-extra"',
            "test",
            'all(test, not(feature = "workspace-tests"))',
        ):
            with self.subTest(cfg=cfg):
                text = f"#[cfg({cfg})]\nfn f() {{ {walk} }}\n"
                self.assertEqual(kinds(self.scan("src/lib.rs", text)), ["manifest-dir-walk"])
        statement = f'fn f() {{\n    #[cfg(feature = "workspace-tests")]\n    {walk}\n}}\n'
        self.assertEqual(kinds(self.scan("src/lib.rs", statement)), ["manifest-dir-walk"])

    def test_a_file_its_leading_inner_attribute_compiles_out(self):
        walk = 'fn f() { let r = Path::new(env!("CARGO_MANIFEST_DIR")).parent(); }\n'
        gated = '#![allow(dead_code)]\n#![cfg(all(feature = "workspace-tests", unix))]\n' + walk
        self.assertEqual(self.scan("tests/a.rs", gated), [])
        late = walk + 'mod m { #![cfg(feature = "workspace-tests")] }\n'
        self.assertEqual(kinds(self.scan("tests/a.rs", late)), ["manifest-dir-walk"])

    def test_cfg_requires(self):
        feature = "workspace-tests"
        for predicate, needs in (
            ('feature = "workspace-tests"', True),
            ('all(test, feature = "workspace-tests")', True),
            ('any(feature = "workspace-tests", all(feature = "workspace-tests", unix))', True),
            ('any(test, feature = "workspace-tests")', False),
            ('not(feature = "workspace-tests")', False),
            ("any()", False),
            ('feature = "workspace-tests", test', False),
            ('feature = workspace-tests', False),
        ):
            with self.subTest(predicate=predicate):
                self.assertEqual(pcs.cfg_requires(predicate, feature), needs)


class ParseListing(unittest.TestCase):
    OUTPUT = (
        "   Compiling demo v0.9.4\n"
        "     Running unittests src/lib.rs (target/debug/deps/demo-0a1b)\n"
        "tests::alpha: test\n"
        "tests::beta: test\n"
        "\n"
        "     Running tests/flows.rs (target/debug/deps/flows-2c3d)\n"
        "flows_run: test\n"
        "bench_like: benchmark\n"
        "     Running unittests src/main.rs (target/debug/deps/demo_bin-4e5f)\n"
        "   Doc-tests demo\n"
        "src/lib.rs - Thing (line 12): test\n"
    )

    def test_names_per_target(self):
        names = pcs.parse_listing(self.OUTPUT)
        self.assertEqual(names["src/lib.rs"], {"tests::alpha", "tests::beta"})
        self.assertEqual(names["tests/flows.rs"], {"flows_run"})
        self.assertEqual(names["src/main.rs"], set())
        self.assertEqual(names[pcs.DOC_TARGET], {"src/lib.rs - Thing (line 12)"})


class DocTestNames(unittest.TestCase):
    def test_package_prefix_is_stripped_on_both_sides(self):
        workspace = pcs.parse_listing(
            "   Doc-tests demo\ncrates/demo/src/lib.rs - Thing (line 3): test\n", "crates/demo"
        )
        standalone = pcs.parse_listing("   Doc-tests demo\ndemo-0.9.4/src/lib.rs - Thing (line 3): test\n", "demo-0.9.4")
        self.assertEqual(workspace, standalone)
        self.assertEqual(workspace[pcs.DOC_TARGET], {"src/lib.rs - Thing (line 3)"})


class Parity(unittest.TestCase):
    ENTRY = {
        "excluded": [{"path": "tests/repo_gate.rs", "reason": "reads the repository"}],
        "workspace_only": [
            {"target": "src/lib.rs", "modules": ["resolver::workspace_tests"], "reason": "needs meerkat-runtime"},
            {"target": "src/lib.rs", "tests": ["tests::reads_sibling_fixture"], "reason": "sibling fixture"},
        ],
    }
    WORKSPACE = {
        "src/lib.rs": {
            "tests::a",
            "resolver::workspace_tests::x",
            "resolver::workspace_tests::y",
            "tests::reads_sibling_fixture",
        },
        "tests/repo_gate.rs": {"gate"},
        "tests/kept.rs": {"kept"},
    }

    def test_declared_differences_are_parity(self):
        standalone = {"src/lib.rs": {"tests::a"}, "tests/kept.rs": {"kept"}}
        self.assertEqual(pcs.parity(self.ENTRY, self.WORKSPACE, standalone), [])

    def test_a_lost_test_fails(self):
        standalone = {"src/lib.rs": set(), "tests/kept.rs": {"kept"}}
        self.assertEqual(
            pcs.parity(self.ENTRY, self.WORKSPACE, standalone),
            ["src/lib.rs: tests::a runs in the workspace but not standalone"],
        )

    def test_a_vacuous_target_fails(self):
        # A file gated on a feature only the stripped self dev-dep enabled.
        standalone = {"src/lib.rs": {"tests::a"}, "tests/kept.rs": set()}
        self.assertEqual(
            pcs.parity(self.ENTRY, self.WORKSPACE, standalone),
            ["tests/kept.rs: kept runs in the workspace but not standalone"],
        )

    def test_a_test_only_standalone_runs_fails(self):
        standalone = {"src/lib.rs": {"tests::a", "tests::extra"}, "tests/kept.rs": {"kept"}}
        self.assertEqual(
            pcs.parity(self.ENTRY, self.WORKSPACE, standalone),
            ["src/lib.rs: tests::extra runs standalone but not in the workspace"],
        )

    def test_equal_counts_with_swapped_names_fail(self):
        standalone = {"src/lib.rs": {"tests::b"}, "tests/kept.rs": {"kept"}}
        self.assertEqual(len(pcs.parity(self.ENTRY, self.WORKSPACE, standalone)), 2)

    def test_module_prefix_is_a_path_not_a_string_prefix(self):
        names = {"resolver::workspace_tests_extra::z", "resolver::workspace_tests::x"}
        self.assertEqual(
            pcs.workspace_only_names(self.ENTRY, "src/lib.rs", names), {"resolver::workspace_tests::x"}
        )

    def test_a_stale_declaration_fails(self):
        # The declared test was renamed and the declared module emptied.
        workspace = {"src/lib.rs": {"tests::a", "tests::reads_sibling_fixture_renamed"}, "tests/kept.rs": {"kept"}}
        standalone = {"src/lib.rs": {"tests::a"}, "tests/kept.rs": {"kept"}}
        self.assertEqual(
            pcs.parity(self.ENTRY, workspace, standalone),
            [
                "src/lib.rs: declared workspace-only module resolver::workspace_tests holds no workspace test",
                "src/lib.rs: declared workspace-only test tests::reads_sibling_fixture is not a workspace test",
                "src/lib.rs: tests::reads_sibling_fixture_renamed runs in the workspace but not standalone",
            ],
        )


class LoadManifest(unittest.TestCase):
    def load(self, text):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "ci").mkdir()
            (root / "ci" / "standalone-workspace-only.toml").write_text(text)
            return pcs.load_manifest(root)

    def test_grouped_workspace_only_loads(self):
        crates = self.load(
            '[crates.demo]\n'
            '[[crates.demo.workspace_only]]\n'
            'target = "src/lib.rs"\nreason = "needs a cyclic dev-dependency"\n'
            'modules = ["a::tests"]\ntests = ["b::tests::one"]\n'
        )
        self.assertEqual(crates["demo"]["workspace_only"][0]["modules"], ["a::tests"])

    def test_a_workspace_only_entry_needs_a_reason_and_a_name(self):
        with self.assertRaises(pcs.UsageError):
            self.load('[[crates.demo.workspace_only]]\ntarget = "src/lib.rs"\nmodules = ["a"]\n')
        with self.assertRaises(pcs.UsageError):
            self.load('[[crates.demo.workspace_only]]\ntarget = "src/lib.rs"\nreason = "x"\n')


class StandaloneFeatures(unittest.TestCase):
    def test_declared_features(self):
        manifest = {"package": {"metadata": {"meerkat": {"standalone-tests": {"features": ["test-support"]}}}}}
        self.assertEqual(pcs.standalone_features(manifest), ["test-support"])
        self.assertEqual(pcs.standalone_features({"package": {}}), [])


def crate_manifest(standalone=None, features=None, dev=None):
    package = {"name": "demo"}
    if standalone is not None:
        package["metadata"] = {"meerkat": {"standalone-tests": standalone}}
    manifest = {"package": package, "features": features or {}}
    if dev is not None:
        manifest["dev-dependencies"] = dev
    return manifest


class PublishedTestContract(unittest.TestCase):
    def failures(self, manifest, readme=None, packaged=("src/lib.rs",)):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            packaged = set(packaged)
            if readme is not None:
                (root / "README.md").write_text(readme)
                packaged.add("README.md")
            return pcs.published_test_contract_failures("demo", manifest, root, packaged)

    def test_the_command_carries_features_and_stack(self):
        manifest = crate_manifest({"features": ["a", "b"], "min-stack": 8388608}, {"a": [], "b": []})
        self.assertEqual(pcs.test_command(manifest), "RUST_MIN_STACK=8388608 cargo test --features a,b")
        self.assertEqual(pcs.test_command(crate_manifest({"features": ["a"]}, {"a": []})), "cargo test --features a")
        self.assertEqual(pcs.test_command(crate_manifest({"min-stack": 8388608})), "RUST_MIN_STACK=8388608 cargo test")
        self.assertIsNone(pcs.test_command(crate_manifest()))

    def test_a_plain_crate_needs_no_readme(self):
        self.assertEqual(self.failures(crate_manifest()), [])

    def test_the_readme_prints_the_exact_command(self):
        manifest = crate_manifest({"features": ["a"]}, {"a": []})
        self.assertEqual(self.failures(manifest, "Run `cargo test --features a`.\n"), [])
        self.assertEqual(len(self.failures(manifest, "Run `cargo test`.\n")), 1)
        self.assertEqual(len(self.failures(manifest)), 1)

    def test_declared_features_exist_and_never_enable_workspace_tests(self):
        manifest = crate_manifest({"features": ["missing", "workspace-tests"]}, {"workspace-tests": []},
                                  {"demo": {"path": ".", "features": ["workspace-tests"]}})
        readme = "cargo test --features missing,workspace-tests\n"
        self.assertEqual(len(self.failures(manifest, readme)), 2)

    def test_workspace_tests_needs_no_dev_dependency(self):
        # The workspace's test builds pass it (scripts/core-workspace-args.mjs --tests).
        declared = {"workspace-tests": []}
        self.assertEqual(self.failures(crate_manifest(None, declared)), [])


class CargoConfigAbove(unittest.TestCase):
    def test_a_configuration_above_the_directory_is_found(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp) / "repo"
            (root / ".cargo").mkdir(parents=True)
            (root / ".cargo" / "config.toml").write_text("[env]\n")
            self.assertEqual(pcs.cargo_config_above(root / "target" / "census"), root / ".cargo" / "config.toml")
            self.assertIsNone(pcs.cargo_config_above(pathlib.Path(tmp) / "elsewhere"))

    def test_the_users_own_cargo_home_does_not_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = pathlib.Path(tmp) / ".cargo"
            home.mkdir()
            (home / "config.toml").write_text("[build]\n")
            previous = os.environ.get("CARGO_HOME")
            os.environ["CARGO_HOME"] = str(home)
            try:
                self.assertIsNone(pcs.cargo_config_above(pathlib.Path(tmp) / "census"))
            finally:
                if previous is None:
                    del os.environ["CARGO_HOME"]
                else:
                    os.environ["CARGO_HOME"] = previous


UNIT_TEST_RULE = """
rust_test(
    name = "demo_crate_unit_test",
    crate = ":demo_crate",
    crate_features = [
{features}
    ],
    deps = [],
)
"""


class BazelWorkspaceTests(unittest.TestCase):
    def failures(self, declared, build=None):
        manifest = crate_manifest(None, declared)
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            if build is not None:
                (root / "BUILD.bazel").write_text(build)
            return pcs.bazel_workspace_tests_failures("demo-crate", manifest, root)

    def rule(self, *features):
        return UNIT_TEST_RULE.format(features="\n".join(f'        "{f}",' for f in features))

    def test_a_crate_without_the_feature_needs_nothing(self):
        self.assertEqual(self.failures({"a": []}), [])

    def test_the_unit_test_target_turns_the_feature_on(self):
        declared = {"workspace-tests": []}
        self.assertEqual(self.failures(declared, self.rule("test-support", "workspace-tests")), [])
        self.assertEqual(len(self.failures(declared, self.rule("test-support"))), 1)
        self.assertEqual(len(self.failures(declared, "rust_library(name = \"demo_crate\")\n")), 1)
        self.assertEqual(len(self.failures(declared)), 1)

    def test_only_the_named_target_counts(self):
        other = self.rule("workspace-tests").replace("demo_crate_unit_test", "demo_crate_other_test")
        self.assertEqual(len(self.failures({"workspace-tests": []}, other + self.rule("test-support"))), 1)

    def test_every_declared_test_feature_is_on(self):
        manifest = crate_manifest({"features": ["test-support", "live"]}, {"test-support": [], "live": []})
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "BUILD.bazel").write_text(self.rule("live", "test-support"))
            self.assertEqual(pcs.bazel_workspace_tests_failures("demo-crate", manifest, root), [])
            (root / "BUILD.bazel").write_text(self.rule("test-support"))
            self.assertEqual(len(pcs.bazel_workspace_tests_failures("demo-crate", manifest, root)), 1)


def canary_source(predicate, message, used=True):
    return (
        "//! Demo.\n\n"
        "// Test-feature canary; .cargo/config.toml [env] sets MEERKAT_WORKSPACE_TEST_FEATURES.\n"
        f"#[cfg(all(test, not({predicate})))]\n"
        "mod test_features_canary {\n"
        "    fn require<T>() {\n"
        "        const {\n"
        "            let _ = size_of::<T>();\n"
        "            assert!(\n"
        '                option_env!("MEERKAT_WORKSPACE_TEST_FEATURES").is_none(),\n'
        f'                "{message}"\n'
        "            );\n"
        "        }\n"
        "    }\n"
        + ("\n    #[used]\n    static REQUIRE: fn() = require::<()>;\n" if used else "")
        + "}\n\npub fn f() {}\n"
    )


def const_canary_source(predicate, message):
    """The earlier shape: a `const _` assert, which `cargo check` and editors
    evaluate too."""
    return (
        "//! Demo.\n\n"
        f"#[cfg(all(test, not({predicate})))]\n"
        "const _: () = assert!(\n"
        '    option_env!("MEERKAT_WORKSPACE_TEST_FEATURES").is_none(),\n'
        f'    "{message}"\n'
        ");\n\npub fn f() {}\n"
    )


class TestFeatureCanary(unittest.TestCase):
    def failures(self, manifest, source):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "src").mkdir()
            (root / "src" / "lib.rs").write_text(source)
            return pcs.canary_failures("demo", manifest, root)

    def test_the_test_features_are_the_declared_ones_then_workspace_tests(self):
        manifest = crate_manifest({"features": ["a", "b"]}, {"a": [], "b": [], "workspace-tests": []})
        self.assertEqual(pcs.test_features(manifest), ["a", "b", "workspace-tests"])
        self.assertEqual(pcs.test_features(crate_manifest(None, {"a": []})), [])

    def test_one_canary_over_exactly_the_test_features(self):
        single = crate_manifest(None, {"workspace-tests": []})
        message = "demo: run `cargo test -p demo --features workspace-tests`"
        self.assertEqual(self.failures(single, canary_source('feature = "workspace-tests"', message)), [])
        several = crate_manifest({"features": ["a", "b"]}, {"a": [], "b": []})
        source = canary_source('all(feature = "a", feature = "b")', "demo: run `cargo test -p demo --features a,b`")
        self.assertEqual(self.failures(several, source), [])

    def test_a_canary_split_over_lines_counts(self):
        several = crate_manifest({"features": ["a", "b"]}, {"a": [], "b": []})
        message = "demo: needs its test features: \\\n                 `cargo test -p demo --features a,b` \\\n                 (more)"
        source = canary_source('all(feature = "a", feature = "b")', message)
        split = source.replace("#[cfg(all(test, not(all(", "#[cfg(all(\n    test,\n    not(all(\n        ")
        self.assertEqual(self.failures(several, split), [])
        broken = canary_source('all(feature = "a", feature = "b")', "demo: run `cargo test -p demo \\\n    --features a,b`")
        self.assertEqual(self.failures(several, broken), [])

    def test_a_missing_wrong_or_doubled_canary_fails(self):
        single = crate_manifest(None, {"workspace-tests": []})
        message = "demo: run `cargo test -p demo --features workspace-tests`"
        self.assertEqual(len(self.failures(single, "pub fn f() {}\n")), 1)
        self.assertEqual(len(self.failures(single, canary_source('feature = "other"', message))), 1)
        self.assertEqual(len(self.failures(single, canary_source('feature = "workspace-tests"', "demo: needs features"))), 1)
        doubled = canary_source('feature = "workspace-tests"', message) * 2
        self.assertEqual(len(self.failures(single, doubled)), 1)
        partial = crate_manifest({"features": ["a", "b"]}, {"a": [], "b": []})
        self.assertEqual(len(self.failures(partial, canary_source('feature = "a"', "demo: run `cargo test -p demo --features a,b`"))), 1)

    def test_the_message_names_the_whole_command(self):
        single = crate_manifest(None, {"workspace-tests": []})
        for message in (
            "demo: needs `--features workspace-tests`",
            "demo: run `cargo test -p other --features workspace-tests`",
            "demo: run cargo test -p demo --features workspace-tests",
        ):
            self.assertEqual(len(self.failures(single, canary_source('feature = "workspace-tests"', message))), 1, message)

    def test_only_a_canary_that_code_generation_alone_evaluates_counts(self):
        single = crate_manifest(None, {"workspace-tests": []})
        message = "demo: run `cargo test -p demo --features workspace-tests`"
        # A `const _` assert trips `cargo check`, clippy and editors too.
        self.assertEqual(len(self.failures(single, const_canary_source('feature = "workspace-tests"', message))), 1)
        # Without the static nothing instantiates the function: no build trips it.
        self.assertEqual(len(self.failures(single, canary_source('feature = "workspace-tests"', message, used=False))), 1)

    def test_a_crate_without_test_features_carries_none(self):
        plain = crate_manifest(None, {"a": []})
        self.assertEqual(self.failures(plain, "pub fn f() {}\n"), [])
        stray = canary_source('feature = "a"', "demo: run `cargo test -p demo --features a`")
        self.assertEqual(len(self.failures(plain, stray)), 1)


class CanaryFixture(unittest.TestCase):
    def test_the_selftest_fixture_carries_the_canary_shape(self):
        """scripts/test-feature-canary-selftest.sh builds this fixture to prove
        how the canary behaves on the pinned toolchain: it must have the shape
        the guard requires of the Core crates."""
        fixture = pcs.ROOT / "scripts" / "tests" / "fixtures" / "test-feature-canary"
        manifest = pcs.tomllib.loads((fixture / "Cargo.toml.txt").read_text())
        self.assertEqual(pcs.test_features(manifest), ["canary-test-feature"])
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "src").mkdir()
            (root / "src" / "lib.rs").write_text((fixture / "lib.rs.txt").read_text())
            self.assertEqual(pcs.canary_failures("test-feature-canary-fixture", manifest, root), [])


class SelfDevDependency(unittest.TestCase):
    def test_a_crate_never_dev_depends_on_itself(self):
        self.assertEqual(pcs.self_dev_dependency_failures("demo", crate_manifest(None, {}, {"other": "1"})), [])
        path_only = crate_manifest(None, {}, {"demo": {"path": ".", "features": ["workspace-tests"]}})
        self.assertEqual(len(pcs.self_dev_dependency_failures("demo", path_only)), 1)
        renamed = crate_manifest(None, {}, {"me": {"path": ".", "package": "demo"}})
        self.assertEqual(len(pcs.self_dev_dependency_failures("demo", renamed)), 1)
        targeted = crate_manifest()
        targeted["target"] = {"cfg(unix)": {"dev-dependencies": {"demo": {"path": "."}}}}
        self.assertEqual(len(pcs.self_dev_dependency_failures("demo", targeted)), 1)


WORKSPACE_ONLY_FEATURES = {"default": ["std"], "std": [], "extra": [], "workspace-tests": []}


class WorkspaceOnlyGates(unittest.TestCase):
    """The pull-request side of the census's parity: read from the sources,
    the lib tests `workspace-tests` gates are the tests the manifest declares
    workspace-only, and the feature gates test code only."""

    LIB = (
        "pub fn shipped() {}\n"
        "#[cfg(test)]\n"
        "mod tests {\n"
        "    #[test]\n"
        "    fn plain() {}\n"
        '    #[cfg(feature = "workspace-tests")]\n'
        "    #[tokio::test]\n"
        "    async fn needs_the_workspace() {}\n"
        "}\n"
    )

    def failures(self, files, rows=(), features=None, standalone=None):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            for relative, text in files.items():
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
            manifest = crate_manifest(standalone, WORKSPACE_ONLY_FEATURES if features is None else features)
            entry = {"workspace_only": [{"target": "src/lib.rs", "reason": "needs a sibling", **row} for row in rows]}
            return pcs.workspace_only_gate_failures("demo", entry, manifest, root)

    def test_a_declared_gated_test_passes(self):
        self.assertEqual(self.failures({"src/lib.rs": self.LIB}, [{"tests": ["tests::needs_the_workspace"]}]), [])

    def test_a_gated_test_the_manifest_does_not_declare_fails(self):
        failures = self.failures({"src/lib.rs": self.LIB})
        self.assertEqual(len(failures), 1)
        self.assertIn("src/lib.rs:8: test tests::needs_the_workspace is gated on workspace-tests", failures[0])
        self.assertIn("does not declare it workspace-only", failures[0])

    def test_a_declared_test_that_is_not_gated_fails(self):
        failures = self.failures(
            {"src/lib.rs": self.LIB}, [{"tests": ["tests::needs_the_workspace", "tests::plain"]}]
        )
        self.assertEqual(len(failures), 1)
        self.assertIn("declared workspace-only test tests::plain is not gated on workspace-tests", failures[0])

    def test_a_declared_test_that_does_not_exist_fails(self):
        failures = self.failures(
            {"src/lib.rs": self.LIB}, [{"tests": ["tests::needs_the_workspace", "tests::renamed"]}]
        )
        self.assertEqual(len(failures), 1)
        self.assertIn("declared workspace-only test tests::renamed is not a test of src/lib.rs", failures[0])

    def test_a_declared_module_covers_its_gated_tests_and_no_other(self):
        lib = (
            '#[cfg(all(test, feature = "workspace-tests"))]\n'
            "mod sibling_tests;\n"
            "#[cfg(test)]\n"
            "mod mixed {\n"
            "    #[test]\n"
            "    fn plain() {}\n"
            '    #[cfg(feature = "workspace-tests")]\n'
            "    #[test]\n"
            "    fn gated() {}\n"
            "}\n"
        )
        files = {"src/lib.rs": lib, "src/sibling_tests.rs": "#[test]\nfn one() {}\nmod inner {\n    #[test]\n    fn two() {}\n}\n"}
        self.assertEqual(self.failures(files, [{"modules": ["sibling_tests"], "tests": ["mixed::gated"]}]), [])
        failures = self.failures(files, [{"modules": ["sibling_tests", "mixed"]}])
        self.assertEqual(len(failures), 1)
        self.assertIn("declared workspace-only module mixed holds mixed::plain, which is not gated", failures[0])
        failures = self.failures(files, [{"modules": ["sibling_tests", "gone"], "tests": ["mixed::gated"]}])
        self.assertEqual(len(failures), 1)
        self.assertIn("declared workspace-only module gone holds no test gated on workspace-tests", failures[0])
        # A module name is a path, not a string prefix.
        failures = self.failures(files, [{"modules": ["sibling"], "tests": ["mixed::gated"]}])
        self.assertEqual(len(failures), 3)

    def test_module_files_are_found_where_rust_finds_them(self):
        files = {
            "src/lib.rs": (
                "mod flat;\nmod nested;\n"
                '#[cfg(all(test, feature = "workspace-tests"))]\n#[path = "elsewhere_tests.rs"]\nmod renamed;\n'
            ),
            "src/flat.rs": '#[cfg(all(test, feature = "workspace-tests"))]\nmod tests;\n',
            "src/flat/tests.rs": "#[test]\nfn in_a_child_file() {}\n",
            "src/nested/mod.rs": (
                "#[cfg(test)]\nmod inline {\n"
                '    #[cfg(feature = "workspace-tests")]\n    mod deeper;\n}\n'
            ),
            "src/nested/inline/deeper.rs": "#[test]\nfn in_an_inline_module() {}\n",
            "src/elsewhere_tests.rs": "#[test]\nfn by_path_attribute() {}\n",
        }
        failures = self.failures(files)
        self.assertEqual(
            sorted(failure.split(" test ")[1].split(" is gated")[0] for failure in failures),
            ["flat::tests::in_a_child_file", "nested::inline::deeper::in_an_inline_module", "renamed::by_path_attribute"],
        )
        self.assertEqual(self.failures(files, [{"modules": ["flat::tests", "nested::inline::deeper", "renamed"]}]), [])

    def test_a_module_without_a_source_file_fails(self):
        failures = self.failures({"src/lib.rs": "mod missing;\n"})
        self.assertEqual(len(failures), 1)
        self.assertIn("src/lib.rs:1: module missing has no source file", failures[0])

    def test_other_predicates_are_decided_under_the_census_configuration(self):
        lib = (
            "#[cfg(test)]\nmod tests {\n"
            '    #[cfg(feature = "workspace-tests")]\n    #[cfg(not(target_arch = "wasm32"))]\n    #[test]\n    fn on_linux() {}\n'
            '    #[cfg(all(feature = "workspace-tests", target_os = "macos"))]\n    #[test]\n    fn on_macos_only() {}\n'
            '    #[cfg(all(feature = "workspace-tests", feature = "extra"))]\n    #[test]\n    fn behind_an_undeclared_test_feature() {}\n'
            '    #[cfg(all(feature = "workspace-tests", feature = "std"))]\n    #[test]\n    fn behind_a_default_feature() {}\n'
            '    #[cfg(all(feature = "workspace-tests", tokio_unstable))]\n    #[test]\n    fn behind_an_unknown_flag() {}\n'
            "}\n"
        )
        # Required: the tests the census host builds only with the feature.
        failures = self.failures({"src/lib.rs": lib})
        self.assertEqual(
            sorted(failure.split(" test ")[1].split(" is gated")[0] for failure in failures),
            ["tests::behind_a_default_feature", "tests::on_linux"],
        )
        declared = ["tests::behind_a_default_feature", "tests::on_linux"]
        self.assertEqual(self.failures({"src/lib.rs": lib}, [{"tests": declared}]), [])
        # A declared test feature counts as on.
        with_extra = self.failures({"src/lib.rs": lib}, [{"tests": declared}], standalone={"features": ["extra"]})
        self.assertEqual(len(with_extra), 1)
        self.assertIn("tests::behind_an_undeclared_test_feature is gated", with_extra[0])
        # A test the workspace's test build compiles out cannot be declared
        # (the census would call the row stale); an undecided one may be.
        compiled_out = self.failures({"src/lib.rs": lib}, [{"tests": [*declared, "tests::on_macos_only"]}])
        self.assertEqual(len(compiled_out), 1)
        self.assertIn("tests::on_macos_only is compiled out of the workspace's test build", compiled_out[0])
        self.assertEqual(self.failures({"src/lib.rs": lib}, [{"tests": [*declared, "tests::behind_an_unknown_flag"]}]), [])

    def test_the_feature_gates_test_code_only(self):
        ok = (
            '#[cfg(feature = "workspace-tests")]\n#[cfg(test)]\nuse helper::Thing;\n'
            '#[cfg(all(test, feature = "workspace-tests"))]\nmod helper {\n    pub struct Thing;\n}\n'
            "#[cfg(test)]\nmod tests {\n"
            '    #[cfg(feature = "workspace-tests")]\n    fn helper() {}\n'
            "    #[test]\n    fn plain() {\n"
            '        #[cfg(feature = "workspace-tests")]\n        helper();\n    }\n}\n'
        )
        self.assertEqual(self.failures({"src/lib.rs": ok}), [])
        for source, line in (
            ('#[cfg(feature = "workspace-tests")]\npub fn only_in_the_workspace() {}\n', 1),
            ('pub fn shipped() {\n    #[cfg(feature = "workspace-tests")]\n    extra();\n}\n', 2),
            ('pub struct Shipped {\n    #[cfg(feature = "workspace-tests")]\n    pub extra: u8,\n}\n', 2),
            ('#[cfg(any(test, unix))]\nmod helpers {\n    #[cfg(feature = "workspace-tests")]\n    pub fn extra() {}\n}\n', 3),
        ):
            with self.subTest(source=source):
                failures = self.failures({"src/lib.rs": source})
                self.assertEqual(len(failures), 1)
                self.assertIn(f"src/lib.rs:{line}: a workspace-tests gate outside test code", failures[0])

    def test_text_in_comments_and_strings_is_not_code(self):
        lib = (
            '// #[cfg(feature = "workspace-tests")]\n// pub fn commented() {}\n'
            'pub const TEXT: &str = "#[cfg(feature = \\"workspace-tests\\")] #[test] fn quoted() {}";\n'
            "#[cfg(test)]\nmod tests {\n"
            "    /* #[test] fn in_a_block_comment() {} */\n"
            '    const BRACES: &str = "}";\n'
            '    #[cfg(feature = "workspace-tests")]\n    #[test]\n    fn after_a_brace_in_a_string() {}\n'
            "}\n"
        )
        failures = self.failures({"src/lib.rs": lib})
        self.assertEqual(len(failures), 1)
        self.assertIn("tests::after_a_brace_in_a_string is gated", failures[0])

    def test_a_crate_without_the_feature_declares_nothing(self):
        files = {"src/lib.rs": "#[cfg(test)]\nmod tests {\n    #[test]\n    fn plain() {}\n}\n"}
        self.assertEqual(self.failures(files, features={}), [])
        failures = self.failures(files, [{"tests": ["tests::plain"]}], features={})
        self.assertEqual(len(failures), 1)
        self.assertIn("the crate has no workspace-tests feature", failures[0])

    def test_rows_of_another_target_are_not_the_lib_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "src").mkdir()
            (root / "src" / "lib.rs").write_text(self.LIB)
            entry = {"workspace_only": [{"target": "tests/other.rs", "reason": "x", "tests": ["tests::needs_the_workspace"]}]}
            failures = pcs.workspace_only_gate_failures("demo", entry, crate_manifest(None, WORKSPACE_ONLY_FEATURES), root)
        self.assertEqual(len(failures), 1)
        self.assertIn("tests::needs_the_workspace is gated", failures[0])

    def test_cfg_value(self):
        on = {"workspace-tests", "std"}
        for predicate, value in (
            ("test", True),
            ('feature = "workspace-tests"', True),
            ('feature = "other"', False),
            ('all(test, feature = "workspace-tests")', True),
            ('all(test, feature = "other")', False),
            ('all(feature = "other", unknown_flag)', False),
            ('all(test, unknown_flag)', None),
            ('any(feature = "other", unix)', True),
            ('any(feature = "other", unknown_flag)', None),
            ('not(target_arch = "wasm32")', True),
            ('target_os = "macos"', False),
            ('not(unknown_flag)', None),
            ("all()", True),
            ("any()", False),
            ('feature = workspace-tests', None),
        ):
            with self.subTest(predicate=predicate):
                self.assertIs(pcs.cfg_value(predicate, on), value)
        self.assertIs(pcs.cfg_value('all(test, feature = "workspace-tests")', on, test=False), False)
        self.assertIs(pcs.cfg_value('any(test, feature = "workspace-tests")', on, test=False), True)

    def test_feature_closure(self):
        manifest = {"features": {"default": ["a"], "a": ["b", "dep:x", "other/feature"], "b": [], "c": []}}
        self.assertEqual(pcs.feature_closure(manifest, ["default", "missing"]), {"default", "a", "b"})


# ---------------------------------------------------------------------------
# The census workflow's jobs (scripts/published_crates_standalone_jobs.py)
# ---------------------------------------------------------------------------

JOBS_SCRIPT = SCRIPT.parent / "published_crates_standalone_jobs.py"
jobs_spec = importlib.util.spec_from_file_location("published_crates_standalone_jobs", JOBS_SCRIPT)
assert jobs_spec is not None and jobs_spec.loader is not None
pcj = importlib.util.module_from_spec(jobs_spec)
sys.modules["published_crates_standalone_jobs"] = pcj
jobs_spec.loader.exec_module(pcj)

CENSUS_WORKFLOW = SCRIPT.parent.parent / ".github" / "workflows" / "published-crates-standalone.yml"
MAKEFILE = SCRIPT.parent.parent / "Makefile"
CENSUS_TARGET = "published-crates-standalone-census"


def census_recipe():
    """The recipe lines of the Makefile's census target: what hands the
    jobs script's values to the census."""
    lines = MAKEFILE.read_text().splitlines()
    recipe = []
    for line in lines[lines.index(f"{CENSUS_TARGET}:") + 1 :]:
        if not line.startswith("\t"):
            break
        recipe.append(line[1:])
    return recipe


def census_recipe_arguments(variables):
    """The census's arguments when make runs that recipe with `variables`:
    make puts each value into the line as text and the shell splits the line
    into words (an empty value adds no word)."""
    (line,) = census_recipe()
    line = line.removeprefix("@")
    for name, value in {"PYTHON": "python3", **variables}.items():
        line = line.replace(f"$({name})", value)
    assert "$" not in line, line
    words = shlex.split(line)
    assert words[:3] == ["python3", "scripts/published_crates_standalone.py", "census"], words
    return words[3:]


def census_starts(arguments, crates):
    """(exit code, the crates the census would test, the phase it would run
    of them) for `arguments` over the release list `crates`: the census's own
    `main`, with the list it reads and the run it starts replaced."""
    started = []

    def record(_root, selected, _out, _stack, _allow_dirty, phase=None):
        started.append((list(selected), phase))
        return 0

    with unittest.mock.patch.object(pcs, "release_crates", return_value=list(crates)), \
            unittest.mock.patch.object(pcs, "census", side_effect=record), \
            contextlib.redirect_stderr(io.StringIO()):
        code = pcs.main(["census", "--out", "unused", *arguments])
    return (code, *(started[0] if started else (None, None)))


def census_selects(arguments, crates):
    """(exit code, the crates the census would test) for `arguments` over the
    release list `crates`."""
    code, selected, _phase = census_starts(arguments, crates)
    return code, selected


def job_starts(crates, job, partitions, isolate, phase=None):
    """What the workflow's job does over the release list `crates`, for the
    step of `phase` when there is one: (exit code, the census arguments it
    starts make with, or None when it starts no census). The jobs script's
    own `run`, with only the start replaced."""
    commands = []

    def record(command):
        commands.append(command)
        return 0

    with unittest.mock.patch.object(pcj, "start_census", side_effect=record), \
            contextlib.redirect_stdout(io.StringIO()):
        try:
            if phase is None:
                code = pcj.run(list(crates), job, partitions, isolate, pathlib.Path("/census-out"))
            else:
                code = pcj.run(list(crates), job, partitions, isolate, pathlib.Path("/census-out"), phase,
                               pcs.ISOLATED_STEPS)
        except pcj.UsageError:
            return 2, None
    if not commands:
        return code, None
    (command,) = commands
    assert command[:2] == ["make", CENSUS_TARGET], command
    words = census_recipe_arguments(dict(word.split("=", 1) for word in command[2:]))
    assert words[:2] == ["--out", "/census-out"], words
    return code, words[2:]


def job_selections(crates, partitions, isolate, extra=()):
    """job -> the crates the census would test in it ([] for a job that
    starts no census, None for a job that fails). `extra` is appended to
    every census's arguments (the controls use it)."""
    selections = {}
    for job in pcj.jobs(partitions):
        code, arguments = job_starts(crates, job, partitions, isolate)
        if code != 0:
            selections[job] = None
        elif arguments is None:
            selections[job] = []
        else:
            code, selected = census_selects([*arguments, *extra], crates)
            selections[job] = selected if code == 0 else None
    return selections


def coverage_problems(crates, selections, partitions, isolate):
    """What is wrong with `selections` as a census of `crates`: every crate
    is tested exactly once, nothing else is, each partition job tests its
    stride with only the five intended placements, and the isolated job
    tests only the isolated crate."""
    problems = []
    tested = [name for names in selections.values() for name in names or []]
    for name in crates:
        if tested.count(name) != 1:
            problems.append(f"{name} is tested {tested.count(name)} times")
    problems += [f"{name} is not a release crate" for name in sorted(set(tested) - set(crates))]
    expected = {}
    for k in range(1, partitions + 1):
        code, ordinary = census_selects(["--shard", f"{k}/{partitions}"], crates)
        if code:
            problems.append(f"could not establish the ordinary partition {k}")
            continue
        expected.update((name, str(k)) for name in ordinary if name != isolate)
    if partitions == 8 and isolate == "meerkat-mob" and isolate in crates:
        for peer, members in (
            ("meerkat-mob-adaptive", ["meerkat-machine-codegen", "meerkat-mob-pack"]),
            ("meerkat-machine-schema", ["meerkat-machine-kernels"]),
            ("meerkat-live", ["meerkat-llm-core"]),
            ("meerkat-gemini", ["meerkat-anthropic"]),
        ):
            if peer in expected:
                for name in members:
                    if name in expected:
                        expected[name] = expected[peer]
    for job in map(str, range(1, partitions + 1)):
        wanted = [name for name in crates if expected.get(name) == job]
        if selections.get(job) != wanted:
            problems.append(f"job {job} tests {selections.get(job)}, expected {wanted}")
    if isolate in crates and selections.get(pcj.ISOLATED) != [isolate]:
        problems.append(f"the isolated job tests {selections.get(pcj.ISOLATED)}")
    return problems


def workflow_census_jobs():
    """(the matrix's jobs, the partition count, the isolated crate) as the
    census workflow states them."""
    text = "\n".join(line for line in CENSUS_WORKFLOW.read_text().splitlines() if not line.lstrip().startswith("#"))
    matrix = re.search(r"^\s+shard: \[(.*)\]$", text, re.M)
    partitions = re.search(r"^\s+--partitions (\d+)$", text, re.M)
    isolate = re.findall(r"^\s+STANDALONE_CENSUS_ISOLATED: (\S+)$", text, re.M)
    assert matrix and partitions and len(isolate) == 1, "the census workflow no longer states its jobs this way"
    return [item.strip().strip('"') for item in matrix.group(1).split(",")], int(partitions.group(1)), isolate[0]


def workflow_census_steps():
    """The census job's steps as the workflow states them, in order: each
    step's name, its `if`, its `uses`, the words of its folded `run`, the
    artifact name it uploads under and the paths it uploads."""
    text = "\n".join(line for line in CENSUS_WORKFLOW.read_text().splitlines() if not line.lstrip().startswith("#"))
    body = text.split("\n  gate:\n", 1)[0].split("\n    steps:\n", 1)[1]
    steps = []
    for block in re.split(r"^      - name: ", body, flags=re.M)[1:]:
        name, _, rest = block.partition("\n")

        def member(pattern):
            found = re.search(pattern, rest, re.M)
            return found.group(1) if found else None

        run = member(r"^        run: >-\n((?:          .*\n?)+)")
        steps.append({
            "name": name,
            "if": member(r"^        if: (.*)$"),
            "id": member(r"^        id: (.*)$"),
            "uses": member(r"^        uses: (.*)$"),
            "run": run.split() if run else None,
            "artifact": member(r"^          name: (.*)$"),
            "paths": re.findall(r"^            (\S.*)$", rest, re.M),
        })
    return steps


# The packaged manifest of the crate the phase rows census: it declares a
# test feature and `workspace-tests`, so the standalone and the workspace
# commands differ in their features as they do for a real crate.
PHASED_PACKAGE = (
    '[package]\nname = "demo"\nversion = "0.9.12"\n\n'
    '[package.metadata.meerkat.standalone-tests]\nfeatures = ["test-support"]\n\n'
    '[features]\ntest-support = []\nworkspace-tests = []\n'
)


def phased_listing(package_dir, names=("tests::alpha", "tests::beta")):
    return (
        "   Compiling demo v0.9.12\n"
        "     Running unittests src/lib.rs (target/debug/deps/demo-0a1b)\n"
        + "".join(f"{name}: test\n" for name in names)
        + "     Running tests/flows.rs (target/debug/deps/flows-2c3d)\n"
        "flows_run: test\n"
        "   Doc-tests demo\n"
        f"{package_dir}/src/lib.rs - Thing (line 12): test\n"
    )


def phased_outputs(**changed):
    """log name -> (exit code, output) of the census's four commands for the
    crate `demo`: every command passes, except the ones `changed` replaces
    (keyed by the log's middle name: naive, test, list_standalone,
    list_workspace)."""
    outputs = {
        "demo.naive.log": (0, "    Finished `test` profile [unoptimized] target(s) in 1.00s\n"),
        "demo.test.log": (0, "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n\n"
                             "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n"),
        "demo.list-standalone.log": (0, phased_listing("demo-0.9.12")),
        "demo.list-workspace.log": (0, phased_listing("crates/demo")),
    }
    for key, value in changed.items():
        outputs[f"demo.{key.replace('_', '-')}.log"] = value
    return outputs


class CensusPhases(unittest.TestCase):
    """`census --phase` runs the census of one crate as four commands of its
    own: together the phases run the commands the unphased census of that
    crate runs, in its order, and the last writes the same census.json; a
    census is never assembled around a part that is not there."""

    # The census's commands for the crate `demo`, in the census's order:
    # (cargo's arguments, where it runs, its target directory, its log).
    COMMANDS = [
        (["test", "-p", "demo", "--no-run"], "the unpacked workspace", "target-standalone", "demo.naive.log"),
        (["test", "-p", "demo", "--features", "test-support", "--no-fail-fast"],
         "the unpacked workspace", "target-standalone", "demo.test.log"),
        (["test", "-p", "demo", "--features", "test-support", "--", "--list", "--format", "terse"],
         "the unpacked workspace", "target-standalone", "demo.list-standalone.log"),
        (["test", "-p", "demo", "--features", "test-support,workspace-tests", "--", "--list", "--format", "terse"],
         "the repository", "target-workspace", "demo.list-workspace.log"),
    ]
    # name -> (the commands' answers, the unphased census's exit code, the
    # four phases' exit codes). A phase fails as its command fails; the last
    # also fails on any problem of the row, as the unphased census does.
    SCENARIOS = {
        "every command passes": (phased_outputs(), 0, [0, 0, 0, 0]),
        "the naive build fails": (
            phased_outputs(naive=(101, "error: could not compile `demo`\n")), 1, [1, 0, 0, 1]),
        "a test fails": (
            phased_outputs(test=(101, "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured\n")),
            1, [0, 1, 0, 1]),
        "the standalone listing fails": (
            phased_outputs(list_standalone=(101, "error: could not compile `demo`\n")), 1, [0, 0, 1, 1]),
        "the workspace listing fails": (
            phased_outputs(list_workspace=(101, "error: could not compile `demo`\n")), 1, [0, 0, 0, 1]),
        "the package lost a test": (
            phased_outputs(list_standalone=(0, phased_listing("demo-0.9.12", names=("tests::alpha",)))),
            1, [0, 0, 0, 1]),
        "every command fails": (
            phased_outputs(naive=(101, "error\n"), test=(101, "error\n"), list_standalone=(101, "error\n"),
                           list_workspace=(101, "error\n")), 1, [1, 1, 1, 1]),
    }

    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="census-phases-")).resolve()
        self.addCleanup(shutil.rmtree, self.tmp)
        self.root = self.tmp / "repository"
        (self.root / "crates" / "demo").mkdir(parents=True)
        self.ran = []
        self.packaging_error = None

    @contextlib.contextmanager
    def world(self, out, outputs, root, cargo=None):
        """The census with what it reads of the repository `root`, its
        packaging and its commands replaced, for a release list of the one
        crate `demo`. `self.ran` holds the commands it starts and
        `self.echoed` whether each was to print its output while it ran;
        `self.work` holds what it did in order, the packaging as "package"
        and each command as its log's name. The packaging raises
        `self.packaging_error` when a row set one.
        With `cargo`, the census runs that program as cargo through its own
        `run`, and `outputs` is not read."""
        self.ran = ran = []
        self.echoed = echoed = []
        self.work = work = []

        def package(_root, _crates, _all_crates, _dirs, target, _allow_dirty, _env):
            work.append("package")
            if self.packaging_error is not None:
                raise self.packaging_error
            unpacked = target / "ws" / "demo-0.9.12"
            unpacked.mkdir(parents=True)
            (unpacked / "Cargo.toml").write_text(PHASED_PACKAGE)
            return {"demo": unpacked}

        def command(cmd, cwd, env, log, echo=False):
            where = {out / "ws": "the unpacked workspace", root: "the repository"}.get(cwd, str(cwd))
            self.assertEqual(cmd[0], "cargo")
            debug = out / "target-standalone" / "debug"
            self.debug_at_start = debug.exists()
            if log.name == "demo.naive.log":
                (debug / "deps").mkdir(parents=True)
                (debug / "deps" / "demo").write_text("built")
            ran.append((cmd[1:], where, pathlib.Path(env["CARGO_TARGET_DIR"]).relative_to(out).as_posix(), log.name))
            echoed.append(echo)
            work.append(log.name)
            code, output = outputs[log.name]
            log.write_text(output)
            return code, output

        replaced = {
            "release_crates": lambda _root: ["demo"],
            "crate_dirs": lambda root: {"demo": root / "crates" / "demo"},
            "load_manifest": lambda _root: {},
            "toolchain": lambda _root: None,
            "cargo": lambda: "cargo",
            "cargo_config_above": lambda _path: None,
            "package_and_unpack": package,
            "run": command,
        }
        if cargo is not None:
            replaced["cargo"] = lambda: str(cargo)
            del replaced["run"]
        with contextlib.ExitStack() as stack:
            for name, replacement in replaced.items():
                stack.enter_context(unittest.mock.patch.object(pcs, name, replacement))
            yield

    def census(self, out, outputs, phase=None, crates=("demo",), cargo=None):
        """The census's own `census` in that world: (exit code, what it
        printed). `self.ran` holds the commands it started, also when it
        raises."""
        with self.world(out, outputs, self.root, cargo), contextlib.redirect_stdout(io.StringIO()) as printed:
            code = pcs.census(self.root, list(crates), out, "mirror", False, phase)
        return code, printed.getvalue()

    def command_line(self, out, outputs, *arguments):
        """The census command in that world: (exit code, what it wrote to
        standard error)."""
        with self.world(out, outputs, pcs.ROOT), contextlib.redirect_stdout(io.StringIO()), \
                contextlib.redirect_stderr(io.StringIO()) as stderr:
            code = pcs.main(["census", "--out", str(out), "--crate", "demo", *arguments])
        return code, stderr.getvalue()

    def packaged(self, out, outputs=None, cargo=None):
        """Run the packaging step of a phased census in `out`, which must
        pass and start no command; returns what it printed."""
        code, printed = self.census(out, outputs, pcs.CENSUS_PACKAGING, cargo=cargo)
        self.assertEqual((code, self.ran, self.work), (0, [], ["package"]))
        return printed

    def phases(self, out, outputs, upto=None):
        """Run the packaging step in `out` when it has not been run there,
        and then the commands' phases in the census's order, all of them or
        the first `upto`: [(phase, exit code, the commands it started, what
        it printed, whether census.json existed after it)]."""
        if not out.exists():
            self.packaged(out, outputs)
        results = []
        for phase in pcs.CENSUS_PHASES[:upto]:
            code, printed = self.census(out, outputs, phase)
            results.append((phase, code, self.ran, printed, (out / "census.json").exists()))
        return results

    def test_the_unphased_census_runs_its_four_commands_in_its_order_and_writes_its_report(self):
        code, printed = self.census(self.tmp / "whole", phased_outputs())
        self.assertEqual(code, 0)
        self.assertEqual(self.ran, self.COMMANDS)
        self.assertEqual(printed, f"  {'demo':<36}OK\n")
        text = (self.tmp / "whole" / "census.json").read_text()
        row = {
            "crate": "demo", "features": ["test-support"], "stack": "mirror", "problems": [],
            "naive_build": True, "tests_pass": True, "results": [["ok", "2", "0", "0"], ["ok", "1", "0", "1"]],
            "targets": {"doc": 1, "src/lib.rs": 2, "tests/flows.rs": 1},
        }
        self.assertEqual(text, json.dumps([row], indent=2) + "\n")

    def test_the_phases_are_one_per_command_in_the_census_order(self):
        self.assertEqual(pcs.CENSUS_PHASES, ("naive-build", "test", "list-standalone", "list-workspace"))
        self.assertEqual(len(pcs.CENSUS_PHASES), len(self.COMMANDS))
        # A phased census starts with the packaging, a step that is no
        # command of the check.
        self.assertEqual(pcs.CENSUS_PACKAGING, "package")
        self.assertEqual(pcs.CENSUS_STEPS, ("package", "naive-build", "test", "list-standalone", "list-workspace"))
        self.assertEqual(set(pcs.CENSUS_PART_MEMBERS), set(pcs.ISOLATED_STEPS))

    def test_only_the_opted_in_workspace_phase_discards_standalone_debug_before_cargo(self):
        for flag, phased in ((None, True), ("0", True), ("1", False), ("1", True)):
            runner = self.tmp / f"runner-{flag}-{phased}"
            out = runner / "standalone-census"
            debug = out / "target-standalone" / "debug"
            with self.subTest(flag=flag, phased=phased), unittest.mock.patch.dict(os.environ, RUNNER_TEMP=str(runner)):
                os.environ.pop("STANDALONE_CENSUS_DISCARD_DEBUG", None)
                if flag is not None:
                    os.environ["STANDALONE_CENSUS_DISCARD_DEBUG"] = flag
                if phased:
                    self.phases(out, phased_outputs(), upto=3)
                    self.assertTrue(self.debug_at_start)
                    self.assertTrue((debug / "deps" / "demo").is_file())
                code, _ = self.census(out, phased_outputs(), "list-workspace" if phased else None)
                keep = not phased or flag != "1"
                self.assertEqual((code, self.debug_at_start, debug.exists()), (0, keep, keep))

    def test_discard_keeps_the_inputs_and_the_verdict_even_after_a_failed_listing(self):
        for name in ("every command passes", "the standalone listing fails", "the workspace listing fails"):
            runner = self.tmp / name
            out = runner / "standalone-census"
            outputs, expected, _ = self.SCENARIOS[name]
            with self.subTest(name), unittest.mock.patch.dict(os.environ, RUNNER_TEMP=str(runner),
                                                             STANDALONE_CENSUS_DISCARD_DEBUG="1"):
                self.census(runner / "whole", outputs)
                self.phases(out, outputs, upto=3)
                for path in ("target-standalone/package/demo.crate", "target-workspace/debug/deps/demo", "package.log"):
                    (out / path).parent.mkdir(parents=True, exist_ok=True)
                    (out / path).write_text("keep")
                debug = out / "target-standalone" / "debug"
                kept = {p: p.read_bytes() for p in out.rglob("*") if p.is_file() and debug not in p.parents}
                self.assertEqual(self.census(out, outputs, "list-workspace")[0], expected)
                self.assertEqual(self.ran, self.COMMANDS[-1:])
                self.assertFalse(debug.exists())
                self.assertEqual({p: p.read_bytes() for p in kept}, kept)
                self.assertEqual((out / "census.json").read_bytes(), (runner / "whole/census.json").read_bytes())

    def test_discard_needs_a_valid_continuation_under_runner_temp_without_symlinks(self):
        for case in ("no root", "wrong root", "out", "target", "debug", "missing part", "duplicate",
                     "missing manifest", "missing debug"):
            runner = self.tmp / case
            out = runner / "standalone-census"
            target = out / "target-standalone"
            debug = target / "debug"
            with self.subTest(case), unittest.mock.patch.dict(os.environ, RUNNER_TEMP=str(runner),
                                                             STANDALONE_CENSUS_DISCARD_DEBUG="1"):
                self.phases(out, phased_outputs(), upto=3)
                if case == "missing debug":
                    shutil.rmtree(debug)
                    self.assertEqual(self.census(out, phased_outputs(), "list-workspace")[0], 0)
                    continue
                if case == "no root":
                    del os.environ["RUNNER_TEMP"]
                elif case == "wrong root":
                    os.environ["RUNNER_TEMP"] = str(self.tmp)
                elif case == "missing part":
                    pcs.census_part_path(out, "demo", "list-standalone").unlink()
                elif case == "duplicate":
                    pcs.write_census_part(out, "demo", "list-workspace", {"rc": 0, "listing": ""})
                elif case == "missing manifest":
                    (out / "ws/demo-0.9.12/Cargo.toml").unlink()
                else:
                    path = {"out": out, "target": target, "debug": debug}[case]
                    moved = path.rename(runner / "elsewhere")
                    path.symlink_to(moved, target_is_directory=True)
                with self.assertRaises(FileNotFoundError if case == "missing manifest" else pcs.UsageError):
                    self.census(out, phased_outputs(), "list-workspace")
                self.assertEqual(self.ran, [])
                self.assertEqual((debug / "deps" / "demo").read_text(), "built")
                self.assertFalse((out / "census.json").exists())

    WORK = ["package", "demo.naive.log", "demo.test.log", "demo.list-standalone.log", "demo.list-workspace.log"]

    def test_a_checkpoint_cannot_be_added_after_tests_have_run(self):
        out = self.tmp / "late-checkpoint"
        self.packaged(out)
        for phase in ("naive-build", "test"):
            self.census(out, phased_outputs(), phase)
        with self.assertRaisesRegex(pcs.UsageError, "must precede test"):
            self.census(out, phased_outputs(), "test-build")
        self.assertFalse(pcs.census_part_path(out, "demo", "test-build").exists())

    def test_checkpoint_preserves_the_test_command_and_cannot_supply_its_verdict(self):
        for build_rc, test_rc in ((0, 0), (101, 0), (0, 101)):
            with self.subTest(build_rc=build_rc, test_rc=test_rc):
                out = self.tmp / f"checkpoint-{build_rc}-{test_rc}"
                outputs = phased_outputs(test_build=(build_rc, "build log"))
                if test_rc:
                    outputs["demo.test.log"] = (test_rc, "test failed")
                self.packaged(out)
                with self.assertRaisesRegex(pcs.UsageError, "naive-build"):
                    self.census(out, outputs, "test-build")
                self.census(out, outputs, "naive-build")
                code, _ = self.command_line(out, outputs, "--phase", "test-build")
                self.assertEqual(code, int(bool(build_rc)))
                command, cwd, target, _ = self.COMMANDS[1]
                self.assertEqual(self.ran, [([*command, "--no-run"], cwd, target, "demo.test-build.log")])
                part = pcs.read_census_part(out, "demo", "test-build")
                self.assertEqual(part["rc"], build_rc)
                self.assertFalse(pcs.census_part_path(out, "demo", "test").exists())
                with self.assertRaisesRegex(pcs.UsageError, "already has"):
                    self.census(out, outputs, "test-build")
                with self.assertRaisesRegex(pcs.UsageError, "phase .test."):
                    self.census(out, outputs, "list-standalone")
                self.assertEqual(self.census(out, outputs, "test")[0], int(bool(test_rc)))
                self.assertEqual(self.ran, [self.COMMANDS[1]])
                self.census(out, outputs, "list-standalone")
                self.assertEqual(self.census(out, outputs, "list-workspace")[0], int(bool(test_rc)))
                self.assertEqual(pcs.read_census_part(out, "demo", "test-build"), part)

    def test_the_packaging_is_a_step_of_its_own_that_runs_no_command_of_the_check(self):
        out = self.tmp / "phased"
        printed = self.packaged(out)
        self.assertEqual(printed, f"  {'demo':<36}package: unpacked as demo-0.9.12\n")
        # What it leaves: the unpacked workspace, the logs directory, and a
        # part that names the crate's unpacked directory. No report.
        self.assertTrue((out / "ws" / "demo-0.9.12" / "Cargo.toml").is_file())
        self.assertEqual(list((out / "logs").iterdir()), [])
        self.assertEqual([path.name for path in (out / "parts").iterdir()], ["demo.package.json"])
        self.assertEqual(json.loads(pcs.census_part_path(out, "demo", "package").read_text()),
                         {"crate": "demo", "phase": "package", "package": "demo-0.9.12"})
        self.assertFalse((out / "census.json").exists())
        # The first command's phase packages nothing again and takes the
        # directory's name from that part.
        code, _printed = self.census(out, phased_outputs(), "naive-build")
        self.assertEqual((code, self.work), (0, ["demo.naive.log"]))
        self.assertEqual(self.ran, self.COMMANDS[:1])
        self.assertEqual(json.loads(pcs.census_part_path(out, "demo", "naive-build").read_text()),
                         {"crate": "demo", "phase": "naive-build", "rc": 0})

    def test_the_packaging_and_the_commands_phases_do_the_work_of_the_unphased_census_once_in_its_order(self):
        for name, (outputs, _code, _codes) in self.SCENARIOS.items():
            with self.subTest(name):
                self.census(self.tmp / f"whole {name}", outputs)
                self.assertEqual(self.work, self.WORK, "the unphased census: the packaging, then its four commands")
                work = []
                for step in pcs.CENSUS_STEPS:
                    self.census(self.tmp / f"phased {name}", outputs, step)
                    work.append(self.work)
                # The same work in the same order, cut at step boundaries:
                # nothing twice, nothing left out, nothing added.
                self.assertEqual(work, [[piece] for piece in self.WORK])

    def test_a_failed_packaging_fails_its_step_as_it_fails_the_unphased_census(self):
        for name, error, expected in (
            ("cargo package fails", pcs.UsageError("cargo package failed (see package.log)"), 2),
            ("an oversized crate file", pcs.OversizedPackage(["demo: demo-0.9.12.crate is 2 bytes, 1 above"]), 1),
        ):
            with self.subTest(name):
                self.packaging_error = error
                whole, phased = self.tmp / f"whole {name}", self.tmp / f"phased {name}"
                whole_code, whole_said = self.command_line(whole, phased_outputs())
                self.assertEqual((whole_code, self.work), (expected, ["package"]))
                code, said = self.command_line(phased, phased_outputs(), "--phase", "package")
                # The same exit status and the same words, and no command.
                self.assertEqual((code, said, self.work), (whole_code, whole_said, ["package"]))
                self.assertFalse((phased / "parts").exists())
                self.assertFalse((phased / "census.json").exists())
                # The naive build's phase then starts no command: the
                # unphased census does not reach it either.
                self.packaging_error = None
                code, said = self.command_line(phased, phased_outputs(), "--phase", "naive-build")
                self.assertEqual((code, self.work), (2, []))
                self.assertIn("no part of phase `package`", said)

    def test_the_phases_together_run_exactly_the_census_commands_in_its_order(self):
        for name, (outputs, _code, _codes) in self.SCENARIOS.items():
            with self.subTest(name):
                self.census(self.tmp / f"whole {name}", outputs)
                self.assertEqual(self.ran, self.COMMANDS, "the unphased census, whatever its commands answer")
                phases = self.phases(self.tmp / f"phased {name}", outputs)
                self.assertEqual([ran for _phase, _code, ran, _printed, _report in phases],
                                 [[command] for command in self.COMMANDS])

    def test_the_last_phase_writes_the_census_the_unphased_census_writes(self):
        for name, (outputs, expected, codes) in self.SCENARIOS.items():
            with self.subTest(name):
                whole, phased = self.tmp / f"whole {name}", self.tmp / f"phased {name}"
                code, printed = self.census(whole, outputs)
                self.assertEqual(code, expected)
                phases = self.phases(phased, outputs)
                self.assertEqual((phased / "census.json").read_bytes(), (whole / "census.json").read_bytes())
                self.assertEqual([code for _phase, code, _ran, _printed, _report in phases], codes)
                self.assertEqual(codes[-1], expected, "the last phase's exit code is the unphased census's")
                self.assertEqual([report for _phase, _code, _ran, _printed, report in phases],
                                 [False, False, False, True])
                self.assertTrue(phases[-1][3].endswith(printed), phases[-1][3])
                self.assertEqual(sorted(path.name for path in (phased / "logs").iterdir()),
                                 sorted(path.name for path in (whole / "logs").iterdir()))
                self.assertEqual(sorted(path.name for path in (phased / "parts").iterdir()),
                                 sorted(f"demo.{phase}.json" for phase in pcs.CENSUS_STEPS))

    def test_each_phase_writes_its_own_part_with_its_commands_exit_code(self):
        outputs, _code, _codes = self.SCENARIOS["every command fails"]
        out = self.tmp / "phased"
        self.packaged(out, outputs)
        for index, phase in enumerate(pcs.CENSUS_PHASES[:-1]):
            code, printed = self.census(out, outputs, phase)
            self.assertEqual(code, 1)
            part = json.loads(pcs.census_part_path(out, "demo", phase).read_text())
            self.assertEqual((part["crate"], part["phase"], part["rc"]), ("demo", phase, 101))
            self.assertEqual(printed, f"  {'demo':<36}{phase}: exit code 101\n")
            later = pcs.CENSUS_PHASES[index + 1 :]
            self.assertFalse([name for name in later if pcs.census_part_path(out, "demo", name).exists()])

    def test_a_phase_fails_as_its_command_fails_and_the_later_phases_still_run_theirs(self):
        for name, (outputs, expected, codes) in self.SCENARIOS.items():
            with self.subTest(name):
                failed = [0 if outputs[log][0] == 0 else 1 for _cmd, _where, _target, log in self.COMMANDS]
                phases = self.phases(self.tmp / name, outputs)
                # Every phase ran its command, whatever the earlier ones
                # answered, and none passed over a failed command.
                self.assertEqual([len(ran) for _phase, _code, ran, _printed, _report in phases], [1, 1, 1, 1])
                self.assertEqual([code for _phase, code, _ran, _printed, _report in phases][:-1], failed[:-1])
                self.assertEqual(codes[:-1], failed[:-1])
                # The last phase fails on its own command and on any problem
                # of the row: a failed earlier command is one.
                self.assertEqual(phases[-1][1], expected)
                self.assertTrue(not any(failed) or expected == 1, "a failed command never ends in a passed census")

    def test_the_report_exists_only_when_every_part_exists(self):
        outputs = phased_outputs()
        out = self.tmp / "phased"
        for index, phase in enumerate(pcs.CENSUS_STEPS):
            self.assertFalse((out / "census.json").exists(), f"before phase {phase}")
            self.census(out, outputs, phase)
            written = sorted(path.name for path in (out / "parts").iterdir())
            self.assertEqual(written, sorted(f"demo.{name}.json" for name in pcs.CENSUS_STEPS[: index + 1]))
            self.assertEqual((out / "census.json").exists(), phase == pcs.CENSUS_STEPS[-1])
        # A part says which crate's and which phase's it is, is one object
        # (the report is a list of rows) and is not named as the report.
        for phase in pcs.CENSUS_STEPS:
            path = pcs.census_part_path(out, "demo", phase)
            part = json.loads(path.read_text())
            self.assertIsInstance(part, dict)
            self.assertEqual((part["crate"], part["phase"]), ("demo", phase))
            self.assertEqual((path.parent, path.name), (out / "parts", f"demo.{phase}.json"))
        self.assertIsInstance(json.loads((out / "census.json").read_text()), list)
        self.assertFalse((out / "parts" / "census.json").exists())

    def test_a_missing_earlier_part_fails_the_assembly_closed(self):
        last = pcs.CENSUS_PHASES[-1]
        for missing in pcs.CENSUS_STEPS[:-1]:
            with self.subTest(missing=missing):
                out = self.tmp / f"without {missing}"
                self.phases(out, phased_outputs(), upto=3)
                pcs.census_part_path(out, "demo", missing).unlink()
                with self.assertRaises(pcs.UsageError) as refused:
                    self.census(out, phased_outputs(), last)
                self.assertIn(f"no part of phase `{missing}`", str(refused.exception))
                self.assertEqual(self.ran, [], "the last command is not run for a census that cannot be assembled")
                self.assertFalse((out / "census.json").exists())
                self.assertFalse(pcs.census_part_path(out, "demo", last).exists())

    def test_the_command_exits_2_and_writes_no_report_without_an_earlier_part(self):
        out = self.tmp / "phased"
        for phase in pcs.CENSUS_STEPS[:-1]:
            self.assertEqual(self.command_line(out, phased_outputs(), "--phase", phase), (0, ""))
        pcs.census_part_path(out, "demo", "test").unlink()
        code, stderr = self.command_line(out, phased_outputs(), "--phase", pcs.CENSUS_PHASES[-1])
        self.assertEqual(code, 2)
        self.assertIn("no part of phase `test`", stderr)
        self.assertEqual(self.ran, [])
        self.assertFalse((out / "census.json").exists())

    def test_the_command_run_once_per_phase_writes_the_report_of_the_command_run_whole(self):
        for name, (outputs, expected, expected_codes) in self.SCENARIOS.items():
            with self.subTest(name):
                whole, phased = self.tmp / f"whole {name}", self.tmp / f"phased {name}"
                self.assertEqual(self.command_line(whole, outputs), (expected, ""))
                commands = self.ran
                codes, ran = [], []
                for phase in pcs.CENSUS_STEPS:
                    codes.append(self.command_line(phased, outputs, "--phase", phase)[0])
                    ran += self.ran
                self.assertEqual(codes, [0, *expected_codes], "the packaging passes; each command's phase as its command")
                self.assertEqual(ran, commands)
                self.assertEqual(commands, self.COMMANDS)
                self.assertEqual((phased / "census.json").read_bytes(), (whole / "census.json").read_bytes())

    def test_a_part_that_is_not_its_phases_own_fails_the_assembly_closed(self):
        package = {"crate": "demo", "phase": "package", "package": "demo-0.9.12"}
        naive = {"crate": "demo", "phase": "naive-build", "rc": 0}
        test = {"crate": "demo", "phase": "test", "rc": 0, "results": []}
        listing = {"crate": "demo", "phase": "list-standalone", "rc": 0, "listing": ""}
        for name, phase, text in (
            ("not JSON", "test", "{"),
            ("not an object", "test", "[]"),
            ("another crate's", "test", json.dumps({**test, "crate": "other"})),
            ("another phase's", "test", json.dumps(listing)),
            ("no exit code", "test", json.dumps({key: value for key, value in test.items() if key != "rc"})),
            ("an exit code that is text", "test", json.dumps({**test, "rc": "0"})),
            ("an exit code that is a truth value", "test", json.dumps({**test, "rc": False})),
            ("no results", "test", json.dumps({key: value for key, value in test.items() if key != "results"})),
            ("no listing", "list-standalone", json.dumps({key: value for key, value in listing.items() if key != "listing"})),
            ("no package directory", "package", json.dumps({key: value for key, value in package.items() if key != "package"})),
            ("a package directory that is not text", "package", json.dumps({**package, "package": 7})),
            ("no exit code of the naive build", "naive-build", json.dumps({key: value for key, value in naive.items() if key != "rc"})),
            ("empty", "package", ""),
        ):
            with self.subTest(name):
                out = self.tmp / name
                self.phases(out, phased_outputs(), upto=3)
                pcs.census_part_path(out, "demo", phase).write_text(text)
                with self.assertRaises(pcs.UsageError):
                    self.census(out, phased_outputs(), pcs.CENSUS_PHASES[-1])
                self.assertEqual(self.ran, [])
                self.assertFalse((out / "census.json").exists())

    def test_a_phase_out_of_order_or_run_again_is_refused_before_its_command(self):
        fresh = self.tmp / "fresh"
        for phase in pcs.CENSUS_PHASES:
            with self.subTest(first=phase):
                with self.assertRaises(pcs.UsageError):
                    self.census(fresh, phased_outputs(), phase)
                self.assertEqual(self.work, [], "no packaging and no command without the packaging step")
                self.assertFalse(fresh.exists())
        out = self.tmp / "phased"
        self.phases(out, phased_outputs(), upto=1)
        with self.assertRaises(pcs.UsageError) as skipped:
            self.census(out, phased_outputs(), "list-standalone")
        self.assertIn("no part of phase `test`", str(skipped.exception))
        self.assertEqual(self.ran, [])
        # The packaging makes the directory, as the unphased census does,
        # and like it refuses a directory that exists.
        with self.assertRaises(FileExistsError):
            self.census(out, phased_outputs(), "package")
        self.assertEqual(self.work, [])
        with self.assertRaises(pcs.UsageError) as again:
            self.census(out, phased_outputs(), "naive-build")
        self.assertIn("already has the part of phase `naive-build`", str(again.exception))
        self.assertEqual(self.work, [])
        self.census(out, phased_outputs(), "test")
        with self.assertRaises(pcs.UsageError) as again:
            self.census(out, phased_outputs(), "test")
        self.assertIn("already has the part of phase `test`", str(again.exception))
        self.assertEqual(self.ran, [])

    def test_a_phase_is_of_exactly_one_crate(self):
        for crates in ((), ("demo", "other")):
            for phase in ("package", "naive-build"):
                with self.subTest(crates=crates, phase=phase):
                    with self.assertRaises(pcs.UsageError):
                        self.census(self.tmp / "out", phased_outputs(), phase, crates=crates)
                    self.assertEqual(self.work, [])
                    self.assertFalse((self.tmp / "out").exists())

    def test_a_phase_passes_its_commands_output_through_and_the_unphased_census_does_not(self):
        self.census(self.tmp / "whole", phased_outputs())
        self.assertEqual(self.echoed, [False, False, False, False])
        self.packaged(self.tmp / "phased")
        self.assertEqual(self.echoed, [])
        for phase in pcs.CENSUS_PHASES:
            self.census(self.tmp / "phased", phased_outputs(), phase)
            self.assertEqual(self.echoed, [True], phase)

    def test_passing_a_commands_output_through_changes_neither_what_it_returns_nor_its_log(self):
        # Both streams, a carriage return, a line that reads like a workflow
        # command, an empty line, a last line without a newline, a failure.
        script = (
            "import sys\n"
            "def say(stream, text):\n"
            "    stream.write(text)\n"
            "    stream.flush()\n"
            "say(sys.stderr, '   Compiling demo v0.9.12\\n')\n"
            "say(sys.stdout, 'test tests::alpha ... ok\\r\\n::error::a line of the command\\n\\n')\n"
            "say(sys.stderr, 'warning: unused\\n')\n"
            "say(sys.stdout, 'the last line has no newline')\n"
            "sys.exit(3)\n"
        )
        output = ("   Compiling demo v0.9.12\ntest tests::alpha ... ok\n::error::a line of the command\n\n"
                  "warning: unused\nthe last line has no newline")
        results = {}
        for name, arguments in (("as before", {}), ("quiet", {"echo": False}), ("passed through", {"echo": True})):
            log = self.tmp / f"{name}.log"
            with contextlib.redirect_stdout(io.StringIO()) as printed:
                code, returned = pcs.run([sys.executable, "-c", script], self.tmp, dict(os.environ), log, **arguments)
            results[name] = (code, returned, log.read_bytes(), printed.getvalue())
        self.assertEqual(results["as before"], results["quiet"])
        self.assertEqual(results["quiet"][:2], (3, output))
        self.assertEqual(results["quiet"][3], "", "nothing is printed unless asked")
        self.assertEqual(results["passed through"][:3], results["quiet"][:3], "the return and the log's bytes")
        passed = results["passed through"][3].splitlines()
        self.assertEqual(passed, [pcs.ECHO_PREFIX + line for line in output.split("\n")])
        self.assertFalse([line for line in passed if line.startswith("::")], "no line can be read as a workflow command")

    def stand_in_cargo(self):
        """A program the census runs as cargo: it answers the census's four
        commands for the crate `demo` on both streams, as cargo does, with a
        carriage return, a line that reads like a workflow command and a last
        line without a newline among its lines. Returns (its path, command
        log -> the lines it writes)."""
        test = ("     Running unittests src/lib.rs\ntest tests::alpha ... ok\n::error::a line of the command\n\n"
                "warning: unused\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out")
        lines = {
            "demo.naive.log": ["   Compiling demo v0.9.12", "    Finished `test` profile"],
            "demo.test.log": test.split("\n"),
            "demo.list-standalone.log": phased_listing("demo-0.9.12").splitlines(),
            "demo.list-workspace.log": phased_listing("crates/demo").splitlines(),
        }
        path = self.tmp / "cargo-stand-in"
        path.write_text(
            f"#!{sys.executable}\n"
            "import sys\n"
            f"STANDALONE = {phased_listing('demo-0.9.12')!r}\n"
            f"WORKSPACE = {phased_listing('crates/demo')!r}\n"
            "arguments = sys.argv[1:]\n"
            "def say(stream, text):\n"
            "    stream.write(text)\n"
            "    stream.flush()\n"
            "if '--no-run' in arguments:\n"
            "    say(sys.stderr, '   Compiling demo v0.9.12\\n')\n"
            "    say(sys.stderr, '    Finished `test` profile\\n')\n"
            "elif '--no-fail-fast' in arguments:\n"
            "    say(sys.stderr, '     Running unittests src/lib.rs\\n')\n"
            "    say(sys.stdout, 'test tests::alpha ... ok\\r\\n::error::a line of the command\\n\\n')\n"
            "    say(sys.stderr, 'warning: unused\\n')\n"
            "    say(sys.stdout, 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')\n"
            "elif '--list' in arguments:\n"
            "    say(sys.stdout, WORKSPACE if any('workspace-tests' in word for word in arguments) else STANDALONE)\n"
            "else:\n"
            "    sys.exit(2)\n"
        )
        path.chmod(0o755)
        return path, lines

    def test_the_phases_logs_parts_and_report_are_the_same_with_and_without_the_passing_through(self):
        cargo, lines = self.stand_in_cargo()
        out = self.tmp / "census"
        run = pcs.run

        def written():
            """What the census left in `out`, which is then removed: the same
            path again, so the logs' own lines about it are the same."""
            kept = {path.relative_to(out).as_posix(): path.read_bytes()
                    for directory in ("logs", "parts") if (out / directory).is_dir()
                    for path in sorted((out / directory).iterdir())}
            kept["census.json"] = (out / "census.json").read_bytes()
            shutil.rmtree(out)
            return kept

        def phased():
            results = [self.census(out, None, phase, cargo=cargo) for phase in pcs.CENSUS_STEPS]
            return [code for code, _printed in results], "".join(printed for _code, printed in results), written()

        with unittest.mock.patch.object(pcs, "run", lambda cmd, cwd, env, log, echo=False: run(cmd, cwd, env, log)):
            quiet_codes, quiet_printed, quiet = phased()
        codes, printed, passed = phased()
        self.assertEqual((codes, quiet_codes), ([0, 0, 0, 0, 0], [0, 0, 0, 0, 0]))
        # Every log, every part and the report: the same bytes.
        self.assertEqual(passed, quiet)
        self.assertEqual(sorted(passed), sorted(
            ["census.json", *(f"logs/{log}" for log in lines), *(f"parts/demo.{phase}.json" for phase in pcs.CENSUS_STEPS)]))
        self.assertEqual(json.loads(passed["census.json"])[0]["results"], [["ok", "2", "0", "0"]])
        # What was passed through is every line of every command, in order,
        # each behind the prefix; without it nothing of a command is printed.
        self.assertEqual([line[len(pcs.ECHO_PREFIX):] for line in printed.splitlines() if line.startswith(pcs.ECHO_PREFIX)],
                         [line for log in lines for line in lines[log]])
        self.assertFalse([line for line in printed.splitlines() if line.startswith("::")])
        self.assertNotIn(pcs.ECHO_PREFIX, quiet_printed)
        self.assertEqual([line for line in printed.splitlines() if not line.startswith(pcs.ECHO_PREFIX)],
                         quiet_printed.splitlines())
        # The unphased census passes nothing through and writes the same
        # logs and the same report.
        code, whole_printed = self.census(out, None, cargo=cargo)
        whole = written()
        self.assertEqual((code, whole_printed), (0, f"  {'demo':<36}OK\n"))
        self.assertEqual(whole, {name: content for name, content in passed.items() if not name.startswith("parts/")})

    def test_the_census_command_hands_the_phase_to_the_census(self):
        crates = ["first", "demo", "last"]
        self.assertEqual(census_starts(["--crate", "demo"], crates), (0, ["demo"], None))
        for phase in pcs.CENSUS_STEPS:
            self.assertEqual(census_starts(["--crate", "demo", "--phase", phase], crates), (0, ["demo"], phase))
        with self.assertRaises(SystemExit) as refused, contextlib.redirect_stderr(io.StringIO()):
            pcs.main(["census", "--out", "unused", "--crate", "demo", "--phase", "tests"])
        self.assertEqual(refused.exception.code, 2)


class CensusJobPhases(unittest.TestCase):
    """The isolated job's census runs as one step per phase; the partition
    jobs' censuses run whole."""

    ISOLATE = "long"
    # Each value beside its total: memory, swap, the disk, and the load
    # beside the processor count.
    RESOURCES = re.compile(
        r"resources phase=(\S+) at=(start|running|end) utc=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ "
        r"mem_available_mib=(\d+|unknown) mem_total_mib=(\d+|unknown) "
        r"swap_free_mib=(\d+|unknown) swap_total_mib=(\d+|unknown) "
        r"disk_free_mib=(\d+|unknown) disk_total_mib=(\d+|unknown) "
        r"load=(\d+\.\d\d,\d+\.\d\d,\d+\.\d\d|unknown) cpus=(\d+|unknown)"
    )

    def crates(self):
        return [f"crate-{index:02d}" for index in range(1, 12)] + [self.ISOLATE] + ["crate-12", "crate-13"]

    def test_the_isolated_job_hands_each_phase_to_the_census_of_its_crate_alone(self):
        crates = self.crates()
        self.assertEqual(job_starts(crates, pcj.ISOLATED, 8, self.ISOLATE), (0, ["--crate", self.ISOLATE]))
        for phase in pcs.ISOLATED_STEPS:
            with self.subTest(phase=phase):
                code, arguments = job_starts(crates, pcj.ISOLATED, 8, self.ISOLATE, phase)
                self.assertEqual((code, arguments), (0, ["--crate", self.ISOLATE, "--phase", phase]))
                self.assertEqual(census_starts(arguments, crates), (0, [self.ISOLATE], phase))

    def test_the_partition_jobs_start_the_commands_they_started_before_the_phases(self):
        crates = self.crates()
        expected = {
            "1": "crate-01 crate-09",
            "2": "crate-02 crate-10",
            "3": "crate-03 crate-11",
            "4": "crate-04",
            "5": "crate-05 crate-12",
            "6": "crate-06 crate-13",
            "7": "crate-07",
            "8": "crate-08",
        }
        for job, names in expected.items():
            with self.subTest(job=job), \
                    unittest.mock.patch.object(pcj, "start_census", return_value=3) as start, \
                    contextlib.redirect_stdout(io.StringIO()) as printed:
                code = pcj.run(crates, job, 8, self.ISOLATE, pathlib.Path("/census-out"))
                self.assertEqual(code, 3, "the census's exit code is the step's")
                (command,), _ = start.call_args
                self.assertEqual(command, [
                    "make",
                    "published-crates-standalone-census",
                    "STANDALONE_CENSUS_OUT=/census-out",
                    "STANDALONE_CENSUS_ARGS=" + " ".join(f"--crate {name}" for name in names.split()),
                ])
                self.assertEqual(printed.getvalue(), f"job {job} of 8: {names}\n")
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            pcj.plan(crates, 8, self.ISOLATE, pcs.ISOLATED_STEPS)
        self.assertEqual(printed.getvalue().splitlines()[:9],
                         [*(f"{job}: {names}" for job, names in expected.items()), f"isolated: {self.ISOLATE}"])

    def test_only_the_isolated_job_has_phases_and_only_the_census_phases(self):
        crates = self.crates()
        for job, isolate, listed, phase in (
            ("1", self.ISOLATE, crates, "test"),
            ("3", self.ISOLATE, crates, "package"),
            ("8", self.ISOLATE, crates, "naive-build"),
            (pcj.ISOLATED, self.ISOLATE, crates, "tests"),
            (pcj.ISOLATED, self.ISOLATE, crates, ""),
            (pcj.ISOLATED, self.ISOLATE, [name for name in crates if name != self.ISOLATE], "test"),
        ):
            with self.subTest(job=job, phase=phase):
                self.assertEqual(job_starts(listed, job, 8, isolate, phase), (2, None))

    def test_the_command_passes_the_phase_through_and_refuses_one_for_a_partition(self):
        census = unittest.mock.Mock(release_crates=lambda _root: self.crates(), ISOLATED_STEPS=pcs.ISOLATED_STEPS)
        for job, code, started in ((pcj.ISOLATED, 0, 1), ("3", 2, 0)):
            with self.subTest(job=job), \
                    unittest.mock.patch.object(pcj, "start_census", return_value=0) as start, \
                    unittest.mock.patch.object(pcj, "census_module", return_value=census), \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(pcj.main(["run", "--job", job, "--partitions", "8", "--isolate", self.ISOLATE,
                                           "--out", "/census-out", "--phase", "list-standalone"]), code)
                self.assertEqual(start.call_count, started)
                if started:
                    (command,), _ = start.call_args
                    self.assertEqual(command[-1], f"STANDALONE_CENSUS_ARGS=--crate {self.ISOLATE} --phase list-standalone")

    def test_the_plan_prints_the_phases_after_the_jobs(self):
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            self.assertEqual(pcj.plan(self.crates(), 8, self.ISOLATE, pcs.ISOLATED_STEPS), 0)
        lines = printed.getvalue().splitlines()
        self.assertEqual([line.split(":")[0] for line in lines[:-1]], pcj.jobs(8))
        self.assertEqual(lines[-2], f"isolated: {self.ISOLATE}")
        self.assertEqual(
            lines[-1],
            "isolated phases, one step each, in this order: package naive-build test-build test list-standalone list-workspace")
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            self.assertEqual(pcj.main(["plan", "--partitions", "8", "--isolate", workflow_census_jobs()[2]]), 0)
        self.assertEqual(printed.getvalue().splitlines()[-1], lines[-1])

    def phase_prints(self, out, phase="test", during=None):
        """What the isolated job prints for a phase whose census runs until
        a resource line has been printed while it ran. `during` is called in
        the census, before it waits."""
        printed = io.StringIO()

        def census(_command):
            if during is not None:
                during()
            deadline = time.monotonic() + 30
            while " at=running " not in printed.getvalue() and time.monotonic() < deadline:
                time.sleep(0.005)
            return 7

        with unittest.mock.patch.object(pcj, "start_census", side_effect=census), \
                unittest.mock.patch.object(pcj, "RESOURCE_INTERVAL_SECONDS", 0.01), \
                contextlib.redirect_stdout(printed):
            code = pcj.run(self.crates(), pcj.ISOLATED, 8, self.ISOLATE, out, phase, pcs.ISOLATED_STEPS)
        self.assertEqual(code, 7, "the census's exit code is the step's")
        return printed.getvalue().splitlines()

    def kept_while_running(self, log, earlier=0):
        """The kept file's lines once it holds, after its first `earlier`
        lines, a line printed while the phase ran: read while the phase
        still runs."""
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            lines = log.read_text().splitlines() if log.is_file() else []
            if any(" at=running " in line for line in lines[earlier:]):
                return lines
            time.sleep(0.005)
        return []

    def test_a_phase_prints_the_runners_resources_at_its_start_every_interval_and_at_its_end(self):
        self.assertEqual(pcj.RESOURCE_INTERVAL_SECONDS, 60.0)
        out = pathlib.Path(tempfile.mkdtemp(prefix="census-resources-"))
        self.addCleanup(shutil.rmtree, out)
        lines = self.phase_prints(out / "census")
        self.assertEqual(lines[0], f"job isolated of 8: {self.ISOLATE}, phase test")
        readings = [self.RESOURCES.fullmatch(line) for line in lines[1:]]
        self.assertTrue(all(readings), lines)
        self.assertEqual({reading.group(1) for reading in readings}, {"test"})
        at = [reading.group(2) for reading in readings]
        self.assertEqual((at[0], at[-1]), ("start", "end"))
        self.assertGreaterEqual(len(at), 3)
        self.assertEqual(set(at[1:-1]), {"running"})
        if pathlib.Path("/proc/meminfo").is_file():
            self.assertFalse([line for line in lines[1:] if "unknown" in line], "every value is read on Linux")
            for reading in readings:
                available, total, swap_free, swap_total, disk_free, disk_total = (int(reading.group(n)) for n in range(3, 9))
                self.assertLessEqual(available, total)
                self.assertLessEqual(swap_free, swap_total)
                self.assertLessEqual(disk_free, disk_total)
                self.assertGreaterEqual(int(reading.group(10)), 1)
        # No census directory yet: the lines are printed, and nothing is made.
        self.assertFalse((out / "census").exists())

    def test_a_phases_resource_lines_are_kept_as_they_are_printed_with_the_logs_the_upload_takes(self):
        out = pathlib.Path(tempfile.mkdtemp(prefix="census-resources-"))
        self.addCleanup(shutil.rmtree, out)
        log = out / "logs" / "resources.log"
        seen = []

        def census_makes_the_logs_directory():
            # As the packaging step's census does, after the step's first line.
            (out / "logs").mkdir()
            seen.append(self.kept_while_running(log))

        first = self.phase_prints(out, "package", census_makes_the_logs_directory)[1:]
        # While the phase ran the file held its lines so far, the first one
        # (printed before the directory existed) included, and no end line:
        # a phase that never ends leaves them.
        self.assertGreaterEqual(len(seen[0]), 2)
        self.assertEqual(seen[0], first[: len(seen[0])])
        self.assertIn(" at=start ", seen[0][0])
        self.assertFalse([line for line in seen[0] if " at=end " in line])
        self.assertEqual(log.read_text().splitlines(), first)
        second = self.phase_prints(out, "test", lambda: seen.append(self.kept_while_running(log, len(first))))[1:]
        self.assertEqual(seen[1], (first + second)[: len(seen[1])])
        self.assertGreater(len(seen[1]), len(first))
        self.assertFalse([line for line in seen[1][len(first):] if " at=end " in line])
        self.assertEqual(log.read_text().splitlines(), first + second)

    def test_a_resource_line_that_cannot_be_kept_does_not_fail_the_phase(self):
        out = pathlib.Path(tempfile.mkdtemp(prefix="census-resources-"))
        self.addCleanup(shutil.rmtree, out)
        (out / "logs" / "resources.log").mkdir(parents=True)
        lines = self.phase_prints(out)
        self.assertTrue(all(self.RESOURCES.fullmatch(line) for line in lines[1:]), lines)
        self.assertEqual(list((out / "logs" / "resources.log").iterdir()), [])

    def test_a_census_that_runs_whole_prints_no_resource_line(self):
        with unittest.mock.patch.object(pcj, "start_census", return_value=0), \
                contextlib.redirect_stdout(io.StringIO()) as printed:
            for job in pcj.jobs(8):
                pcj.run(self.crates(), job, 8, self.ISOLATE, pathlib.Path("/census-out"))
        self.assertNotIn("resources", printed.getvalue())
        self.assertNotIn("phase", printed.getvalue())


class CensusJobs(unittest.TestCase):
    """Every release crate is tested by exactly one job of the census
    workflow, whatever the release list becomes."""

    ISOLATE = "long"

    def crates(self, count=20, at=12):
        """A release list of `count` crates with the isolated one at entry `at`."""
        names = [f"crate-{index:02d}" for index in range(1, count)]
        return names[: at - 1] + [self.ISOLATE] + names[at - 1 :]

    def assert_covered(self, crates, partitions=8, isolate=None):
        isolate = isolate or self.ISOLATE
        selections = job_selections(crates, partitions, isolate)
        self.assertEqual(coverage_problems(crates, selections, partitions, isolate), [])
        return selections

    def test_the_release_list_with_the_workflows_own_jobs(self):
        jobs, partitions, isolate = workflow_census_jobs()
        crates = pcs.release_crates(SCRIPT.parent.parent)
        self.assertEqual(jobs, pcj.jobs(partitions))
        self.assertIn(isolate, crates)
        selections = self.assert_covered(crates, partitions, isolate)
        self.assertEqual([job for job, names in selections.items() if isolate in names], [pcj.ISOLATED])
        self.assertEqual(selections[pcj.ISOLATED], [isolate])

    def test_shared_builds_follow_the_peer_when_the_release_list_moves(self):
        crates = ["meerkat-mob-pack", "meerkat-machine-codegen", "meerkat-mob", "meerkat-mob-adaptive"]
        for prefix in ([], ["new"], [f"new-{i}" for i in range(7)]):
            selected = self.assert_covered(prefix + crates, isolate="meerkat-mob")
            peer_job = selected[str((len(prefix) + 3) % 8 + 1)]
            self.assertEqual([name for name in peer_job if name in crates], [crates[0], crates[1], crates[3]])

    def test_absent_peer_does_not_drop_a_crate_or_select_an_empty_census(self):
        crates = ["meerkat-machine-kernels", "meerkat-mob", "meerkat-live", "meerkat-llm-core"]
        selected = self.assert_covered(crates, isolate="meerkat-mob")
        self.assertEqual(selected["1"], ["meerkat-machine-kernels"])
        self.assertEqual(selected["3"], ["meerkat-live", "meerkat-llm-core"])
        self.assertEqual(job_starts(crates, "4", 8, "meerkat-mob"), (0, None))

    def test_other_partition_counts_and_isolates_keep_the_original_stride(self):
        crates = ["meerkat-anthropic", "meerkat-mob", "meerkat-gemini"]
        self.assert_covered(crates, 3, "meerkat-mob")
        self.assert_covered(crates, 8, "meerkat-gemini")
        self.assert_covered(crates, 8, "meerkat-anthropic")

    def test_a_crate_added_at_the_front(self):
        self.assert_covered(["crate-new", *self.crates()])

    def test_a_crate_added_in_the_middle(self):
        crates = self.crates()
        self.assert_covered(crates[:9] + ["crate-new"] + crates[9:])

    def test_a_crate_added_at_the_end(self):
        self.assert_covered([*self.crates(), "crate-new"])

    def test_a_crate_removed(self):
        crates = self.crates()
        self.assert_covered(crates[:3] + crates[4:])

    def test_two_crates_swapped(self):
        crates = self.crates()
        crates[2], crates[15] = crates[15], crates[2]
        self.assert_covered(crates)

    def test_the_isolated_crate_at_another_entry_lands_in_another_partition(self):
        for at, job in ((1, "1"), (12, "4"), (20, "4"), (8, "8")):
            with self.subTest(at=at):
                crates = self.crates(at=at)
                selections = self.assert_covered(crates)
                ordinary = census_selects(["--shard", f"{job}/8"], crates)[1]
                self.assertIn(self.ISOLATE, ordinary)
                self.assertEqual(selections[job], [name for name in ordinary if name != self.ISOLATE])

    def test_the_isolated_crate_alone_in_its_partition_leaves_a_job_that_starts_no_census(self):
        crates = self.crates(count=12, at=8)
        self.assertEqual(census_selects(["--shard", "8/8"], crates)[1], [self.ISOLATE])
        self.assertEqual(job_starts(crates, "8", 8, self.ISOLATE), (0, None))
        self.assertEqual(self.assert_covered(crates)["8"], [])

    def test_a_list_shorter_than_the_partition_count(self):
        crates = self.crates(count=5, at=3)
        selections = self.assert_covered(crates)
        self.assertEqual([job for job, names in selections.items() if names == []], ["3", "6", "7", "8"])
        for job in ("6", "7", "8"):
            self.assertEqual(job_starts(crates, job, 8, self.ISOLATE), (0, None))

    def test_an_isolated_name_the_list_no_longer_has_fails_its_job_and_leaves_the_partitions_whole(self):
        crates = [name for name in self.crates() if name != self.ISOLATE]
        selections = job_selections(crates, 8, self.ISOLATE)
        self.assertIsNone(selections.pop(pcj.ISOLATED))
        self.assertEqual(job_starts(crates, pcj.ISOLATED, 8, self.ISOLATE), (2, None))
        tested = [name for names in selections.values() for name in names]
        self.assertEqual(sorted(tested), sorted(crates))
        for job, names in selections.items():
            self.assertEqual(names, census_selects(["--shard", f"{job}/8"], crates)[1])

    def test_a_job_without_a_crate_never_reaches_the_census_as_every_crate(self):
        crates = self.crates()
        # Why: the census with no `--crate` tests the whole list.
        self.assertEqual(census_selects([], crates), (0, crates))
        with self.assertRaises(pcj.UsageError):
            pcj.census_arguments([])
        with self.assertRaises(pcj.UsageError):
            pcj.census_command([], pathlib.Path("/census-out"))
        for job in pcj.jobs(8):
            code, arguments = job_starts(crates, job, 8, self.ISOLATE)
            self.assertEqual(code, 0)
            self.assertEqual(arguments[0], "--crate")
            self.assertEqual(arguments[::2], ["--crate"] * (len(arguments) // 2))
            self.assertTrue(all(pcj.CRATE_NAME.fullmatch(name) for name in arguments[1::2]))
            self.assertNotIn("--shard", arguments)

    def test_an_unusable_request_is_a_usage_error(self):
        crates = self.crates()
        for job, partitions, isolate, listed in (
            ("9", 8, self.ISOLATE, crates),
            ("0", 8, self.ISOLATE, crates),
            ("", 8, self.ISOLATE, crates),
            ("1/8", 8, self.ISOLATE, crates),
            ("1", 0, self.ISOLATE, crates),
            ("1", 8, "", crates),
            ("1", 8, "two words", crates),
            ("1", 8, "--shard", crates),
            ("1", 8, self.ISOLATE, [*crates, crates[0]]),
            ("1", 8, self.ISOLATE, [*crates, "bad name"]),
        ):
            with self.subTest(job=job, partitions=partitions, isolate=isolate):
                self.assertEqual(job_starts(listed, job, partitions, isolate), (2, None))

    def test_the_command_fails_closed_and_starts_nothing_on_a_usage_error(self):
        with unittest.mock.patch.object(pcj, "start_census") as start, \
                unittest.mock.patch.object(pcj, "census_module", return_value=unittest.mock.Mock(
                    release_crates=lambda _root: self.crates())), \
                contextlib.redirect_stderr(io.StringIO()) as err:
            code = pcj.main(["run", "--job", "1", "--partitions", "8", "--isolate", "", "--out", "/census-out"])
        self.assertEqual(code, 2)
        self.assertIn("--isolate must name a crate", err.getvalue())
        start.assert_not_called()

    def test_the_check_fails_when_the_stride_is_applied_a_second_time(self):
        crates = self.crates()
        selections = job_selections(crates, 8, self.ISOLATE, extra=("--shard", "2/8"))
        self.assertNotEqual(coverage_problems(crates, selections, 8, self.ISOLATE), [])

    def test_the_check_fails_when_the_isolated_crate_stays_in_its_partition(self):
        crates = self.crates()
        selections = {str(k): census_selects(["--shard", f"{k}/8"], crates)[1] for k in range(1, 9)}
        selections[pcj.ISOLATED] = [self.ISOLATE]
        self.assertIn(f"{self.ISOLATE} is tested 2 times", coverage_problems(crates, selections, 8, self.ISOLATE))

    def test_the_check_fails_when_a_job_tests_every_crate(self):
        crates = self.crates()
        selections = job_selections(crates, 8, self.ISOLATE)
        selections["3"] = census_selects([], crates)[1]
        self.assertNotEqual(coverage_problems(crates, selections, 8, self.ISOLATE), [])


class CensusWorkflow(unittest.TestCase):
    """published-crates-standalone.yml starts every census through the jobs
    script, names the isolated crate once, and its gate needs every job."""

    def lines(self):
        return [line for line in CENSUS_WORKFLOW.read_text().splitlines() if not line.lstrip().startswith("#")]

    def test_the_makefile_recipe_hands_the_out_directory_and_the_arguments_to_the_census(self):
        # Unquoted: the shell splits the arguments into the census's words.
        # A recipe without them would start a census of every crate.
        self.assertEqual(census_recipe(), [
            "@$(PYTHON) scripts/published_crates_standalone.py census "
            "--out $(STANDALONE_CENSUS_OUT) $(STANDALONE_CENSUS_ARGS)"
        ])

    def test_no_job_may_fail_and_leave_the_gate_green(self):
        self.assertNotIn("continue-on-error", "\n".join(self.lines()))

    # The jobs script gets the same arguments inside the memory guard.
    RUN = (
        'python3 scripts/published_crates_standalone_jobs.py run --job "${{ matrix.shard }}" '
        '--partitions 8 --isolate "${STANDALONE_CENSUS_ISOLATED}" '
        '--out "${{ runner.temp }}/standalone-census"'
    ).split()
    STOP_CACHE = "sccache --stop-server >/dev/null 2>&1 || true;"

    def phase_command(self, phase):
        command = [*self.RUN, "--phase", phase]
        if phase == pcs.CENSUS_PACKAGING:
            return command
        return [*self.STOP_CACHE.split(), "bash", "scripts/run-memory-limited", f"census-{phase}", *command]

    def test_only_the_workspace_listing_discards_the_standalone_build(self):
        flag = 'STANDALONE_CENSUS_DISCARD_DEBUG: "1"'
        text = "\n".join(self.lines())
        self.assertEqual(text.count("STANDALONE_CENSUS_DISCARD_DEBUG"), 1)
        step = text.split("      - name: " + self.LATER_PHASES[-1] + "\n")[1].split("      - name: ", 1)[0]
        self.assertIn("        env:\n          " + flag + "\n", step)

    def test_only_the_isolated_build_serializes_compilers(self):
        jobs = [line.strip() for line in self.lines() if "CARGO_BUILD_JOBS" in line]
        self.assertEqual(jobs, ["CARGO_BUILD_JOBS: ${{ matrix.shard == 'isolated' && '1' || '4' }}"])

    OUT = "${{ runner.temp }}/standalone-census"
    PHASE_IF = "${{ matrix.shard == 'isolated' }}"
    # The naive build: when the packaging step itself passed, whatever the
    # upload after the packaging did, and not after a cancel.
    NAIVE_IF = "${{ !cancelled() && matrix.shard == 'isolated' && steps.packaging.outcome == 'success' }}"
    LATER_PHASE_IF = "${{ !cancelled() && matrix.shard == 'isolated' }}"
    UPLOAD_IF = "${{ always() && matrix.shard == 'isolated' }}"
    PACKAGING = "Standalone census, packaging (before phase 1)"
    PACKAGING_UPLOAD = "Upload census parts after the packaging"
    NAIVE = "Standalone census, phase 1 of 4 (naive build)"
    LATER_PHASES = ["Standalone census, phase 2 of 4 (build with declared features)",
                    "Standalone census, phase 2 of 4 (tests)",
                    "Standalone census, phase 3 of 4 (standalone test names)",
                    "Standalone census, phase 4 of 4 (workspace test names, report)"]
    # The steps every job of the matrix ran before the phases, in order.
    EVERY_JOBS_STEPS = ["Checkout", "Setup Rust", "Setup sccache", "Setup mold linker", "Cache cargo",
                        "Standalone census", "Upload census report"]
    GATE = """\
  gate:
    name: Published crates standalone gate
    needs: census
    if: ${{ !cancelled() }}
    runs-on: ubuntu-24.04
    timeout-minutes: 5
    steps:
      - name: Require every census shard
        env:
          CENSUS_RESULT: ${{ needs.census.result }}
        run: |
          if [[ "${CENSUS_RESULT}" != "success" ]]; then
            echo "The standalone census did not pass on every shard (result: ${CENSUS_RESULT})." >&2
            exit 1
          fi
          echo "Every published crate's tests pass from its package at ${GITHUB_SHA}."
"""

    def test_the_phases_are_guarded_to_the_isolated_job_and_the_other_jobs_run_what_they_ran(self):
        self.assertEqual(pcj.ISOLATED, "isolated")
        steps = workflow_census_steps()
        confined = [step for step in steps
                    if step["if"] in (self.PHASE_IF, self.NAIVE_IF, self.LATER_PHASE_IF, self.UPLOAD_IF)]
        others = [step for step in steps if step not in confined]
        # Every step the phases added runs in the isolated job alone.
        self.assertEqual(len(confined), 2 * len(pcs.ISOLATED_STEPS))
        self.assertEqual([step["name"] for step in others], self.EVERY_JOBS_STEPS)
        # The other jobs' steps are the ones they had: no condition, except
        # that the one-step census leaves the isolated job to the phases and
        # the report is uploaded whatever the outcome.
        conditions = {step["name"]: step["if"] for step in others if step["if"] is not None}
        self.assertEqual(conditions, {"Standalone census": "${{ matrix.shard != 'isolated' }}",
                                      "Upload census report": "${{ always() }}"})
        whole = next(step for step in others if step["name"] == "Standalone census")
        self.assertEqual(whole["run"], self.RUN)

    def test_a_failed_phase_fails_the_job_and_the_gate_as_a_failed_census_does(self):
        text = "\n".join(self.lines())
        steps = workflow_census_steps()
        phases = [step for step in steps if step["run"] is not None and "--phase" in step["run"]]
        # A phase's exit status is its step's: nothing forgives it, and the
        # later phases start whatever it was (only a cancelled job stops them).
        self.assertNotIn("continue-on-error", text)
        self.assertNotIn("|| true", text.replace(self.STOP_CACHE, ""))
        # The packaging starts only when what is before it passed, and the
        # naive build only when the packaging step passed: the one-step
        # census does not build after a failed packaging either.
        self.assertEqual([step["if"] for step in phases],
                         [self.PHASE_IF, self.NAIVE_IF, *[self.LATER_PHASE_IF] * 4])
        for step, phase in zip(phases, pcs.ISOLATED_STEPS, strict=True):
            self.assertEqual(step["run"], self.phase_command(phase))
        # The gate is the one it was: it reads the census job's result.
        self.assertTrue(CENSUS_WORKFLOW.read_text().endswith(self.GATE))

    @staticmethod
    def started(steps, shard, failing=(), cancelled_before=None):
        """The names of the census job's steps that start in the job of
        `shard`, by the conditions the workflow states, when the steps named
        in `failing` fail and every other step that starts passes, and the
        run is cancelled before the step `cancelled_before`.

        The conditions are evaluated as GitHub documents them: a condition
        without a status function carries an implicit `success()`, true
        while no earlier step failed and the run is not cancelled;
        `always()` is true; `!cancelled()` is true unless the run was
        cancelled; `steps.<id>.outcome` is the named earlier step's own
        result (success, failure, or skipped when it did not start). This
        is that documented behaviour written down, not a run of it; a
        condition of another form fails the row, so a new form is modelled
        before it is relied on."""
        failed = cancelled = False
        outcomes, started = {}, []
        for step in steps:
            cancelled = cancelled or step["name"] == cancelled_before
            terms = []
            if step["if"] is not None:
                assert step["if"].startswith("${{") and step["if"].endswith("}}"), step["if"]
                terms = [term.strip() for term in step["if"][3:-2].split("&&")]
            starts = True
            if not any(term in ("always()", "!cancelled()", "success()") for term in terms):
                starts = not failed and not cancelled
            for term in terms:
                outcome = re.fullmatch(r"steps\.([a-z_]+)\.outcome == '(success|failure|skipped)'", term)
                if term == "always()":
                    value = True
                elif term == "!cancelled()":
                    value = not cancelled
                elif term == "success()":
                    value = not failed and not cancelled
                elif term in ("matrix.shard == 'isolated'", "matrix.shard != 'isolated'"):
                    value = (shard == "isolated") == ("==" in term)
                elif outcome is not None:
                    assert outcome.group(1) in outcomes, f"{step['name']} reads a step that is not before it: {term}"
                    value = outcomes[outcome.group(1)] == outcome.group(2)
                else:
                    raise AssertionError(f"{step['name']}: a condition this row does not model: {term!r}")
                starts = starts and value
            result = "skipped"
            if starts:
                started.append(step["name"])
                result = "failure" if step["name"] in failing else "success"
                failed = failed or result == "failure"
            if step["id"] is not None:
                outcomes[step["id"]] = result
        return started

    def test_the_naive_build_starts_exactly_when_the_packaging_step_itself_passed(self):
        text = "\n".join(self.lines())
        steps = workflow_census_steps()
        names = [step["name"] for step in steps]
        for name in (self.PACKAGING, self.PACKAGING_UPLOAD, self.NAIVE, *self.LATER_PHASES):
            self.assertIn(name, names)
        # The packaging step is the one step with an id, and the naive build
        # reads that step's own outcome. No step's failure is forgiven.
        self.assertEqual({step["name"]: step["id"] for step in steps if step["id"] is not None},
                         {self.PACKAGING: "packaging"})
        self.assertEqual(steps[names.index(self.NAIVE)]["if"], self.NAIVE_IF)
        self.assertNotIn("continue-on-error", text)

        def isolated(**what):
            return self.started(steps, pcj.ISOLATED, **what)

        # Every step passes: the isolated job starts everything but the
        # one-step census.
        self.assertEqual(isolated(), [name for name in names if name != "Standalone census"])
        # The upload after the packaging fails: the naive build still starts
        # (on main no upload stood before the first build), and so do the
        # later phases.
        started = isolated(failing=[self.PACKAGING_UPLOAD])
        self.assertIn(self.NAIVE, started)
        self.assertEqual([name for name in self.LATER_PHASES if name in started], self.LATER_PHASES)
        # The packaging fails: no naive build, as in the one-step census.
        # Its upload runs, and the later phases start (and stop on the
        # missing part: the census's own rows).
        started = isolated(failing=[self.PACKAGING])
        self.assertNotIn(self.NAIVE, started)
        self.assertIn(self.PACKAGING_UPLOAD, started)
        self.assertEqual([name for name in self.LATER_PHASES if name in started], self.LATER_PHASES)
        # A setup step fails: neither the packaging nor the naive build.
        started = isolated(failing=["Setup Rust"])
        self.assertNotIn(self.PACKAGING, started)
        self.assertNotIn(self.NAIVE, started)
        # Cancelled after a packaging that passed: no command's phase starts,
        # the uploads do.
        started = isolated(cancelled_before=self.PACKAGING_UPLOAD)
        self.assertIn(self.PACKAGING, started)
        self.assertFalse([name for name in (self.NAIVE, *self.LATER_PHASES) if name in started])
        self.assertIn(self.PACKAGING_UPLOAD, started)
        self.assertIn("Upload census report", started)
        # The naive build fails: the later phases still start.
        started = isolated(failing=[self.NAIVE])
        self.assertEqual([name for name in self.LATER_PHASES if name in started], self.LATER_PHASES)
        # Build failure still records the checkpoint and runs the real tests.
        started = isolated(failing=[self.LATER_PHASES[0]])
        self.assertIn("Upload census parts after the declared-feature build", started)
        self.assertIn(self.LATER_PHASES[1], started)
        # A numbered job starts the steps it always had, also when its
        # census fails, and none of the isolated job's.
        self.assertEqual(self.started(steps, "3"), self.EVERY_JOBS_STEPS)
        self.assertEqual(self.started(steps, "3", failing=["Standalone census"]), self.EVERY_JOBS_STEPS)

    def test_a_phases_upload_is_named_as_a_part_and_only_the_last_step_uploads_the_report(self):
        text = "\n".join(self.lines())
        steps = workflow_census_steps()
        uploads = [step for step in steps if step["artifact"] is not None]
        report = "published-crates-standalone-${{ matrix.shard }}"
        self.assertEqual([step["artifact"] for step in uploads][-1], report)
        self.assertEqual(uploads[-1]["name"], "Upload census report")
        for upload in uploads[:-1]:
            with self.subTest(upload=upload["name"]):
                self.assertEqual(upload["if"], self.UPLOAD_IF)
                self.assertRegex(upload["artifact"], r"^published-crates-standalone-\$\{\{ matrix\.shard \}\}-phase-[0-4]-\S+$")
                self.assertNotEqual(upload["artifact"], report)
                self.assertFalse([path for path in upload["paths"] if "census.json" in path])
        self.assertEqual([step["name"] for step in steps if any("census.json" in path for path in step["paths"])],
                         ["Upload census report"])
        self.assertEqual(text.count("census.json"), 1)
        # Nothing in the workflow reads an uploaded part back: the gate has
        # the job's result, which the last phase's report decides.
        self.assertNotIn("download-artifact", text)
        gate = text.split("\n  gate:\n", 1)[1]
        self.assertFalse([word for word in ("parts", "phase", "artifact", "census.json") if word in gate])

    def test_every_job_starts_its_census_through_the_jobs_script(self):
        text = "\n".join(self.lines())
        started = [step for step in workflow_census_steps() if step["run"] is not None]
        # The partitions run their census whole, in one step; every other
        # step that runs anything is a phase of the isolated job's census.
        whole = [step for step in started if "--phase" not in step["run"]]
        self.assertEqual([(step["name"], step["if"], step["run"]) for step in whole],
                         [("Standalone census", f"${{{{ matrix.shard != '{pcj.ISOLATED}' }}}}", self.RUN)])
        for step in started:
            self.assertEqual(step["run"].count(self.RUN[1]), 1, step["name"])
        self.assertNotIn("STANDALONE_CENSUS_ARGS", text)
        self.assertNotIn("--shard", text)
        self.assertNotIn("published-crates-standalone-census", text)

    def test_the_isolated_job_runs_one_step_per_phase_in_the_census_order_and_uploads_after_each(self):
        steps = workflow_census_steps()
        names = [step["name"] for step in steps]
        phased = [index for index, step in enumerate(steps) if step["run"] is not None and "--phase" in step["run"]]
        # Keep the original commands in order with one build checkpoint.
        self.assertEqual([steps[index]["run"] for index in phased],
                         [self.phase_command(phase) for phase in pcs.ISOLATED_STEPS])
        self.assertEqual([steps[index]["name"] for index in phased], [
            "Standalone census, packaging (before phase 1)",
            "Standalone census, phase 1 of 4 (naive build)",
            "Standalone census, phase 2 of 4 (build with declared features)",
            "Standalone census, phase 2 of 4 (tests)",
            "Standalone census, phase 3 of 4 (standalone test names)",
            "Standalone census, phase 4 of 4 (workspace test names, report)",
        ])
        # Phase, its upload, the next phase, its upload, ..., then the report.
        first = names.index("Standalone census") + 1
        self.assertEqual(phased, list(range(first, first + 2 * len(pcs.ISOLATED_STEPS), 2)))
        report = names.index("Upload census report")
        self.assertEqual(report, phased[-1] + 2)
        self.assertEqual(report, len(steps) - 1)
        parts = pcs.census_part_path(pathlib.Path(self.OUT), "crate", "phase").parent.as_posix()
        self.assertEqual(parts, f"{self.OUT}/parts")
        for number, index, phase in zip((0, 1, 2, 2, 3, 4), phased, pcs.ISOLATED_STEPS, strict=True):
            with self.subTest(phase=phase):
                step, upload = steps[index], steps[index + 1]
                # The packaging starts when the job's setup passed, and the
                # naive build when the packaging passed (the one-step census
                # builds nothing after a failed packaging); a later command's
                # phase also after a failed phase, as the one-step census
                # runs its later commands after a failed one.
                self.assertEqual(step["if"], (self.PHASE_IF, self.NAIVE_IF)[number] if number <= 1 else self.LATER_PHASE_IF)
                self.assertIsNone(step["uses"])
                # After the phase whatever its outcome, and only in this job.
                self.assertEqual(upload["if"], self.UPLOAD_IF)
                self.assertIsNone(upload["run"])
                self.assertEqual(upload["uses"], steps[report]["uses"])
                self.assertEqual(upload["artifact"],
                                 f"published-crates-standalone-${{{{ matrix.shard }}}}-phase-{number}-{phase}")
                self.assertEqual(upload["paths"], [parts, f"{self.OUT}/logs"])
        artifacts = [step["artifact"] for step in steps if step["artifact"] is not None]
        self.assertEqual(len(artifacts), len(pcs.ISOLATED_STEPS) + 1)
        self.assertEqual(len(set(artifacts)), len(artifacts), "an artifact name of its own per upload")
        # The report's upload is every job's, as before the phases.
        self.assertEqual((steps[report]["if"], steps[report]["artifact"], steps[report]["paths"]),
                         ("${{ always() }}", "published-crates-standalone-${{ matrix.shard }}",
                          [f"{self.OUT}/census.json", f"{self.OUT}/logs"]))

    def test_the_isolated_crate_is_named_once(self):
        _jobs, _partitions, isolate = workflow_census_jobs()
        self.assertEqual([line.strip() for line in self.lines() if isolate in line],
                         [f"STANDALONE_CENSUS_ISOLATED: {isolate}"])

    def test_the_jobs_have_names_and_reports_of_their_own_and_the_gate_needs_them_all(self):
        text = "\n".join(self.lines())
        jobs, partitions, _isolate = workflow_census_jobs()
        self.assertEqual(len(set(jobs)), partitions + 1)
        self.assertIn("name: Standalone census (${{ matrix.shard }}${{ matrix.shard != 'isolated' && '/8' || '' }})", text)
        self.assertIn("name: published-crates-standalone-${{ matrix.shard }}\n", text)
        self.assertIn("      fail-fast: false\n", text)
        census, gate = text.split("\n  gate:\n", 1)
        self.assertEqual(census.count("\n  census:\n"), 1)
        self.assertIn("    needs: census\n", gate)
        self.assertIn("CENSUS_RESULT: ${{ needs.census.result }}", gate)
        self.assertIn('if [[ "${CENSUS_RESULT}" != "success" ]]; then', gate)


if __name__ == "__main__":
    unittest.main()
