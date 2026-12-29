#!/usr/bin/env python3
"""Regression tests for release version bump and staging ownership."""

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


SCRIPTS = Path(__file__).parent


class ReleaseVersionScriptsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        (self.root / "scripts").mkdir()
        (self.root / "sdk/python").mkdir(parents=True)
        (self.root / "sdk/typescript").mkdir(parents=True)
        (self.root / "crates/meerkat-meta").mkdir(parents=True)
        (self.root / "crates/meta-store-conformance").mkdir(parents=True)
        (self.root / "docs/sdks").mkdir(parents=True)
        (self.root / "crates/meerkat-meta/src").mkdir()

        for name in (
            "bump-sdk-versions.sh",
            "release-hook.sh",
            "verify-version-parity.sh",
        ):
            destination = self.root / "scripts" / name
            shutil.copy2(SCRIPTS / name, destination)
            destination.chmod(0o755)

        repo_cargo = self.root / "scripts/repo-cargo"
        repo_cargo.write_text('#!/usr/bin/env bash\nexec cargo "$@"\n')
        repo_cargo.chmod(0o755)

        # The crate manifest sits where the scripts read Meta's version from:
        # crates/meerkat-meta/Cargo.toml below Meta's root (meta/ in the
        # monorepo), as in the real tree.
        (self.root / "crates/meerkat-meta/Cargo.toml").write_text(
            '[package]\nname = "meerkat-meta"\nversion = "0.8.1"\nedition = "2024"\n'
        )
        (self.root / "crates/meerkat-meta/src/lib.rs").write_text("")
        (self.root / "sdk/python/pyproject.toml").write_text(
            '[project]\nname = "meerkat-meta"\nversion = "0.8.0"\n'
        )
        (self.root / "sdk/typescript/package.json").write_text(
            json.dumps({"name": "@rkat/meta-sdk", "version": "0.8.0"}, indent=2)
            + "\n"
        )
        (self.root / "sdk/typescript/package-lock.json").write_text(
            json.dumps(
                {
                    "name": "@rkat/meta-sdk",
                    "version": "0.8.0",
                    "packages": {"": {"version": "0.8.0"}},
                },
                indent=2,
            )
            + "\n"
        )
        (self.root / "crates/meerkat-meta/BUILD.bazel").write_text(
            'rustc_env = {"CARGO_PKG_VERSION": "0.8.0"}\n'
        )
        # A SECOND generated BUILD.bazel, because one is not a test of the
        # defect. bump-sdk-versions.sh used to sed meerkat-meta's file by
        # name and release-hook.sh used to stage it by name, so
        # crates/meta-store-conformance/BUILD.bazel drifted a release behind from
        # the moment that crate existed. With a single-crate fixture both the
        # broken and the fixed script pass.
        (self.root / "crates/meta-store-conformance").mkdir(parents=True, exist_ok=True)
        (self.root / "crates/meta-store-conformance/BUILD.bazel").write_text(
            'rustc_env = {"CARGO_PKG_VERSION": "0.8.0"}\n'
        )
        (self.root / "MODULE.bazel").write_text(
            'module(\n    name = "meerkat_meta",\n    version = "0.8.0",\n)\n'
        )
        (self.root / "docs/quickstart.mdx").write_text(
            'meerkat-meta = "0.8.0"\n'
        )
        (self.root / "docs/sdks/rust.mdx").write_text(
            'meerkat-meta = "0.8.0"\n'
        )
        # Meta Forge names Meta's version for its Guide and its development pin.
        (self.root / "installer/launchkit").mkdir(parents=True)
        (self.root / "installer/launchkit/guide_sdk.py").write_text(
            '"""Fixture."""\nSELECTED_VERSION = "0.8.0"\n'
        )
        (self.root / "installer/pyproject.toml").write_text(
            '[project]\nname = "meta-forge"\nversion = "0.3.1"\n'
            'dependencies = [\n  "fastapi>=0.115,<1",\n  "meerkat-meta==0.8.0",\n]\n'
        )

        self.run_command("git", "init", "-q")
        self.run_command("git", "config", "user.email", "test@example.com")
        self.run_command("git", "config", "user.name", "Release Script Test")
        self.run_command("git", "add", ".")
        self.run_command("git", "commit", "-qm", "fixture")

    def tearDown(self):
        self.temp.cleanup()

    def run_command(self, *args, check=True, extra_env=None, cwd=None):
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(self.root / "target")
        # A None value removes the variable.
        for key, value in (extra_env or {}).items():
            if value is None:
                env.pop(key, None)
            else:
                env[key] = value
        result = subprocess.run(
            args,
            cwd=cwd or self.root,
            env=env,
            capture_output=True,
            text=True,
        )
        if check and result.returncode != 0:
            self.fail(
                f"command failed ({result.returncode}): {' '.join(args)}\n"
                f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
            )
        return result

    def test_release_hook_bumps_and_stages_bazel_module_version(self):
        self.run_command(
            "scripts/release-hook.sh", "0.8.1", extra_env={"DRY_RUN": "false"}
        )

        module = (self.root / "MODULE.bazel").read_text()
        self.assertIn('version = "0.8.1"', module)

        staged = self.run_command(
            "git", "diff", "--cached", "--name-only"
        ).stdout.splitlines()
        self.assertIn("MODULE.bazel", staged)
        self.assertIn("docs/quickstart.mdx", staged)
        self.assertIn("docs/sdks/rust.mdx", staged)

        # EVERY generated BUILD.bazel, bumped and staged. The conformance crate
        # is the one the old hardcoded paths missed, so asserting it is what
        # makes this a test of the defect rather than of the happy path.
        for crate in ("meerkat-meta", "meta-store-conformance"):
            build_file = f"crates/{crate}/BUILD.bazel"
            self.assertIn(
                '"CARGO_PKG_VERSION": "0.8.1"',
                (self.root / build_file).read_text(),
                f"{build_file} was not bumped",
            )
            self.assertIn(build_file, staged, f"{build_file} was not staged")

        # And nothing generated may be left dirty: a release commit that omits
        # a regenerated file ships a version its build files disagree with.
        dirty = self.run_command(
            "git", "diff", "--name-only"
        ).stdout.splitlines()
        self.assertNotIn("crates/meta-store-conformance/BUILD.bazel", dirty)
        self.assertNotIn("crates/meerkat-meta/BUILD.bazel", dirty)
        self.assertIn(
            'meerkat-meta = "=0.8.1"',
            (self.root / "docs/quickstart.mdx").read_text(),
        )
        # Meta Forge's Guide version and development pin move with Meta's.
        self.assertIn('SELECTED_VERSION = "0.8.1"', (self.root / "installer/launchkit/guide_sdk.py").read_text())
        project = (self.root / "installer/pyproject.toml").read_text()
        self.assertIn('"meerkat-meta==0.8.1"', project)
        self.assertIn('version = "0.3.1"', project, "Forge's own version is not Meta's")
        self.assertIn("installer/launchkit/guide_sdk.py", staged)
        self.assertIn("installer/pyproject.toml", staged)

        self.run_command("scripts/verify-version-parity.sh")

    ROOT_MODULE = b'module(name = "meerkat", version = "0.7.0")\n'
    PUBLISHED_INPUT = "meta/installer/release/inputs.json"

    def joined_repository(self, files=None, published=None):
        """The repository that holds Meta beside the other products, as one commit.

        Meta's fixture stands under meta/. The top level holds the pin check
        with its configuration, the only Bazel module, and two Connect
        manifests that pin Meta's packages. `files` adds further files by
        their path from the top level. `published` adds a published release
        input that names that Meta release, with what the check reads to judge
        it: the products, and Meta's changelog, which stamps 0.8.0 and 0.7.9,
        so that 0.8.0 is the release before the 0.8.1 the hook bumps to.
        """
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        top = Path(holder.name)
        shutil.copytree(
            self.root,
            top / "meta",
            ignore=shutil.ignore_patterns(".git", "target", "MODULE.bazel"),
        )
        # In the joined repository Core owns the only Bazel module.
        (top / "MODULE.bazel").write_bytes(self.ROOT_MODULE)
        (top / "scripts").mkdir()
        shutil.copy2(
            SCRIPTS.parent.parent / "scripts/check_inrepo_version_pins.py",
            top / "scripts/check_inrepo_version_pins.py",
        )
        workspace = '[workspace]\nresolver = "3"\nmembers = ["meta/crates/meerkat-meta"]\n'
        # As in the real configuration: the check's own description quotes
        # example pins, which are no pins of this tree.
        config = {
            "schema_version": 1,
            "allow": [
                {
                    "path": "scripts/check_inrepo_version_pins.py",
                    "reason": "The check's own description quotes example pins.",
                }
            ],
        }
        files = dict(files or {})
        if published is not None:
            workspace += '\n[workspace.package]\nversion = "0.7.0"\n'
            config["published_release_inputs"] = {
                "reason": "A published release's assets are pinned after its publication.",
                "paths": ["meta/installer/release/**"],
            }
            files["ci/products.json"] = json.dumps(
                {
                    "schema_version": 1,
                    "products": [
                        {"name": "core", "root": "", "tag_prefix": "v"},
                        {"name": "meta", "root": "meta", "tag_prefix": "meta-v"},
                    ],
                }
            )
            files["meta/CHANGELOG.md"] = (
                "# Changelog\n\n## [Unreleased]\n\n"
                "## [0.8.0] - 2026-01-28\n\n- A note.\n\n"
                "## [0.7.9] - 2026-01-27\n\n- A note.\n"
            )
            url = (
                "https://github.com/lukacf/meerkat/releases/download/"
                f"meta-v{published}/checksums.sha256"
            )
            files[self.PUBLISHED_INPUT] = (
                json.dumps({"manifest": {"url": url}}, indent=2) + "\n"
            )
        files["ci/inrepo-version-pins.json"] = json.dumps(config, indent=2) + "\n"
        (top / "Cargo.toml").write_text(workspace)
        manifest = top / "connect/sdk/typescript/package.json"
        project = top / "connect/sdk/python/pyproject.toml"
        manifest.parent.mkdir(parents=True)
        project.parent.mkdir(parents=True)
        manifest.write_text(
            json.dumps(
                {
                    "name": "@rkat/toolkit",
                    "version": "0.8.0",
                    "peerDependencies": {"@rkat/meta-sdk": ">=0.8.0 <0.9.0"},
                },
                indent=2,
            )
            + "\n"
        )
        project.write_text(
            '[project]\nname = "meerkat-toolkit"\nversion = "0.8.0"\n\n'
            '[project.optional-dependencies]\nnative-host = ["meerkat-meta==0.8.0"]\n'
        )
        for path, text in files.items():
            target = top / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text)
        self.run_command("git", "init", "-q", cwd=top)
        self.run_command("git", "config", "user.email", "test@example.com", cwd=top)
        self.run_command("git", "config", "user.name", "Release Script Test", cwd=top)
        self.run_command("git", "add", ".", cwd=top)
        self.run_command("git", "commit", "-qm", "fixture", cwd=top)
        return top

    def release_in(self, top, check=True):
        """Meta's release hook for 0.8.1, run from the top level of the joined repository."""
        return self.run_command(
            "meta/scripts/release-hook.sh",
            "0.8.1",
            cwd=top,
            check=check,
            extra_env={"DRY_RUN": "false"},
        )

    def staged_in(self, top):
        return self.run_command(
            "git", "diff", "--cached", "--name-only", cwd=top
        ).stdout.splitlines()

    def assertStoppedBeforeStaging(self, top, hook):
        """The hook ended with the check's failure: the bump is made, nothing is staged, and a second run is not skipped."""
        self.assertEqual(hook.returncode, 1, hook.stdout + hook.stderr)
        # The hook's own line ends what it prints, and names the list of moved
        # manifests where the run keeps one.
        last = hook.stderr.rstrip().splitlines()[-1]
        self.assertTrue(
            last.startswith(
                "release-hook: the in-repo pin check fails on the bumped tree; nothing is staged"
            ),
            hook.stderr,
        )
        self.assertEqual(
            "named in meta/.release-hook-moved-pins, which that run removes." in last,
            (top / "meta/.release-hook-moved-pins").exists(),
            last,
        )
        self.assertNotIn("release-hook: staging SDK version files", hook.stdout)
        self.assertEqual(self.staged_in(top), [])
        self.assertFalse((top / "meta/.release-hook-done").exists())
        # The stop comes after the bump, which a bump by hand still completes.
        self.assertIn(
            'version = "0.8.1"', (top / "meta/sdk/python/pyproject.toml").read_text()
        )

    def test_release_hook_stops_on_a_pin_the_bump_cannot_move(self):
        # The bump moves the pins of dependency manifests and goes on past one
        # it cannot move, here a requirement in prose. A release must not: the
        # hook runs the top level's pin check on the bumped tree and stops
        # before it stages anything. Without that step the release commit was
        # made, and the pin first failed in the checks of its pull request.
        readme = "connect/README.md"
        top = self.joined_repository({readme: "Install `meerkat-meta==0.8.0`.\n"})

        hook = self.release_in(top, check=False)

        self.assertStoppedBeforeStaging(top, hook)
        # Printed by the bump, which goes on past it, and again by the hook's
        # own run of the check, which stops on it.
        self.assertEqual(
            hook.stderr.count(
                f"{readme}:1: requirement meerkat-meta==0.8.0: pins meerkat-meta 0.8.0, "
                "below its version 0.8.1 in this tree"
            ),
            2,
            hook.stderr,
        )
        # The bump moved the pins of two manifests outside Meta's root before
        # the stop. The next run's bump finds them moved and names none, so
        # the stopped run keeps their names for the run that completes.
        moved = [
            "connect/sdk/python/pyproject.toml",
            "connect/sdk/typescript/package.json",
        ]
        kept = top / "meta/.release-hook-moved-pins"
        self.assertEqual(
            kept.read_text(), "".join(f"0.8.1\t{path}\n" for path in moved)
        )

        # With the pin put right the same command completes and stages the
        # release, with the manifests the stopped run moved.
        (top / readme).write_text("Install `meerkat-meta==0.8.1`.\n")
        rerun = self.release_in(top)
        self.assertNotIn("moved in-repo pins in", rerun.stdout)
        staged = self.staged_in(top)
        self.assertIn("meta/sdk/python/pyproject.toml", staged)
        for path in moved:
            self.assertIn(path, staged, f"{path} was moved by the stopped run and not staged")
        # The file put right by hand is not the hook's to stage.
        self.assertEqual(
            self.run_command("git", "diff", "--name-only", cwd=top).stdout.splitlines(),
            [readme],
        )
        self.assertFalse(kept.exists())
        self.assertEqual((top / "meta/.release-hook-done").read_text(), "0.8.1\n")

    def test_release_hook_names_the_kept_list_only_where_a_run_keeps_one(self):
        # The closing line of a stopped run points at the list of moved
        # manifests. A run whose bump moves none keeps no list, and its
        # closing line names no file that is not there.
        top = self.joined_repository({"connect/README.md": "Install `meerkat-meta==0.8.0`.\n"})
        kept = top / "meta/.release-hook-moved-pins"

        first = self.release_in(top, check=False)
        self.assertStoppedBeforeStaging(top, first)
        self.assertTrue(kept.exists())

        # The manifests are moved by now; with the list taken away, a second
        # run's bump moves nothing and has nothing to keep.
        kept.unlink()
        second = self.release_in(top, check=False)
        self.assertStoppedBeforeStaging(top, second)
        self.assertFalse(kept.exists())
        self.assertNotIn(".release-hook-moved-pins", second.stderr)

    def test_release_hook_stages_no_file_kept_for_another_version(self):
        # The names a stopped run keeps belong to its version. A list left by
        # a release that was given up names files this run did not move: they
        # are not staged, whatever has changed in them since.
        readme = "connect/README.md"
        top = self.joined_repository({readme: "Notes.\n"})
        (top / "meta/.release-hook-moved-pins").write_text(f"0.7.5\t{readme}\n")
        (top / readme).write_text("Notes, changed by hand.\n")

        self.release_in(top)

        staged = self.staged_in(top)
        self.assertNotIn(readme, staged)
        self.assertIn("connect/sdk/python/pyproject.toml", staged)
        self.assertFalse((top / "meta/.release-hook-moved-pins").exists())

    def test_release_hook_completes_when_a_kept_file_is_gone(self):
        # A file a stopped run moved can be gone by the run that completes, as
        # when the manifest was removed in between. Its name is passed over: a
        # path that matches nothing would end the staging with an error.
        top = self.joined_repository()
        (top / "meta/.release-hook-moved-pins").write_text("0.8.1\tconnect/gone/package.json\n")

        self.release_in(top)

        staged = self.staged_in(top)
        self.assertIn("connect/sdk/python/pyproject.toml", staged)
        self.assertIn("connect/sdk/typescript/package.json", staged)
        self.assertEqual((top / "meta/.release-hook-done").read_text(), "0.8.1\n")

    MOVED_BY_THE_BUMP = [
        "connect/sdk/python/pyproject.toml",
        "connect/sdk/typescript/package.json",
    ]

    def assertEndedWithTheBump(self, top, hook, status):
        """The hook ended where its bump failed: with the bump's status and report, and nothing staged."""
        self.assertEqual(hook.returncode, status, hook.stdout + hook.stderr)
        last = (hook.stderr.rstrip().splitlines() or [""])[-1]
        self.assertTrue(
            last.startswith(
                f"release-hook: the version bump ended with status {status}; nothing is staged"
            ),
            hook.stderr,
        )
        self.assertEqual(
            "named in meta/.release-hook-moved-pins, which that run removes." in last,
            (top / "meta/.release-hook-moved-pins").exists(),
            last,
        )
        self.assertNotIn("release-hook: checking the in-repo version pins", hook.stdout)
        self.assertNotIn("release-hook: staging SDK version files", hook.stdout)
        self.assertEqual(self.staged_in(top), [])
        self.assertFalse((top / "meta/.release-hook-done").exists())

    def test_release_hook_keeps_the_names_a_bump_moved_before_a_write_failed(self):
        # The bump's pin check names each manifest as it writes it. When a
        # write fails, the bump ends with an error after it has moved the
        # manifests before that one. The hook takes their names from the
        # bump's report before it ends, so that the run after the repair
        # stages them: that run's bump finds them moved and names none.
        if os.geteuid() == 0:
            self.skipTest("a privileged user writes a read-only file, so this write cannot be made to fail")
        top = self.joined_repository()
        first, second = self.MOVED_BY_THE_BUMP
        (top / second).chmod(0o444)

        hook = self.release_in(top, check=False)

        self.assertEndedWithTheBump(top, hook, 2)
        self.assertIn(f"moved in-repo pins in {first}", hook.stdout)
        self.assertNotIn(f"moved in-repo pins in {second}", hook.stdout)
        self.assertIn("Permission denied", hook.stderr)
        kept = top / "meta/.release-hook-moved-pins"
        self.assertEqual(kept.read_text(), f"0.8.1\t{first}\n")

        # With the file writable again the same command completes. Its bump
        # moves and names the manifest that was left; the hook stages both.
        (top / second).chmod(0o644)
        rerun = self.release_in(top)
        self.assertNotIn(f"moved in-repo pins in {first}", rerun.stdout)
        self.assertIn(f"moved in-repo pins in {second}", rerun.stdout)
        staged = self.staged_in(top)
        for path in self.MOVED_BY_THE_BUMP:
            self.assertIn(path, staged, f"{path} was moved by the bump and not staged")
        self.assertEqual(
            self.run_command("git", "diff", "--name-only", cwd=top).stdout.splitlines(), []
        )
        self.assertFalse(kept.exists())
        self.assertEqual((top / "meta/.release-hook-done").read_text(), "0.8.1\n")

    def test_release_hook_ends_with_a_failed_bumps_status_and_keeps_what_it_named(self):
        # Whatever ends the bump, the hook prints the bump's report, keeps the
        # manifests the report names, and ends with the bump's own status. A
        # bump that names none leaves no list, and the closing line names no
        # file that is not there. Status 1 is what most failing steps end
        # with. The bump passes over that status from its own pin check, where
        # it means a finding; from the bump as a whole it is a failure like
        # any other.
        top = self.joined_repository()
        bump = top / "meta/scripts/bump-sdk-versions.sh"
        real = bump.read_text()
        first, second = self.MOVED_BY_THE_BUMP
        kept = top / "meta/.release-hook-moved-pins"

        bump.write_text("#!/usr/bin/env bash\necho 'Bumping SDK versions'\nexit 1\n")
        nothing_moved = self.release_in(top, check=False)
        self.assertEndedWithTheBump(top, nothing_moved, 1)
        self.assertIn("Bumping SDK versions", nothing_moved.stdout)
        self.assertFalse(kept.exists())
        self.assertNotIn(".release-hook-moved-pins", nothing_moved.stderr)

        bump.write_text(
            "#!/usr/bin/env bash\n"
            f"echo 'moved in-repo pins in {first}'\n"
            "echo 'the bump ends here' >&2\n"
            "exit 4\n"
        )
        one_moved = self.release_in(top, check=False)
        self.assertEndedWithTheBump(top, one_moved, 4)
        self.assertIn(f"moved in-repo pins in {first}", one_moved.stdout)
        self.assertEqual(kept.read_text(), f"0.8.1\t{first}\n")

        # The bump as it is completes the release, with a name it now gives a
        # second time: the manifests are staged, the kept one among them.
        bump.write_text(real)
        self.release_in(top)
        staged = self.staged_in(top)
        for path in self.MOVED_BY_THE_BUMP:
            self.assertIn(path, staged)
        self.assertFalse(kept.exists())
        self.assertEqual((top / "meta/.release-hook-done").read_text(), "0.8.1\n")

    def test_release_hook_stops_when_published_release_inputs_are_a_second_release_behind(self):
        # Files that record a published release move only by a refresh after a
        # publication. They may name the release before the version a bump
        # moves to; one release further behind, the refresh after the last
        # publication was skipped, and the bump of the next release stops in
        # the hook, before a release commit is made.
        top = self.joined_repository(published="0.7.9")

        hook = self.release_in(top, check=False)

        self.assertStoppedBeforeStaging(top, hook)
        self.assertIn(
            f"{self.PUBLISHED_INPUT}:3: release lukacf/meerkat release meta-v0.7.9: pins meta 0.7.9, "
            "older than 0.8.0, the release before its version 0.8.1 in this tree (meta/CHANGELOG.md)",
            hook.stderr,
        )
        self.assertIn(
            "a published release input that is too far behind moves only when the inputs "
            "are refreshed from a published release; --write moves none",
            hook.stderr,
        )

    def test_release_hook_passes_on_inputs_of_the_release_before_and_says_so_once(self):
        # The ordinary release: the inputs were refreshed from the last
        # publication, so they name the release before the new version. The
        # hook completes, and what the check says about them is printed once,
        # by the bump: the hook's own run of the check prints only a failure.
        top = self.joined_repository(published="0.8.0")

        hook = self.release_in(top)

        self.assertEqual(hook.stderr.count("WARNING"), 1, hook.stderr)
        self.assertIn(
            "WARNING: 1 published release input pin(s) name meta 0.8.0", hook.stderr
        )
        self.assertNotIn("the in-repo pin check fails", hook.stderr)
        self.assertEqual(
            hook.stdout.count("check_inrepo_version_pins: every in-repo pin names its version in this tree"),
            1,
            hook.stdout,
        )
        self.assertIn("release-hook: checking the in-repo version pins", hook.stdout)
        self.assertIn("meta/sdk/python/pyproject.toml", self.staged_in(top))
        self.assertEqual((top / "meta/.release-hook-done").read_text(), "0.8.1\n")

    def test_release_hook_stages_the_pins_it_moves_in_the_other_products(self):
        # In the repository that holds Meta beside the other products, the bump
        # moves their pins on Meta's packages: the top level's pin check runs
        # with --write and prints each manifest it changed. Those files are
        # outside Meta's root, and the hook stages them with its own: nothing
        # the hook changed stays modified and out of the index.
        top = self.joined_repository()
        root_module = top / "MODULE.bazel"
        root_module_bytes = self.ROOT_MODULE
        manifest = top / "connect/sdk/typescript/package.json"
        project = top / "connect/sdk/python/pyproject.toml"

        hook = self.run_command(
            "meta/scripts/release-hook.sh",
            "0.8.1",
            cwd=top,
            extra_env={"DRY_RUN": "false"},
        )

        self.assertIn('"@rkat/meta-sdk": ">=0.8.1 <0.9.0"', manifest.read_text())
        self.assertIn('native-host = ["meerkat-meta==0.8.1"]', project.read_text())
        moved = [
            "connect/sdk/python/pyproject.toml",
            "connect/sdk/typescript/package.json",
        ]
        for path in moved:
            self.assertIn(f"moved in-repo pins in {path}", hook.stdout)
        staged = self.run_command(
            "git", "diff", "--cached", "--name-only", cwd=top
        ).stdout.splitlines()
        unstaged = self.run_command(
            "git", "diff", "--name-only", cwd=top
        ).stdout.splitlines()
        for path in moved:
            self.assertIn(path, staged, f"{path} was moved and not staged")
        self.assertIn("meta/sdk/python/pyproject.toml", staged)
        self.assertFalse((top / "meta/MODULE.bazel").exists())
        self.assertNotIn("MODULE.bazel", staged)
        self.assertEqual(root_module.read_bytes(), root_module_bytes)
        self.assertEqual(unstaged, [], "the hook left changes out of the index")

    def test_release_hook_writes_nothing_in_a_dry_run(self):
        # cargo-release runs the pre-release hook in its dry run too, with
        # DRY_RUN=true (and DRY_RUN=false on --execute). The 0.9.2 cut's dry
        # run bumped the version files, then failed the parity check against
        # the unbumped Cargo version and left them modified.
        def worktree():
            return self.run_command(
                "git", "status", "--porcelain", "--ignored", "--untracked-files=all"
            ).stdout

        before = worktree()
        dry = self.run_command(
            "scripts/release-hook.sh", "0.8.1", extra_env={"DRY_RUN": "true"}
        )
        self.assertEqual(worktree(), before)
        self.assertEqual(
            self.run_command("git", "diff", "--cached", "--name-only").stdout, ""
        )
        self.assertFalse((self.root / ".release-hook-done").exists())
        self.assertIn('version = "0.8.0"', (self.root / "MODULE.bazel").read_text())
        self.assertIn("dry run", dry.stdout)

        # An execute still bumps and stages.
        self.run_command(
            "scripts/release-hook.sh", "0.8.1", extra_env={"DRY_RUN": "false"}
        )
        self.assertIn('version = "0.8.1"', (self.root / "MODULE.bazel").read_text())
        self.assertIn(
            "MODULE.bazel",
            self.run_command("git", "diff", "--cached", "--name-only").stdout.split(),
        )

    def test_release_hook_refuses_an_unset_or_unknown_dry_run(self):
        # cargo-release always passes DRY_RUN=true or DRY_RUN=false; anything
        # else (an unpinned tool, a direct run) is refused before any write.
        def worktree():
            return self.run_command(
                "git", "status", "--porcelain", "--ignored", "--untracked-files=all"
            ).stdout

        before = worktree()
        for value in (None, "", "yes", "TRUE", "1"):
            with self.subTest(dry_run=value):
                result = self.run_command(
                    "scripts/release-hook.sh",
                    "0.8.1",
                    check=False,
                    extra_env={"DRY_RUN": value},
                )
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn("DRY_RUN must be true or false", result.stderr)
                self.assertEqual(worktree(), before)
                self.assertFalse((self.root / ".release-hook-done").exists())

    def test_version_parity_rejects_unparsable_bazel_module_version(self):
        self.run_command("scripts/bump-sdk-versions.sh", "0.8.1")
        (self.root / "MODULE.bazel").write_text(
            'module(\n    name = "meerkat_meta",\n)\n'
        )

        result = self.run_command(
            "scripts/verify-version-parity.sh",
            check=False,
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(
            "MODULE.bazel module version is missing or unparsable",
            result.stdout,
        )

    def test_version_parity_rejects_nested_lockfile_root_drift(self):
        self.run_command("scripts/bump-sdk-versions.sh", "0.8.1")
        lock_path = self.root / "sdk/typescript/package-lock.json"
        lock = json.loads(lock_path.read_text())
        lock["packages"][""]["version"] = "0.8.0"
        lock_path.write_text(json.dumps(lock, indent=2) + "\n")

        result = self.run_command(
            "scripts/verify-version-parity.sh",
            check=False,
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(
            'package-lock.json version mismatch (top-level=0.8.1, packages[""]=0.8.0, expected=0.8.1)',
            result.stdout,
        )

    def test_rust_install_docs_require_exact_pins_on_every_bump(self):
        for _ in range(2):
            self.run_command("scripts/bump-sdk-versions.sh", "0.8.1")
            self.run_command("scripts/verify-version-parity.sh")
        for name in ("quickstart.mdx", "sdks/rust.mdx"):
            page = self.root / "docs" / name
            pinned = page.read_text()
            self.assertIn('meerkat-meta = "=0.8.1"', pinned)
            page.write_text(pinned.replace('"=0.8.1"', '"0.8.1"'))
            result = self.run_command("scripts/verify-version-parity.sh", check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(f"{name} install version mismatch", result.stdout)
            page.write_text(pinned)

    def test_version_parity_rejects_stale_rust_install_docs(self):
        self.run_command("scripts/bump-sdk-versions.sh", "0.8.1")
        (self.root / "docs/sdks/rust.mdx").write_text(
            'meerkat-meta = "=0.7.39"\n'
        )

        result = self.run_command(
            "scripts/verify-version-parity.sh",
            check=False,
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(
            "docs/sdks/rust.mdx install version mismatch (=0.7.39 != =0.8.1)",
            result.stdout,
        )

    def test_version_parity_rejects_a_stale_forge_guide_or_development_pin(self):
        self.run_command("scripts/bump-sdk-versions.sh", "0.8.1")
        self.run_command("scripts/verify-version-parity.sh")
        guide = self.root / "installer/launchkit/guide_sdk.py"
        project = self.root / "installer/pyproject.toml"
        bumped = guide.read_text(), project.read_text()
        for path, stale, message in (
            (guide, '"""Fixture."""\nSELECTED_VERSION = "0.8.0"\n',
             "Forge Guide Meta version mismatch (0.8.0 != 0.8.1)"),
            (project, bumped[1].replace("meerkat-meta==0.8.1", "meerkat-meta==0.7.9"),
             "Forge development Meta SDK pin mismatch (0.7.9 != 0.8.1)"),
        ):
            with self.subTest(path=path.name):
                path.write_text(stale)
                result = self.run_command("scripts/verify-version-parity.sh", check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stdout)
                guide.write_text(bumped[0])
                project.write_text(bumped[1])


if __name__ == "__main__":
    unittest.main()
