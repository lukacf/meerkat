"""Display-only presentation groups and the independent legacy group label."""

import pytest

from meerkat_meta import (
    DISPLAY_GROUP_LABEL,
    AgentPage,
    AgentRecord,
    AgentSet,
    AgentSpec,
)
from meerkat_meta.errors import ContractMismatchError

DIGEST = "sha256:" + "a" * 64


def spec(**members):
    return AgentSpec(name="scout", profile="researcher", **members).to_dict()


def record(labels=None, **fields):
    raw = {"name": "scout", "profile": "researcher", "spec_digest": DIGEST, "archived": False,
           "readiness": "dormant"}
    if labels is not None:
        raw["labels"] = labels
    return AgentRecord.from_dict({**raw, **fields})


def test_the_display_group_is_the_label_group():
    assert DISPLAY_GROUP_LABEL == "group"


def test_a_create_writes_the_display_group_as_its_label():
    assert spec(display_group="Coordinators")["labels"] == {"group": "Coordinators"}
    # The agent's other labels go with it, as they were.
    assert spec(display_group="Coordinators", labels={"team": "north"})["labels"] == {
        "team": "north", "group": "Coordinators"}
    # Without the member a create is what it was: no label, and no labels at all where there are none.
    assert "labels" not in spec()
    assert spec(labels={"team": "north"})["labels"] == {"team": "north"}


def test_a_display_group_is_trimmed_at_its_ends_and_kept_inside():
    # The six characters: space, tab, line feed, carriage return, vertical tab, form feed.
    assert spec(display_group=" \t\n\r\x0b\x0cResearch \t\n\r\x0b\x0c")["labels"] == {"group": "Research"}
    assert spec(display_group="Field  team")["labels"] == {"group": "Field  team"}
    # Any other character stays, at an end too: a no-break space is part of the name.
    assert spec(display_group="\u00a0")["labels"] == {"group": "\u00a0"}
    assert spec(display_group="\u00a0Research")["labels"] == {"group": "\u00a0Research"}


@pytest.mark.parametrize("value, sentence", [
    (7, "display_group is a text"),
    (["Research"], "display_group is a text"),
    ("", "display_group is not empty"),
    (" \t\n", "display_group is not empty"),
    ("Re\x07search", "display_group holds no control character"),
    ("Re\x7fsearch", "display_group holds no control character"),
    ("Re\x85search", "display_group holds no control character"),
    # A control character that is none of the six is not trimmed away at an end.
    ("Research\x1f", "display_group holds no control character"),
], ids=["a-number", "a-list", "empty", "spaces-alone", "bell", "delete", "next-line", "unit-separator-at-the-end"])
def test_a_display_group_that_is_no_group_name_is_refused_before_anything_is_sent(value, sentence):
    with pytest.raises(ValueError) as refused:
        spec(display_group=value)
    assert str(refused.value) == sentence
    with pytest.raises(ValueError) as refused:
        AgentSet(display_group=value).to_dict()
    assert str(refused.value) == "set." + sentence


def test_the_member_and_the_label_name_one_group_or_are_refused():
    two = "display_group and the label 'group' name two display groups; name one"
    with pytest.raises(ValueError) as refused:
        spec(display_group="Coordinators", labels={"group": "Specialists"})
    assert str(refused.value) == two
    with pytest.raises(ValueError) as refused:
        AgentSet(display_group="Coordinators", labels={"group": "Specialists"}).to_dict()
    assert str(refused.value) == "set." + two
    # A label that names no group at all is another value too: empty, or no text.
    for label in ("", " \t", 7):
        with pytest.raises(ValueError) as refused:
            spec(display_group="Coordinators", labels={"group": label})
        assert str(refused.value) == two
    # The same value twice is one group.
    assert spec(display_group=" Coordinators ", labels={"group": "Coordinators"})["labels"] == {
        "group": "Coordinators"}
    assert AgentSet(display_group="Coordinators", labels={"group": "Coordinators"}).to_dict() == {
        "labels": {"group": "Coordinators"}}
    # The label is compared trimmed, as the member is sent, and the member's value is written.
    assert spec(display_group="Coordinators", labels={"group": " Coordinators\n"})["labels"] == {
        "group": "Coordinators"}
    assert spec(display_group=" Coordinators ", labels={"group": " Coordinators "})["labels"] == {
        "group": "Coordinators"}
    assert AgentSet(display_group="Coordinators", labels={"group": "\tCoordinators"}).to_dict() == {
        "labels": {"group": "Coordinators"}}
    # Without the member the label goes as it is written.
    assert spec(labels={"group": " Coordinators "})["labels"] == {"group": " Coordinators "}
    assert spec(labels={"group": ""})["labels"] == {"group": ""}


def test_an_update_sets_the_display_group_as_its_label():
    assert AgentSet(display_group=" Field ").to_dict() == {"labels": {"group": "Field"}}
    assert AgentSet(display_group="Field", labels={"team": "north"}, labels_remove=["shift"]).to_dict() == {
        "labels": {"team": "north", "group": "Field"}, "labels_remove": ["shift"]}
    # An update that names neither is what it was.
    assert AgentSet().to_dict() == {}
    assert AgentSet(labels={}).to_dict() == {"labels": {}}
    assert AgentSet(labels={"team": "north"}, labels_remove=["shift"]).to_dict() == {
        "labels": {"team": "north"}, "labels_remove": ["shift"]}


def test_an_update_clears_the_display_group_by_removing_its_label():
    assert AgentSet(clear_display_group=True).to_dict() == {"labels_remove": ["group"]}
    # Beside other removals, and named once where the caller named the label too.
    assert AgentSet(clear_display_group=True, labels_remove=["shift"]).to_dict() == {
        "labels_remove": ["shift", "group"]}
    assert AgentSet(clear_display_group=True, labels_remove=["group"]).to_dict() == {"labels_remove": ["group"]}
    assert AgentSet(clear_display_group=True, labels={"team": "north"}).to_dict() == {
        "labels": {"team": "north"}, "labels_remove": ["group"]}


@pytest.mark.parametrize("members, sentence", [
    (dict(clear_display_group=True, display_group="Field"), "set.display_group is set or cleared, not both"),
    (dict(clear_display_group=True, labels={"group": "Field"}),
     "set.clear_display_group removes the label 'group' that set.labels sets"),
    (dict(display_group="Field", labels_remove=["group"]),
     "set.display_group sets the label 'group' that set.labels_remove removes"),
], ids=["set-and-cleared", "cleared-beside-the-label", "set-beside-its-removal"])
def test_an_update_that_sets_and_removes_the_group_at_once_is_refused(members, sentence):
    with pytest.raises(ValueError) as refused:
        AgentSet(**members).to_dict()
    assert str(refused.value) == sentence


def test_an_agents_record_reads_its_display_group_back():
    assert record({"group": "Field", "team": "north"}).display_group == "Field"
    # Absent where the agent carries no such label.
    assert record({"team": "north"}).display_group is None
    assert record().display_group is None
    # A label that is no text names no group.
    assert record({"group": 7}).display_group is None
    # A label written raw is read trimmed, and one that is empty then is no display group.
    assert record({"group": " Field\n"}).display_group == "Field"
    assert record({"group": ""}).display_group is None
    assert record({"group": " \t"}).display_group is None
    # The labels themselves are read as before, as they are stored.
    assert dict(record({"group": "Field", "team": "north"}).labels) == {"group": "Field", "team": "north"}
    assert dict(record({"group": " Field\n"}).labels) == {"group": " Field\n"}
    assert dict(record({"group": ""}).labels) == {"group": ""}


def test_presentation_group_is_independent_of_the_group_label():
    name = " \t\n\r\x0b\x0c\u00a0Field  Team \t\n\r\x0b\x0c"
    assert spec(presentation_group=name) == {
        "name": "scout", "profile": "researcher", "presentation_group": "\u00a0Field  Team",
    }
    assert "presentation_group" not in spec(display_group="Policy")
    created = spec(display_group="Policy", presentation_group=" Editorial ")
    assert created["labels"] == {"group": "Policy"}
    assert created["presentation_group"] == "Editorial"
    agent = record(created["labels"], presentation_group=" Editorial ")
    assert agent.presentation_group == "Editorial"
    assert agent.display_group == "Policy"
    assert record({"group": "Policy"}).presentation_group is None
    assert record(presentation_group=None).presentation_group is None
    assert record(presentation_group="Editorial").display_group is None


def test_presentation_group_updates_set_clear_and_omit_independently():
    assert AgentSet(presentation_group=" Team ").to_dict() == {"presentation_group": "Team"}
    assert AgentSet(clear_presentation_group=True).to_dict() == {"clear_presentation_group": True}
    assert AgentSet(clear_presentation_group=False).to_dict() == {}
    assert AgentSet(presentation_group="Team", clear_display_group=True).to_dict() == {
        "presentation_group": "Team", "labels_remove": ["group"],
    }
    assert AgentSet(clear_presentation_group=True, display_group="Policy").to_dict() == {
        "clear_presentation_group": True, "labels": {"group": "Policy"},
    }
    with pytest.raises(ValueError, match="clear_presentation_group"):
        AgentSet(presentation_group="Team", clear_presentation_group=True).to_dict()
    with pytest.raises(TypeError, match="clear_presentation_group"):
        AgentSet(clear_presentation_group=1).to_dict()


@pytest.mark.parametrize("value", [
    7, False, ["Team"], "", " \n\t", "\u00a0", " \u2003\u3000 ", "A\tB", "A\x85B", "A\x1f",
])
def test_presentation_group_rejects_invalid_text(value):
    with pytest.raises(ValueError, match="presentation_group"):
        spec(presentation_group=value)
    with pytest.raises(ValueError, match="presentation_group"):
        AgentSet(presentation_group=value).to_dict()
    with pytest.raises(ContractMismatchError, match="presentation_group"):
        record(presentation_group=value)


def test_summary_and_record_preserve_old_constructor_arguments_and_omitted_values():
    base = {"name": "scout", "profile": "researcher", "spec_digest": DIGEST,
            "archived": False, "readiness": "dormant"}
    page = AgentPage.from_dict({"agents": [base, {**base, "presentation_group": " Team "}]})
    assert [agent.presentation_group for agent in page.agents] == [None, "Team"]
    record = AgentRecord(
        "scout", "researcher", DIGEST, False, "dormant", None, None, None, (), None,
        None, False, ("Read",), {}, {"group": "Policy"}, ("peer",), "model", "override",
    )
    assert record.instructions == ("Read",)
    assert record.model_override == "override"
    assert record.display_group == "Policy"
    assert record.presentation_group is None
