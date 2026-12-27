"""Local Forge browser actions for one approved team and its native host."""

from __future__ import annotations

import asyncio
from contextlib import closing
from dataclasses import dataclass
from ipaddress import IPv4Address, IPv4Network
import json
import re
import sqlite3
import time
from urllib.parse import urlsplit
from uuid import UUID, uuid4

from fastapi import HTTPException, Request
from pydantic import HttpUrl

from .blueprint import ID, parse_blueprint_json
from .colony_client import ColonyClient, ColonyError, ColonyPlan, LaunchExit
from .local_team import SelectedTeam, selected_team
from .meta_host_startup import _json
from .projects import DraftConflict


# Forge admits only these browser actions. The native operators validate the
# values, resolve the selected operations and make all authorization decisions.
_INACTIVE = ("idle", "failed", "stopped", "unconfirmed")
_ACTIONS = {
    "plan": set(),
    "setup": {"review_id", "command"},
    "deploy": {"review_id"},
    "cancel": {"review_id"},
    "control": {"instance", "command"},
    "stop": {"instance"},
    "stop_for_setup": {"instance"},
}
_PACKAGE_SOURCE = {"tool", "publisher", "license", "source", "archive_url", "archive_sha256", "pin", "confirm"}
_PACKAGE_PREVIEWS = {
    "inspect_package": _PACKAGE_SOURCE | {"operation", "input_schema_json"},
    "preview_package_listing": _PACKAGE_SOURCE,
}
_PACKAGE_REVIEWS = {
    "list_package_tools": {"review_id", "review_sha256", "confirm"},
    "select_package_tool": {"review_id", "review_sha256", "operation"},
    "install_package": {"review_id", "review_sha256", "confirm"},
}
_PUBLIC_DISCOVERY = {
    "registry": {"keyword", "confirm"},
    "discover": {"url", "confirm"},
}
_LIVE_FINDER_PREVIEWS = {
    "finder_preview": {"model", "mode", "need"},
    "finder_select": {"model", "need", "url", "inventory_id"},
    "finder_packages": {"model", "need", "package_ids"},
    "finder_draft": {"model", "need", "url", "inventory_id", "operation", "definition_sha256"},
}
_LIVE_READ_SCOPE = {"member", "read_operation", "resource", "purpose"}
_BUILD_SELECTION = {"run_id", "step", "resource", "member", "purpose"}
_STUDIO_LIMITS = {"days": (1, 31), "max_releases": (1, 64), "sample_per_arm": (5, 10_000),
                  "min_lift_bps": (1, 10_000)}
_STUDIO_NETWORKS = tuple(map(IPv4Network, ("127.0.0.1/32", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")))
_COMMANDS = {
    "setup": {
        **_PACKAGE_PREVIEWS,
        **_PACKAGE_REVIEWS,
        "finder_preview": {"model", "mode", "need"},
        "finder_select": {"url", "model", "need"},
        "finder_packages": {"tool", "model", "need", "package_ids"},
        "finder_draft": {"url", "operation", "definition_sha256", "model", "need"},
        "finder_installed_draft": {"tool", "receipt_sha256", "model", "need"},
        "finder_query": {"review_id", "confirm"},
        **_PUBLIC_DISCOVERY,
        "inspect": {"url", "operation"},
        "lookup_account": {"url", "confirm"},
        "extend_read": {"member", "operation", "resource", "purpose"},
        "prepare": {"bindings"},
        "skip": set(),
        "edit_addition": set(),
        "authorize": {"review_id", "destination_sha256", "confirm"},
        "account": {"server", "command", "confirm"},
    },
    "control": {
        "controls": set(),
        "studio_status": set(),
        "studio_start": {"listen", *_STUDIO_LIMITS},
        "studio_rollback": {"game", "current"},
        "studio_retire": {"game", "current"},
        "studio_stop": set(),
        **_PUBLIC_DISCOVERY,
        "inspect": {"url", "operation", "inventory_id"},
        **_LIVE_FINDER_PREVIEWS,
        "finder_query": {"review_id", "confirm"},
        "lookup_account": {"url", "confirm"},
        "add_account_read": _LIVE_READ_SCOPE | {"binding_json"},
        "add_public_read": _LIVE_READ_SCOPE | {"inventory_id", "url", "operation", "definition_sha256",
                                               "arguments_json", "result_kib"},
        "begin_live_package": _LIVE_READ_SCOPE,
        "preview_npm_listing": {"selection_id", "tool", "npm_package_id", "confirm"},
        "list_npm_package_tools": {"review_id", "review_sha256", "pin", "confirm"},
        **{name: fields | {"selection_id"} for name, fields in _PACKAGE_PREVIEWS.items()},
        **_PACKAGE_REVIEWS,
        "add_installed_read": _LIVE_READ_SCOPE | {"selection_id", "receipt_sha256", "raw_operation",
                                                  "arguments_json"},
        "retire_live_read": {"identity", "tool"},
        # Routing is separate from reviewing a host-held proposal. A write
        # review cannot replace the destination or supply arguments.
        "add_write_route": {"member", "operation", "resource", "purpose", "raw_operation", "confirm"},
        "review_write": {"proposal_id"},
        "reject_write": {"proposal_id"},
        "check_installation": {"identity", "tool"},
        "recent_public_reads": {"identity"},
        "public_read_fingerprints": {"identity"},
        "run_status": {"run_id"},
        "run_results": {"run_id"},
        "run_inputs": {"run_id", "flow", "definition_digest"},
        "run_once": {"flow"},
        "review": {"operation", "identity", "tool"},
        "daily": {"time", "timezone", "flow"},
        "unschedule": {"id"},
        "delivery": _BUILD_SELECTION,
        "publish": _BUILD_SELECTION,
        "revise_build": _BUILD_SELECTION | {"flow", "content_sha256", "feedback"},
        "confirm": {"review_id"},
        "cancel": {"review_id"},
        "console": set(),
    },
}


def _uuid(value, *, version=None):
    if not isinstance(value, str):
        return False
    identifier = UUID(value)
    return str(identifier) == value and (version is None or identifier.version == version)


def _validate_public_search(search, fixed):
    # Match Connect's PublicSearch without rewriting the reviewed phrases.
    if not isinstance(search, dict) or set(search) != {"parameter", "phrases"}:
        raise ValueError
    parameter, phrases = search["parameter"], search["phrases"]
    if (not isinstance(parameter, str) or not re.fullmatch("[A-Za-z][A-Za-z0-9_-]{0,63}", parameter)
            or parameter in fixed or len(fixed) >= 16):
        raise ValueError
    if not isinstance(phrases, list) or not 1 <= len(phrases) <= 8:
        raise ValueError
    for phrase in phrases:
        if (not isinstance(phrase, str) or not 1 <= len(phrase) <= 120
                or not all(re.fullmatch("[A-Za-z0-9][A-Za-z0-9._+-]*", word) for word in phrase.split(" "))):
            raise ValueError
    if len(set(phrases)) != len(phrases):
        raise ValueError


def _account_domain(url):
    parsed = urlsplit(url)
    if (parsed.scheme != "https" or not parsed.hostname or parsed.username is not None
            or "?" in url or "#" in url):
        raise ValueError
    return parsed.hostname


def _account_binding(binding):
    # This is a closed wire shape. The host validates the selected service and
    # public arguments. It collects Slack secrets through a separate prompt.
    def exact(obj, **fields):
        if obj.keys() != fields.keys() or any(type(obj[key]) is not expected for key, expected in fields.items()):
            raise ValueError

    if binding.get("confirm") != "read":
        raise ValueError
    kind = binding.get("kind")
    if kind == "slack":
        exact(binding, kind=str, account=str, confirm=str, channel=str, limit=int, slack=dict)
        exact(binding["slack"], app_id=str, client_id=str, callback_port=int, browser_prompt=bool)
        if binding["slack"]["browser_prompt"] is not True:
            raise ValueError
        return
    call = dict(kind=str, account=str, confirm=str, operation=str, public_arguments=dict)
    if kind == "oauth":
        exact(binding, url=str, **call)
        _account_domain(binding["url"])
    elif kind == "hosted":
        exact(binding, hosted=dict, **call)
        exact(binding["hosted"], identity=dict, strategy=str, library_digest=str)
        exact(binding["hosted"]["identity"], publisher=str, name=str, version=str)
    else:
        raise ValueError
    if any(type(value) not in (str, bool, int) for value in binding["public_arguments"].values()):
        raise ValueError


def _validate_write_route(command):
    for key in command.keys() - {"action", "url", "raw_operation", "confirm"}:
        value = command[key]
        if (not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/@-]{0,191}", value)
                or any(part in ("", ".", "..") for part in value.split("/"))):
            raise ValueError
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}", command["raw_operation"]):
        raise ValueError
    match = re.fullmatch(r"inspect ([a-z0-9][a-z0-9.-]*)", command["confirm"])
    if not match or re.fullmatch("[0-9.]+", match[1]):
        raise ValueError
    # A saved service is resolved by the host. A new public URL must match
    # the typed domain and survive canonicalization, as in Connect discovery.
    if "url" in command:
        if match[1].rstrip(".") == "mcp.slack.com":
            raise ValueError
        url = command["url"]
        parsed = HttpUrl(url)
        if (len(url.encode()) > 2048 or parsed.scheme != "https" or parsed.host != match[1]
                or parsed.username is not None or parsed.password is not None
                or parsed.query is not None or parsed.fragment is not None
                or not (str(parsed) == url or (parsed.path == "/" and str(parsed) == url + "/"))):
            raise ValueError


def _command(action, command, origin):
    if not isinstance(command, dict):
        raise ValueError
    name = command.get("action")
    fields = _COMMANDS[action].get(name)
    if fields is None:
        raise ValueError
    if name == "add_write_route":
        fields = fields | ({"url"} if "url" in command else {"identity", "tool"})
    if name in _PACKAGE_PREVIEWS and "mirror_base64" in command:
        mirror = command["mirror_base64"]
        if not isinstance(mirror, str) or not 0 < len(mirror) <= 699_052:
            raise ValueError
        fields = fields | {"mirror_base64"}
    if name == "registry" and "after" in command:
        if not isinstance(command["after"], str) or not re.fullmatch("[0-9a-f]{64}", command["after"]):
            raise ValueError
        fields = fields | {"after"}
    if name == "review" and command.get("operation") == "revoke":
        fields = fields | {"grant_id"}
        if not command.get("grant_id"):
            raise ValueError
    if name == "review" and command.get("operation") == "grant" and "grant_window" in command:
        if command["grant_window"] not in ("1h", "8h", "24h"):
            raise ValueError
        fields = fields | {"grant_window"}
    if name in ("daily", "run_once") and "params_json" in command:
        fields = fields | {"params_json"}
    expected = fields | {"action"}
    if name == "add_public_read" and "public_search" in command:
        expected.add("public_search")
    if set(command) != expected:
        raise ValueError
    if name == "studio_start":
        # Neither the deployment binding nor an absolute expiry is a browser
        # input. The native owner computes both when it prepares the review.
        for key, (minimum, maximum) in _STUDIO_LIMITS.items():
            if type(command[key]) is not int or not minimum <= command[key] <= maximum:
                raise ValueError
        listen = command["listen"]
        if not isinstance(listen, str) or not re.fullmatch(r"[0-9.]{7,15}:(0|[1-9][0-9]{3,4})", listen):
            raise ValueError
        host, port = listen.split(":")
        address = IPv4Address(host)
        if not any(address in network for network in _STUDIO_NETWORKS) or (port != "0" and not 1024 <= int(port) <= 65535):
            raise ValueError
        return
    for key in fields:
        if not isinstance(command[key], list if key in ("bindings", "package_ids") else str):
            raise ValueError
        if name == "retire_live_read" and not command[key].strip():
            raise ValueError
        if key in ("inventory_id", "selection_id") and not _uuid(command[key], version=4):
            raise ValueError
    if name == "add_write_route":
        _validate_write_route(command)
    if "proposal_id" in fields and not re.fullmatch("[0-9a-f]{64}", command["proposal_id"]):
        raise ValueError
    if name in ("confirm", "cancel") and not _uuid(command["review_id"], version=4):
        raise ValueError
    if name == "prepare" and any(
        isinstance(row, dict) and row.get("kind") == "studio" and set(row) != {"kind"}
        for row in command["bindings"]
    ):
        raise ValueError
    if action == "control" and name in _LIVE_FINDER_PREVIEWS:
        if name == "finder_preview" and command["mode"] != "keywords":
            raise ValueError
        need = command["need"]
        if (not all(command[key].strip() for key in fields - {"package_ids"}) or need.strip() != need
                or len(need.encode()) > 256 or re.search(r"[\x00-\x1f\x7f-\x9f]", need)):
            raise ValueError
    if action == "control" and name == "finder_query":
        if not _uuid(command["review_id"], version=4) or command["confirm"] != "find":
            raise ValueError
    for key in fields & {"archive_sha256", "pin", "npm_package_id", "review_sha256"}:
        if not re.fullmatch("[0-9a-f]{64}", command[key]):
            raise ValueError
    if name == "preview_npm_listing":
        if command["confirm"] != "registry.npmjs.org" or not re.fullmatch("[A-Za-z0-9_-]{1,64}", command["tool"]):
            raise ValueError
    if name == "list_npm_package_tools" and not _uuid(command["review_id"], version=4):
        raise ValueError
    if name in ("list_package_tools", "list_npm_package_tools") and command["confirm"] != "launch once to list tools":
        raise ValueError
    if action == "control" and name == "install_package" and command["confirm"] != "install and allow launch":
        raise ValueError
    if name in _PACKAGE_REVIEWS and not _uuid(command["review_id"]):
        raise ValueError
    if name == "finder_packages":
        ids = command["package_ids"]
        if (not 1 <= len(ids) <= 16
                or not all(isinstance(item, str) and re.fullmatch("[0-9a-f]{64}", item) for item in ids)
                or len(set(ids)) != len(ids)):
            raise ValueError
    if "definition_sha256" in fields and not re.fullmatch("[0-9a-f]{64}", command["definition_sha256"]):
        raise ValueError
    if action == "control" and name == "lookup_account":
        if command["confirm"] != "sign in " + _account_domain(command["url"]):
            raise ValueError
    for key in fields & {"arguments_json", "binding_json"}:
        raw = command[key]
        if len(raw.encode()) > 16 * 1024:
            raise ValueError
        value = _json(raw)
        if not isinstance(value, dict):
            raise ValueError
        # Check nested Unicode and finite numbers, then relay the original text unchanged.
        json.dumps(value, ensure_ascii=False, allow_nan=False).encode()
        if key == "binding_json":
            _account_binding(value)
        elif "public_search" in command:
            _validate_public_search(command["public_search"], value)
    if "receipt_sha256" in fields and not re.fullmatch("[0-9a-f]{64}", command["receipt_sha256"]):
        raise ValueError
    if name in ("run_status", "run_inputs", "revise_build") and not _uuid(command["run_id"]):
        raise ValueError
    if name in ("run_inputs", "revise_build") and (
        command["run_id"] == str(UUID(int=0)) or not re.fullmatch(ID, command["flow"])
    ):
        raise ValueError
    if name == "run_inputs" and not re.fullmatch("sha256:[0-9a-f]{64}", command["definition_digest"]):
        raise ValueError
    if name in ("studio_rollback", "studio_retire") and (
        not re.fullmatch("game-[0-9a-f]{16}", command["game"])
        or not re.fullmatch("[0-9a-f]{64}", command["current"])
    ):
        raise ValueError
    if name == "revise_build" and (
        not re.fullmatch(ID, command["step"])
        or not all(command[key].strip() for key in ("member", "resource", "purpose", "feedback"))
        or not re.fullmatch("[0-9a-f]{64}", command["content_sha256"])
        or len(command["feedback"].encode("utf-8")) > 4096
    ):
        raise ValueError
    if name == "console":
        command["origin"] = origin


async def _selection(request, *, settings=False):
    if request.method == "GET":
        query = request.query_params
        if not query and not settings:
            return {}
        fields = {"version", "sha256"}
        if not settings and query.get("view") == "deployment":
            fields.add("view")
        if (len(query.multi_items()) != len(fields) or set(query) != fields
                or not re.fullmatch("[1-9][0-9]{0,18}", query["version"])):
            raise ValueError
        data = {**query, "version": int(query["version"])}
    else:
        types = request.headers.getlist("content-type")
        if (request.method != "POST" or request.query_params or len(types) != 1
                or types[0].split(";")[0].strip().lower() != "application/json"):
            raise ValueError
        raw = await request.body()
        if len(raw) > (32_768 if settings else 1_000_000):
            raise ValueError
        data = parse_blueprint_json(raw)
    if (type(data.get("version")) is not int or not 0 < data["version"] < 2**63
            or not isinstance(data.get("sha256"), str) or not re.fullmatch("[0-9a-f]{64}", data["sha256"])):
        raise ValueError
    return data


async def _parse(request, origin):
    data = await _selection(request)
    if request.method == "POST":
        action = data.get("action")
        if action not in _ACTIONS or set(data) != {"action", "version", "sha256"} | _ACTIONS[action]:
            raise ValueError
        for key in ("review_id", "instance"):
            if key in data and not _uuid(data[key]):
                raise ValueError
        if "command" in data:
            _command(action, data["command"], origin)
            # Also reject invalid Unicode and non-finite numbers in nested bindings.
            json.dumps(data["command"], ensure_ascii=False, allow_nan=False).encode()
    return data


def _launches(store, identity):
    # A launch ID is only for finding an earlier deployment after an edit or
    # restart. Never reconstruct status, settings or approvals from this index.
    path = (store.root / "guided-setups.sqlite3").absolute()
    if not path.exists():
        return {}
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        if not db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='guide_colony_launches'").fetchone():
            return {}
        rows = db.execute("SELECT version, digest, launch FROM guide_colony_launches "
                          "WHERE guide_id=? ORDER BY rowid DESC", (identity,))
        launches = {}
        for version, digest, launch in rows:
            launches.setdefault((version, digest), []).append(launch)
        return launches


def _record(store, team, launch):
    # Commit before dispatch so a lost browser response or Forge shutdown
    # cannot orphan a detached host. Never keep this transaction over I/O.
    with store._database() as db:
        db.execute("BEGIN IMMEDIATE")
        state = store._admission_state(db, team.identity)
        if selected_team(state, team.identity, team.version, team.digest) != team:
            raise DraftConflict("Review the current saved team again.")
        db.execute("CREATE TABLE IF NOT EXISTS guide_colony_launches "
                   "(guide_id TEXT NOT NULL, version INTEGER NOT NULL, digest TEXT NOT NULL, launch TEXT PRIMARY KEY)")
        row = db.execute("INSERT INTO guide_colony_launches SELECT id, version, ?, ? FROM guided_setups "
                         "WHERE id=? AND version=?", (team.digest, launch, team.identity, team.version))
        if not row.rowcount:
            raise DraftConflict("Review the current saved team again.")


def _record_stop(store, launch, instance):
    # Store only an exact native acknowledgement. A lost response leaves the
    # same uncertainty after Forge restarts, even if the socket disappeared.
    with store._database() as db:
        db.execute("CREATE TABLE IF NOT EXISTS guide_colony_stops "
                   "(launch TEXT PRIMARY KEY, instance TEXT NOT NULL)")
        db.execute("INSERT INTO guide_colony_stops VALUES(?,?)", (launch, instance))


def _confirmed_stop(store, launch):
    path = (store.root / "guided-setups.sqlite3").absolute()
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        if not db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='guide_colony_stops'").fetchone():
            return False
        row = db.execute("SELECT instance FROM guide_colony_stops WHERE launch=?", (launch,)).fetchone()
        return row is not None and _uuid(row[0])


def _select(store, identity, version, digest):
    with store.build_admission(identity) as state:
        return selected_team(state, identity, version, digest)


@dataclass
class _Review:
    team: SelectedTeam
    review_id: str
    plan: ColonyPlan

    def view(self):
        return {"status": "review", "review_id": self.review_id,
                "team": self.team.content.decode(), "services": self.plan.services}


@dataclass
class _Starting:
    launch: str
    exited: LaunchExit
    deadline: float

    def pending(self):
        return not self.exited.is_set() and time.monotonic() < self.deadline


class BrowserColony:
    def __init__(self, client: ColonyClient):
        self._client = client
        # Acquire admission before the state lock. Keep FIFO admission for
        # the whole setup exchange so a later deploy cannot pass a cancel.
        self._closed = False
        self._admission = asyncio.Lock()
        self._lock = asyncio.Lock()
        self._setup: tuple[str, str] | None = None
        self._reviews: dict[str, _Review] = {}
        self._starting: dict[str, _Starting] = {}
        self._stopping: dict[str, asyncio.Task] = {}
        self._failed_stops: set[str] = set()

    def _ensure_open(self):
        if self._closed:
            raise HTTPException(409, "Reopen Forge to manage your colonies.")

    async def close(self):
        async with self._admission, self._lock:
            self._closed = True
            stops = list(self._stopping.values())
            for task in stops:
                task.cancel()
            await asyncio.gather(*stops, *(review.plan.close() for review in self._reviews.values()),
                                 return_exceptions=True)
            # A task cancelled before its first step never runs its finally.
            self._stopping.clear()
            self._reviews.clear()

    async def _stop(self, store, digest, launch, instance):
        try:
            result = await self._client.control(digest, {"action": "stop"}, instance)
            if result != {"status": "stopped", "instance": instance}:
                self._failed_stops.add(instance)
                return
            await asyncio.to_thread(_record_stop, store, launch, instance)
            self._failed_stops.discard(instance)
        except (ColonyError, OSError, sqlite3.Error):
            self._failed_stops.add(instance)
        finally:
            self._stopping.pop(launch, None)

    async def _status(self, store, digest, launches, *, include_launch=False):
        if any(launch in self._stopping for launch in launches):
            return {"status": "stopping"}
        start = self._starting.get(digest)
        try:
            host = await self._client.control(digest, {"action": "status"})
        except ColonyError:
            if start and start.launch in launches and start.pending():
                return {"status": "starting"}
            return {"status": "unavailable"}
        state = host.get("status")
        if state == "absent":
            if start and not start.exited.is_set():
                if start.launch not in launches:
                    return {"status": "unavailable"}
                if start.pending():
                    return {"status": "starting"}
                # A late host can still come up. Never infer exit from the polling deadline.
                return {"status": "unavailable", "detail": "The launch process is still running. "
                        "Check status again before trying to deploy another copy."}
            if start and start.launch in launches:
                return {"status": "failed", "detail": start.exited.detail()}
            if not launches:
                return {"status": "idle"}
            # Launches are newest first. A previous clean stop says nothing
            # about a later start, even for exactly the same team bytes.
            if await asyncio.to_thread(_confirmed_stop, store, launches[0]):
                return {"status": "stopped"}
            return {"status": "unconfirmed", "detail": "No host is responding. Forge could not confirm a clean "
                    "shutdown. Check again or review the team before restarting."}
        if (state not in ("running", "stopping") or host.get("launch") not in launches
                or (start and not start.exited.is_set() and host["launch"] != start.launch)
                or not _uuid(host.get("instance"))):
            return {"status": "unavailable"}
        self._starting.pop(digest, None)
        result = {"status": state, "instance": host["instance"]}
        if include_launch:
            result["launch"] = host["launch"]
        if state == "running" and host["instance"] in self._failed_stops:
            result["detail"] = "The stop was not confirmed. This colony is still running. You can try stopping it again."
        return result

    async def _running(self, store, digest, launches, instance):
        if not launches:
            raise DraftConflict("This saved team has no matching deployment.")
        status = await self._status(store, digest, launches, include_launch=True)
        if status["status"] != "running" or status["instance"] != instance:
            raise DraftConflict("Check the current running colony before continuing.")
        return status["launch"]

    async def saved_providers(self, root, request):
        from .colony_browser_session import guard_colony_request
        from .colony_providers import list_saved, removal_selection, remove_saved
        from .meta_host_startup import _joined_filesystem

        try:
            selection = removal_selection(request, await request.body() if request.method == "POST" else b"")
        except (ValueError, TypeError, RecursionError):
            raise HTTPException(422, "Choose one saved colony provider key to remove.") from None
        async with self._admission, self._lock:
            self._ensure_open()
            if guard_colony_request(request) is not None:
                raise HTTPException(403, "Reopen Forge to manage your saved colony keys.")
            try:
                if selection:
                    _, cancelled = await _joined_filesystem(remove_saved, root, **selection)
                    # Discard setup processes that may retain the removed key.
                    # Deployed hosts have their own environment and lifecycle.
                    matching = [identity for identity, review in self._reviews.items()
                                if review.team.digest == selection["sha256"]]
                    plans = [self._reviews.pop(identity).plan for identity in matching]
                    await asyncio.gather(*(plan.close() for plan in plans))
                    if cancelled:
                        raise asyncio.CancelledError
                return {"saved": await asyncio.to_thread(list_saved, root)}
            except (OSError, ValueError, TypeError, RecursionError):
                raise HTTPException(409, "Could not confirm the saved colony keys. Refresh before trying again.") from None

    async def providers(self, store, identity, data):
        async with self._admission, self._lock:
            self._ensure_open()
            version, digest = data["version"], data["sha256"]
            team = await asyncio.to_thread(_select, store, identity, version, digest)
            if "provider" not in data:
                settings = await self._client.providers(team)
            else:
                # The verified Guide can advance without changing the exported
                # team. Its old revision can no longer cancel its own review.
                prior = self._reviews.get(identity)
                if prior and prior.team.version < version and prior.team.digest == digest:
                    if not prior.plan.closed:
                        await prior.plan.close()
                    self._reviews.pop(identity)
                if any(review.team.digest == digest and not review.plan.closed for review in self._reviews.values()):
                    raise DraftConflict("Close the startup review before changing provider settings.")
                history = await asyncio.to_thread(_launches, store, identity)
                status = await self._status(store, digest, history.get((version, digest), []))
                if status["status"] not in _INACTIVE:
                    raise DraftConflict("Stop this colony before changing its model settings.")
                team = await asyncio.to_thread(_select, store, identity, version, digest)
                if "api_key" in data:
                    settings = await self._client.save_provider(team, data["provider"], data["api_key"])
                else:
                    settings = await self._client.remove_provider(team, data["provider"])
            return {"version": version, "sha256": digest, "host_configured": settings["host_configured"],
                    "providers": [{key: row[key] for key in ("provider", "configured", "editable", "source")}
                                  for row in settings["providers"]]}

    async def request(self, store, identity, data):
        self._ensure_open()
        if not data:
            history = await asyncio.to_thread(_launches, store, identity)
            return {"deployments": [{"version": version, "sha256": digest} for version, digest in history]}
        version, digest = data["version"], data["sha256"]
        if data.get("action") == "control":
            # The native host fences each instance and serializes decisions.
            # Do not hold the startup lock while an operator completes a login.
            history = await asyncio.to_thread(_launches, store, identity)
            await self._running(store, digest, history.get((version, digest), []), data["instance"])
            return await self._client.control(digest, data["command"], data["instance"])
        selection = {"version": version, "sha256": digest}
        action = data.get("action")
        pending = self._setup
        if (pending and action in (None, "stop", "stop_for_setup")
                and identity != pending[0] and digest != pending[1]):
            # Keep our place ahead of a queued close if the exchange ends
            # while we wait for another poll. A replacement setup needs a
            # fresh admission check.
            async with self._lock:
                if self._setup is pending or self._setup is None:
                    answer = await self._act(store, identity, version, digest, data)
                    return {**selection, **answer}

        async with self._admission:
            if action == "setup":
                self._setup = (identity, digest)
            try:
                async with self._lock:
                    answer = await self._act(store, identity, version, digest, data)
                    if not isinstance(answer, _Review):
                        return {**selection, **answer}
                    review = answer
                try:
                    reply = await review.plan.setup(data["command"])
                except ColonyError:
                    if not review.plan.closed:
                        raise  # An explicit refusal leaves the planner usable.
                    raise HTTPException(502, "Forge could not confirm the setup outcome. "
                                        "Check the current status before continuing.") from None
                return {**selection, **review.view(), "result": reply["result"]}
            finally:
                # Admission still excludes every other setup. No await on
                # cancellation, even when an unrelated host is still polling.
                self._setup = None

    async def _act(self, store, identity, version, digest, data) -> dict | _Review:
        self._ensure_open()
        history = await asyncio.to_thread(_launches, store, identity)
        launches = history.get((version, digest), [])
        action = data.get("action")
        review = self._reviews.get(identity)
        if data.get("view") == "deployment":
            # A saved launch and a new setup review can share the same bytes.
            # Management observes only the former and leaves the review intact.
            if not launches:
                raise DraftConflict("This saved team has no matching deployment.")
            status = await self._status(store, digest, launches)
            if review and review.team.version == version and review.team.digest == digest and not review.plan.closed:
                status["setup_pending"] = True
            return status
        if review and review.plan.closed:
            self._reviews.pop(identity)
            review = None

        # A previous launch can still be managed after this Guide changes.
        # No previous revision can enter setup or authorize another launch.
        if action in ("stop", "stop_for_setup"):
            instance = data["instance"]
            launch = await self._running(store, digest, launches, instance)
            if action == "stop_for_setup":
                # Ordinary stop still works for historical deployments. Avoid
                # stopping to add services to a team that cannot enter setup.
                # The saved team must be checked again after the host drains.
                if review:
                    raise DraftConflict("Finish the existing setup review before adding services.")
                await asyncio.to_thread(_select, store, identity, version, digest)
            # The host may need minutes to drain. The page polls for actual
            # completion and never treats this acknowledgement as a stop.
            self._stopping[launch] = asyncio.create_task(self._stop(store, digest, launch, instance))
            return {"status": "stopping"}

        if not action and launches and (not review or review.team.version != version):
            return await self._status(store, digest, launches)

        team = await asyncio.to_thread(_select, store, identity, version, digest)
        if not action:
            if review and review.team == team:
                return review.view()
            return await self._status(store, digest, launches)
        if action == "plan":
            if review and review.team == team:
                return review.view()
            status = await self._status(store, digest, launches)
            if status["status"] not in _INACTIVE:
                raise DraftConflict("Check the existing host before starting a new review.")
            if review:
                await review.plan.close()
            plan = await self._client.plan(team)
            review = _Review(team, str(uuid4()), plan)
            self._reviews[identity] = review
            return review.view()

        if not review or review.team != team or review.review_id != data["review_id"]:
            raise DraftConflict("This startup review expired. Review the saved team again.")
        if action == "cancel":
            self._reviews.pop(identity)
            await review.plan.close()
            return {"status": "idle"}
        if action == "setup":
            name = data["command"]["action"]
            if name in _PACKAGE_PREVIEWS or name in _PACKAGE_REVIEWS:
                if (await self._status(store, digest, launches))["status"] not in _INACTIVE:
                    raise DraftConflict("Check the existing host before reviewing software.")
            return review

        # A second Guide can compile to the same team. Its operator may have
        # started that host while this review was open.
        if (await self._status(store, digest, launches))["status"] not in _INACTIVE:
            raise DraftConflict("Check the existing host before deploying.")
        launch = str(uuid4())

        async def before_launch():
            await asyncio.to_thread(_record, store, team, launch)

        exited = await review.plan.deploy(launch, before_launch=before_launch)
        self._reviews.pop(identity)
        self._starting[digest] = _Starting(launch, exited, time.monotonic() + 300)
        return {"status": "starting"}


async def handle(request: Request, identity: str, store, browser: BrowserColony, origin: str):
    """Called only after the server authenticates the local browser and origin."""
    try:
        store.identity(identity)
        data = await _parse(request, origin)
    except (ValueError, TypeError, RecursionError):
        raise HTTPException(422, "Expected one saved team selection and a supported colony action.") from None
    try:
        return await browser.request(store, identity, data)
    except (DraftConflict, ColonyError) as error:
        raise HTTPException(409, str(error)) from None
    except (OSError, sqlite3.Error, ValueError, TypeError, KeyError, RecursionError):
        raise HTTPException(409, "Check the saved team and local colony status before continuing.") from None


async def providers(request: Request, identity: str, store, browser: BrowserColony):
    """Keep private model settings out of Guide state and operator commands."""
    try:
        store.identity(identity)
        data = await _selection(request, settings=True)
        if request.method == "POST":
            fields = set(data) - {"version", "sha256", "provider"}
            if data.get("provider") not in ("openai", "anthropic", "gemini"):
                raise ValueError
            if fields == {"api_key"}:
                if not isinstance(data["api_key"], str) or not data["api_key"].strip():
                    raise ValueError
            elif fields != {"remove"} or data["remove"] is not True:
                raise ValueError
    except (ValueError, TypeError, RecursionError):
        raise HTTPException(422, "Select the saved team and one supported provider setting.") from None
    try:
        return await browser.providers(store, identity, data)
    except (DraftConflict, ColonyError) as error:
        raise HTTPException(409, str(error)) from None
    except (OSError, sqlite3.Error, ValueError, TypeError, KeyError, RecursionError):
        raise HTTPException(409, "Check this team's local model settings before continuing.") from None
