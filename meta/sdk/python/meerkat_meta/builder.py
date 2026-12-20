"""Meta builder chain for composing and booting a Meta runtime."""
from __future__ import annotations

import copy
import logging
import math
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Any, Awaitable, Callable, Iterable, Literal, Mapping, Sequence

from .agent_builder import _check_schedule_fire_registration
from ._transport import InitProgress, PersistentTransport, checked_init_progress_handler
from .errors import GatewayStartupCleanupError, GatewayTransportConflictError, RpcError
from .identity_first_models import IdentityBootstrapMode, RoleMigrationDeclaration
from .live import ExperimentalLiveGatewayConfig, OpenAiLiveGatewayConfig
from .models import AuthBindingRef, NativeRealm, ToolArtifactRef

_log = logging.getLogger("meerkat_meta")

# The shortest console log retention a gateway takes: one hour.
CONSOLE_LOG_MIN_RETENTION_MS = 60 * 60 * 1_000

if TYPE_CHECKING:
    # Named by the annotation of `MetaBuilder.build`, which imports it when
    # it runs. Without this a type checker cannot tell what `build` returns.
    from .runtime import MetaRuntime


@dataclass
class MetaBuilderConfig:
    mob_config_path: str | None = None
    mob_config_inline: str | None = None
    prepared_application_bundle: bytes | None = None
    prepared_application_digest: str | None = None
    session_builder: Any | None = None
    error_callback: Any | None = None
    job_credential_resolver: Any | None = None
    event_log: Any | None = None
    runtime_store: Any | None = None
    console_read_only: bool | None = None
    console_list_nested_mobs: bool | None = None
    console_log_retention_ms: int | None = None
    console_fetch_timeout_ms: int | None = None
    console_require_app_auth: bool | None = None
    console_config_path: str | None = None
    http_listen: str | None = None
    http_public_base_url: str | None = None
    allow_remote: bool | None = None
    gating_config_path: str | None = None
    access_config_path: str | None = None
    meerkat_config_path: str | None = None
    # ``runtime_options.member_comms_address``; ``None`` sends nothing.
    member_comms_address: str | None = None
    provider_credentials_root: str | None = None
    # ``runtime_options.session_identity_config_root``; ``None`` sends nothing.
    session_identity_config_root: str | None = None
    # ``runtime_options.native_realm``; ``None`` sends nothing.
    native_realm: NativeRealm | None = None
    # ``runtime_options.member_auth_binding``; ``None`` sends nothing.
    member_auth_binding: AuthBindingRef | None = None
    workgraph_enabled: bool | str | None = None
    # ``runtime_options.mob_announcements``, sent as given; ``None`` sends nothing.
    mob_announcements: dict[str, Any] | None = None
    fork_instruction_policy: str | None = None
    # ``runtime_options.decisions`` ingresses; ``None`` sends nothing.
    decision_ingresses: list[dict[str, Any]] | None = None
    # ``runtime_options.identity_creation``, sent as given; ``None`` sends nothing.
    identity_creation: dict[str, Any] | None = None
    routing_config_path: str | None = None
    host_runnables: list[str] = field(default_factory=list)
    # Schedule-fire handlers by host runnable name, given to the builder so
    # that they are in place before the runtime first connects. Host-local:
    # nothing of them is sent to the gateway.
    schedule_fire_handlers: dict[str, Any] = field(default_factory=dict)
    installed_artifacts: list[ToolArtifactRef] | None = None
    memory_config: Any | None = None
    agent_memory_config: Any | None = None
    auth_config: Any | None = None
    implicit_delegate_idle_retire_secs: int | None = None
    implicit_delegate_idle_retire_configured: bool = False
    # ``runtime_options.max_sessions``; ``None`` sends nothing.
    max_sessions: int | None = None
    gateway_bin: str | None = None
    # A host gateway transport, or a factory called once per connect that
    # returns one (``gateway_transport()``); None spawns ``gateway_bin``.
    gateway_transport: Any | None = None
    # Caller cap, in seconds, on waiting for an accepted meta/init to
    # settle. None waits until the gateway settles, exits, or the reader
    # fails. Running out raises InitOutcomeUnknownError.
    init_deadline: float | None = None
    gateway_init_timeout: float = 60.0
    # The meta/init parameter shutdown_in_flight_drain_ms; None sends nothing.
    shutdown_in_flight_drain_ms: int | None = None
    modules: list[dict[str, Any]] = field(default_factory=list)
    extra_routes: Any | None = None
    persistent_state: str | None = None
    declare_spec_update_expected_revision: int | None = None
    # Identity-first provider fields (REQ-44)
    roster_provider: Any | None = None
    role_migrations: list[dict[str, str]] | None = None
    application_tool_policies: list[str] | None = None
    child_application_tool_policy: dict[str, str] | None = None
    topology_provider: Any | None = None
    agent_customizer: Any | None = None
    identity_bootstrap_mode: IdentityBootstrapMode | None = None
    # runtime_options.member_restore; None sends nothing (on demand).
    member_restore: str | None = None
    experimental_live_config: ExperimentalLiveGatewayConfig | None = None
    openai_live_config: OpenAiLiveGatewayConfig | None = None
    console_voice_config: OpenAiLiveGatewayConfig | None = None
    # Observer of the gateway's startup phases (``on_init_progress()``): a
    # plain function given one InitProgress per meta/init_progress line.
    # None observes nothing. After every earlier field, so that it moves
    # none's place.
    init_progress_handler: Callable[[InitProgress], None] | None = None
    # ``runtime_options.console_allowed_origins``; None or empty sends
    # nothing. After the handler, so that it moves no earlier field's place.
    console_allowed_origins: list[str] | None = None
    # ``runtime_options.console_mcp`` (``console_mcp()``); ``None`` sends
    # nothing. After every earlier field too, for the same reason.
    console_mcp: bool | None = None
    # Each host registration opts in independently.
    console_voice_webrtc_camera: bool = False
    console_voice_instant_connect: bool | Literal["automatic"] = False
    console_voice_external_live_session_instructions: str | None = None
    openai_live_webrtc_camera: bool = False
    openai_live_playback_policy: Literal[
        "caller_confirmed_snapshots", "provider_managed_unmeasured"
    ] = "caller_confirmed_snapshots"


class MetaBuilder:
    """Chainable builder for Meta runtime configuration.

    Usage:
        runtime = await (
            Meta.builder()
            .mob("config/mob.toml")
            .session_service(builder)
            .roster(my_roster)
            .build()
        )
    """

    def __init__(self) -> None:
        self._config = MetaBuilderConfig()
        # The files `_apply_convention_defaults` applied: the config field
        # each one filled, its path, and what it configures.
        self._convention_applied: dict[str, tuple[str, str]] = {}

    def mob(self, config_path: str) -> MetaBuilder:
        """Set the mob definition from a TOML file path."""
        self._config.mob_config_path = config_path
        return self

    def mob_inline(self, toml_content: str) -> MetaBuilder:
        """Set the mob definition from an inline TOML string.

        Mutually exclusive with mob(config_path).
        """
        self._config.mob_config_inline = toml_content
        return self

    def prepared_application(self, bundle: bytes, digest: str) -> MetaBuilder:
        """Start from an authenticated prepared application instead of mob TOML.

        ``bundle`` is the prepared application's bytes exactly as prepared,
        and ``digest`` the digest declared for them. Both are transport only:
        the gateway's native host composition authenticates them before any
        definition, storage, identity or roster step, and refuses the start
        when it cannot. Nothing here parses or reconstructs the bundle.

        Mutually exclusive with mob() and mob_inline().
        """
        if not isinstance(bundle, (bytes, bytearray)):
            raise TypeError("prepared_application bundle must be bytes")
        if not isinstance(digest, str) or not digest:
            raise ValueError("prepared_application digest must be a non-empty string")
        self._config.prepared_application_bundle = bytes(bundle)
        self._config.prepared_application_digest = digest
        return self

    def session_service(self, builder: Any) -> MetaBuilder:
        self._config.session_builder = builder
        return self

    def event_log(self, config: Any = None, *, storage: Any = None, **kwargs: Any) -> MetaBuilder:
        """Configure the operational event log.

        Preferred form — a typed declaration from
        :mod:`meerkat_meta.config.event_log`::

            from meerkat_meta.config import event_log
            Meta.builder().event_log(event_log.memory(batch_size=64))
            Meta.builder().event_log(event_log.memory(max_events=20_000))
            Meta.builder().event_log(event_log.null())

        The gateway accepts only the declared ephemeral storage kinds
        (``"memory"`` — queryable in-process store; ``"null"`` —
        events dropped) and rejects anything else at startup. Without this
        call no events are ingested at all.

        The memory store keeps its newest events within ``max_events``
        events and ``max_bytes`` bytes; a limit that is not named has the
        gateway's default, and ``unbounded=True`` keeps every event. A
        launch that names one of the three is refused with
        :class:`CapabilityUnavailableError`, once ``meta/init`` has
        settled, by a gateway without the ``event_log_retention`` feature
        capability: such a gateway would ignore the key and keep every
        event.

        Args:
            config: A typed config (``event_log.memory()`` / ``event_log.null()``)
                or a raw wire dict.
            storage: Legacy keyword form: an EventLogStore implementation or
                a storage string; mutually exclusive with ``config``.
            **kwargs: Additional wire fields for the keyword form
                (batch_size, flush_interval_ms, max_events, max_bytes,
                unbounded, filter).
        """
        if config is not None and storage is not None:
            raise ValueError("event_log accepts either config or storage=..., not both")
        if config is not None:
            if kwargs:
                raise ValueError("event_log keyword options apply to the storage=... form only")
            self._config.event_log = config
            return self
        if storage is None:
            raise ValueError("event_log requires a config or storage=...")
        self._config.event_log = {"storage": storage, **kwargs}
        return self

    def runtime_store(self, config: Any) -> MetaBuilder:
        """Declare the runtime store's durability explicitly.

        The gateway's runtime store (session resume/archive/retire) is
        persistent SQLite by default; a failed open is a startup error, not
        a silent in-memory fallback. The only declarable alternative is the
        explicit in-memory form::

            from meerkat_meta.config import runtime_store
            Meta.builder().runtime_store(runtime_store.memory())

        Sessions then do not survive gateway restart, and the choice shows
        up in the storage census (``meta/status`` → ``storage.slots``).
        Accepts the typed config or the raw wire dict
        ``{"storage": "memory"}``.
        """
        self._config.runtime_store = config
        return self

    def on_error(self, callback: Callable[..., Any] | Callable[..., Awaitable[Any]]) -> MetaBuilder:
        """Register an error hook for operational alerting.

        The callback receives an ``ErrorEvent`` and is fire-and-forget.
        It can be sync or async::

            async def on_error(event: ErrorEvent):
                await slack.post(f"[{event.category}] {event.message}")

            rt = await Meta.builder().mob("mob.toml").on_error(on_error).build()
        """
        self._config.error_callback = callback
        return self

    def job_credentials(
        self,
        resolver: Callable[
            [str | None, tuple[str, ...]],
            Any | Awaitable[Any],
        ],
    ) -> MetaBuilder:
        """Resolve detached-job credentials afresh for each committed attempt.

        The resolver receives the runner's single bound profile name and the
        required scopes. It must return an ephemeral mapping; Meta passes it
        only to the host runner context and never serializes it to job RPC.
        """
        if not callable(resolver):
            raise TypeError(
                f"job credential resolver must be callable, got {type(resolver).__name__}"
            )
        self._config.job_credential_resolver = resolver
        return self

    def gating(self, config_path: str) -> MetaBuilder:
        """Load gating tiers and escalation from an existing config file.

        Conventionally ``config/gating.toml`` (auto-discovered when present).
        The gateway reads and validates the file at startup: a missing path,
        a directory, or an unreadable or invalid file refuses initialization,
        and an explicit empty path is rejected here. Without this, gating
        stays off only when nothing is at ``config/gating.toml`` (a missing or
        dangling parent directory counts as nothing there). Any other entry
        there (even a directory or a dangling ``gating.toml`` link) and any
        lookup error other than "not found" is forwarded to the gateway's
        strict loader, which refuses initialization when it cannot open or
        read the file or rejects its contents. The loader does not check the
        file type, so a FIFO there blocks startup instead of refusing it.
        """
        if config_path == "":
            raise ValueError(
                "gating requires a non-empty path: since Meta 0.9.0 an empty path no longer "
                "switches gating off. To keep gating off, do not call gating(), and keep "
                "nothing at config/gating.toml under the working directory, which the "
                "builder loads when present"
            )
        self._config.gating_config_path = config_path
        return self

    def access_control(self, config_path: str) -> MetaBuilder:
        """Enable ABAC access control backed by an existing TOML file.

        Conventionally ``config/access.toml`` (auto-discovered when present).
        The gateway reads and validates the file at startup: a missing path, a
        directory, or an unreadable or invalid file refuses initialization,
        and an explicit empty path is rejected here. Name the first admin in
        the file; a configuration without admins grants administration to
        nobody. Console admin edits persist back to the same path. Without
        this, access control stays off only when nothing is at
        ``config/access.toml`` (a missing or dangling parent directory counts
        as nothing there). Any other entry there (even a directory or a
        dangling ``access.toml`` link) and any lookup error other than "not
        found" is forwarded to the gateway's strict loader, which refuses
        initialization when it cannot open, read, parse or validate the file.
        The loader does not check the file type, so a FIFO there blocks
        startup instead of refusing it.
        """
        if config_path == "":
            raise ValueError(
                "access_control requires a non-empty path: since Meta 0.9.0 an empty path "
                "no longer switches access control off. To keep access control off, do not "
                "call access_control(), and keep nothing at config/access.toml under the "
                "working directory, which the builder loads when present"
            )
        self._config.access_config_path = config_path
        return self

    def meerkat_config(self, path: str | Path) -> MetaBuilder:
        """Load a meerkat host ``config.toml`` into every agent the gateway builds.

        Emitted as ``runtime_options.meerkat_config_path``. This is the only door
        for the tables meerkat keeps in its host config rather than in
        ``mob.toml``: ``[self_hosted]`` (servers and model aliases) and
        ``[realm]`` (backend, auth and binding profiles). A host-config
        ``[models]`` table reaches the factory too, but a profile's ``model``
        must be catalogued, provider-annotated or defined under ``mob.toml``'s
        own ``[models.<id>]`` to pass the init model check. The gateway reads
        the file once at init and refuses a missing, malformed or
        non-validating file (meerkat's ``Config::validate``); it also
        refuses a ``mob.toml`` that carries ``[self_hosted]`` or ``[realm]`` at
        top level, so a table in the wrong file is an error rather than a silent
        drop. Opt-in: without this call the gateway builds from meerkat's default
        config as before. Mirrors the TypeScript builder's ``meerkatConfig``.
        """
        text = str(path)
        if not text.strip():
            raise ValueError("meerkat_config path must not be empty")
        self._config.meerkat_config_path = text
        return self

    def member_comms_tcp(self, address: str = "127.0.0.1:0") -> MetaBuilder:
        """Give locally hosted mob members signed TCP comms endpoints.

        A member of another gateway runs in another process and cannot reach
        the default in-process endpoints. With this, each local member binds
        a TCP port on ``address`` (port ``0``: one the system picks), and
        ``MobHandle.peer_info`` reports it as ``dialable_address``, which is
        what ``MobHandle.wire_cross_mob`` wires two gateways by. Pass a
        concrete externally reachable interface address for peers on another
        host. Emitted as ``runtime_options.member_comms_address``.

        The default address (port ``0``) is for a mob that does not outlive
        its process: on persistent state a restarted member binds another
        port, is restored broken, and its wires to members of other
        gateways are dead (``MobHandle.wire_cross_mob`` says how to wire
        them again). Give a mob with persistent state a fixed address, a
        port of your choice. With member socket endpoints, run one member
        per gateway today.
        """
        if not address.strip():
            raise ValueError("member_comms_tcp address must not be empty")
        self._config.member_comms_address = address
        return self

    def provider_credentials_root(self, path: str | Path) -> MetaBuilder:
        """Keep every agent's provider credentials under ``path``.

        Emitted as ``runtime_options.provider_credentials_root``. ``path`` is
        the credentials directory itself, an absolute path: the gateway opens
        it once at init (creating it when missing), and every agent it builds
        (members, the agents they create, live sessions and the agent memory
        engines) resolves and persists provider logins and tokens there
        instead of the process default ``<config dir>/meerkat/credentials``,
        which every process of the OS user shares. A relative path, or a root
        the gateway cannot open, refuses init; it never falls back to the
        default. Runtimes that share a root share provider logins, so give
        each user their own, and pass the same root on every reopen of that
        user's state. A host that kept users apart with a per-process
        ``XDG_CONFIG_HOME=<C>`` passes ``<C>/meerkat/credentials`` to keep
        their existing logins. Opt-in: without this call the gateway keeps the
        process default as before. Mirrors the TypeScript builder's
        ``providerCredentialsRoot``.
        """
        text = str(path)
        if not text.strip():
            raise ValueError("provider_credentials_root path must not be empty")
        self._config.provider_credentials_root = text
        return self

    def session_identity_config_root(self, path: str | Path) -> MetaBuilder:
        """Keep the members' comms key pairs under ``path``.

        Emitted as ``runtime_options.session_identity_config_root``. A member
        on in-process comms has a key pair of its own, one directory per
        session. With this root the gateway keeps them under
        ``<path>/.rkat/session_comms_identity`` and looks nowhere else.
        Without it they are under the per-user default of the account that
        runs the gateway: ``$XDG_STATE_HOME/meerkat/session_comms_identity``
        (else ``~/.local/state/meerkat/session_comms_identity``) on Linux,
        ``~/Library/Application Support/meerkat/session_comms_identity`` on
        macOS.

        A restored member's comms endpoint must match the one its state
        recorded, so a start that does not find the key pairs brings every
        restored member up broken. Keep the root on storage that survives a
        restart and moves with the state directory, and pass the same root on
        every reopen: a start on another host with that state and that root
        then recovers as a restart on the same host does. Turning the root
        on, or changing it, for members whose key pairs are elsewhere marks
        each of them broken at the next start: copy their per-session
        directories into ``<path>/.rkat/session_comms_identity`` first.

        The same root is the user-global convention root of the agents the
        gateway builds, which Meerkat consults when it resolves skill
        repositories. Pass an absolute path: the gateway takes the path as it
        is given and does not check that the directory exists. A relative
        path is not refused: it resolves against the working directory of
        the gateway process, which is this host's own when the SDK starts
        the gateway, so a host started from another directory looks for the
        key pairs in another place. Opt-in: without this call the gateway
        keeps the per-user default as before. Mirrors the TypeScript
        builder's ``sessionIdentityConfigRoot`` and the Rust builder's
        ``session_identity_config_root``.
        """
        text = str(path)
        if not text.strip():
            raise ValueError("session_identity_config_root path must not be empty")
        self._config.session_identity_config_root = text
        return self

    def native_realm(
        self,
        realm_id: str,
        *,
        context_root: str | Path,
        state_root: str | Path,
        user_config_root: str | Path,
    ) -> MetaBuilder:
        """Build every agent from a native realm's effective configuration.

        Emitted as ``runtime_options.native_realm``. ``realm_id`` names a realm
        a native host keeps under ``state_root``, the realms root it lives
        under; ``user_config_root`` is the home-like root whose
        ``.rkat/config.toml`` is the ``global`` realm's document, and
        ``context_root`` the native host's context root. Each root is an
        absolute path. The gateway reads the realm's whole configuration
        once at init with Meerkat's own native reader, copying and writing
        nothing, and every agent it builds starts from it in place of a host
        config file: this and :meth:`meerkat_config` are refused together.
        A realm the state root does not hold, or a configuration that cannot
        be read or does not validate, refuses init; it never falls back to
        the default configuration. Requires :meth:`member_auth_binding`, the
        binding the members build with. Opt-in: without this call nothing is
        sent. Mirrors the TypeScript builder's ``nativeRealm``.
        """
        self._config.native_realm = NativeRealm(
            realm_id=realm_id,
            context_root=str(context_root),
            state_root=str(state_root),
            user_config_root=str(user_config_root),
        )
        return self

    def member_auth_binding(self, binding: AuthBindingRef) -> MetaBuilder:
        """Build every member with ``binding``.

        Emitted as ``runtime_options.member_auth_binding``: a configured
        binding of the members' configuration (a :meth:`native_realm`'s, or
        the :meth:`meerkat_config` file's). Its ``origin``, when set, is
        ``"configured"``. At init the gateway refuses a binding the
        configuration does not define, a definition profile whose model or
        provider the binding does not serve, and anything that would make
        provider calls off the binding: an automatic spawn policy, a model
        fallback target off the binding, image generation, or the agent
        memory engines, in the definition, a realm profile it references or
        a stored child mob, and an identity declaration an earlier launch
        adopted that was sealed with no binding or another one. Every member
        it builds then uses exactly this binding, or its build is refused:
        roster members, helpers and forks, later spawns and ``spawn_member``
        members, respawns and resets, members rebuilt on their sessions
        after a restart, and the members of child mobs. A member Meerkat
        rebuilds from its own records (a fork seated before the launch named
        the binding) keeps the binding its session recorded, so one recorded
        off this binding is refused at its rebuild and must be re-created. A
        spawn that names another binding is refused, as are identity
        declaration changes, an attach of a session whose live actor runs
        another binding, and a child mob that would make provider calls off
        the binding. It never falls back to a default binding. A running
        gateway never changes it: a new binding takes effect in a new
        launch. Opt-in: without this call nothing is sent and the members
        keep Meerkat's default binding selection. Mirrors the TypeScript
        builder's ``memberAuthBinding``.
        """
        if not isinstance(binding, AuthBindingRef):
            raise TypeError("member_auth_binding requires an AuthBindingRef")
        self._config.member_auth_binding = binding
        return self

    def openai_live(
        self,
        config: OpenAiLiveGatewayConfig,
        *,
        webrtc_camera: bool = False,
        playback_policy: Literal[
            "caller_confirmed_snapshots", "provider_managed_unmeasured"
        ] = "caller_confirmed_snapshots",
    ) -> MetaBuilder:
        """Install the public OpenAI Live stdio registration.

        Set ``webrtc_camera=True`` to use GPT Live 1.2 for a WebRTC peer
        with optional video. Voice alone defaults to GPT Live 1.1.
        Set ``playback_policy="provider_managed_unmeasured"`` for continuous
        media without exact speaker receipts. Transcript rows retain explicit
        unmeasured provenance. Owner registration and activation still apply.

        Serialized as ``runtime_options.openai_live``. Disabled by default and
        requires a gateway binary compiled with ``openai-live``. It exposes
        stdio RPC only and does not mount an HTTP live route. Mutually
        exclusive with the deprecated :meth:`experimental_live`.
        """
        if not isinstance(config, OpenAiLiveGatewayConfig):
            raise TypeError("openai_live requires OpenAiLiveGatewayConfig")
        config.to_dict(webrtc_camera=webrtc_camera)
        if playback_policy not in (
            "caller_confirmed_snapshots", "provider_managed_unmeasured"
        ):
            raise ValueError("invalid openai_live playback_policy")
        self._config.openai_live_playback_policy = playback_policy
        self._config.openai_live_config = config
        self._config.openai_live_webrtc_camera = webrtc_camera
        return self

    def console_voice(
        self,
        config: OpenAiLiveGatewayConfig,
        *,
        webrtc_camera: bool = False,
        instant_connect: bool | Literal["automatic"] = False,
        external_live_session_instructions: str | None = None,
    ) -> MetaBuilder:
        """Register authenticated console voice via ``runtime_options.console_voice``.

        Requires persistent sessions, console auth, and an ``openai-live``
        gateway. The principal must match the authenticated console subject.
        Set ``webrtc_camera=True`` to use GPT Live 1.2 and let the caller
        choose when to share a camera. Voice alone defaults to GPT Live 1.1.
        Instant Connect is off by default. Set ``instant_connect=True`` to
        prepare a WebRTC ticket with a signed Live webhook, or use
        ``instant_connect="automatic"`` to prepare without a webhook.
        Preparation opens neither the microphone nor the camera.
        Supplying ``external_live_session_instructions`` also enables strict
        stdio Live under the same principal, binding and playback policy.
        Only those external calls use the supplied trusted instructions.
        The ordinary WebSocket route remains a separate opt-in.
        """
        if not isinstance(config, OpenAiLiveGatewayConfig):
            raise TypeError("console_voice requires OpenAiLiveGatewayConfig")
        config.to_console_dict(
            webrtc_camera=webrtc_camera,
            instant_connect=instant_connect,
            external_live_session_instructions=external_live_session_instructions,
        )
        self._config.console_voice_instant_connect = instant_connect
        self._config.console_voice_external_live_session_instructions = (
            external_live_session_instructions
        )
        self._config.console_voice_config = config
        self._config.console_voice_webrtc_camera = webrtc_camera
        return self

    def experimental_live(
        self, config: ExperimentalLiveGatewayConfig
    ) -> MetaBuilder:
        """DEPRECATED: install the pre-release GPT Live host registration.

        Prefer :meth:`openai_live`. This is disabled by default and requires a
        gateway binary compiled with ``experimental-gpt-live`` plus matching
        Gate0 build evidence. It exposes stdio RPC only and does not mount an
        HTTP live route.
        """
        if not isinstance(config, ExperimentalLiveGatewayConfig):
            raise TypeError("experimental_live requires ExperimentalLiveGatewayConfig")
        config.to_dict()
        self._config.experimental_live_config = config
        return self

    def workgraph(self, enabled: bool | str = True) -> MetaBuilder:
        """Enable or disable the WorkGraph subsystem (default: enabled).

        Wired into ``runtime_options.workgraph``. Omitted entirely when never
        called, so a gateway with its own default is left alone. A string is
        an explicit durable-store DIRECTORY (``workgraph.sqlite3`` created
        inside) — for launches without a state dir that would otherwise be
        memory-backed.
        """
        self._config.workgraph_enabled = enabled if isinstance(enabled, str) else bool(enabled)
        return self

    def mob_announcements(self, config: Mapping[str, Any] | bool = True) -> MetaBuilder:
        """Enable mob announcements (``runtime_options.mob_announcements``).

        ``True`` sends ``{"enabled": true}`` and ``False`` sends
        ``{"enabled": false}``. A mapping is sent unchanged, for the batch,
        retention and limit options (``{"enabled": true, "batch": {...},
        "retention_ms": ...}``; see the configuration reference). The gateway
        enables them only on a persistent, identity-first launch, and refuses
        the init otherwise. Omitted entirely when never called.
        """
        if isinstance(config, bool):
            self._config.mob_announcements = {"enabled": config}
        else:
            self._config.mob_announcements = dict(config)
        return self

    def fork_instruction_policy(self, policy: str) -> MetaBuilder:
        """Set what a fork of a member with activated host instructions does.

        Emitted as ``runtime_options.fork_instruction_policy``:
        ``"require_explicit_activation"`` (the gateway default when unset),
        ``"reactivate_inherited"`` (the fork re-activates, in the child, every
        key that was effective in the source at the fork) or ``"refuse"``.
        """
        if policy not in ("require_explicit_activation", "reactivate_inherited", "refuse"):
            raise ValueError(
                "fork_instruction_policy must be 'require_explicit_activation', "
                "'reactivate_inherited' or 'refuse'"
            )
        self._config.fork_instruction_policy = policy
        return self

    def decision_ingresses(self, ingresses: Sequence[Mapping[str, Any]]) -> MetaBuilder:
        """Declare the decision ingresses the host attests people through.

        Emitted as ``runtime_options.decisions`` (``{"ingresses": [...]}``).
        Each entry names its ``ingress`` (1 to 64 of ``a-z``, ``0-9``,
        ``.``, ``_`` and ``-``; never ``operator``, the built-in stdio
        operator), ``attests`` (``"person"``) and ``max_clock_skew_ms``, how
        far ahead of the gateway's clock an attested event's time may be, at
        most one hour (``3_600_000``). The gateway refuses the init when an
        entry is malformed or the access configuration's approver map names
        an ingress not declared here.
        """
        self._config.decision_ingresses = [dict(entry) for entry in ingresses]
        return self

    def identity_creation(self, policy: Mapping[str, Any]) -> MetaBuilder:
        """Launch with the host's policy for changes of long-term agents.

        Emitted as ``runtime_options.identity_creation``, sent unchanged: the
        gateway owns the policy's shape and refuses the init for one it
        cannot read. Without a policy, and with one whose ``enabled`` is
        false, every change of ``runtime.identities`` is refused
        ``change_denied``. A rule selects by the change, the requester and
        the target, and gives an outcome; this SDK's calls are the host on
        the ``rpc`` surface::

            Meta.builder().identity_creation({
                "enabled": True,
                "approval": {"rules": [{
                    "change": ["adopt"],
                    "requester": {"kind": "host", "surface": "rpc"},
                    "outcome": {"kind": "allow"},
                }]},
            })

        The optional ``model_choices`` policy member maps profile names to
        lists of explicit model IDs. An absent or empty map permits only
        inheritance. Listing IDs does not grant permission to create agents.

        The outcomes of this release are ``allow``, ``require_approval``
        (with an ``approver``) and ``deny``; a policy that names ``notify``
        or ``review`` is refused at init. The policy needs a persistent
        launch (``persistent_state``). Omitted entirely when never called.
        """
        if not isinstance(policy, Mapping):
            raise TypeError("identity_creation takes the policy as a mapping")
        self._config.identity_creation = copy.deepcopy(dict(policy))
        return self

    def routing(self, config_path: str) -> MetaBuilder:
        self._config.routing_config_path = config_path
        return self

    def host_runnables(self, names: Sequence[str]) -> MetaBuilder:
        """Register named deterministic (non-LLM) schedule targets.

        Wired into ``runtime_options.host_runnables``. Each name becomes a
        schedule-host runnable: a durable schedule with target
        ``{"target_kind": "host_runnable", "runnable": "<name>"}`` fires as
        ``callback/schedule_fire`` into this process, dispatched to the
        handler registered via :meth:`on_schedule_fire` (in place before the
        first connect) or :meth:`MetaRuntime.on_schedule_fire`.
        """
        names = list(names)
        for name in names:
            if not isinstance(name, str) or not name.strip():
                raise ValueError(f"host runnable names must be non-empty strings, got {name!r}")
        self._config.host_runnables = names
        return self

    def on_schedule_fire(self, name: str, handler: Any) -> MetaBuilder:
        """Register the handler for a named host runnable before the first connect.

        ``handler`` runs when a durable schedule with a ``host_runnable``
        target of ``name`` fires (``callback/schedule_fire``), with the
        occurrence dict (``schedule_id``, ``occurrence_id``, ``due_at``,
        optional ``payload``). Sync or async; raising fails the occurrence
        attempt in the durable schedule store.

        The handler is in place before :meth:`build` connects, so a schedule
        that is due when the gateway starts finds it. A handler registered on
        the runtime (:meth:`MetaRuntime.on_schedule_fire`) is there only once
        ``build()`` has returned, and the gateway can fire such a schedule
        before that. The handler can therefore run before ``build()`` returns:
        it must not need the runtime object. A later call for one name
        replaces the earlier, and a registration on the runtime still replaces
        or adds afterwards.

        ``name`` must be one :meth:`host_runnables` declares, in either order
        of the two calls: :meth:`build` refuses a handler for an undeclared
        name with ``ValueError``, since the gateway fires declared names only.
        A declared name may have no handler at ``build()``.
        """
        _check_schedule_fire_registration(name, handler)
        self._config.schedule_fire_handlers[name] = handler
        return self

    def installed_artifacts(self, artifacts: Iterable[ToolArtifactRef]) -> MetaBuilder:
        """Name the artifacts this host installed (extension packages, plugins).

        Wired into ``runtime_options.installed_artifacts`` at the trusted
        bootstrap. With a set, every callback tool must name a
        :class:`ToolArtifactRef` from it (``register_tool(..., artifact=...)``)
        whose digest matches; an unknown, mismatched or missing reference
        refuses the build before any tool is published. Without a set,
        callback tools stay unassociated. Attribution only, never authority.
        """
        artifacts = list(artifacts)
        installed: dict[str, str] = {}
        for artifact in artifacts:
            if not isinstance(artifact, ToolArtifactRef):
                raise TypeError(
                    "installed artifacts must be ToolArtifactRef, got "
                    f"{type(artifact).__name__}: {artifact!r}"
                )
            if installed.setdefault(artifact.artifact_id, artifact.digest) != artifact.digest:
                raise ValueError(
                    f"installed artifact {artifact.artifact_id!r} is listed with two different "
                    "digests"
                )
        self._config.installed_artifacts = artifacts
        return self

    def memory(self, config: Any = None, *, stores: list[str] | None = None) -> MetaBuilder:
        """Set memory config. Accepts config object or stores=["knowledge_graph", ...]."""
        if config is None and stores is not None:
            raise ValueError(
                "memory(stores=...) is not supported by the Rust gateway; "
                "pass memory.local_json()"
            )
        self._config.memory_config = config
        return self

    def agent_memory(self, config: Any = True, **kwargs: Any) -> MetaBuilder:
        """Configure identity-scoped durable agent memory.

        With no arguments this enables the gateway default. Keyword arguments
        use Python names and serialize to the Rust gateway's snake_case wire
        keys, for example ``agent_memory(selection="contextual", max_entries=3)``.

        ``store`` accepts only ``"sqlite"`` (the default). ``store="markdown"``
        is retired as a live store: the gateway refuses it at init (-32014) and
        names the migration, which is one lossless step - point the default
        sqlite store at the SAME agent-memory directory and it imports every
        un-imported ``.md`` file on first open, preserving ids, tags and
        timestamps and renaming each source ``.md.imported``. Tag CONTENT is
        preserved; the store collates tags, so order is not.

        ``selector`` is RETIRED. The LLM recall-selector stage was removed
        unactivated, so recall is the deterministic lexical path on every turn.
        The gateway accepts only absence or ``"off"`` for migration
        compatibility and refuses every activation-shaped value.

        ``hygienist`` is PARKED. Only ``False`` or a mapping with
        ``enabled=False`` is accepted for migration compatibility. The
        internal Rust engine remains available for validation, but the public
        SDK/gateway path has no supported activation or provider proof.

        ``own_memory_only_profiles`` is a list of distinct profile names of
        the launch mob. An agent of a listed profile, an agent it created
        (and so on up the agents that created each other), and an agent whose
        profile its own mob does not define, is listed the records of its
        own memory only in the memory index of its build: none of its mob's
        shared records and none of the realm's. It is a filter on what an
        agent is listed, not a boundary between tenants, and it takes effect
        at an agent's next new session. The gateway refuses the start when a
        listed name is no profile of the launch mob.

        ``distiller`` and ``steward`` each take a ``guidance`` text: what
        belongs in agent memory in this deployment and what belongs in
        another system the deployment has (an order system, a wiki, a ticket
        tracker). It is the last section of the stage's prompt. It holds at
        most 4096 bytes of UTF-8; the gateway refuses a longer one whole at
        init, and an empty one or one that is no string. A stage without
        the key sends the prompt it always sent. A run under guidance names
        it by a ``sha256:`` version of the text.
        """
        if kwargs:
            if config is not True:
                raise ValueError("agent_memory accepts either config or keyword options")
            config = kwargs
        if config is False or config is None:
            self._config.agent_memory_config = {"enabled": False}
            return self
        if config is True:
            self._config.agent_memory_config = True
            return self
        if not isinstance(config, dict):
            self._config.agent_memory_config = config
            return self

        # Fail loud on unknown keys instead of silently dropping them: a
        # typo'd option would otherwise be scrubbed here and the gateway's
        # own unknown-field rejection would never fire.
        known = {
            "enabled",
            "realm",
            "selection",
            "max_entries",
            "maxEntries",
            "recall_timeout_ms",
            "recallTimeoutMs",
            "recall_failure_policy",
            "recallFailurePolicy",
            "instruction_header",
            "instructionHeader",
            "per_turn_injection",
            "perTurnInjection",
            "defang_inbound",
            "defangInbound",
            "store",
            "llm_writes",
            "llmWrites",
            "recorder_tool",
            "recorderTool",
            "content_trust",
            "contentTrust",
            "selector",
            "distiller",
            "steward",
            "operator_scope",
            "operatorScope",
            "own_memory_only_profiles",
            "ownMemoryOnlyProfiles",
            "hygienist",
        }
        unknown = sorted(set(config) - known)
        if unknown:
            raise ValueError(
                "agent_memory got unsupported option(s): " + ", ".join(unknown)
            )

        wire: dict[str, Any] = {}
        if "enabled" in config:
            wire["enabled"] = config["enabled"]
        if "realm" in config:
            wire["realm"] = config["realm"]
        if "selection" in config:
            wire["selection"] = config["selection"]
        if "max_entries" in config:
            wire["max_entries"] = config["max_entries"]
        elif "maxEntries" in config:
            wire["max_entries"] = config["maxEntries"]
        if "recall_timeout_ms" in config:
            wire["recall_timeout_ms"] = config["recall_timeout_ms"]
        elif "recallTimeoutMs" in config:
            wire["recall_timeout_ms"] = config["recallTimeoutMs"]
        if "recall_failure_policy" in config:
            wire["recall_failure_policy"] = config["recall_failure_policy"]
        elif "recallFailurePolicy" in config:
            wire["recall_failure_policy"] = config["recallFailurePolicy"]
        if "instruction_header" in config:
            wire["instruction_header"] = config["instruction_header"]
        elif "instructionHeader" in config:
            wire["instruction_header"] = config["instructionHeader"]
        if "per_turn_injection" in config:
            wire["per_turn_injection"] = config["per_turn_injection"]
        elif "perTurnInjection" in config:
            wire["per_turn_injection"] = config["perTurnInjection"]
        if "defang_inbound" in config:
            wire["defang_inbound"] = config["defang_inbound"]
        elif "defangInbound" in config:
            wire["defang_inbound"] = config["defangInbound"]
        # Forwarded verbatim on purpose. `store="markdown"` is retired and the
        # gateway refuses it with a typed migration verdict; re-deciding that
        # here would be a second definition of one policy, and this SDK would
        # be the copy that goes stale.
        if "store" in config:
            wire["store"] = config["store"]
        if "llm_writes" in config:
            wire["llm_writes"] = config["llm_writes"]
        elif "llmWrites" in config:
            wire["llm_writes"] = config["llmWrites"]
        if "recorder_tool" in config:
            wire["recorder_tool"] = config["recorder_tool"]
        elif "recorderTool" in config:
            wire["recorder_tool"] = config["recorderTool"]
        if "content_trust" in config:
            wire["content_trust"] = config["content_trust"]
        elif "contentTrust" in config:
            wire["content_trust"] = config["contentTrust"]
        if "selector" in config:
            if config["selector"] != "off":
                raise ValueError(
                    "agent_memory selector is RETIRED; remove it or set selector='off'"
                )
            wire["selector"] = config["selector"]
        if "operator_scope" in config:
            wire["operator_scope"] = config["operator_scope"]
        elif "operatorScope" in config:
            wire["operator_scope"] = config["operatorScope"]
        # Forwarded as given: the gateway checks the names against the
        # launch mob's definition and refuses the start on one it lacks.
        own_memory_only = config.get(
            "own_memory_only_profiles", config.get("ownMemoryOnlyProfiles")
        )
        if own_memory_only is not None:
            # A tuple is a list on the wire; anything else goes as given, for
            # the gateway to judge.
            wire["own_memory_only_profiles"] = (
                list(own_memory_only)
                if isinstance(own_memory_only, tuple)
                else own_memory_only
            )
        distiller = config.get("distiller")
        if distiller is not None:
            if isinstance(distiller, dict):
                unknown = sorted(
                    set(distiller)
                    - {
                        "enabled",
                        "guidance",
                        "runs_per_hour",
                        "runsPerHour",
                        "min_interactions",
                        "minInteractions",
                        "max_output_tokens",
                        "maxOutputTokens",
                        "minInteractions",
                        "model",
                    }
                )
                if unknown:
                    raise ValueError(
                        "agent_memory distiller got unsupported option(s): "
                        + ", ".join(unknown)
                    )
                distiller_wire: dict[str, Any] = {}
                if "enabled" in distiller:
                    distiller_wire["enabled"] = distiller["enabled"]
                # What belongs in agent memory in this deployment and what
                # belongs elsewhere, as the last section of the stage's
                # prompt. Forwarded as given: the gateway validates it.
                if "guidance" in distiller:
                    distiller_wire["guidance"] = distiller["guidance"]
                ceiling = _stage_max_output_tokens(distiller, "distiller")
                if ceiling is not _ABSENT:
                    distiller_wire["max_output_tokens"] = ceiling
                if "runs_per_hour" in distiller:
                    distiller_wire["runs_per_hour"] = distiller["runs_per_hour"]
                elif "runsPerHour" in distiller:
                    distiller_wire["runs_per_hour"] = distiller["runsPerHour"]
                if "min_interactions" in distiller:
                    distiller_wire["min_interactions"] = distiller["min_interactions"]
                elif "minInteractions" in distiller:
                    distiller_wire["min_interactions"] = distiller["minInteractions"]
                if "model" in distiller:
                    distiller_wire["model"] = distiller["model"]
                wire["distiller"] = distiller_wire
            else:
                wire["distiller"] = distiller
        steward = config.get("steward")
        if steward is not None:
            if isinstance(steward, dict):
                unknown = sorted(
                    set(steward)
                    - {
                        "enabled",
                        "cadence",
                        "guidance",
                        "model",
                        "per_mob",
                        "perMob",
                        "runs_per_day",
                        "runsPerDay",
                        "min_signals",
                        "minSignals",
                        "max_output_tokens",
                        "maxOutputTokens",
                        "write_scopes",
                        "writeScopes",
                        "promotion_gate",
                        "promotionGate",
                    }
                )
                if unknown:
                    raise ValueError(
                        "agent_memory steward got unsupported option(s): "
                        + ", ".join(unknown)
                    )
                steward_wire: dict[str, Any] = {}
                if "enabled" in steward:
                    steward_wire["enabled"] = steward["enabled"]
                if "cadence" in steward:
                    steward_wire["cadence"] = steward["cadence"]
                # As the distiller's: the last section of the two prompts
                # of a dream that decide what memory keeps.
                if "guidance" in steward:
                    steward_wire["guidance"] = steward["guidance"]
                if "model" in steward:
                    steward_wire["model"] = steward["model"]
                if "per_mob" in steward:
                    steward_wire["per_mob"] = steward["per_mob"]
                elif "perMob" in steward:
                    steward_wire["per_mob"] = steward["perMob"]
                if "runs_per_day" in steward:
                    steward_wire["runs_per_day"] = steward["runs_per_day"]
                elif "runsPerDay" in steward:
                    steward_wire["runs_per_day"] = steward["runsPerDay"]
                # Exposed because a hard-wired ceiling once left a
                # reasoning-model steward committing zero ops with no
                # reachable knob. A field the SDK will not forward is
                # unreachable no matter what Rust does.
                ceiling = _stage_max_output_tokens(steward, "steward")
                if ceiling is not _ABSENT:
                    steward_wire["max_output_tokens"] = ceiling
                if "min_signals" in steward:
                    steward_wire["min_signals"] = steward["min_signals"]
                elif "minSignals" in steward:
                    steward_wire["min_signals"] = steward["minSignals"]
                # Where the steward may write: "all" (the default),
                # "identity" or "own_identity". The gateway validates the
                # value; a gateway older than the key refuses it.
                if "write_scopes" in steward:
                    steward_wire["write_scopes"] = steward["write_scopes"]
                elif "writeScopes" in steward:
                    steward_wire["write_scopes"] = steward["writeScopes"]
                # Who decides the steward's promotion gates and how long one
                # stays open: the gate's `requested_approver` and
                # `approval_timeout_ms`. The gateway validates both; a
                # gateway older than the key refuses it.
                if "promotion_gate" in steward:
                    steward_wire["promotion_gate"] = _promotion_gate_wire(
                        steward["promotion_gate"]
                    )
                elif "promotionGate" in steward:
                    steward_wire["promotion_gate"] = _promotion_gate_wire(
                        steward["promotionGate"]
                    )
                wire["steward"] = steward_wire
            else:
                wire["steward"] = steward
        hygienist = config.get("hygienist")
        if hygienist is not None:
            if hygienist is not False and not (
                isinstance(hygienist, dict) and hygienist.get("enabled") is False
            ):
                raise ValueError(
                    "agent_memory hygienist is PARKED and cannot be enabled; "
                    "remove it, use False, or use {'enabled': False}"
                )
            if isinstance(hygienist, dict):
                unknown = sorted(
                    set(hygienist)
                    - {
                        "enabled",
                        "runs_per_day",
                        "runsPerDay",
                        "model",
                        "max_output_tokens",
                        "maxOutputTokens",
                    }
                )
                if unknown:
                    raise ValueError(
                        "agent_memory hygienist got unsupported option(s): "
                        + ", ".join(unknown)
                    )
                hygienist_wire: dict[str, Any] = {}
                if "enabled" in hygienist:
                    hygienist_wire["enabled"] = hygienist["enabled"]
                ceiling = _stage_max_output_tokens(hygienist, "hygienist")
                if ceiling is not _ABSENT:
                    hygienist_wire["max_output_tokens"] = ceiling
                if "runs_per_day" in hygienist:
                    hygienist_wire["runs_per_day"] = hygienist["runs_per_day"]
                elif "runsPerDay" in hygienist:
                    hygienist_wire["runs_per_day"] = hygienist["runsPerDay"]
                if "model" in hygienist:
                    hygienist_wire["model"] = hygienist["model"]
                wire["hygienist"] = hygienist_wire
            else:
                wire["hygienist"] = hygienist
        self._config.agent_memory_config = wire
        return self

    def auth(self, config: Any) -> MetaBuilder:
        self._config.auth_config = config
        return self

    def console_fetch_timeout_ms(self, timeout_ms: int) -> MetaBuilder:
        if not isinstance(timeout_ms, int) or timeout_ms <= 0:
            raise ValueError("console_fetch_timeout_ms must be a positive integer")
        self._config.console_fetch_timeout_ms = timeout_ms
        return self

    def console_read_only(self, read_only: bool = True) -> MetaBuilder:
        self._config.console_read_only = bool(read_only)
        return self

    def console_list_nested_mobs(self, listed: bool) -> MetaBuilder:
        """Set whether the console lists the mobs nested under the gateway's mob.

        Emitted as ``runtime_options.console_list_nested_mobs``. The gateway
        default lists them: the mobs a member of that mob created, and the
        mobs made under those at any depth, with their members, to the
        callers the access rules allow. Pass ``False`` to hide every nested
        mob and its members on every console read, as releases before the
        listing did. Mirrors the TypeScript builder's
        ``consoleListNestedMobs``.
        """
        self._config.console_list_nested_mobs = bool(listed)
        return self

    def console_mcp(self, enabled: bool = True) -> MetaBuilder:
        """Serve the Console's MCP door, ``POST /console/mcp``.

        Emitted as ``runtime_options.console_mcp``. The gateway default
        serves no such path. With the option on, the gateway checks
        the caller's Console access and the credential's permissions.
        Since Meta 0.9.26, a named personal token with the Decide
        approvals permission can let a client decide approvals as the
        signed-in user. Existing credentials keep their original tools.

        The gateway then names ``"console_mcp"`` among its feature
        capabilities (:func:`meerkat_meta.supports_console_mcp`), and
        :attr:`MetaRuntime.console_mcp_url` is the door's address. A gateway
        older than the option refuses the launch as an unsupported runtime
        option. Mirrors the TypeScript builder's ``consoleMcp``.
        """
        self._config.console_mcp = bool(enabled)
        return self

    def console_log(self, *, retention_ms: int) -> MetaBuilder:
        """Declare how long the console log keeps the frames retention removes.

        Emitted as ``runtime_options.console_log = {"retention_ms": N}``, a
        whole number of milliseconds, at least 3600000 (one hour). The
        gateway then removes, at its start and every hour, the console log's
        frames older than that from the old end of the log, and keeps the
        frames a person looks back for however old they are: send records,
        private replies, agent lifecycle records, app locators and the
        record of each removal. Without this call nothing is sent and the
        console log keeps every frame. A gateway older than the option
        refuses the launch as an unsupported runtime option. Mirrors the
        TypeScript builder's ``consoleLog``.
        """
        if isinstance(retention_ms, bool) or not isinstance(retention_ms, int):
            raise ValueError(
                "console_log retention_ms must be a whole number of milliseconds"
            )
        if retention_ms < CONSOLE_LOG_MIN_RETENTION_MS:
            raise ValueError(
                "console_log retention_ms must be at least "
                f"{CONSOLE_LOG_MIN_RETENTION_MS} (one hour)"
            )
        self._config.console_log_retention_ms = retention_ms
        return self

    def console_auth_required(self, required: bool) -> MetaBuilder:
        """Set whether console routes require app authentication.

        Emitted as ``runtime_options.console_require_app_auth``. The gateway
        default is fail-closed: without ``.auth(...)`` the console trusts no
        signing key and refuses every request with 401. Pass ``False`` only
        for an explicitly open local or host-protected console. Mirrors the
        TypeScript builder's ``consoleAuthRequired``.
        """
        self._config.console_require_app_auth = bool(required)
        return self

    def console_config(self, path: str | Path) -> MetaBuilder:
        """Console UI TOML (``ConsoleUiConfig``) for the bundled console.

        Emitted as ``runtime_options.console_config_path`` and projected
        through ``/console/experience`` as ``console_config``. Mirrors the
        TypeScript builder's ``consoleConfig``.
        """
        self._config.console_config_path = str(path)
        return self

    def console_allowed_origins(self, origins: Iterable[str]) -> MetaBuilder:
        """List the origins whose pages this gateway's console answers.

        Emitted as ``runtime_options.console_allowed_origins``. A browser
        page of a listed origin (another gateway's console that lists this
        gateway, for one) may ask this console's routes with the credentials
        the browser holds for this gateway. Listing an origin lets that
        origin's pages act at this gateway as whoever is signed in here,
        within its rules: the caller is whoever those credentials name here,
        and this gateway's access rules decide every read and every write.
        The answer is given only while access control is on; while it is off
        a request from a listed origin is refused (403
        ``remote_reach_refused``, reason ``access_control_off``).

        Each origin is an ``http`` or ``https`` origin (scheme, host,
        optional port) with no path, at most 32 of them. The gateway is the
        one parser: this setter passes the strings on as they are, and the
        gateway refuses the launch for a value outside the form. Without this
        call, or with an empty list, nothing is sent and no origin is
        listed. A gateway older than the option refuses the launch as an
        unsupported runtime option. Mirrors the TypeScript builder's
        ``consoleAllowedOrigins``.
        """
        if isinstance(origins, (str, bytes)):
            raise ValueError("console_allowed_origins must be a list of origin strings")
        listed = list(origins)
        if any(not isinstance(origin, str) or not origin for origin in listed):
            raise ValueError("console_allowed_origins must hold non-empty origin strings")
        self._config.console_allowed_origins = listed
        return self

    def http_listen(self, listen: str) -> MetaBuilder:
        """Bind the gateway HTTP listener to ``listen`` (``HOST:PORT``).

        Emitted as ``runtime_options.http_listen``. The default is
        ``127.0.0.1:0``: loopback, ephemeral port, the only bind every earlier
        release had. A non-loopback address (``0.0.0.0:8080``) is refused at
        init unless the console enforces app auth (``.auth(...)``) or the
        launch acknowledges the exposure with ``.allow_remote()``; the gateway
        logs a WARN line for every non-loopback bind. IP literals only, no
        hostnames. The init result's ``http_base_url`` keeps the same-host
        form (``127.0.0.1`` for a wildcard bind). Mirrors the TypeScript
        builder's ``httpListen``.
        """
        if not isinstance(listen, str) or not listen.strip():
            raise ValueError("http_listen must be a non-empty HOST:PORT string")
        self._config.http_listen = listen.strip()
        return self

    def http_public_base_url(self, url: str) -> MetaBuilder:
        """Advertise the base URL clients reach the gateway at through a proxy.

        Emitted as ``runtime_options.http_public_base_url`` and reported back
        in the init result; the gateway never binds it. Read it after
        ``connect()`` as ``runtime.rust_http_public_base_url``. Mirrors the
        TypeScript builder's ``httpPublicBaseUrl``.
        """
        if not isinstance(url, str) or not url.strip():
            raise ValueError("http_public_base_url must be a non-empty URL string")
        self._config.http_public_base_url = url.strip()
        return self

    def allow_remote(self, allow: bool = True) -> MetaBuilder:
        """Acknowledge that ``http_listen`` exposes the listener beyond this host.

        Emitted as ``runtime_options.allow_remote``. Same word and rule as
        ``--allow-remote`` on ``rkat-rpc --tcp``: an exposure acknowledgement,
        not an auth mechanism. Without app auth the console treats every caller
        as one anonymous caller, even behind a proxy that signs people in;
        configure ``auth_config`` to tell people apart. Mirrors the TypeScript
        builder's ``allowRemote``.
        """
        self._config.allow_remote = bool(allow)
        return self

    def shutdown_in_flight_drain_ms(self, window_ms: int) -> MetaBuilder:
        """Let in-flight member turns finish on a graceful stop, for up to ``window_ms``.

        Emitted as the ``meta/init`` parameter ``shutdown_in_flight_drain_ms``.
        On this SDK's shutdown handshake or a SIGTERM, the gateway stops the
        mob with its members' current runs left running and waits for them,
        up to the window, before it shuts down. A turn still running at the
        bound is settled by the shutdown, as without a drain: a durable
        member's turn and its eligible queued input are kept for the member's
        next start, and any other turn is cancelled. The gateway's
        advertised shutdown horizon grows by the window plus 10 seconds for
        the drain's own Stop, and this transport waits that much longer on
        close. 0 (the default) drains nothing; the most is 300000 (5 minutes).
        Mirrors the TypeScript builder's ``shutdownInFlightDrainMs``.
        """
        if (
            not isinstance(window_ms, int)
            or isinstance(window_ms, bool)
            or not 0 <= window_ms <= 300_000
        ):
            raise ValueError(
                "shutdown_in_flight_drain_ms must be an integer of milliseconds "
                "in 0..=300000"
            )
        self._config.shutdown_in_flight_drain_ms = window_ms
        return self

    def implicit_delegate_idle_retirement(
        self, seconds: int | None
    ) -> MetaBuilder:
        """Configure idle auto-retirement for implicit delegation members.

        The default is owned by the gateway. Pass ``None`` to disable automatic
        retirement for runtimes that intentionally keep implicit delegates warm.
        """
        if seconds is not None and seconds < 0:
            raise ValueError(
                "implicit delegate idle retirement seconds must be non-negative or None"
            )
        self._config.implicit_delegate_idle_retire_secs = seconds
        self._config.implicit_delegate_idle_retire_configured = True
        return self

    def max_sessions(self, max_sessions: int) -> MetaBuilder:
        """Set the gateway's session limit.

        Emitted as ``runtime_options.max_sessions``; the gateway's default
        when unset is 16. Keep it at or above the number of agent sessions
        (members, helpers and scheduled runs included) that can be awake on
        the host at once, not only those with a turn running: a session past
        the limit is not started (``Max sessions reached``). A positive
        integer; zero, a negative number, a ``bool`` or a non-integer raises
        ``ValueError``. Mirrors the TypeScript builder's ``maxSessions``.
        """
        if (
            not isinstance(max_sessions, int)
            or isinstance(max_sessions, bool)
            or max_sessions <= 0
        ):
            raise ValueError("max_sessions must be a positive integer")
        self._config.max_sessions = max_sessions
        return self

    def gateway(self, bin_path: str) -> MetaBuilder:
        self._config.gateway_bin = bin_path
        return self

    def gateway_transport(
        self,
        transport: PersistentTransport | Callable[[], PersistentTransport],
    ) -> MetaBuilder:
        """Run the gateway through a host transport instead of spawning one.

        ``transport`` is a transport the host composed, typically an
        ``AdoptedGatewayTransport`` over a gateway child the host started and
        keeps, or a factory taking no arguments that every ``connect()`` calls
        once to build one. ``connect()`` starts and initializes it, and
        ``shutdown()`` and a failed start stop it. It is host-local only:
        nothing about it is sent in RPC.

        The SDK then never spawns a gateway, even when ``gateway()`` is set
        too, and never falls back to one. A transport serves one connect; a
        factory serves each. ``build()`` refuses, with
        ``GatewayTransportConflictError`` and before anything is handed over,
        a transport that was already started or stopped. A transport given
        to ``MetaRuntime(config, transport)`` as well is refused the same way
        at connect. Python twin of the TypeScript ``gatewayTransport()``,
        which in TypeScript also requires ``gateway()``.
        """
        if not isinstance(transport, PersistentTransport) and not callable(transport):
            raise TypeError(
                "gateway_transport() takes a PersistentTransport or a factory that "
                f"returns one; got {type(transport).__name__}"
            )
        self._config.gateway_transport = transport
        return self

    def gateway_init_timeout(self, seconds: float) -> MetaBuilder:
        """Cap how long ``connect()`` waits for the gateway to answer ``meta/init``.

        The answer is the gateway's ``accepted`` acknowledgement, or an older
        gateway's single final response. The default is 60 seconds, the
        transport's request timeout. A host whose gateway answers late (slow
        startup before init is accepted) can raise it: it bounds that wait,
        it does not make the startup faster. Running out raises
        ``InitOutcomeUnknownError`` and cleans the gateway up, as before.

        It applies to that one request only. Ordinary RPCs and provider
        callback deadlines keep their own timeouts, and the wait for an
        accepted init to settle is :meth:`init_deadline`.
        """
        if (
            isinstance(seconds, bool)
            or not isinstance(seconds, (int, float))
            or not math.isfinite(seconds)
            or seconds <= 0
        ):
            raise ValueError("gateway_init_timeout must be a positive finite number of seconds")
        self._config.gateway_init_timeout = float(seconds)
        return self

    def init_deadline(self, seconds: float | None) -> MetaBuilder:
        """Cap how long ``connect()`` waits for an accepted ``meta/init``.

        A gateway that accepted init keeps working through its startup
        phases (provider callbacks, restore, prewarm) and then settles ready
        or failed. By default the SDK waits for that settlement, the gateway
        exiting, or the reader failing. Set a deadline only when the host has
        its own startup budget: running out raises
        ``InitOutcomeUnknownError``, because the gateway may already have
        changed native state, and the gateway is asked to shut down. The
        deadline is noticed on the event loop that runs ``connect()``: if
        that loop is busy when it passes, an init that has settled by the
        time the loop is free again is reported as it settled.
        """
        if seconds is not None and (
            isinstance(seconds, bool)
            or not isinstance(seconds, (int, float))
            or not math.isfinite(seconds)
            or seconds <= 0
        ):
            raise ValueError("init_deadline must be a positive finite number of seconds or None")
        self._config.init_deadline = None if seconds is None else float(seconds)
        return self

    def on_init_progress(
        self, handler: Callable[[InitProgress], None] | None
    ) -> MetaBuilder:
        """Observe the gateway's startup phases while ``connect()`` waits.

        A gateway that accepted ``meta/init`` names each startup phase as it
        enters it (``storage`` ... ``restore`` ... ``serve``, and ``cleanup``
        before a failed settlement). ``handler`` is called once per phase
        with an :class:`InitProgress` (``init_id`` and ``phase``, as the
        gateway sent them), in the gateway's order, on the event loop that
        runs ``connect()``. Every call happens before ``connect()`` returns
        or raises, and none after it::

            def started(progress: InitProgress) -> None:
                print(f"gateway: {progress.phase}")

            rt = await Meta.builder().mob("mob.toml").on_init_progress(started).build()

        If the wait ends with ``InitOutcomeUnknownError``, the error's
        ``last_phase`` is the last phase the handler was given.

        The handler only observes. Its return value is ignored; an exception
        it raises is logged as a warning and dropped, and the init goes on.
        It must be a plain function: a coroutine function, or an object whose
        ``__call__`` is one, is refused, since nothing would await it, and a
        coroutine that a plain function returns is closed without running,
        with a warning. ``None`` removes it. An older gateway that answers
        ``meta/init`` with one final response sends no phases, so the handler
        is never called.

        Keep it short. The gateway asks for no answer to a progress line, so
        it never waits for the handler itself. A handler that blocks does
        hold up the event loop it runs on, which also runs the provider
        callbacks the gateway makes during startup (one that arrives
        meanwhile starts only when the handler returns, while the gateway's
        bound on it keeps running) and notices ``init_deadline`` (a deadline
        that passes meanwhile is noticed when the handler returns, and an
        init that has settled by then is reported as it settled).
        """
        self._config.init_progress_handler = checked_init_progress_handler(handler)
        return self

    def modules(self, module_specs: list[dict[str, Any]]) -> MetaBuilder:
        self._config.modules = module_specs
        return self

    def persistent_state(self, path: str) -> MetaBuilder:
        """Enable persistent state at the given path.

        When set, the gateway creates SQLite-backed session/runtime state,
        canonical mob definition and events, Meta metadata, console logs,
        and binary blob storage under this directory. When not set, the
        gateway uses ephemeral stores.
        """
        self._config.persistent_state = path
        return self

    def declare_spec_update(self, expected_revision: int) -> MetaBuilder:
        """Apply this boot's mob definition as a one-shot revision-pinned update.

        The definition supplied by :meth:`mob` or :meth:`mob_inline` is compared
        and swapped against the canonical definition in :meth:`persistent_state`.
        ``expected_revision`` must be the revision observed before constructing
        the replacement definition. Exact replay converges; a stale revision or
        different content at the successor revision raises the typed
        ``StorageResolutionError`` during ``build()``.

        Use this only on the activation that is authorized to change the
        definition. Later ordinary restarts should omit the declaration.
        """
        if isinstance(expected_revision, bool) or not isinstance(expected_revision, int):
            raise TypeError("expected_revision must be a non-negative integer")
        if expected_revision < 0:
            raise ValueError("expected_revision must be a non-negative integer")
        self._config.declare_spec_update_expected_revision = expected_revision
        return self

    def role_migrations(
        self, declarations: Iterable[RoleMigrationDeclaration | dict[str, str]]
    ) -> MetaBuilder:
        """Authorize member role migrations for THIS boot only.

        A durable member whose role changed refuses to resume until it is named
        here. Pass the exact identity and the role it is migrating FROM::

            .role_migrations([
                RoleMigrationDeclaration(
                    identity="domain:automation", from_role="domain"
                )
            ])

        Never persisted: drop it from the next boot and the authority is gone.
        A malformed entry refuses the boot rather than silently arming nothing.
        """
        normalized = [
            declaration
            if isinstance(declaration, RoleMigrationDeclaration)
            else RoleMigrationDeclaration.from_dict(declaration)
            for declaration in declarations
        ]
        seen: dict[str, str] = {}
        for declaration in normalized:
            existing = seen.get(declaration.identity)
            if existing is not None and existing != declaration.from_role:
                # Two conflicting declarations for one identity have no
                # defensible resolution, and the gateway would otherwise let
                # dict order decide which predecessor role becomes migration
                # authority. An identical repeat is unambiguous and allowed.
                raise ValueError(
                    f"role_migrations declares {declaration.identity!r} twice with "
                    f"different predecessor roles ({existing!r} and "
                    f"{declaration.from_role!r}); migration authority cannot be "
                    "resolved by order"
                )
            seen[declaration.identity] = declaration.from_role
        self._config.role_migrations = [
            declaration.to_dict() for declaration in normalized
        ]
        return self

    def application_tool_policies(
        self, policies: Iterable[str | bytes]
    ) -> MetaBuilder:
        """Serve compiled application tool policies to governed members.

        Each entry is the EXACT canonical JSON of one compiled policy, as
        produced by your policy compiler::

            .application_tool_policies([compiled_team_tools_bytes])

        Pass the compiler's bytes through unchanged. Parsing verifies the
        policy digest against the bytes it is given, so re-serialising the
        JSON here would have Meta check a digest against bytes it had just
        produced itself rather than the ones you compiled.

        The provider identity comes from the artifact: each policy declares its
        own author, and members bind to it by that carried id. Meta registers
        one provider per distinct author and names none itself.

        A malformed entry, or one whose digest does not match its bytes,
        refuses the boot rather than silently arming nothing.
        """
        normalized: list[str] = []
        for index, policy in enumerate(policies):
            if isinstance(policy, bytes):
                try:
                    decoded = policy.decode("utf-8")
                except UnicodeDecodeError as error:
                    raise ValueError(
                        f"application_tool_policies[{index}] is not valid UTF-8: {error}"
                    ) from error
            elif isinstance(policy, str):
                decoded = policy
            else:
                raise TypeError(
                    f"application_tool_policies[{index}] must be str or bytes, "
                    f"got {type(policy).__name__}"
                )
            if not decoded.strip():
                # An empty entry cannot be a compiled policy, and passing it on
                # would surface as a parse error at boot with nothing pointing
                # at which entry was blank.
                raise ValueError(
                    f"application_tool_policies[{index}] is empty; each entry must be "
                    "the canonical JSON of one compiled policy"
                )
            normalized.append(decoded)
        self._config.application_tool_policies = normalized
        return self

    def child_application_tool_policy(
        self, binding: Mapping[str, str]
    ) -> MetaBuilder:
        """Choose the application tool policy child mob members are built with.

        Child mobs are the mobs a governed member creates with ``mob_create``
        and the implicit mob its ``delegate`` helpers run in. ``binding`` is an
        ``ApplicationToolPolicyBinding``::

            .child_application_tool_policy(
                {"kind": "provider", "provider_id": "example", "policy_id": "child-tools"}
            )

        or the explicit opt-out ``{"kind": "unmanaged"}``, which lets child
        members run without the host's tool policy.

        Once ``application_tool_policies`` are served, Meerkat refuses
        ``mob_create`` and ``delegate`` with a typed tool error
        (``child_tool_policy_required``) until a child policy is chosen; there
        is no implicit default. Same-mob ``fork_off``, ``mob_spawn_member`` and
        councils are not affected. The gateway refuses the boot when a provider
        binding names a provider or policy no served policy carries.
        """
        if not isinstance(binding, Mapping):
            raise TypeError(
                "child_application_tool_policy must be a mapping, "
                f"got {type(binding).__name__}"
            )
        kind = binding.get("kind")
        if kind == "unmanaged":
            if set(binding) != {"kind"}:
                raise ValueError(
                    "an unmanaged child_application_tool_policy takes no other keys"
                )
        elif kind == "provider":
            if set(binding) != {"kind", "provider_id", "policy_id"}:
                raise ValueError(
                    "a provider child_application_tool_policy needs exactly "
                    "kind, provider_id and policy_id"
                )
            for key in ("provider_id", "policy_id"):
                value = binding[key]
                if not isinstance(value, str) or not value.strip():
                    raise ValueError(
                        f"child_application_tool_policy {key} must be a non-empty string"
                    )
        else:
            raise ValueError(
                "child_application_tool_policy kind must be 'provider' or 'unmanaged' "
                f"(inherit is not valid for child mobs), got {kind!r}"
            )
        self._config.child_application_tool_policy = dict(binding)
        return self

    def roster(self, provider: Any) -> MetaBuilder:
        """Set the identity-first roster provider."""
        self._config.roster_provider = provider
        return self

    def topology_provider(self, provider: Any) -> MetaBuilder:
        """Set the identity-first topology provider."""
        self._config.topology_provider = provider
        return self

    def agent_customizer(self, customizer: Any) -> MetaBuilder:
        """Set the identity-first agent customizer."""
        self._config.agent_customizer = customizer
        return self

    def identity_bootstrap_mode(
        self, mode: IdentityBootstrapMode
    ) -> MetaBuilder:
        """Set the identity materialization policy used during gateway init.

        Calling this method declares identity-first intent and therefore
        requires ``roster(...)``, including for explicit eager mode. The option
        is omitted unless this method is called, preserving the classic gateway
        when no roster is configured and the eager default when one is.
        """
        if not isinstance(mode, IdentityBootstrapMode):
            raise TypeError("mode must be an IdentityBootstrapMode")
        self._config.identity_bootstrap_mode = mode
        return self

    def member_restore(self, restore: str) -> MetaBuilder:
        """Set how the mob materializes its seated members when it starts.

        Emitted as ``runtime_options.member_restore``: ``"on_demand"`` (the
        gateway default when unset: only the members that hold work are
        materialized at start, every other member on its first delivery),
        ``"on_demand_verified"`` (as ``"on_demand"``, plus one read-only
        check of every other member before ready, so a member whose session
        cannot be resumed reads broken at ready) or ``"eager"`` (every member
        is materialized at start). Under every value each roster identity is
        a member of the mob, listed, addressable and reported active from
        ready, and a read never materializes a member. A gateway older than
        this option refuses it as an unsupported runtime option.
        """
        if restore not in ("on_demand", "on_demand_verified", "eager"):
            raise ValueError(
                "member_restore must be 'on_demand', 'on_demand_verified' or 'eager'"
            )
        self._config.member_restore = restore
        return self

    async def build(self) -> MetaRuntime:
        """Validate the configuration and return a connected runtime.

        A failed startup returns no runtime. When the gateway transport's stop
        then fails too, ``GatewayStartupCleanupError.cleanup`` reaches the
        runtime that keeps that transport; for a cancelled or interrupted
        startup, the propagating exception carries it as ``gateway_cleanup``
        (see ``MetaRuntime.connect()``).

        When the gateway refuses the start and this builder applied a file by
        convention (one found in the working directory that no builder method
        named), one warning on the ``meerkat_meta`` logger names those files.
        """
        self._validate()
        self._apply_convention_defaults()
        from .runtime import MetaRuntime
        try:
            return await MetaRuntime._create(self._config)
        except (RpcError, GatewayStartupCleanupError) as failure:
            self._say_convention_files_of_a_refused_start(failure)
            raise

    def _say_convention_files_of_a_refused_start(self, failure: BaseException) -> None:
        """Log once which files this builder applied by convention.

        The program named none of them, so the gateway's refusal alone does
        not say where a refused file came from.
        """
        refusal = (
            failure.startup_error
            if isinstance(failure, GatewayStartupCleanupError)
            else failure
        )
        applied = [
            f"{path} ({what})"
            for option, (path, what) in self._convention_applied.items()
            if getattr(self._config, option) == path
        ]
        if applied and isinstance(refusal, RpcError):
            _log.warning(
                "the gateway refused this start. The builder applied these files "
                "by convention, from the working directory, because no builder "
                "method named one: %s",
                ", ".join(applied),
            )

    def _validate(self) -> None:
        if self._config.mob_config_path and self._config.mob_config_inline:
            raise ValueError(
                "mob() and mob_inline() are mutually exclusive"
            )
        if self._config.prepared_application_bundle is not None and (
            self._config.mob_config_path or self._config.mob_config_inline
        ):
            raise ValueError(
                "prepared_application() is mutually exclusive with mob() and "
                "mob_inline()"
            )
        if self._config.declare_spec_update_expected_revision is not None:
            if not (
                self._config.mob_config_path
                or self._config.mob_config_inline
                or self._config.prepared_application_bundle is not None
            ):
                raise ValueError(
                    "declare_spec_update() requires mob(), mob_inline() or "
                    "prepared_application() to supply the replacement definition"
                )
            if not self._config.persistent_state:
                raise ValueError(
                    "declare_spec_update() requires persistent_state() because "
                    "ephemeral mob storage has no durable definition to update"
                )
        if (
            self._config.identity_bootstrap_mode is not None
            and self._config.roster_provider is None
        ):
            raise ValueError(
                "identity_bootstrap_mode() requires roster() because every "
                "explicit bootstrap mode is identity-first"
            )
        undeclared = sorted(
            name
            for name in self._config.schedule_fire_handlers
            if name not in self._config.host_runnables
        )
        if undeclared:
            raise ValueError(
                "on_schedule_fire() was given a handler for a host runnable that "
                "host_runnables() does not declare: "
                + ", ".join(repr(name) for name in undeclared)
                + "; the gateway fires declared names only"
            )
        transport = self._config.gateway_transport
        if isinstance(transport, PersistentTransport) and not transport._is_fresh():
            raise GatewayTransportConflictError(
                "gateway_transport() was given a transport that was already started "
                "or stopped; a host transport serves one connect, and a factory "
                "serves each"
            )

    def _apply_convention_defaults(self) -> None:
        """Fill in conventional config paths when not explicitly set.

        Convention (relative to cwd):
        - config/gating.toml → gating config
        - config/access.toml → ABAC access control config
        - deployment/routing.toml → routing config

        Only checks when the corresponding builder method was NOT called.
        Explicit paths always win. Files that don't exist are skipped. For
        config/access.toml and config/gating.toml only a "not found" lookup
        (including a missing or dangling parent) is skipped: any other entry,
        or any other lookup error, is forwarded to the gateway's strict loader
        instead of access control or gating silently staying off.
        """
        if self._config.gating_config_path is None:
            candidate = Path("config/gating.toml")
            if _entry_present(candidate):
                self._config.gating_config_path = str(candidate)
                self._convention_applied["gating_config_path"] = (str(candidate), "gating")

        if self._config.access_config_path is None:
            candidate = Path("config/access.toml")
            if _entry_present(candidate):
                self._config.access_config_path = str(candidate)
                self._convention_applied["access_config_path"] = (
                    str(candidate),
                    "access control",
                )

        if self._config.routing_config_path is None:
            candidate = Path("deployment/routing.toml")
            if candidate.is_file():
                self._config.routing_config_path = str(candidate)
                self._convention_applied["routing_config_path"] = (str(candidate), "routing")


def _entry_present(path: Path) -> bool:
    """Whether the lookup of ``path`` finds an entry or fails other than "not found".

    Discovery for a file whose presence opts into a security control: only
    ``FileNotFoundError`` (nothing there, including a missing or dangling
    parent) means "off". A directory, a dangling final link,
    ``NotADirectoryError`` or any other ``OSError`` is reported so the strict
    loader handles it.
    """
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    except OSError:
        return True
    return True


_ABSENT: Any = object()


def _stage_max_output_tokens(stage: Mapping[str, Any], name: str) -> Any:
    """The output-token ceiling of one agent memory stage, under either spelling.

    A stage's options take ``max_output_tokens`` and ``maxOutputTokens``.
    Both spellings with different values are refused: neither is the
    caller's word more than the other. ``_ABSENT`` when neither is given.
    """
    snake = stage.get("max_output_tokens", _ABSENT)
    camel = stage.get("maxOutputTokens", _ABSENT)
    if snake is not _ABSENT and camel is not _ABSENT and snake != camel:
        raise ValueError(
            f"agent_memory {name} got max_output_tokens and maxOutputTokens "
            "with different values; give one of them"
        )
    return snake if snake is not _ABSENT else camel


def _promotion_gate_wire(gate: Any) -> Any:
    """The gateway's form of the steward's ``promotion_gate`` option.

    A mapping is sent with the gateway's key names; a key it does not know is
    refused here. Any other value is sent as given: the gateway refuses it.
    """
    if not isinstance(gate, Mapping):
        return gate
    unknown = sorted(
        set(gate)
        - {
            "requested_approver",
            "requestedApprover",
            "approval_timeout_ms",
            "approvalTimeoutMs",
        }
    )
    if unknown:
        raise ValueError(
            "agent_memory steward promotion_gate got unsupported option(s): "
            + ", ".join(unknown)
        )
    wire: dict[str, Any] = {}
    if "requested_approver" in gate:
        wire["requested_approver"] = gate["requested_approver"]
    elif "requestedApprover" in gate:
        wire["requested_approver"] = gate["requestedApprover"]
    if "approval_timeout_ms" in gate:
        wire["approval_timeout_ms"] = gate["approval_timeout_ms"]
    elif "approvalTimeoutMs" in gate:
        wire["approval_timeout_ms"] = gate["approvalTimeoutMs"]
    return wire


class Meta:
    @staticmethod
    def builder() -> MetaBuilder:
        return MetaBuilder()
