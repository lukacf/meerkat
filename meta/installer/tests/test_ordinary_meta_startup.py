"""Ordinary source/configuration seam with the actual Meta SDK configuration.

Gateway and compiled-policy files are inert specimens. Only the connection
tests replace MetaRuntime with a bounded fixture; no native, model, compiler,
authentication, Console or installed application success is established.
"""
from types import SimpleNamespace
import hashlib

import pytest

from launchkit.meta_host_startup import CustodyError, ExactFile
from launchkit.ordinary_meta_startup import OrdinaryMetaStartup
from meerkat_meta.builder import MetaBuilderConfig


def pin(path, content, mode=0o600):
    path.write_bytes(content)
    path.chmod(mode)
    return ExactFile(path, hashlib.sha256(content).hexdigest())


@pytest.fixture
def case(tmp_path):
    tmp_path.chmod(0o700)
    (tmp_path / 'config').mkdir(mode=0o700)
    f = SimpleNamespace(root=tmp_path, current=True, events=[])

    def current():
        if not f.current:
            raise CustodyError('original source owner is unavailable')

    async def asynchronous():
        current()

    f.lease = SimpleNamespace(root=tmp_path, require_current=current)
    f.source = SimpleNamespace(receipt={'destination': str(tmp_path)},
        require_owner_current=current, require_current=current,
        require_filesystem_current=current, require_current_async=asynchronous)
    f.gateway = pin(tmp_path / 'ordinary-rpc', b'inert executable specimen\n', 0o700)
    f.definition = pin(tmp_path / 'config/mob.toml', b'[mob]\nid="ordinary-test"\n', 0o644)
    f.policy = pin(tmp_path / 'compiled-policy', b'{"inert_policy_specimen":true}\n')
    f.app = SimpleNamespace(context=SimpleNamespace(root=tmp_path, runtime=None),
        dynamic=False, _application_callbacks=None,
        bind_schedule_runnables=lambda runtime: f.events.append('bind'))
    f.owner = OrdinaryMetaStartup(project_lease=f.lease, accepted_source=f.source,
        gateway=f.gateway, definition=f.definition, compiled_policies=(f.policy,),
        startup_timeout=30)
    return f


async def configure(f, **overrides):
    await f.owner.prepare(f.app)
    return f.owner.builder_config(**{
        'persistent_state': str(f.root / '.mobkit/state'),
        'roster_provider': f.app, 'topology_provider': f.app,
        'session_builder': object(), 'http_listen': '127.0.0.1:0',
        'console_require_app_auth': True, **overrides})


@pytest.mark.asyncio
async def test_actual_meta_config_retains_exact_inputs_without_toolkit_or_helper(case):
    f = case
    before = sorted(p.relative_to(f.root).as_posix() for p in f.root.rglob('*'))
    config = await configure(f)
    assert type(config) is MetaBuilderConfig
    assert config.mob_config_inline.encode() == f.definition.path.read_bytes()
    assert [value.encode() for value in config.application_tool_policies] == [f.policy.read()]
    assert config.prepared_application_bundle is None and config.prepared_application_digest is None
    assert config.session_builder is not None and config.console_require_app_auth is True
    assert f.app._application_callbacks is None and f.app.context.runtime is None
    assert not (f.root / 'shared').exists()
    assert sorted(p.relative_to(f.root).as_posix() for p in f.root.rglob('*')) == before


@pytest.mark.asyncio
async def test_absent_compiled_policy_preserves_sdk_optional_policy_semantics(case):
    f = case
    f.owner = OrdinaryMetaStartup(project_lease=f.lease, accepted_source=f.source,
        gateway=f.gateway, definition=f.definition, compiled_policies=(), startup_timeout=30)
    config = await configure(f)
    assert config.application_tool_policies is None
    assert f.app._application_callbacks is None and f.app.context.runtime is None


@pytest.mark.asyncio
async def test_actual_meta_runtime_store_provider_is_retained(case):
    store = object()
    config = await configure(case, runtime_store=store)
    assert config.runtime_store is store
    case.owner._check_config(config, case.app)


@pytest.mark.asyncio
async def test_dynamic_roster_refuses_an_ordinary_start_first_with_its_own_text(case):
    """A dynamic agent roster cannot start as an ordinary Meta application.

    The refusal names it ahead of the generic fixed-application refusal, which
    the callbacks set here would also raise. No runtime is selected.
    """
    f = case
    f.app.dynamic = True
    f.app._application_callbacks = object()
    with pytest.raises(CustodyError) as refused:
        await f.owner.prepare(f.app)
    text = str(refused.value)
    assert 'dynamic agent roster' in text and 'fixed roster' in text, text
    from launchkit.connect_application_startup import DYNAMIC_ROSTER_UNSUPPORTED
    assert text == DYNAMIC_ROSTER_UNSUPPORTED
    assert f.owner.runtime is None and f.events == [] and f.app.context.runtime is None


@pytest.mark.asyncio
@pytest.mark.parametrize('change', ['writable', 'symlink', 'hardlink', 'fifo'])
async def test_public_definition_modes_do_not_admit_unsafe_source(case, change):
    f = case
    path = f.definition.path
    if change == 'writable':
        path.chmod(0o666)
    elif change == 'hardlink':
        import os
        os.link(path, path.with_name('second-link'))
    else:
        original = path.with_name('original')
        path.rename(original)
        if change == 'symlink':
            path.symlink_to(original)
        else:
            import os
            os.mkfifo(path)
    with pytest.raises(CustodyError):
        await f.owner.prepare(f.app)
    assert f.owner.runtime is None


@pytest.mark.asyncio
@pytest.mark.parametrize('field,value', [
    ('mob_config_path', '/another/mob.toml'), ('mob_config_inline', '[mob]'),
    ('prepared_application_bundle', b'inert'), ('prepared_application_digest', 'another'),
    ('application_tool_policies', ['another']), ('gateway_bin', '/another/gateway'),
    ('gateway_transport', lambda: object()),
    ('persistent_state', '/another/state'), ('declare_spec_update_expected_revision', 2),
    ('roster_provider', object()), ('topology_provider', object()),
    ('meerkat_config_path', '/another/host-config'),
])
async def test_competing_selected_inputs_refused_before_runtime(case, field, value):
    with pytest.raises(CustodyError):
        await configure(case, **{field: value})
    assert case.owner.runtime is None and case.app.context.runtime is None


@pytest.mark.asyncio
async def test_managed_model_requires_original_selected_configuration(case):
    with pytest.raises(CustodyError, match='original trusted startup model'):
        case.owner.require_model_configuration({'classes': [{'model_auth': 'managed_host'}]})


@pytest.mark.asyncio
@pytest.mark.parametrize('change', ['definition', 'policy', 'gateway', 'lost-source', 'changed-root'])
async def test_source_and_owner_changes_refuse_before_native_construction(case, monkeypatch, change):
    f = case
    config = await configure(f)
    if change in {'definition', 'policy', 'gateway'}:
        getattr(f, change).path.write_bytes(b'changed source')
    elif change == 'lost-source':
        f.current = False
    else:
        f.lease.root = f.root / 'replacement'
    import meerkat_meta.runtime
    monkeypatch.setattr(meerkat_meta.runtime, 'MetaRuntime', lambda config: pytest.fail('No native constructor expected'))
    with pytest.raises(CustodyError):
        await f.owner.connect(config, f.app)
    assert f.owner.runtime is None and f.app.context.runtime is None


def runtime_fixture(f, monkeypatch, *, fail=False, change=None):
    class Runtime:
        def __init__(self, config):
            self.config = config
            f.events.append('construct')

        async def connect(self):
            f.events.append('connect')
            if change is not None:
                change()
            if fail:
                raise RuntimeError('bounded SDK failure specimen')

        async def shutdown(self):
            f.events.append('shutdown')

    import meerkat_meta.runtime
    monkeypatch.setattr(meerkat_meta.runtime, 'MetaRuntime', Runtime)
    return Runtime


@pytest.mark.asyncio
async def test_one_connected_owner_and_idempotent_joined_shutdown(case, monkeypatch):
    f = case
    config = await configure(f)
    Runtime = runtime_fixture(f, monkeypatch)
    runtime = await f.owner.connect(config, f.app)
    assert isinstance(runtime, Runtime) and runtime is f.owner.runtime is f.app.context.runtime
    with pytest.raises(CustodyError, match='already entered'):
        await f.owner.connect(config, f.app)
    await f.owner.shutdown(runtime)
    await f.owner.shutdown(runtime)
    assert f.events == ['construct', 'bind', 'connect', 'shutdown']
    with pytest.raises(CustodyError, match='original runtime'):
        await f.owner.shutdown(object())


@pytest.mark.asyncio
@pytest.mark.parametrize('change', ['failure', 'source-changed'])
async def test_failed_start_settles_same_runtime_without_retry(case, monkeypatch, change):
    f = case
    config = await configure(f)
    runtime_fixture(f, monkeypatch, fail=change == 'failure',
        change=(lambda: f.policy.path.write_bytes(b'changed source')) if change == 'source-changed' else None)
    with pytest.raises((RuntimeError, CustodyError)):
        await f.owner.connect(config, f.app)
    assert f.app.context.runtime is None
    assert f.events == ['construct', 'bind', 'connect', 'shutdown']
    with pytest.raises(CustodyError, match='already entered'):
        await f.owner.connect(config, f.app)


@pytest.mark.asyncio
@pytest.mark.parametrize('field,value', [
    ('session_builder', object()), ('runtime_store', object()), ('agent_customizer', object()),
    ('auth_config', object()), ('gateway_transport', lambda: object()),
    ('http_listen', '0.0.0.0:9999'),
    ('console_require_app_auth', False), ('meerkat_config_path', '/another/config'),
])
async def test_changed_config_cannot_replace_original_providers_or_http_selection(case, monkeypatch, field, value):
    f = case
    config = await configure(f)
    setattr(config, field, value)
    import meerkat_meta.runtime
    monkeypatch.setattr(meerkat_meta.runtime, 'MetaRuntime', lambda config: pytest.fail('No native constructor expected'))
    with pytest.raises(CustodyError):
        await f.owner.connect(config, f.app)
    assert f.owner.runtime is None


@pytest.mark.asyncio
async def test_provider_change_during_startup_settles_the_original_runtime(case, monkeypatch):
    f = case
    config = await configure(f)
    runtime_fixture(f, monkeypatch, change=lambda: setattr(config, 'session_builder', object()))
    with pytest.raises(CustodyError):
        await f.owner.connect(config, f.app)
    assert f.app.context.runtime is None
    assert f.events == ['construct', 'bind', 'connect', 'shutdown']


@pytest.mark.asyncio
@pytest.mark.parametrize('inherited_stack', [None, '8388608', '33554432'])
async def test_ordinary_gateway_stack_budget_is_only_in_its_child_environment(case, monkeypatch, inherited_stack):
    """Exercise the real SDK spawn boundary, intercepting before any child starts."""
    import os
    from meerkat_meta._transport import PersistentTransport
    import meerkat_meta._transport as sdk_transport

    monkeypatch.delenv('META_GATEWAY_STDERR_FILE', raising=False)
    monkeypatch.delenv('META_GATEWAY_STDERR', raising=False)
    if inherited_stack is None:
        monkeypatch.delenv('RKAT_WORKER_STACK_BYTES', raising=False)
    else:
        monkeypatch.setenv('RKAT_WORKER_STACK_BYTES', inherited_stack)
    monkeypatch.setenv('RUST_MIN_STACK', '2097152')
    monkeypatch.setenv('FORGE_STACK_TEST_MARKER', 'preserved')
    parent = dict(os.environ)
    config = await configure(case)
    selected = case.owner._new_runtime(config)._make_gateway_transport()
    unrelated = PersistentTransport(str(case.gateway.path))
    calls = []

    class BeforeChildStart(RuntimeError):
        pass

    def capture(argv, **options):
        calls.append((argv, options))
        raise BeforeChildStart('inert interception before child creation')

    monkeypatch.setattr(sdk_transport.subprocess, 'Popen', capture)
    for transport in (selected, unrelated):
        with pytest.raises(BeforeChildStart):
            transport.start()
    assert len(calls) == 2
    assert calls[0][0] == [str(case.gateway.path), '--persistent']
    assert calls[0][1]['env'].get('RKAT_WORKER_STACK_BYTES') == '16777216'
    # Compare all inherited entries without printing environment values on failure.
    selected_environment_matches = calls[0][1]['env'] == {**parent, 'RKAT_WORKER_STACK_BYTES': '16777216'}
    unrelated_environment_matches = calls[1][1]['env'] == parent
    parent_environment_unchanged = dict(os.environ) == parent
    assert selected_environment_matches
    assert unrelated_environment_matches
    assert parent_environment_unchanged
    assert case.owner.runtime is None and case.app.context.runtime is None


@pytest.mark.asyncio
async def test_optional_transport_factory_cannot_enter_ordinary_configuration(case):
    with pytest.raises(CustodyError):
        await configure(case, gateway_transport=None)
    assert case.owner.config is None and case.owner.runtime is None


@pytest.mark.asyncio
async def test_changed_gateway_refuses_at_actual_native_factory(case):
    config = await configure(case)
    runtime = case.owner._new_runtime(config)
    config.gateway_bin = '/another/gateway'
    with pytest.raises(CustodyError, match='changed before native construction'):
        runtime._make_gateway_transport()
    assert case.owner.runtime is None and case.app.context.runtime is None


def test_ordinary_host_starts_with_only_meta_and_no_connect_files(case):
    """Exercise the SDK builder and startup lifecycle with no site packages."""
    from pathlib import Path
    import shutil
    import subprocess
    import sys
    import meerkat_meta

    isolated = case.root / "isolated"
    package = isolated / "launchkit"
    package.mkdir(parents=True)
    for name in ("__init__.py", "meta_host_startup.py", "ordinary_meta_startup.py"):
        shutil.copyfile(Path(__file__).parents[1] / "launchkit" / name, package / name)
    (isolated / "meerkat_meta").symlink_to(Path(meerkat_meta.__file__).parent, target_is_directory=True)
    script = """
import asyncio
from importlib.util import find_spec
from pathlib import Path
import sys
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

root = Path(sys.argv[1])
sys.path.insert(0, str(root / "isolated"))
from launchkit.meta_host_startup import ExactFile, shutdown_joined
from launchkit.ordinary_meta_startup import OrdinaryMetaStartup
from meerkat_meta.runtime import MetaRuntime

assert find_spec("meerkat_toolkit") is None
assert find_spec("launchkit.connect_application_startup") is None
assert find_spec("launchkit.connect_installer_caller") is None

async def run():
    current = lambda: None
    source = SimpleNamespace(receipt={"destination": str(root)}, require_owner_current=current,
        require_current=current, require_filesystem_current=current, require_current_async=AsyncMock())
    app = SimpleNamespace(context=SimpleNamespace(root=root, runtime=None), dynamic=False,
        _application_callbacks=None, bind_schedule_runnables=lambda runtime: None)
    owner = OrdinaryMetaStartup(project_lease=SimpleNamespace(root=root, require_current=current),
        accepted_source=source, gateway=ExactFile(root / "ordinary-rpc", sys.argv[2]),
        definition=ExactFile(root / "config/mob.toml", sys.argv[3]), compiled_policies=(),
        startup_timeout=30)
    assert owner.requires_toolkit is False
    await owner.prepare(app)
    config = owner.builder_config(persistent_state=str(root / ".mobkit/state"),
        roster_provider=app, topology_provider=app, session_builder=object())
    with patch.object(MetaRuntime, "connect") as connect, patch.object(MetaRuntime, "shutdown") as stop:
        runtime = await owner.connect(config, app)
        assert runtime is app.context.runtime
        source.require_current_async.assert_awaited()
        await owner.shutdown(runtime)
        await owner.shutdown(runtime)
        connect.assert_awaited_once()
        stop.assert_awaited_once()
        assert shutdown_joined(owner)

asyncio.run(run())
"""
    subprocess.run([sys.executable, "-I", "-S", "-c", script, str(case.root),
        case.gateway.sha256, case.definition.sha256], check=True, timeout=30)
