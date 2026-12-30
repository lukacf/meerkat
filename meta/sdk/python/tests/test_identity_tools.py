"""The read of an agent's tools (``meta/identity/tools``) and what the SDK
leaves alone.

The read sends its method with exactly the params it names and answers a
typed page: the tool families, and each family's tools with what the profile
gives, what the agent's record adds, and whether the caller may add a tool or
hand it back. The reasons a tool may not be added or handed back are a closed
vocabulary; a token newer than this SDK is kept as its token.

The SDK sends no choice of tools: no create and no update names an agent's
stored tools, so an update of an agent that holds a choice leaves it.

The plan of a change that has tools in it says what the host's rules for a
change of tools gave by themselves (``tools_outcome``), beside its outcome.

The fixture ``fixtures/identity_tools_pages.json`` is not recorded from a
running gateway. Each page is written out from the gateway's own rules for
one stated read, member for member: a unit as ``family_unit`` of
``identity_creation/tools_read.rs`` computes it, the page as the family's
read in ``identity_creation/gate.rs`` and the surface in
``rpc/identity_methods.rs`` complete it, and the shapes the gateway's rows
hold (``tests/meta_identity_methods.rs`` and the rows of ``tools_read.rs``).
The mob is the one of those rows: every profile has the comms family on and
no other, so its host offers no shell, no image generation and no WorkGraph
to an agent's enable. The pages:

- ``agent``: the stdio host reads an agent whose record adds one tool
  (``datetime``) and whose member was never built. The page is whole: the
  eight families and every tool of each.
- ``agent_built``: the same agent after its next build, cut to the built-in
  family.
- ``agent_under_a_rule``: the same agent read on a Console by a person its
  access rules give the agent's tools, and the one tool ``task_list``; cut
  to four families.
- ``agent_denied``: the same agent read on a Console by a person the access
  rules refuse a change of its tools; cut to two families.
- ``agent_approval_unavailable``: the same agent read on a Console by a
  person with that right, where the host's rules would hold the change for
  a decision; cut to two families.
- ``profile_change_denied``: the stdio host reads the profile alone where
  no rule of the host's identity policy names the class tools; cut to four
  families.
- ``agent_owner_read_only``: the stdio host reads an agent its host
  configures; cut to two families.
- ``profile_alone``: a person signed in to a Console that has no access
  configuration reads the profile alone; cut to two families.

A cut page leaves whole units out, and every unit it shows is whole. The
TypeScript SDK's tests read a copy of the same bytes.
"""

import dataclasses
import json
import re
from pathlib import Path

import pytest

from meerkat_meta.errors import ContractMismatchError, IdentityRefusedError

from .test_identity_family import (
    _IDENTITY_CREATION,
    DIGEST,
    NEXT_DIGEST,
    done,
    make_identities,
    refusal_error,
)

_FIXTURE = Path(__file__).resolve().parent / "fixtures" / "identity_tools_pages.json"
_TYPESCRIPT_FIXTURE = (
    Path(__file__).resolve().parents[2]
    / "typescript"
    / "tests"
    / "fixtures"
    / "identity-tools-pages.json"
)

# The ten reasons, in the order the gateway lists them.
CONTRACT_REASONS = (
    "tool_choices_not_taken_by_this_build",
    "access_denied",
    "no_access_configuration",
    "tool_grant_required",
    "tool_family_has_no_table",
    "tool_given_by_profile",
    "tool_not_offered_by_host",
    "tool_held_by_a_member",
    "tool_overrides_of_a_placed_agent",
    "tool_overrides_by_an_agent",
)


def pages():
    return json.loads(_FIXTURE.read_text(encoding="utf-8"))


def page_with(entry=None, **members):
    """A smallest page: the built-in family of a profile that does not give
    it, with one of its tools, as the stdio host reads a profile alone.
    Each member is replaceable; a test that replaces one says what it reads,
    not what a gateway sends."""
    tool = {
        "name": "datetime",
        "title": "datetime",
        "profile": "off",
        "add": {"allowed": True},
        "hand_back": {"allowed": True},
    }
    tool.update(entry or {})
    page = {
        "profile": "worker",
        "can_change": True,
        "access_configured": True,
        "removal": "not_supported",
        "units": [
            {
                "kind": "family",
                "id": "builtins",
                "preset": "off",
                "resolved": {"state": "off"},
                "switchable": {
                    "enable": True,
                    "disable": False,
                    "reason": "not_removed_per_agent",
                },
                "entries": [tool],
            }
        ],
    }
    page.update(members)
    return page


# ---------------------------------------------------------------------------
# Request spelling
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_the_tools_read_names_the_agent_a_profile_or_both():
    identities, transport = make_identities(
        results={"meta/identity/tools": page_with()}
    )
    await identities.tools("scout")
    await identities.tools(profile="researcher")
    await identities.tools("scout", profile="senior-researcher")
    assert transport.calls == [
        ("meta/identity/tools", {"name": "scout"}),
        ("meta/identity/tools", {"profile": "researcher"}),
        ("meta/identity/tools", {"name": "scout", "profile": "senior-researcher"}),
    ]


@pytest.mark.asyncio
async def test_a_tools_read_that_names_nothing_sends_nothing():
    identities, transport = make_identities()
    with pytest.raises(ValueError, match="name the agent, a profile, or both"):
        await identities.tools()
    assert transport.calls == []


# ---------------------------------------------------------------------------
# The typed page
# ---------------------------------------------------------------------------


# The families, and the tools of the built-in one, in the order the gateway
# lists them.
FAMILIES = (
    "builtins",
    "shell",
    "comms",
    "memory",
    "workgraph",
    "mob",
    "schedule",
    "image_generation",
)
BUILTIN_TOOLS = (
    "task_list",
    "task_get",
    "task_create",
    "task_update",
    "datetime",
    "apply_patch",
    "view_image",
    "blob_save_file",
    "blob_load_file",
    "blob_inspect",
)


def _units(page):
    return {unit.id: unit for unit in page.units}


async def _read(fixture, name=None, *, profile=None):
    """The typed read of one fixture page."""
    identities, _ = make_identities(results={"meta/identity/tools": pages()[fixture]})
    return await identities.tools(name, profile=profile)


@pytest.mark.asyncio
async def test_the_tools_of_an_agent_are_read_typed():
    from meerkat_meta import (
        AgentToolActive,
        AgentToolChoice,
        AgentToolEntry,
        AgentToolResolved,
        AgentToolsPage,
        AgentToolSwitchable,
        AgentToolUnit,
        AgentToolUsable,
    )

    identities, _ = make_identities(results={"meta/identity/tools": pages()["agent"]})
    page = await identities.tools("scout")

    assert isinstance(page, AgentToolsPage)
    assert page.profile == "worker"
    assert page.spec_digest == DIGEST
    assert page.spec_revision == 2
    assert page.session_id is None
    assert page.can_change is True
    assert page.change_refusal is None
    assert page.access_configured is True
    assert page.removal == "not_supported"
    assert tuple(unit.id for unit in page.units) == FAMILIES
    assert all(unit.kind == "family" for unit in page.units)
    units = _units(page)

    # The profile does not give the built-in family, and the agent's record
    # adds one of its tools: the next build mounts the family for that tool,
    # and the family's own switch stays as the profile has it.
    builtins = units["builtins"]
    assert isinstance(builtins, AgentToolUnit)
    assert builtins.preset == "off"
    assert builtins.override == "inherit"
    assert builtins.resolved == AgentToolResolved(state="on")
    assert builtins.switchable == AgentToolSwitchable(
        enable=True, disable=False, reason="not_removed_per_agent"
    )
    assert builtins.grants == ()
    assert tuple(entry.name for entry in builtins.entries) == BUILTIN_TOOLS
    # A tool the record already holds is not added again, and that is said
    # without a reason; every other tool of the family can be added.
    assert builtins.entries[4] == AgentToolEntry(
        name="datetime",
        title="datetime",
        profile="off",
        stored="add",
        add=AgentToolChoice(allowed=False),
        hand_back=AgentToolChoice(allowed=True),
    )
    held = builtins.entries[4].add
    assert (held.allowed, held.reason, held.known_reason) == (False, None, False)
    for entry in builtins.entries:
        if entry.name != "datetime":
            assert entry == AgentToolEntry(
                name=entry.name,
                title=entry.name,
                profile="off",
                add=AgentToolChoice(allowed=True),
                hand_back=AgentToolChoice(allowed=True),
            )

    # A tool of a family the profile gives has nothing to add, whatever the
    # family; a tool of a family the profile does not give, and that has no
    # table of its own, is not added by itself.
    given = AgentToolChoice(False, "tool_given_by_profile")
    no_table = AgentToolChoice(False, "tool_family_has_no_table")
    assert units["comms"].preset == "on"
    assert [entry.add for entry in units["comms"].entries] == [given] * 5
    # The hosted tools follow the item, order and register catalogs.
    assert [entry.name for entry in units["workgraph"].entries[-6:]] == [
        "workgraph_register_revoke", "workgraph_register_spend", "workgraph_register_delete",
        "workgraph_wait", "workgraph_wait_status", "workgraph_unblock",
    ]
    for family in ("shell", "memory", "workgraph", "mob", "schedule", "image_generation"):
        assert units[family].preset == "off", family
        assert units[family].entries, family
        assert all(entry.add == no_table for entry in units[family].entries), family

    for unit in page.units:
        for entry in unit.entries:
            # An entry says of the profile what its family's unit says, its
            # title is its tool's name, and it has no description.
            assert entry.profile == unit.preset, entry.name
            assert entry.title == entry.name, entry.name
            assert entry.description is None, entry.name
            # The hand-back speaks for the caller's right at this read: it
            # is allowed on every entry, also one the record holds nothing
            # for.
            assert entry.hand_back == AgentToolChoice(True), entry.name
    # A tool the record adds is the one entry that says so.
    assert [
        entry.name for unit in page.units for entry in unit.entries if entry.stored
    ] == ["datetime"]

    # The member was never built: nothing is known of what it has mounted,
    # for any family, and no family lists a mounted tool.
    for unit in page.units:
        assert unit.active == AgentToolActive(state="not_known", source="none"), unit.id
        assert unit.tools == (), unit.id
    # What the next build mounts is not known to be usable before it is
    # built; what it leaves out cannot be used then.
    assert builtins.usable == AgentToolUsable(state="not_known")
    assert units["comms"].usable == AgentToolUsable(state="not_known")
    assert units["memory"].usable == AgentToolUsable(state="no")

    # A family the host does not offer says so as the lock, as why it is
    # not usable and as why its enable is not taken.
    shell = units["shell"]
    assert shell.resolved == AgentToolResolved(state="off", lock="not_offered_by_host")
    assert shell.usable == AgentToolUsable(state="no", reason="not_offered_by_host")
    assert shell.switchable == AgentToolSwitchable(
        enable=False, disable=False, reason="not_offered_by_host"
    )
    assert units["comms"].switchable == AgentToolSwitchable(
        enable=False, disable=False, reason="always_on"
    )
    for family, grant in (("workgraph", "workgraph_namespace"), ("mob", "spawn_profiles")):
        assert units[family].grants == (grant,), family
        assert units[family].switchable == AgentToolSwitchable(
            enable=False, disable=False, reason="grants_authority"
        ), family


@pytest.mark.asyncio
async def test_a_built_member_says_what_it_has_mounted():
    """After the agent's next build its live member has the added tool and
    no other tool of the family: the unit says so, and what is stored and
    what can be added read as before."""
    from meerkat_meta import AgentToolActive, AgentToolUsable

    page = await _read("agent_built", "scout")
    never_built = _units(await _read("agent", "scout"))["builtins"]

    assert [unit.id for unit in page.units] == ["builtins"]
    builtins = page.units[0]
    assert builtins.active == AgentToolActive(state="on", source="live")
    assert builtins.usable == AgentToolUsable(state="yes")
    assert builtins.tools == ("datetime",)
    assert page.session_id == "01994f2d-a78f-77ab-b7fa-92f32fc2a485"
    for before, entry in zip(never_built.entries, builtins.entries, strict=True):
        reached = entry.name == "datetime"
        assert before.active is None and before.usable is None
        assert entry == dataclasses.replace(
            before,
            active=AgentToolActive(state="on" if reached else "off", source="live"),
            usable=AgentToolUsable(state="yes" if reached else "no"),
        )
    assert (builtins.preset, builtins.override, builtins.resolved, builtins.switchable) == (
        never_built.preset,
        never_built.override,
        never_built.resolved,
        never_built.switchable,
    )


def test_a_saved_tool_can_be_unavailable_on_the_live_session():
    from meerkat_meta import AgentToolActive, AgentToolsPage, AgentToolUsable

    raw = page_with(
        entry={
            "stored": "add",
            "active": {"state": "off", "source": "live"},
            "usable": {"state": "no", "reason": "temporarily_unavailable"},
        },
        session_id="01994f2d-a78f-77ab-b7fa-92f32fc2a485",
    )
    entry = AgentToolsPage.from_dict(raw).units[0].entries[0]
    assert entry.stored == "add"
    assert entry.active == AgentToolActive(state="off", source="live")
    assert entry.usable == AgentToolUsable(state="no", reason="temporarily_unavailable")


def test_a_recorded_build_is_read_with_its_time():
    """A member that is not materialized reads its last recorded build, with
    that build's time. The unit is the memory family of a profile that gives
    it, as the gateway's own row of a recorded build holds it."""
    from meerkat_meta import AgentToolActive, AgentToolsPage, AgentToolUsable

    raw = page_with()
    raw["units"] = [
        {
            "kind": "family",
            "id": "memory",
            "preset": "on",
            "override": "inherit",
            "resolved": {"state": "on"},
            "active": {"state": "on", "source": "recorded", "as_of_ms": 1_700_000_000_000},
            "usable": {"state": "not_known"},
            "switchable": {
                "enable": True,
                "disable": False,
                "reason": "not_removed_per_agent",
            },
            "tools": ["memory_search"],
            "entries": [
                {
                    "name": "memory_search",
                    "title": "memory_search",
                    "profile": "on",
                    "add": {"allowed": False, "reason": "tool_given_by_profile"},
                    "hand_back": {"allowed": True},
                }
            ],
        }
    ]
    memory = AgentToolsPage.from_dict(raw).units[0]
    assert memory.active == AgentToolActive(
        state="on", source="recorded", as_of_ms=1_700_000_000_000
    )
    assert memory.usable == AgentToolUsable(state="not_known")
    assert memory.tools == ("memory_search",)


@pytest.mark.asyncio
async def test_a_person_under_a_rule_adds_single_tools_and_no_family():
    """A person the Console judges by right is offered no family's enable:
    a unit whose enable the family offers says ``access_denied``, and one
    whose enable was refused already keeps its own reason. Of the single
    tools the person adds the ones its rules list; any other reads
    ``tool_grant_required`` on its add alone."""
    from meerkat_meta import AgentToolChoice, AgentToolSwitchable

    page = await _read("agent_under_a_rule", "scout")
    of_the_host = _units(await _read("agent", "scout"))
    units = _units(page)

    assert page.can_change is True
    assert page.change_refusal is None
    assert list(units) == ["builtins", "shell", "comms", "memory"]
    refused = AgentToolSwitchable(enable=False, disable=False, reason="access_denied")
    for family, unit in units.items():
        assert unit.switchable.enable is False, family
        if of_the_host[family].switchable.enable:
            assert unit.switchable == refused, family
        else:
            assert unit.switchable == of_the_host[family].switchable, family
    assert [family for family, unit in units.items() if unit.switchable == refused] == [
        "builtins",
        "memory",
    ]

    adds = {entry.name: entry.add for entry in units["builtins"].entries}
    assert adds["task_list"] == AgentToolChoice(True)
    assert adds["datetime"] == AgentToolChoice(False)
    for name, add in adds.items():
        if name not in ("task_list", "datetime"):
            assert add == AgentToolChoice(False, "tool_grant_required"), name
    # Nothing else of the page differs from the host's read of the agent.
    for family, unit in units.items():
        theirs = of_the_host[family]
        assert dataclasses.replace(unit, switchable=theirs.switchable, entries=()) == (
            dataclasses.replace(theirs, entries=())
        ), family
        if family != "builtins":
            assert unit.entries == theirs.entries, family
        for entry in unit.entries:
            assert entry.hand_back == AgentToolChoice(True), entry.name


def test_no_hand_back_of_the_fixture_carries_a_reason_of_the_add_alone():
    """A hand-back is refused only where the launch or the surface refuses
    the caller: the reasons that say why a tool is not added never sit on
    it."""
    from meerkat_meta import AgentToolsPage

    add_only = {
        "tool_grant_required",
        "tool_family_has_no_table",
        "tool_given_by_profile",
        "tool_not_offered_by_host",
    }
    for name, raw in pages().items():
        page = AgentToolsPage.from_dict(raw)
        for unit in page.units:
            for entry in unit.entries:
                assert entry.hand_back.reason not in add_only, (name, entry.name)
                if page.can_change:
                    assert entry.hand_back.allowed, (name, entry.name)


def test_every_fixture_page_is_one_the_gateway_writes_whole_units_of():
    """What the gateway writes of every page, whoever reads it: an entry
    says of the profile what its unit says; a unit lists at least one tool;
    the built-in family lists its ten; one page has one source of what is
    mounted; and a read of a profile alone states nothing of an agent."""
    from meerkat_meta import AgentToolsPage

    for name, raw in pages().items():
        page = AgentToolsPage.from_dict(raw)
        assert [unit.id for unit in page.units] == [
            family for family in FAMILIES if family in _units(page)
        ], name
        sources = {unit.active.source for unit in page.units if unit.active is not None}
        assert len(sources) <= 1, name
        of_an_agent = page.spec_digest is not None
        for unit in page.units:
            assert unit.entries, (name, unit.id)
            assert (unit.override is not None) == of_an_agent, (name, unit.id)
            assert (unit.active is not None) == of_an_agent, (name, unit.id)
            assert (unit.usable is not None) == of_an_agent, (name, unit.id)
            assert unit.switchable.disable is False, (name, unit.id)
            assert unit.switchable.reason is not None, (name, unit.id)
            for entry in unit.entries:
                assert entry.profile == unit.preset, (name, entry.name)
                assert entry.title == entry.name, (name, entry.name)
                assert entry.description is None, (name, entry.name)
                assert of_an_agent or entry.stored is None, (name, entry.name)
        if "builtins" in _units(page):
            assert (
                tuple(entry.name for entry in _units(page)["builtins"].entries)
                == BUILTIN_TOOLS
            ), name


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("fixture", "read", "kind", "change", "stored"),
    [
        # A person the Console's access rules refuse the change.
        ("agent_denied", {"name": "scout"}, "access_denied", None, ["datetime"]),
        # A person with the right, where the host's rules would hold the
        # change for a decision, and this caller can ask for none.
        (
            "agent_approval_unavailable",
            {"name": "scout"},
            "approval_unavailable",
            None,
            ["datetime"],
        ),
        # No rule of the host's identity policy names the class tools.
        ("profile_change_denied", {"profile": "worker"}, "change_denied", "tools", []),
        # The agent is one its host configures.
        ("agent_owner_read_only", {"name": "host-a"}, "owner_read_only", None, []),
    ],
)
async def test_the_page_says_which_refusal_an_entrys_access_denied_stands_for(
    fixture, read, kind, change, stored
):
    """An entry reads ``access_denied`` for every refusal of the caller as
    a whole that has no token of its own, on both of its choices and in
    place of any reason of its own tool; the page's ``change_refusal`` is
    what tells the cases apart, and no entry carries its kind as a reason."""
    from meerkat_meta import (
        AGENT_TOOL_REASONS,
        AgentToolChoice,
        AgentToolsChangeRefusal,
    )

    identities, transport = make_identities(
        results={"meta/identity/tools": pages()[fixture]}
    )
    page = await identities.tools(read.get("name"), profile=read.get("profile"))

    assert transport.calls == [("meta/identity/tools", read)]
    assert page.can_change is False
    assert page.change_refusal == AgentToolsChangeRefusal(kind=kind, change=change)
    assert page.access_configured is True
    assert (page.spec_digest is not None) == ("name" in read)
    denied = AgentToolChoice(False, "access_denied")
    entries = [entry for unit in page.units for entry in unit.entries]
    assert entries
    for entry in entries:
        assert (entry.add, entry.hand_back) == (denied, denied), entry.name
        assert entry.add.known_reason
    assert kind == "access_denied" or kind not in AGENT_TOOL_REASONS
    # What the page says of the agent is the same to every caller: a tool
    # its record adds still reads so.
    assert [entry.name for entry in entries if entry.stored == "add"] == stored


@pytest.mark.asyncio
async def test_the_tools_of_a_profile_alone_are_read_typed():
    from meerkat_meta import AgentToolChoice, AgentToolsChangeRefusal

    identities, _ = make_identities(
        results={"meta/identity/tools": pages()["profile_alone"]}
    )
    page = await identities.tools(profile="worker")

    assert page.profile == "worker"
    assert page.spec_digest is None
    assert page.spec_revision is None
    assert page.can_change is False
    assert page.change_refusal == AgentToolsChangeRefusal(kind="access_denied")
    # Nobody can add a tool until the host lists an administrator, and
    # every entry says that in place of access_denied.
    assert page.access_configured is False
    assert page.removal == "not_supported"
    unconfigured = AgentToolChoice(False, "no_access_configuration")
    for unit in page.units:
        # Nothing is stored and nothing is mounted for an agent that does
        # not exist.
        assert unit.override is None
        assert unit.active is None
        assert unit.usable is None
        for entry in unit.entries:
            assert entry.stored is None
            assert (entry.add, entry.hand_back) == (unconfigured, unconfigured), entry.name


def test_a_description_is_read_where_the_gateway_gives_one():
    """No entry has a description today; the member stays optional and is
    read when it is there, as a title that is not the tool's name is."""
    from meerkat_meta import AgentToolsPage

    bare = AgentToolsPage.from_dict(page_with()).units[0].entries[0]
    assert (bare.title, bare.description) == ("datetime", None)
    told = AgentToolsPage.from_dict(
        page_with(
            entry={"title": "Date and time", "description": "Reads the current date and time."}
        )
    )
    entry = told.units[0].entries[0]
    assert (entry.name, entry.title) == ("datetime", "Date and time")
    assert entry.description == "Reads the current date and time."


@pytest.mark.parametrize("allowed", [True, False])
def test_a_choice_needs_no_reason_whether_or_not_it_is_allowed(allowed):
    from meerkat_meta import AgentToolChoice, AgentToolsPage

    page = AgentToolsPage.from_dict(
        page_with(entry={"add": {"allowed": allowed}, "hand_back": {"allowed": allowed}})
    )
    entry = page.units[0].entries[0]
    assert entry.add == entry.hand_back == AgentToolChoice(allowed=allowed, reason=None)


def test_the_typed_page_drops_no_member_of_the_fixture():
    """Every member the fixture writes is a field of the type that reads it:
    a member this SDK did not read would show here."""
    from meerkat_meta import AgentToolsPage

    def check(raw, value, where):
        if isinstance(raw, dict):
            assert dataclasses.is_dataclass(value), where
            names = {field.name for field in dataclasses.fields(value)}
            for key, member in raw.items():
                assert key in names, f"{where}.{key} is not read"
                check(member, getattr(value, key), f"{where}.{key}")
        elif isinstance(raw, list):
            assert len(raw) == len(value), where
            for index, (item, read) in enumerate(zip(raw, value)):
                check(item, read, f"{where}[{index}]")
        else:
            assert raw == value, where

    for name, raw in pages().items():
        check(raw, AgentToolsPage.from_dict(raw), name)


def test_the_fixture_is_the_one_the_typescript_sdk_reads():
    assert _FIXTURE.read_bytes() == _TYPESCRIPT_FIXTURE.read_bytes()


@pytest.mark.parametrize(
    "broken",
    [
        {"units": None},
        {"profile": None},
        {"can_change": None},
        {"access_configured": None},
        {"access_configured": "yes"},
        {"removal": None},
        {"change_refusal": {"feature": "tool_choices_not_taken_by_this_build"}},
        {"units": [{"kind": "family", "id": "builtins", "preset": "off"}]},
        {
            "units": [
                {
                    "kind": "family",
                    "id": "builtins",
                    "preset": "off",
                    "resolved": {"state": "off"},
                    "switchable": {"enable": True, "disable": False},
                }
            ]
        },
    ],
)
def test_a_page_that_is_not_the_contracts_is_a_contract_mismatch(broken):
    from meerkat_meta import AgentToolsPage

    raw = page_with()
    for key, value in broken.items():
        if value is None:
            del raw[key]
        else:
            raw[key] = value
    with pytest.raises(ContractMismatchError):
        AgentToolsPage.from_dict(raw)


@pytest.mark.parametrize(
    "entry",
    [
        {"name": 7},
        {"title": None},
        {"profile": None},
        {"add": None},
        {"add": {"reason": "access_denied"}},
        {"hand_back": "no"},
        {"hand_back": {"allowed": "no"}},
    ],
)
def test_an_entry_that_is_not_the_contracts_is_a_contract_mismatch(entry):
    from meerkat_meta import AgentToolsPage

    with pytest.raises(ContractMismatchError):
        AgentToolsPage.from_dict(page_with(entry=entry))


@pytest.mark.asyncio
async def test_a_refused_tools_read_raises_the_familys_typed_error():
    identities, _ = make_identities(
        errors={
            "meta/identity/tools": refusal_error(
                "identity_unknown", field="name", retryable=False, detail="No agent."
            )
        }
    )
    with pytest.raises(IdentityRefusedError) as raised:
        await identities.tools("nobody")
    assert raised.value.kind == "identity_unknown"
    assert raised.value.field == "name"


# ---------------------------------------------------------------------------
# The reasons are a closed vocabulary
# ---------------------------------------------------------------------------


def _gateway_tool_reasons():
    """The reason tokens as the gateway lists them once: the array
    ``TOOL_REASON_TOKENS`` of ``identity_creation/tool_overrides.rs``.

    The array is written from constants, some of other modules, so its
    tokens are read from the row beside it, which holds the array equal to
    the ten literal tokens, each once and in order."""
    source = (_IDENTITY_CREATION / "tool_overrides.rs").read_text(encoding="utf-8")
    declared = re.findall(
        r"^pub const TOOL_REASON_TOKENS: \[&str; (\d+)\] = \[\n(.*?)^\];$",
        source,
        flags=re.MULTILINE | re.DOTALL,
    )
    assert len(declared) == 1, "TOOL_REASON_TOKENS is not declared exactly once"
    size, body = declared[0]
    members = [line.strip() for line in body.splitlines() if line.strip()]
    assert len(members) == int(size), "the array's members are not one a line"
    held = re.findall(
        r"assert_eq!\(\s*TOOL_REASON_TOKENS,\s*\[(.*?)\]\s*\);",
        source,
        flags=re.DOTALL,
    )
    assert len(held) == 1, "no single row holds TOOL_REASON_TOKENS to its literal tokens"
    tokens = re.findall(r'^\s*"([a-z_]+)",$', held[0], flags=re.MULTILINE)
    assert len(tokens) == len(set(tokens)) == int(size), (
        "the row does not list each token of the array once"
    )
    return tokens


def test_the_tool_reasons_are_the_gateways_closed_vocabulary():
    from meerkat_meta import AGENT_TOOL_REASONS

    tokens = _gateway_tool_reasons()
    assert len(tokens) == 10
    assert "tool_held_by_a_member" in tokens
    assert AGENT_TOOL_REASONS == frozenset(tokens), (
        "meerkat_meta.identities.AGENT_TOOL_REASONS and TOOL_REASON_TOKENS "
        "differ: a reason is added or removed in both, and the change is Breaking"
    )
    assert isinstance(AGENT_TOOL_REASONS, frozenset)
    # The tokens this file names one by one are the gateway's, in its order.
    assert list(CONTRACT_REASONS) == tokens


@pytest.mark.parametrize("reason", CONTRACT_REASONS)
def test_each_reason_of_the_vocabulary_is_read_as_known(reason):
    from meerkat_meta import AgentToolsPage

    page = AgentToolsPage.from_dict(
        page_with(
            entry={
                "add": {"allowed": False, "reason": reason},
                "hand_back": {"allowed": False, "reason": reason},
            }
        )
    )
    entry = page.units[0].entries[0]
    assert entry.add.reason == reason and entry.add.known_reason
    assert entry.hand_back.reason == reason and entry.hand_back.known_reason


def test_a_reason_newer_than_this_sdk_is_kept_as_its_token():
    """The page stays readable: a reason this SDK does not list never turns
    the read into an exception. It is kept as its token, not allowed, and
    said to be unknown. The vocabulary test is what fails."""
    from meerkat_meta import AGENT_TOOL_REASONS, AgentToolsPage

    page = AgentToolsPage.from_dict(
        page_with(
            entry={
                "add": {"allowed": False, "reason": "tool_needs_a_second_approver"},
                "hand_back": {"allowed": True},
                "stored": "add",
            }
        )
    )
    entry = page.units[0].entries[0]
    assert entry.add.allowed is False
    assert entry.add.reason == "tool_needs_a_second_approver"
    assert entry.add.reason not in AGENT_TOOL_REASONS
    assert entry.add.known_reason is False
    # No reason is not an unknown reason's opposite: there is none to know.
    assert entry.hand_back.reason is None
    assert entry.hand_back.known_reason is False


def test_an_advisory_word_of_the_page_is_kept_raw():
    from meerkat_meta import AgentToolsPage

    raw = page_with(
        entry={"profile": "held", "stored": "lend", "badge": "new"},
        removal="by_request",
        notice="kept",
    )
    raw["units"][0].update(
        preset="pinned",
        override="borrow",
        resolved={"state": "pinned", "lock": "host_policy"},
        active={"state": "warming", "source": "replayed"},
        usable={"state": "soon", "reason": "starting"},
    )
    page = AgentToolsPage.from_dict(raw)
    unit = page.units[0]
    assert page.removal == "by_request"
    assert (unit.preset, unit.override) == ("pinned", "borrow")
    assert (unit.resolved.state, unit.resolved.lock) == ("pinned", "host_policy")
    assert (unit.active.state, unit.active.source) == ("warming", "replayed")
    assert (unit.usable.state, unit.usable.reason) == ("soon", "starting")
    assert (unit.entries[0].profile, unit.entries[0].stored) == ("held", "lend")


# ---------------------------------------------------------------------------
# The SDK sends no choice
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_an_update_of_an_agent_that_holds_a_choice_leaves_the_choice():
    """An update that does not name ``tool_overrides`` leaves the stored
    choice as it is, and the SDK's update cannot name it: with every member
    of the update given, the request carries no ``tool_overrides``."""
    from meerkat_meta import AgentSet, SourceEvidence

    holds_a_choice = pages()["agent"]
    assert any(
        entry.get("stored") == "add"
        for unit in holds_a_choice["units"]
        for entry in unit["entries"]
    )
    identities, transport = make_identities(
        results={
            "meta/identity/tools": holds_a_choice,
            "meta/identity/update": done({"name": "scout", "state": "committed"}),
        }
    )
    page = await identities.tools("scout")
    await identities.update(
        "scout",
        expected_spec_digest=page.spec_digest,
        request_id="req-update",
        set=AgentSet(
            display_name="Scout II",
            instructions=["Find primary sources."],
            context={"team": "research"},
            labels={"area": "archives"},
            labels_remove=["trial"],
            profile="senior-researcher",
            addressability="internal_only",
            runtime_mode_override="turn_driven",
            display_group="Archive",
            presentation_group="Editorial",
        ),
        peers_add=["librarian"],
        peers_remove=["editor"],
        proposer="host",
        source_evidence=SourceEvidence(
            attestor="host", subject="scout", source_ref="ticket-1", observed_at_ms=5
        ),
    )
    await identities.update("scout", expected_spec_digest=DIGEST, request_id="req-noop")

    updates = [params for method, params in transport.calls if method.endswith("/update")]
    assert len(updates) == 2
    for params in updates:
        assert "tool_overrides" not in params
        assert "tool_overrides" not in params["set"]
        assert "tool_overrides" not in json.dumps(params)
    # Both groups are set. Only the legacy helper writes the group label.
    members = {field.name for field in dataclasses.fields(AgentSet)}
    assert updates[0]["set"].keys() == members - {
        "display_group", "clear_display_group", "clear_presentation_group",
    }
    assert updates[0]["set"]["presentation_group"] == "Editorial"
    assert updates[0]["set"]["labels"] == {"area": "archives", "group": "Archive"}
    assert updates[1]["set"] == {}


def test_no_request_of_the_family_can_name_a_tool_choice():
    """Nothing that sends a choice is added: no request type of the family
    has a member for an agent's stored tools, on a create or on an update."""
    from meerkat_meta import AgentRef, AgentSet, AgentSpec, CreateAgents, UpdateAgent

    for request in (AgentSpec, AgentSet, CreateAgents, UpdateAgent, AgentRef):
        for field in dataclasses.fields(request):
            assert "tool" not in field.name, (request.__name__, field.name)
    spec = AgentSpec(name="scout", profile="researcher")
    assert "tool_overrides" not in spec.to_dict()


# ---------------------------------------------------------------------------
# The plan of a change that has tools in it
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_a_plan_says_what_the_rules_for_a_change_of_tools_gave():
    """The plan of a change of a class that also changes or carries an
    agent's tools has ``tools_outcome``: what the host's rules for a change
    of tools gave by themselves, beside ``outcome``, the stricter of the
    two, and ``change``, the class. A plan with no tools in it, and the plan
    of an update of tools alone, has none. The value is advisory: one this
    SDK does not know is kept as its text, and one that is no text is not
    read.

    The answers are the ones of the gateway's own rows
    (``identity_creation/tests.rs``): a move of an agent to another profile
    is of the class ``profile``, and a move of an agent whose record holds
    tools carries them, so the rules for a change of tools are asked too.
    """
    from meerkat_meta import AgentSet, IdentityChangePlan, UpdateAgent

    plan = {
        "outcome": "allow",
        "change": "profile",
        "timeout_ms": 600_000,
        "request_digest": DIGEST,
        "subject_digest": NEXT_DIGEST,
        "rendering": "update scout",
    }
    move = UpdateAgent(
        name="scout",
        expected_spec_digest=DIGEST,
        request_id="req-1",
        set=AgentSet(profile="analyst"),
    )
    identities, transport = make_identities(
        results={"meta/identity/plan": dict(plan, tools_outcome="allow")}
    )

    # The agent holds tools, and both sets of rules allow the move.
    carried = await identities.plan("update", move)
    assert carried.tools_outcome == "allow"
    assert carried == IdentityChangePlan(
        outcome="allow",
        change="profile",
        timeout_ms=600_000,
        request_digest=DIGEST,
        subject_digest=NEXT_DIGEST,
        rendering="update scout",
        tools_outcome="allow",
    )

    # The rules for a change of tools hold it for a person: the move is
    # held, and the class it names is still the move's.
    transport._results["meta/identity/plan"] = dict(
        plan,
        outcome="require_approval",
        approver_id="owner",
        tools_outcome="require_approval",
    )
    held = await identities.plan("update", move)
    assert (held.outcome, held.change, held.approver_id) == (
        "require_approval",
        "profile",
        "owner",
    )
    assert held.tools_outcome == "require_approval"

    # The same move of an agent that holds no tools: the member is absent,
    # and reads None.
    transport._results["meta/identity/plan"] = plan
    without = await identities.plan("update", move)
    assert without.tools_outcome is None
    assert without == dataclasses.replace(carried, tools_outcome=None)

    # An outcome newer than this SDK is kept as its text.
    transport._results["meta/identity/plan"] = dict(plan, tools_outcome="second_approver")
    assert (await identities.plan("update", move)).tools_outcome == "second_approver"

    # A value that is no text is not an outcome: it is not read.
    for not_text in (True, 1, None, ["allow"], {"outcome": "allow"}):
        transport._results["meta/identity/plan"] = dict(plan, tools_outcome=not_text)
        assert (await identities.plan("update", move)).tools_outcome is None

    # Every plan above was asked with the move as it is.
    assert {method for method, _ in transport.calls} == {"meta/identity/plan"}

    # Two plans of updates this SDK does not send, as the gateway answers
    # them. A change of a label together with a reset of the agent's tools:
    # the label's rule holds it, the rules for a change of tools allow it,
    # and the plan says both.
    both = IdentityChangePlan.from_dict(
        dict(
            plan,
            outcome="require_approval",
            change="authority",
            approver_id="owner",
            tools_outcome="allow",
        )
    )
    assert (both.outcome, both.change, both.tools_outcome) == (
        "require_approval",
        "authority",
        "allow",
    )
    # An update of tools alone: no class decided, ``change`` is the word
    # ``tools``, the outcome is the tools rules' answer, and it is not said
    # twice.
    tools_alone = IdentityChangePlan.from_dict(dict(plan, change="tools"))
    assert (tools_alone.change, tools_alone.outcome) == ("tools", "allow")
    assert tools_alone.tools_outcome is None
