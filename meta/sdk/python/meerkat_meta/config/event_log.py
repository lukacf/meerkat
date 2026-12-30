"""Event-log durability declaration for Meta runtime.

The gateway ingests operational events only when
``runtime_options.event_log`` is configured; the absence of the key means
no ingestion at all (the honest silent case). The two wire-supported
storage kinds are both *declared ephemeral* choices:

- :func:`memory`: a queryable in-process store
  (``{"storage": "memory"}``); serves ``meta/query_events``. It keeps its
  newest events within two limits, a number of events (``max_events``) and
  a number of bytes as the gateway counts them (``max_bytes``); a limit
  that is not named has the gateway's default, and ``unbounded=True`` keeps
  every event until the gateway stops. A reader whose cursor lies before
  dropped rows of its selection is refused with
  :class:`~meerkat_meta.EventLogHistoryTrimmedError`, never answered short.
- :func:`null`: events are explicitly dropped (``{"storage": "null"}``);
  queries return empty.

The limits are read by a gateway that lists the ``event_log_retention``
feature capability. An earlier gateway ignores them and keeps every event,
so a launch that names ``max_events``, ``max_bytes`` or ``unbounded``
against such a gateway is refused with
:class:`~meerkat_meta.CapabilityUnavailableError` once ``meta/init`` has
settled, and the gateway is stopped.

Durable event-log backends are embedder-only today: the Rust
``UnifiedRuntimeBuilder`` accepts any ``EventLogStore`` implementation, but
the gateway wire supports only the declarations above and rejects anything
else at startup (``unsupported runtime_options.event_log.storage``). The
resolved choice is visible in the storage census (``meta/status`` →
``storage.slots``).
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import Any

#: The keys of the declaration that say how much a memory event log keeps.
#: A gateway reads them when it lists the ``event_log_retention`` feature
#: capability.
RETENTION_KEYS: tuple[str, ...] = ("max_events", "max_bytes", "unbounded")


def _positive_int(name: str, value: Any) -> None:
    if value is not None and (
        not isinstance(value, int) or isinstance(value, bool) or value <= 0
    ):
        raise ValueError(f"{name} must be a positive integer (got {value!r})")


@dataclass(frozen=True)
class MemoryEventLogConfig:
    """Queryable in-process event store (declared ephemeral).

    ``max_events`` and ``max_bytes`` bound what the store keeps: its newest
    events within both. A limit left ``None`` has the gateway's default.
    ``unbounded=True`` keeps every event and cannot be combined with a
    limit.
    """

    batch_size: int | None = None
    flush_interval_ms: int | None = None
    max_events: int | None = None
    max_bytes: int | None = None
    unbounded: bool = False

    def __post_init__(self) -> None:
        # A zero interval panics the gateway's ingestion task
        # (`tokio::time::interval` requires a non-zero period), and the
        # wire only accepts positive integers.
        _positive_int("flush_interval_ms", self.flush_interval_ms)
        _positive_int("max_events", self.max_events)
        _positive_int("max_bytes", self.max_bytes)
        if not isinstance(self.unbounded, bool):
            raise ValueError(f"unbounded must be a boolean (got {self.unbounded!r})")
        if self.unbounded and (self.max_events is not None or self.max_bytes is not None):
            raise ValueError(
                "unbounded=True keeps every event: it cannot be combined with "
                "max_events or max_bytes"
            )

    def to_dict(self) -> dict[str, Any]:
        result: dict[str, Any] = {"storage": "memory"}
        if self.batch_size is not None:
            result["batch_size"] = self.batch_size
        if self.flush_interval_ms is not None:
            result["flush_interval_ms"] = self.flush_interval_ms
        if self.max_events is not None:
            result["max_events"] = self.max_events
        if self.max_bytes is not None:
            result["max_bytes"] = self.max_bytes
        if self.unbounded:
            result["unbounded"] = True
        return result


@dataclass(frozen=True)
class NullEventLogConfig:
    """Events are explicitly dropped (declared ephemeral, queries empty)."""

    def to_dict(self) -> dict[str, Any]:
        return {"storage": "null"}


def memory(
    batch_size: int | None = None,
    flush_interval_ms: int | None = None,
    *,
    max_events: int | None = None,
    max_bytes: int | None = None,
    unbounded: bool = False,
) -> MemoryEventLogConfig:
    """Declare a queryable in-process event store.

    The store keeps its newest events within ``max_events`` events and
    ``max_bytes`` bytes (as the gateway counts an event in memory, several
    times its JSON size); a limit left out has the gateway's default.
    ``unbounded=True`` keeps every event until the gateway stops. Naming any
    of the three needs a gateway with the ``event_log_retention`` feature
    capability (see the module documentation).
    """
    return MemoryEventLogConfig(
        batch_size=batch_size,
        flush_interval_ms=flush_interval_ms,
        max_events=max_events,
        max_bytes=max_bytes,
        unbounded=unbounded,
    )


def null() -> NullEventLogConfig:
    """Declare that operational events are dropped."""
    return NullEventLogConfig()
