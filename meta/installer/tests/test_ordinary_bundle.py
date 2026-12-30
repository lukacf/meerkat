"""Run the explicit local host path with inert wheels and a non-runnable gateway."""
import json
import os
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace

import pytest

from launchkit import application_host_launch, bootstrap, guide_sdk, ordinary_bundle as bundle, runtime_selection
from launchkit.bootstrap import platform_target
from test_application_host_launch import supplier
from test_meta_runtime_catalog import approved
from test_meta_runtime_selection import meta_product
from test_sdk_wheel_integrity import digest
from test_selected_dependency_install import inert_wheel


COMMIT = "abcde123" * 5


@pytest.fixture
def manifest(meta_product, approved, tmp_path, monkeypatch, request):
    monkeypatch.setattr(bootstrap, "_selected_guide_runtime", None)
    monkeypatch.setattr(bootstrap, "platform_target", lambda: "x86_64-unknown-linux-gnu")
    monkeypatch.setattr(bundle.metadata, "version", lambda name: meta_product.wheel.version)
    for name, content in meta_product.wheel.payload.items():
        path = tmp_path / "site" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)
    origin = tmp_path / "site/meerkat_meta/__init__.py"
    monkeypatch.setattr(bundle, "find_spec", lambda name: SimpleNamespace(origin=str(origin)))
    requirements = meta_product.target.dependency_requirements.path
    pins = requirements.read_text()
    omit = getattr(request, "param", None)
    (meta_product.root / "wheels").mkdir(mode=0o700)
    for name in ("mcp", "httpx", "starlette", "uvicorn", "PyJWT"):
        if omit in {name, "all"}:
            continue
        wheel = inert_wheel(name, "1.0.0")
        relative = "wheels/" + wheel.filename
        (meta_product.root / relative).write_bytes(wheel.content)
        approved["dependency_wheels"].append((relative, digest(wheel.content)))
        pins += f"{name}==1.0.0 --hash=sha256:{digest(wheel.content)}\n"
    requirements.write_text(pins)
    approved["dependency_requirements"] = (requirements.name, digest(requirements.read_bytes()))
    path = meta_product.root.parent / "approved.toml"
    path.write_text(f'artifact_root = "{meta_product.root.name}"\nsource_commit = "{COMMIT}"\n'
        '[application]\n' + ''.join(f"{name} = {json.dumps(value)}\n" for name, value in approved.items()))
    monkeypatch.setenv(bundle.MANIFEST_ENV, str(path))
    monkeypatch.setenv(bundle.SHA256_ENV, digest(path.read_bytes()))
    return path


@pytest.mark.parametrize("manifest", ["mcp", "httpx", "starlette", "uvicorn", "PyJWT", "all"], indirect=True)
def test_rejects_missing_host_wheels_even_when_batch_matches_its_pins(manifest):
    with pytest.raises(ValueError, match="missing local host wheels"):
        bundle.make_host()
    assert bootstrap.selected_guide_runtime() is None


@pytest.fixture
def local_env(manifest, meta_product, tmp_path):
    # Use real distribution metadata and Python module lookup in a fresh
    # interpreter. Importing the inert SDK instead of inspecting it raises.
    site = tmp_path / "site"
    info = site / meta_product.wheel.prefix
    info.mkdir()
    (info / "METADATA").write_bytes(meta_product.wheel.metadata["METADATA"])
    current = platform_target()
    targets = {triple: name for name, triple in bundle.PRODUCT_TARGETS.items()}
    if current not in targets:
        pytest.skip("The local Forge host requires Linux x86-64 or Apple Silicon.")
    manifest.write_text(manifest.read_text().replace("linux-x86_64", targets[current]))
    installer = Path(bundle.__file__).resolve().parents[1]
    return {"PYTHONPATH": os.pathsep.join([str(installer), str(site)]), "HOME": str(tmp_path),
        "META_FORGE_HOME": str(tmp_path / "forge-state"), bundle.MANIFEST_ENV: str(manifest),
        bundle.SHA256_ENV: digest(manifest.read_bytes()),
        application_host_launch.FACTORY_ENV: "launchkit.ordinary_bundle:make_host"}


def test_verify_cli_without_site_packages_or_connect(manifest, local_env, tmp_path):
    result = subprocess.run([sys.executable, "-S", "-m", "launchkit.ordinary_bundle", "verify",
        str(manifest), "--sha256", digest(manifest.read_bytes())], check=True, capture_output=True,
        cwd=tmp_path, env=local_env, text=True)
    assert COMMIT in result.stdout


def test_real_create_app_selects_guide_and_local_registry_in_fresh_process(local_env, tmp_path):
    script = """
from launchkit.application_host_launch import create_app
app = create_app()
from launchkit import bootstrap, server
from launchkit.runtime_candidates import MetaRuntimeTarget
import os
assert app is server.app
assert str(server.STUDIO_ROOT) == os.environ["META_FORGE_HOME"]
registry = server.application_host
assert type(registry.runtime_target) is MetaRuntimeTarget
assert registry.ordinary_meta_gateway == bootstrap.selected_guide_runtime().gateway
assert registry.runtime_target.gateway.path == registry.ordinary_meta_gateway.path
assert registry.remote_control_selection is None
"""
    result = subprocess.run([sys.executable, "-c", script], cwd=tmp_path, env=local_env,
        capture_output=True, text=True, timeout=30)
    assert result.returncode == 0, result.stderr


def test_pack_only_selected_files_move_and_launch(manifest, meta_product, tmp_path, supplier,
        monkeypatch, capsys):
    pin = digest(manifest.read_bytes())
    (meta_product.root / "do-not-copy").write_text("unselected")
    packed = tmp_path / "packed"
    bundle.main(["pack", str(manifest), "--sha256", pin, "--output", str(packed)])
    moved = packed.rename(tmp_path / "moved")
    copied = moved / "approved.toml"
    assert copied.read_bytes() == manifest.read_bytes()
    meta_product.root.rename(tmp_path / "unavailable")
    manifest.unlink()
    monkeypatch.chdir(tmp_path / "site")
    bundle.main(["verify", str(copied), "--sha256", pin])
    assert capsys.readouterr().out.count(COMMIT) == 2
    assert bootstrap.selected_guide_runtime() is None

    supplier.modules["launchkit.ordinary_bundle"] = bundle
    supplier.modules["launchkit.runtime_selection"] = runtime_selection
    selected = []
    supplier.modules["launchkit.server"].select_local_application_runtime = (
        lambda target, **options: selected.append((target, bootstrap.selected_guide_runtime())))
    monkeypatch.setenv(bundle.MANIFEST_ENV, str(copied))
    monkeypatch.setenv(application_host_launch.FACTORY_ENV, "launchkit.ordinary_bundle:make_host")
    assert application_host_launch.create_app() is supplier.app
    (target, guide), = selected
    assert type(target) is runtime_selection.MetaRuntimeTarget
    assert target.artifact_root == moved / meta_product.root.name
    assert target.gateway.path == guide.gateway.path
    assert target.gateway.sha256 == guide.gateway.sha256 == meta_product.gateway.sha256
    assert guide.meta_source == guide.core_source == COMMIT
    assert guide.version == guide.core_version == target.meta.version
    files = {item.path for item in runtime_selection.selected_runtime_artifacts(target).evidence}
    assert {path for path in moved.rglob("*") if path.is_file()} == files | {copied}
    for path in (moved, *moved.rglob("*")):
        expected = 0o700 if path.is_dir() or path == target.gateway.path else 0o600
        assert path.stat().st_mode & 0o777 == expected


@pytest.mark.parametrize("change", ["missing_path", "missing_pin", "wrong_pin", "uppercase",
    "tampered", "symlink", "hardlink", "oversize"])
def test_manifest_must_be_independently_pinned_before_parsing(manifest, change, monkeypatch):
    if change == "missing_path":
        monkeypatch.delenv(bundle.MANIFEST_ENV)
    elif change == "missing_pin":
        monkeypatch.delenv(bundle.SHA256_ENV)
    elif change in {"wrong_pin", "uppercase"}:
        monkeypatch.setenv(bundle.SHA256_ENV, ("0" if change == "wrong_pin" else "A") * 64)
    elif change == "tampered":
        manifest.write_text(manifest.read_text().replace(COMMIT, "b" * 40))
    elif change == "symlink":
        manifest.symlink_to(manifest.rename(manifest.with_suffix(".original")))
    elif change == "hardlink":
        manifest.with_suffix(".alias").hardlink_to(manifest)
    else:
        monkeypatch.setattr(bundle, "MAX_METADATA_BYTES", len(manifest.read_bytes()) - 1)
    monkeypatch.setattr(bundle.tomllib, "loads", lambda *_: pytest.fail("manifest reached TOML parser"))
    with pytest.raises(ValueError):
        bundle.make_host()
    assert bootstrap.selected_guide_runtime() is None


@pytest.mark.parametrize(("before", "after"), [
    ("artifact_root", 'unknown = 1\nartifact_root'), ("[application]", "[application]\nfactory = 'code'"),
    ("dependency_wheels", "toolkit_wheel"), ("source_commit", "wrong_key"),
    ("[application]", "source_commit = 'duplicate'\n[application]"),
    (COMMIT, "main"), (COMMIT, COMMIT.upper()), (COMMIT, "a" * 39),
    ("ordinary inputs", "/tmp"), ("ordinary inputs", "../escape"), ("ordinary inputs", "."),
    ("ordinary inputs", "./ordinary inputs"), ("ordinary inputs", "other//inputs"),
    ("linux-x86_64", "macos-arm64"), ("linux-x86_64", "other"),
    (f'version = "{guide_sdk.declared_core_version()}"', 'version = "0.9.25"'),
    ('gateway = ["rpc_gateway"', 'gateway = ["../rpc_gateway"'),
])
def test_even_approved_manifest_requires_strict_local_selection(manifest, before, after):
    raw = manifest.read_text()
    assert before in raw
    manifest.write_text(raw.replace(before, after))
    with pytest.raises(ValueError):
        bundle.verify(manifest, digest(manifest.read_bytes()))
    assert bootstrap.selected_guide_runtime() is None


@pytest.mark.parametrize("artifact", ["model_catalog", "meta_wheel", "dependency_requirements",
    "dependency_wheels", "gateway", "installed_sdk", "extra_module", "wrong_version", "manifest"])
def test_factory_always_reverifies_before_publishing(manifest, meta_product, tmp_path, monkeypatch, artifact):
    bundle.verify(manifest, digest(manifest.read_bytes()))
    if artifact == "manifest":
        manifest.write_text(manifest.read_text() + "\n")
    elif artifact == "wrong_version":
        monkeypatch.setattr(bundle.metadata, "version", lambda name: "0.9.25")
    elif artifact in {"installed_sdk", "extra_module"}:
        module = "builder.py" if artifact == "installed_sdk" else "extra.py"
        (tmp_path / "site/meerkat_meta" / module).write_bytes(b"changed")
    else:
        item = getattr(meta_product.target, artifact)
        if artifact == "dependency_wheels":
            item, = item
        item.path.write_bytes(b"changed")
    with pytest.raises(ValueError):
        bundle.make_host()
    assert bootstrap.selected_guide_runtime() is None


def test_pack_refuses_existing_directory_and_cleans_failed_copy(manifest, tmp_path, monkeypatch):
    pin = digest(manifest.read_bytes())
    output = tmp_path / "bundle"
    output.mkdir(mode=0o700)
    marker = output / "keep"
    marker.write_text("existing")
    with pytest.raises(ValueError):
        bundle.pack(manifest, pin, output)
    assert marker.read_text() == "existing"

    original = bundle.verify
    def changed_copy(path, sha256):
        if path != manifest:
            path.write_text("modified")
        return original(path, sha256)

    monkeypatch.setattr(bundle, "verify", changed_copy)
    destination = tmp_path / "new"
    with pytest.raises(SystemExit) as error:
        bundle.main(["pack", str(manifest), "--sha256", pin, "--output", str(destination)])
    assert error.value.code != 0 and not destination.exists()
    assert bootstrap.selected_guide_runtime() is None
