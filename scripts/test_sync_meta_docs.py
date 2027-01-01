#!/usr/bin/env python3
"""Unit tests for the Meta documentation snapshot transformer."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("sync-meta-docs.py")
SPEC = importlib.util.spec_from_file_location("sync_meta_docs", SCRIPT)
assert SPEC and SPEC.loader
sync = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(sync)


class SyncMetaDocsTests(unittest.TestCase):
    def test_namespaces_root_relative_links_and_assets(self) -> None:
        source = '<Card href="/quickstart" />\n<img src="/images/a.png" />\n'
        rendered = sync.rewrite_root_links(source)
        self.assertIn('href="/meta/quickstart"', rendered)
        self.assertIn('src="/meta/images/a.png"', rendered)

    def test_root_links_preserve_code_fences(self) -> None:
        for fence in ("```", "````", "~~~"):
            with self.subTest(fence=fence):
                example = f'{fence}md\n[example](/quickstart)\n{fence}\n'
                self.assertEqual(sync.rewrite_root_links(example), example)

    def test_legacy_anchor_correction_requires_an_unambiguous_existing_heading(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            docs = Path(temp)
            (docs / "concepts").mkdir()
            roster = docs / "concepts" / "roster.mdx"
            heading = "## Profiles are templates; members are declared\n"
            legacy = "/concepts/roster#profiles-are-templates-members-are-declared"
            canonical = "/concepts/roster#profiles-are-templates%3B-members-are-declared"
            stable = "/concepts/roster#profiles-are-templates-and-members-are-declared"
            roster.write_text(heading, encoding="utf-8")
            corrections = sync.released_anchor_corrections(docs)
            self.assertEqual(corrections, {legacy: stable, canonical: stable})
            source = (
                f"[Profiles are templates]({legacy})\n"
                f'<Card href="{legacy}" />\n'
                f"[Encoded fragment]({canonical})\n"
            )
            self.assertEqual(
                sync.normalize_released_anchors(source, corrections),
                source.replace(legacy, stable).replace(canonical, stable),
            )

            for text in (
                "",
                f"```md\n{heading}```\n",
                f"~~~md\n{heading}~~~\n",
                heading * 2,
                heading + "## Profiles are templates members are declared\n",
                heading + "## Profiles are templates and members are declared\n",
            ):
                with self.subTest(text=text):
                    roster.write_text(text, encoding="utf-8")
                    corrections = sync.released_anchor_corrections(docs)
                    self.assertEqual(corrections, {})
                    self.assertEqual(
                        sync.normalize_released_anchors(source, corrections), source
                    )
                    self.assertEqual(
                        sync.normalize_released_heading(text, "concepts/roster", corrections), text
                    )
            roster.unlink()
            self.assertEqual(sync.released_anchor_corrections(docs), {})

    def test_legacy_anchor_correction_preserves_unrelated_links_and_examples(self) -> None:
        legacy = "/concepts/roster#profiles-are-templates-members-are-declared"
        corrections = {
            legacy: "/concepts/roster#profiles-are-templates-and-members-are-declared",
            "/concepts/roster#profiles-are-templates%3B-members-are-declared":
                "/concepts/roster#profiles-are-templates-and-members-are-declared",
        }
        source = (
            f"[external](https://example.com{legacy})\n"
            f'[external](//example.com{legacy})\n'
            "[valid](/concepts/roster#profiles-are-templates-and-members-are-declared)\n"
            "[encoded](/concepts/roster#capabilities%2Fget)\n"
            "[valid](/concepts/roster#runtime-modes)\n"
            "[unknown](/concepts/roster#unknown-fragment)\n"
            "[different page](/guides/roster#profiles-are-templates-members-are-declared)\n"
            f"Literal URL: {legacy}\n"
        )
        for fence in ("```", "````", "~~~"):
            source += f'{fence}md\n[example]({legacy})\n<Card href="{legacy}" />\n{fence}\n'
        self.assertEqual(sync.normalize_released_anchors(source, corrections), source)

    def test_known_heading_is_stable_across_hosted_and_pinned_renderers(self) -> None:
        legacy = "/concepts/roster#profiles-are-templates-members-are-declared"
        anchor = "profiles-are-templates-and-members-are-declared"
        corrections = {legacy: f"/concepts/roster#{anchor}"}
        heading = "## Profiles are templates; members are declared\n"
        source = f"```md\n{heading}```\n\n{heading}\n## Runtime modes\n"
        rendered = sync.normalize_released_heading(source, "concepts/roster", corrections)
        stable_heading = "## Profiles are templates and members are declared\n"
        self.assertIn(stable_heading, rendered)
        self.assertEqual(rendered.count(stable_heading), 1)
        self.assertTrue(rendered.startswith(f"```md\n{heading}```\n"))
        self.assertTrue(rendered.endswith("## Runtime modes\n"))
        self.assertEqual(sync.normalize_released_heading(source, "api/rpc", corrections), source)
        self.assertEqual(sync.normalize_released_heading(source, "concepts/roster", {}), source)
        self.assertEqual(sync.normalize_released_heading(rendered, "concepts/roster", corrections), rendered)

    def test_release_snapshot_normalizes_required_icons(self) -> None:
        source = '---\ntitle: "Introduction"\ndescription: "Intro"\n---\n'
        rendered = sync.ensure_page_icon(source, "introduction")
        self.assertIn('icon: "boxes-stacked"', rendered)
        self.assertEqual(sync.ensure_page_icon(rendered, "introduction"), rendered)

    def test_reads_workspace_package_version(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            cargo_toml = Path(temp) / "Cargo.toml"
            cargo_toml.write_text(
                '[workspace]\n\n[workspace.package]\nversion = "1.2.3"\n',
                encoding="utf-8",
            )
            self.assertEqual(sync.workspace_version(cargo_toml), "1.2.3")

    def test_reads_the_meta_crate_package_version(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            cargo_toml = Path(temp) / "Cargo.toml"
            cargo_toml.write_text(
                '[package]\nname = "meerkat-meta"\nversion = "0.9.8"\nedition.workspace = true\n\n'
                '[dependencies]\nserde = { version = "1" }\n',
                encoding="utf-8",
            )
            self.assertEqual(sync.package_version(cargo_toml), "0.9.8")
            cargo_toml.write_text('[package]\nname = "meerkat-meta"\nversion.workspace = true\n', encoding="utf-8")
            with self.assertRaisesRegex(SystemExit, "package version not found"):
                sync.package_version(cargo_toml)

    def test_release_navigation_replaces_retired_pages_at_the_product_boundary(self) -> None:
        source_config = {
            "navigation": {
                "tabs": [
                    {
                        "tab": "Documentation",
                        "groups": [
                            {
                                "group": "Getting started",
                                "pages": ["introduction", "quickstart"],
                            }
                        ],
                    }
                ]
            }
        }
        site_config = {
            "navigation": {
                "products": [
                    {"product": "Meerkat", "tabs": []},
                    {
                        "product": "Meta",
                        "description": "preserved",
                        "tabs": [
                            {
                                "tab": "Plans",
                                "groups": [
                                    {
                                        "group": "Plans",
                                        "pages": [
                                            "meta/plans/storage-unification-plan"
                                        ],
                                    }
                                ],
                            }
                        ],
                    },
                ]
            }
        }

        rendered = sync.site_config_for_source(source_config, site_config)

        meta = rendered["navigation"]["products"][1]
        self.assertEqual(meta["description"], "preserved")
        self.assertEqual(
            meta["tabs"][0]["groups"][0]["pages"],
            ["meta/introduction", "meta/quickstart"],
        )
        self.assertNotIn("storage-unification-plan", json.dumps(rendered))
        self.assertEqual(site_config["navigation"]["products"][1]["tabs"][0]["tab"], "Plans")

    def test_release_navigation_requires_one_meta_product(self) -> None:
        source_config = {"navigation": {"tabs": [{"tab": "Docs", "groups": []}]}}
        with self.assertRaisesRegex(SystemExit, "exactly one Meta product"):
            sync.site_config_for_source(
                source_config,
                {"navigation": {"products": []}},
            )

    def test_every_page_requires_frontmatter(self) -> None:
        with self.assertRaisesRegex(SystemExit, "lacks frontmatter"):
            sync.ensure_page_icon("## No frontmatter\n", "guides/x")
        with self.assertRaisesRegex(SystemExit, "unclosed frontmatter"):
            sync.ensure_page_icon('---\ntitle: "x"\n', "guides/x")

    def test_snapshot_keeps_publication_metadata_in_the_manifest_only(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp) / "meerkat-meta"
            docs = source / "docs"
            (docs / "guides").mkdir(parents=True)
            (docs / "api").mkdir()
            (docs / "concepts").mkdir()
            (source / "Cargo.toml").write_text(
                '[workspace]\n\n[workspace.package]\nversion = "1.2.3"\n',
                encoding="utf-8",
            )
            (docs / "docs.json").write_text(
                json.dumps(
                    {
                        "navigation": {
                            "tabs": [
                                {
                                    "tab": "Documentation",
                                    "groups": [
                                        {
                                            "group": "Start",
                                            "pages": [
                                                "introduction", "guides/deploy",
                                                "quickstart", "api/rpc", "concepts/roster",
                                            ],
                                        }
                                    ],
                                }
                            ]
                        }
                    }
                ),
                encoding="utf-8",
            )
            (docs / "introduction.mdx").write_text(
                '---\ntitle: "Introduction"\ndescription: "Intro"\n---\n\nSee [deploy](/guides/deploy).\n',
                encoding="utf-8",
            )
            (docs / "guides" / "deploy.mdx").write_text(
                '---\ntitle: "Deploy"\ndescription: "Deploy"\nicon: "ship"\n---\n## Steps\n',
                encoding="utf-8",
            )
            legacy = "/concepts/roster#profiles-are-templates-members-are-declared"
            for page_id in ("quickstart", "api/rpc"):
                (docs / f"{page_id}.mdx").write_text(
                    '---\ntitle: "Page"\ndescription: "Page"\nicon: "book"\n---\n\n'
                    f"[Profiles are templates]({legacy})\n"
                    "[Runtime modes](/concepts/roster#runtime-modes)\n",
                    encoding="utf-8",
                )
            (docs / "concepts" / "roster.mdx").write_text(
                '---\ntitle: "Roster"\ndescription: "Roster"\nicon: "users"\n---\n\n'
                "## Profiles are templates; members are declared\n\n## Runtime modes\n",
                encoding="utf-8",
            )
            git = ["git", "-C", str(source)]
            subprocess.run(["git", "init", "-q", str(source)], check=True)
            subprocess.run([*git, "add", "."], check=True)
            subprocess.run(
                [
                    *git,
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.com",
                    "commit",
                    "-q",
                    "-m",
                    "docs",
                ],
                check=True,
            )
            # A release tag on the source commit must not leak into the mirror:
            # documentation tracks the branch, not releases.
            subprocess.run([*git, "tag", "v1.2.3"], check=True)
            subprocess.run([*git, "branch", "-M", "main"], check=True)

            destination = Path(temp) / "meta"
            sync.build_snapshot(source, destination, source_ref=None, require_clean=True)

            manifest = json.loads((destination / "_source.json").read_text(encoding="utf-8"))
            # A standalone meerkat-meta checkout still renders, with its own
            # repository's links and its workspace version.
            self.assertEqual(manifest["source_repository"], sync.STANDALONE_REPOSITORY)
            self.assertEqual(manifest["source_path"], "docs")
            self.assertEqual(manifest["source_version"], "1.2.3")
            self.assertEqual(manifest["source_branch"], "main")
            self.assertEqual(manifest["source_ref"], "main")
            self.assertEqual(manifest["source_commit"], sync.git_output(source, "rev-parse", "HEAD"))
            self.assertEqual(
                manifest["source_commit_date"],
                sync.git_output(source, "show", "-s", "--format=%cs", "HEAD"),
            )
            self.assertIs(manifest["source_docs_dirty"], False)
            self.assertEqual(manifest["content_sha256"], sync.validate.tree_digest(destination))
            pages = sorted(destination.rglob("*.mdx"))
            self.assertEqual(len(pages), 5)
            for page in pages:
                rendered = page.read_text(encoding="utf-8")
                self.assertNotIn("Mirrored from", rendered)
                self.assertNotIn(manifest["source_commit"][:12], rendered)
                self.assertNotIn(manifest["source_commit_date"], rendered)
                self.assertNotIn(manifest["source_version"], rendered)
            self.assertEqual(
                (destination / "guides/deploy.mdx").read_bytes(),
                (docs / "guides/deploy.mdx").read_bytes(),
            )
            introduction = (destination / "introduction.mdx").read_text(encoding="utf-8")
            self.assertIn("[deploy](/meta/guides/deploy)", introduction)
            self.assertNotIn("v1.2.3", introduction)
            self.assertIn('icon: "boxes-stacked"', introduction)
            for page_id in ("quickstart", "api/rpc"):
                rendered = (destination / f"{page_id}.mdx").read_text(encoding="utf-8")
                self.assertIn(
                    "/meta/concepts/roster#profiles-are-templates-and-members-are-declared",
                    rendered,
                )
                self.assertIn("/meta/concepts/roster#runtime-modes", rendered)
                self.assertIn(legacy, (docs / f"{page_id}.mdx").read_text(encoding="utf-8"))
            self.assertEqual(sync.git_output(source, "status", "--porcelain"), "")
            roster = (destination / "concepts" / "roster.mdx").read_text(encoding="utf-8")
            self.assertIn("## Profiles are templates and members are declared", roster)
            self.assertIn(
                "## Profiles are templates; members are declared",
                (docs / "concepts" / "roster.mdx").read_text(encoding="utf-8"),
            )

            (docs / "quickstart.mdx").write_text("dirty", encoding="utf-8")
            with self.assertRaisesRegex(SystemExit, "uncommitted changes"):
                sync.build_snapshot(
                    source, Path(temp) / "dirty", source_ref="main", require_clean=True
                )

    def test_in_tree_source_records_this_repository_its_docs_path_and_the_meta_crate_version(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp) / "meerkat"
            meta = repo / "meta"
            docs = meta / "docs"
            docs.mkdir(parents=True)
            # The repository's own workspace version is not Meta's.
            (repo / "Cargo.toml").write_text(
                '[workspace]\n\n[workspace.package]\nversion = "9.9.9"\n',
                encoding="utf-8",
            )
            crate = meta / "crates" / "meerkat-meta"
            crate.mkdir(parents=True)
            (crate / "Cargo.toml").write_text(
                '[package]\nname = "meerkat-meta"\nversion = "0.9.8"\n',
                encoding="utf-8",
            )
            group = {"group": "Start", "pages": ["introduction"]}
            (docs / "docs.json").write_text(
                json.dumps({"navigation": {"tabs": [{"tab": "Documentation", "groups": [group]}]}}),
                encoding="utf-8",
            )
            (docs / "introduction.mdx").write_text(
                '---\ntitle: "Introduction"\ndescription: "Intro"\n---\n\nSee [deploy](/guides/deploy).\n',
                encoding="utf-8",
            )
            (repo / "README.md").write_text("readme\n", encoding="utf-8")
            git = ["git", "-C", str(repo), "-c", "user.name=test", "-c", "user.email=test@example.com"]
            subprocess.run(["git", "init", "-q", "-b", "main", str(repo)], check=True)
            subprocess.run([*git, "add", "."], check=True)
            subprocess.run([*git, "-c", "commit.gpgsign=false", "commit", "-q", "-m", "monorepo"], check=True)
            # Uncommitted work outside meta/docs does not make the docs dirty.
            (repo / "README.md").write_text("edited\n", encoding="utf-8")

            destination = Path(temp) / "meta-mirror"
            sync.build_snapshot(meta, destination, source_ref=None, require_clean=True)

            manifest = json.loads((destination / "_source.json").read_text(encoding="utf-8"))
            commit = sync.git_output(repo, "rev-parse", "HEAD")
            self.assertEqual(manifest["source_repository"], "https://github.com/lukacf/meerkat")
            self.assertEqual(manifest["source_path"], "meta/docs")
            self.assertEqual(manifest["source_version"], "0.9.8")
            self.assertEqual(manifest["source_ref"], "main")
            self.assertEqual(manifest["source_commit"], commit)
            self.assertIs(manifest["source_docs_dirty"], False)
            introduction = (destination / "introduction.mdx").read_text(encoding="utf-8")
            self.assertNotIn(commit[:12], introduction)
            self.assertNotIn("0.9.8", introduction)
            self.assertEqual(introduction.split("\n---\n", 1)[1], "\nSee [deploy](/meta/guides/deploy).\n")
            self.assertIn("[deploy](/meta/guides/deploy)", introduction)

            (docs / "introduction.mdx").write_text("dirty", encoding="utf-8")
            with self.assertRaisesRegex(SystemExit, "uncommitted changes"):
                sync.build_snapshot(meta, Path(temp) / "dirty", source_ref="main", require_clean=True)


if __name__ == "__main__":
    unittest.main()
