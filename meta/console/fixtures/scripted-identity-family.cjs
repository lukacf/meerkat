"use strict";

// A scripted family of the long-term agent changes and reads the console
// calls (`meta/identity/*`), for the console's own rows: the unit and
// component rows drive it through a transport, the browser row through the
// mock console server. It keeps agents in memory and answers every call in
// the wire's own shapes: a change's typed outcome (`done`,
// `pending_decision`, `pending_preparation`), a refusal as the one JSON-RPC
// error (code -32058, the refusal's sentence as the message, the typed
// refusal as `data`), the flat directory verdict, and the record a read
// answers. The refusal sentences are the gateway's own.

const crypto = require("node:crypto");

const IDENTITY_REFUSED_CODE = -32058;

const SENTENCES = {
  invalid_name: "The name is not a valid agent name: choose another.",
  name_taken: "The name is taken: choose another. A removed agent's name is never available again.",
  profile_unknown: "The mob has no profile of this name: name one of the mob's profiles.",
  peer_unknown: "The peer is no agent you may name: list agents of the mob, or other agents of the same request.",
  change_denied: "The host's rules deny this change for you: it was not made, and repeating it changes nothing.",
  identity_unknown: "No agent has this name: list the agents and name one.",
  stale_spec: "The agent changed since you read it: read it again and send the current spec digest.",
  operation_reused: "This operation id was used with another request: send a new id for a new request, or the same request to read its result.",
  owner_read_only: "This agent is declared by the host's configuration, and a run-time change does not write the host's configuration: change it there, or release the agent from configuration first (adopt), after which it is changed at run time.",
  not_archived: "The agent is not archived: there is nothing to unarchive.",
  decision_not_found: "No such decision.",
  changes_held: "The host holds changes of agents for now: retry the same request later.",
  unsupported: "The request needs something this release does not support: leave it out.",
  // The kind's one sentence, as a gateway says it of an update that changes
  // nothing. The script's other refusals of this kind say words of its own.
  invalid_request: "The request has nothing to act on, contradicts itself or holds a malformed value: correct the named field.",
  // [A20] seen.
  authority_field_needs_approval: "This label is an authority field, which only a human decision sets: leave it out, or ask under a rule that requires approval.",
  // The kind's own sentence. The script gives the kind for one thing only, with words of its own ([A24], below).
  approval_unavailable: "The change needs a decision and nobody can be asked to decide it: nothing was written.",
};

// What a gateway says of a change of tools that its rules would have a person decide, asked by a caller the console
// judges by right: it is not held. [A24] seen: a gateway said these words.
const NOT_HELD_UNDER_A_RIGHT = "The host's rules hold this change for a person's decision, and a change of an agent's tools asked under your own right on the agent is not held: nothing was written. An administrator can ask it.";

// What the read of an operation answers once its decision ended without
// the change: the closed decision, with the state it closed in and that
// state's sentence.
// [A17] seen.
const CLOSED_SENTENCES = {
  rejected: "The change was rejected by the person who decides it.",
  withdrawn: "The change was withdrawn: ask again.",
  expired: "Nobody decided the change before its deadline: ask again.",
};
function closedDecision(state, detail = CLOSED_SENTENCES[state]) {
  return { outcome: "refused", kind: "decision_closed", state, retryable: false, detail };
}

const RETRYABLE = new Set(["changes_held"]);

// An agent's own tool choices (`tool_overrides` on a create, in an update's
// `set`, on a plan and on the record) and the read of an agent's tool units
// (`meta/identity/tools`). The unit is the tool family.
//
// A MOCK. This script stands in for a gateway in the console's own rows.
// What it answers follows the gateway's read and write of tool choices as
// this tree has them (meta/crates/meerkat-meta/src/identity_creation:
// tools_read.rs, tool_overrides.rs, gate.rs, approval.rs; meta/docs/api/
// rpc.mdx, the sections on `meta/identity/tools` and on tool overrides),
// read in their source. No row over this script is evidence of what a
// gateway does, and a form that saves against it is a mock of a form.
// Some of the script's answers were also laid beside a gateway's: the
// requests of eleven of the form's rows were sent to a gateway built from
// this tree, outside this repository's rows and not through the form, and
// each answer compared with the script's for the same request. Where the
// two differed the script was changed to follow the gateway; what was so
// compared is marked "seen". What a row of the form does with an answer
// was not run through a gateway by that.
// Each thing the script takes from the gateway is marked again at its
// line, [A1] to [A24], with where it stands:
//   "source"   = as the gateway's source in this tree has it, by reading;
//   "document" = as the gateway's document (rpc.mdx) says it;
//   "stated"   = as it was described for the gateway's side, where the
//                source that decides it was not read here;
//   "seen"     = as a gateway built from this tree answered the same
//                request, compared with the script's answer;
//   "script"   = the script's own: the gateway has no such answer, or the
//                script does not act out the gateway's rule.
//   "by source" (in [A24]) = as the gateway's source says it, by reading,
//                where no gateway's answer was compared. [A24] says of each
//                of its parts whether it was seen or is by source.
//  A1  The refusal kinds of a write and their fields (source, document):
//      a name that is no family or a value that is no switch is
//      invalid_request (malformed) at the family's field; any switch of
//      comms is unsupported tool_family_always_on; an enable of mob or of
//      workgraph tool_family_grants_authority; an enable of a family the
//      host does not compose tool_family_not_offered_by_host; an enable of
//      a family the profile's tool grant gate names
//      tool_family_grant_required; any switch for an agent its host's
//      configuration places elsewhere tool_overrides_of_a_placed_agent, at
//      the member; a tools change no rule of the host admits change_denied
//      with change tools and no field. Every unsupported refusal says the
//      kind's one sentence, as its message and as its detail.
//  A2  The console's own -32030 for a caller it does not let change tool
//      choices, by the member's presence, before the request is parsed
//      (stated, document). WHO that caller is belongs to the gateway and
//      its host's access rules: this script has one switch for it and
//      says nothing of roles. Such a caller cannot carry a choice either
//      (source): an update that would carry an agent's stored choices [A18]
//      [A20], and the plan of one, are answered the same refusal, for the
//      agent the update names. That is asked once the request's own
//      faults are answered (an agent or a profile the team does not have,
//      a record that changed since, a peer it does not have, a label both
//      set and taken off) and before the host's rules are.
//  A3  The read's change_refusal, first reason first (source): what the
//      console itself refuses (the script's caller switch); an agent its
//      host configures (owner_read_only); an agent placed elsewhere
//      (unsupported, tool_overrides_of_a_placed_agent); a tools class no
//      rule admits (change_denied with change tools). A refusal by an
//      agent that asks is not scripted.
//  A4  When a stored choice reaches an agent (document): at its next
//      build; an agent that is running keeps what it has mounted until
//      then, working or idle; saving revokes no grant and stops no call.
//      The outcome of a change carries NO member about tools.
//  A5  An agent that was never built answers active {not_known, none}
//      (source).
//  A6  switchable says what a change may store for the family, whoever
//      asks, with a reason where a switch is not taken: always_on,
//      grants_authority, not_offered_by_host, grant_required, the first
//      of them that holds, in that order (source). Whether THIS caller may
//      change anything is can_change, not this. What "not offered" means
//      (source): the team's definition offers the family to no agent's
//      enable. The definition bounds the shell, image generation and
//      shared work items: each is offered while a profile of the team has
//      its switch on, or is bound by reference to a realm profile. The
//      script's set (setToolsOffered) stands in for the definition, and
//      for those three a profile of the script's team that has the switch
//      on offers the family whatever the set says. The script has no
//      profile bound by reference.
//  A7  The grants workgraph_namespace and spawn_profiles, listed for the
//      two families whether they are mounted or not (source).
//  A8  A tool_overrides that is no JSON object is refused invalid_request
//      (malformed) at the member (document); a member beside the families,
//      or families that are no object, is refused by the request's parser
//      with no field (stated).
//  A9  A switch that only restates what the agent's profile gives already
//      is not stored (source, document). The script's rule for "restates"
//      is its own short form of the build's: an enable of a family the
//      profile turns on, a disable of a family the profile leaves off
//      that its grant gate does not name.
//  A10 The tools class is judged on a difference from what is stored,
//      after the restated switches are left out; nothing else to change
//      is the empty update, invalid_request (empty) at `set` (document).
//  A11 The read carries the digest and the revision of the agent's row,
//      the ones the record carries and an update names, and exactly these
//      top-level members (source, document).
//  A12 The order in which a write that carries the member is judged
//      (source for the family's part; stated for the console's refusal
//      first): the caller; the member's shape; a placed agent; a switch
//      the family does not take, each at its field; then a name or a
//      value that is none; then the class; then, for an agent its host
//      configures, owner_read_only at `name`. A family written with the
//      value the record already holds is no new write, in an update that
//      does not move the agent (source, document): it is carried as it
//      is, neither judged nor left out where it has come to restate the
//      profile. On a create and in a move every family named is judged,
//      in a move on the new profile.
//  A13 What a build mounts and what the read says of use (source for:
//      the stored switch over the profile's, comms always, a gated family
//      mounted closed unless the agent disables it, and for a family
//      the team does not offer: a stored enable of it is not taken, the
//      profile's gate still mounts it closed (on, locked grant_required,
//      whatever the team offers to an enable), and where the build is
//      known not to mount it the lock says that the team does not offer
//      it, and where what a build mounts is not known there is no lock;
//      script for a running agent's use, which a handle sets).
//  A14 A member that is null is no member, on a create and in an update's
//      `set`, and no caller is refused over it (stated).
//  A15 The read's own refusals (document): neither an agent nor a profile
//      named is invalid_request at `name`; an agent the team does not
//      have is identity_unknown at `name`; a profile it does not have is
//      profile_unknown at `profile`. The script has no rule of who may
//      view an agent.
//  A16 An agent of the host's configuration: the read refuses a change
//      as owner_read_only before the host's rules are asked (source); a
//      write is refused owner_read_only at `name` after the family's
//      field refusals and the class (stated).
//  A17 A held change of tools (seen for one case; script for the rest): a
//      gateway judges an approved change of tools again when it carries it
//      out. Where the team stopped offering a family between the ask and
//      the decision, the approved enable of it ends refused: the read of
//      its operation answers {outcome refused, kind decision_closed, state
//      execution_refused, not retryable}, nothing is stored, and the
//      record names no open request. The script acts that case, by fitting
//      the held update's tool choices again when it is decided. It judges
//      nothing else again then (a record that changed meanwhile, the
//      host's rules as they then stand). A held request sent AGAIN under
//      its request id (seen): the gateway's present answer. It judges a
//      request that is sent again as a new request before it compares it
//      with the one it holds, so after the team stopped offering the
//      family the held enable sent again is answered that family's refusal
//      at its field, while the read of its operation still says that it
//      waits. The script answers so, for a held update's tool choices and
//      for nothing else of a request sent again. While the team is
//      unchanged, a held request sent again answers the held state.
//      A decision that ended without its change (seen): the read of its
//      operation answers {outcome refused, kind decision_closed, not
//      retryable} with the state it closed in and that state's sentence:
//      rejected by the person who decides it, withdrawn by the person who
//      asked, or expired, where nobody decided it before its deadline.
//      After each the record holds nothing of the change and names no
//      open request. The script has no timer: its clock is the one it is
//      given, and a deadline that has passed is seen when the script is
//      next asked anything. Script, not seen: a request that ended, sent
//      again under its id, is answered that same closed decision.
//  A18 A move over stored choices (source and document, for the profile
//      and for the class): an update's tool choices are fitted to the
//      profile the agent is of after the update. A move that names no tool
//      choice, or names the ones the record holds, keeps the stored ones,
//      and where the record holds some it carries them: it is also a
//      change of tools, asked for the agent AS THE MOVE LEAVES IT only
//      (on the profile moved to). A class no rule admits there is refused
//      change_denied for tools with no field, and a rule that has a person
//      decide holds the move.
//  A19 Which agent a change of tools is asked for (source): the rules
//      select an agent by what it is (here: its profile), and an update
//      has two targets, the agent as it is and as the update leaves it.
//      An update that names tool choices of its own is asked for both,
//      and the strictest answer is the update's. A reset (the update
//      leaves the agent holding no choice) is asked for the agent AS IT IS
//      only: as it leaves, the agent holds nothing a rule would have to
//      admit. So a move with a reset in the same request is one step that
//      needs no rule for tools on the profile moved to, and is still
//      refused where the rules deny tool choices for the agent as it is.
//      The script's rules select by profile, and by one label an agent
//      carries [A20].
//  A20 A change of the labels a rule selects by (source): the host's
//      rules select an agent by its profile and by the labels the host
//      names for that (the script: setAuthorityLabels). An update that
//      changes those labels (it sets one on an agent that did not carry
//      it, sets one to another value, or takes one off), names no tool
//      choice of its own, and is of an agent whose
//      record holds some, carries them as a move does [A18]: it is also a
//      change of tools, asked for the agent AS THE CHANGE LEAVES IT only,
//      refused change_denied for tools with no field where no rule admits
//      it there, held where a person decides. With a reset in the same
//      request it is asked for the agent as it is only [A19], so with a
//      reset the stored choices are no reason to refuse it. A change of a
//      label the rules do not select by, and a label written again with
//      the value it has, carry nothing. An update that names the profile
//      the agent is of already is no move.
//      The change of such a label is itself a change of a class of its own
//      (source, seen). A gateway does not start with a rule that would let
//      it through without a person, so a rule for the class has a person
//      decide it (the request waits, and until it is decided the record
//      keeps the label and every stored choice) or denies it; and where no
//      rule names the class, what the host's rules give a change no rule
//      names decides. Where they deny it, which is a host's answer where
//      it sets no other, the change is refused change_denied for the class
//      authority, with no field. Where they allow it (setChangeDefault), a
//      label TAKEN OFF is made at once, alone on an agent that stores no
//      tool choice and with a reset on one that stores some, and a label
//      that is SET is refused authority_field_needs_approval, naming the
//      label's key and no field: only a person's decision sets one. So a
//      label set on an agent has three answers: held, denied as a change
//      of its class, or refused for want of a person's decision. All of
//      this was seen, and so was this: an update that changes such
//      labels and leaves the agent carrying one (a value changed; one of
//      two taken off; a second one added; a value changed beside one the
//      update does not touch) is judged as a label set, and names the
//      first, in the order of their names, of the labels the agent would
//      then carry, which need not be one the update touched. The script has no
//      requester that is an agent (to one the gateway names the member the
//      labels were sent in), and no host whose answer for what no rule
//      names is a person's decision.
//      A NEW agent with such a label (seen) is never made at once either,
//      and what decides it is what the rules give the CREATE, not the
//      class of a label's change: only a person's decision makes such an
//      agent. Where nothing holds the create for a person it is refused
//      authority_field_needs_approval, naming the label's key and no
//      field, and its plan is refused the same, whatever the rules give a
//      change of such a label; where a rule holds the create of an agent
//      so labelled (the script: setCreateChange), the plan says so and the
//      create waits, there is no agent while it waits, and once decided
//      the agent is made with the label and its record says that a person
//      decided it. A new agent with no label, or with a label the rules do
//      not select by, is made at once. That a record says "decided" was
//      seen for a create held over a label; for every other create a
//      person decided (one held by its profile's verdict, or over its tool
//      choices) the script says it by source.
//  A21 The order in which an update is answered (source; [A2] for the
//      first step): the console's own refusal of a caller for a member of
//      tool choices; an agent the team does not have; what the request
//      says wrongly of its own labels; a switch a family does not take, at
//      its field (the fit of the choices); a record that changed since; a
//      name that is no family or a value that is no switch; a profile and
//      then a peer the team does not have; the caller's standing for a
//      carried set; then the
//      host's rules, asked class by class: the classes the update names in
//      their order (the agent's text, who reaches it and how it runs, tool
//      choices, peers, the labels the rules select by [A20], the move),
//      tool choices before the move itself, and after them a
//      class the update only carries. So where the rules deny tool choices
//      the update NAMES and the move, the refusal names the tool choices;
//      where they deny a set the update CARRIES and the move, it names the
//      move. Last of all comes the refusal of a move into a profile the
//      host prepares. That one is answered only where nothing else refuses
//      the update, and also where the rules would have a person decide:
//      the move is refused, and nothing is held. The refusal of a class
//      the rules deny names the class and no field, the move's as the tool
//      choices'. Only a rule that names the class admits a change of
//      tools: where the host never ruled on tool choices (the script:
//      setToolsChange("unruled")) the gateway refuses as soon as it
//      reaches the class, so a set an update only carries is then the one
//      named even beside a move the rules deny; a host RULE that denies
//      tool choices leaves the move to be named there. The tool choices
//      are fitted before all of the request's later checks: a switch a
//      family does not take is answered before a record that changed
//      since, a profile or a peer the team does not have, and everything
//      after them. What the request says wrongly of its own labels is read
//      before the fit. A name that is no family, or a value that is no
//      switch, is no matter of the fit: it is answered after a record that
//      changed since and before a profile the team does not have.
//      What the rules give an update that nothing refuses is the strictest
//      answer of its classes and, where it changes or carries tool choices,
//      of the rules for tool choices, which are the host's own beside the
//      classes. A plan names a class: tool choices for an update of them
//      alone; for any other the first, in the order above without tool
//      choices, of the classes that got their strictest answer, exactly as
//      the same update without tools is named (a move with a reset, both
//      allowed, is planned with the move's class). Beside the class such a
//      plan says what the rules for tool choices gave by themselves
//      (`tools_outcome`).
//  A22 The memory tools under the host's answer for a profile (source,
//      document). Two things go by the name memory: the memory tools, a
//      family like the others, and the agent's own memory, which the host
//      gives or does not give the agents of a profile. Where the host
//      gives a profile's agents none (the script: setMemoryBound), an
//      enable of the memory tools is refused for an agent of that profile
//      (tool_family_not_offered_by_host, at the family's field), and a
//      disable and a reset are taken. The host's answer is no bound on a
//      build: the read says what the build mounts, and only the switch
//      says that an enable is not taken. No stored choice: off, locked
//      not_offered_by_host, where the profile's switch is off; on, with no
//      lock, where it is on; not known, with no lock, where what the
//      profile says is not known. A record that already stores the enable:
//      on, with no lock. A stored disable: off, locked. The script has no
//      profile bound by reference, whose switch the gateway's read does
//      not have: a family its profile does not name stands in for it.
//      NOT CONFIRMED AGAINST A GATEWAY for a profile the team defines
//      itself: the host's answer that such a profile's agents get no
//      memory of their own is one only a host written in Rust gives, and
//      the gateway that was run takes none at its start; there, such a
//      profile's own switch is the answer and is no bound (seen: an enable
//      of the memory tools is then stored). Seen for the other bound, a
//      profile bound to a realm profile: the three reads (the profile
//      alone, an agent with no stored choice, an agent that stores the
//      enable) and the refused enable agree with the script told the same.
//      A disable and a reset there were not run.
//  A23 Shapes a gateway's answers have beside the typed members the
//      console reads (seen, but for what is marked source): each agent
//      that is committed, in a done outcome of a create, of an update and
//      of the read of an operation, carries the id of its session (an
//      agent whose host's preparation is pending was in no answer that was
//      compared, and has none here); a record names the
//      operations of changes of its agent that wait for a person
//      (open_operations), and has the digest it had while they wait; a
//      plan and a decision carry the time the decision is open, four hours
//      where the host's rules name none, and a day for a new agent;
//      an update that changes nothing is refused with the one sentence of
//      its kind; the refusal of a caller the console takes no tool choices
//      from names the permission in its sentence. A create is planned as
//      an update is (seen). The plan of an update of an agent that the
//      host's configuration still lists, while the agent runs from its own
//      record, says so (roster_listing_superseded, seen; the document
//      gives the member to every plan, and the script gives it to an
//      update's alone). Script: a plan's
//      rendering is a title, where a gateway's is the whole text of the
//      request; the console shows neither.
//  A24 A caller the console's access rules give the tools of some agents
//      (SEEN IN PART: the gateway's source is in this tree, and a gateway
//      built from it, its access rules enforced, was asked the same
//      requests as the script. What that pass saw is listed at the end of
//      this note as SEEN; everything else here is BY SOURCE, by reading,
//      with no gateway's answer beside it).
//      A console judges a change of an agent's tool choices
//      by its caller in one of three ways. It judges nothing, and the
//      family alone does (an administrator of its access configuration;
//      the script told nothing). It refuses the caller every change of
//      tools (its access rules are not enforced, or it has no access
//      configuration: [A2], setToolsCaller). Or, where its access rules
//      are enforced, it judges by the caller's right on the agent the
//      change is about (setToolsRight), and then:
//      the read says the right per agent, of the agent it names as its
//      record stands: can_change false with change_refusal access_denied
//      for an agent the caller has no right on, or may not change at all;
//      a read of a profile alone names no agent, and says that the caller
//      may choose a new agent's tools only where the caller may create an
//      agent AND is given the tools of every agent, by a rule that selects
//      none: a right given by a selector reads access_denied there, though
//      a create of an agent the selector gives would pass (the right on a
//      new agent's tools is judged at the create). One corner is left: a
//      rule that selects none beside one that denies by a selector reads
//      yes there, for a rule with a selector answers no question that
//      names no agent, and the create of an agent the deny names is
//      refused;
//      an update is asked its own right first (the refusal then names the
//      permission to change the agent); an update that carries the member
//      is refused for the agent it names, as it stands, before the family
//      reads the request; and an update that names tool choices, or
//      carries the stored ones, or changes ANY label of an agent whose
//      record stores some (a label the host's rules select by or not), is
//      asked the right for the agent as it stands and as the update
//      leaves it (the profile moved to, every label it then has), once the
//      request's own faults are answered and before the host's rules, a
//      reset for the agent as it is alone. An agent that stores no tool
//      choice is asked nothing for a change of its labels. (The script
//      reads "changes a label" off the members: `labels` that names a key,
//      or `labels_remove` that names one.)
//      a create is asked its own right first, then the right for each
//      agent it would make with tool choices, by its name, its profile and
//      its labels, before the family reads it, and the refusal names no
//      agent; an agent made without tool choices is asked nothing of it;
//      a plan is refused as its change would be; and passing here admits
//      nothing by itself, the host's rules for tool choices are asked
//      after it.
//      A change of tools asked under such a right is NOT HELD for a
//      person's decision. A request that asked the right (it names tool
//      choices; it moves or relabels an agent that stores some; it creates
//      an agent with some) and that the rules, for any of its classes,
//      would hold for a person is refused `approval_unavailable` at the
//      member the right was asked at (`set.tool_overrides`, `set.profile`,
//      `set.labels`, `set.labels_remove` where the request only removes
//      labels, `agents[i].tool_overrides` of the first agent that names
//      some), not retryable, and no decision is opened; its plan answers
//      the same. The refusals of the judging itself stand before it. The
//      read then says can_change false with change_refusal
//      approval_unavailable where the rule for tool choices, for the agent
//      as its record stands (a profile alone: for that profile), would
//      have a person decide; the caller's own standing (access_denied) is
//      said before it. A caller the console judges nothing of (an
//      administrator) is held and carried out as before, and reads that
//      they may. A request that asked no right on tools is held as every
//      such change is.
//      Where a host attached a family of its own for the team, a gateway
//      refuses every caller who is no administrator, with the same two
//      answers the script's older switch gives (setToolsCaller: every
//      change refused, the read access_denied); there it refuses ANY
//      change of the labels of an agent that stores choices, where the
//      script's older switch refuses only one the rules select by: not
//      acted.
//      NOT ACTED: a create with tool choices whose agent writes a label
//      key only the gateway writes is refused `reserved_key` at that
//      agent's labels before the right is asked. The script has no such
//      keys, and the console's New agent form sends no label.
//      Every refusal here is the console's own -32030, naming the
//      permission and the agent an update names (none for a create), and
//      no field. Script: who is given what is the script's rules, by an
//      agent's name, its profile or one label, by none of them (`every`),
//      or a rule that denies by them (`deny`); the script decides an
//      agent's right by its record, where a console's access rules may
//      decide a seated agent by its member.
//      SEEN on a gateway built from this tree (one pass, access rules
//      enforced; 49 answers laid beside the script's, every typed member
//      and every sentence equal):
//      - the read's right per agent: yes for an agent a rule gives by its
//        name and for one a rule gives by a label; access_denied for an
//        agent no rule gives, and for a caller who may only view;
//      - an update that names tool choices: made for an agent the caller
//        is given; for another refused -32030, naming the tools
//        permission and the agent, and its plan the same; a change of
//        that agent that names no tool choice made; a reset made;
//      - an update's own right: a caller who may only view is refused
//        -32030, naming the permission to change the agent, with tool
//        choices and without;
//      - a change of a label, one the host's rules do not select by, of
//        an agent that stores choices, by a caller whose right that label
//        gives: refused -32030 for the tools, its plan the same, nothing
//        written; the same change of an agent that stores none made, and
//        the read of it then access_denied;
//      - not held: the read's approval_unavailable, for an agent and for
//        a profile alone; an update and its plan refused
//        approval_unavailable at set.tool_overrides, not retryable, no
//        decision opened; a create refused at agents[0].tool_overrides
//        where the rule for tool choices would have a person decide, and
//        made without tool choices; an administrator's change held,
//        decided and carried out;
//      - the read of a profile alone: access_denied for a right given by
//        selectors; yes for a rule that selects none; and the corner (a
//        rule that selects none beside a deny by profile): yes, the
//        create refused, and the read of the agent then made without
//        choices access_denied;
//      - a create: the tools right asked for the agent it would make, by
//        its name and by its profile, the refusal naming no agent; an
//        agent made without tool choices asked nothing.
//      BY SOURCE still (no gateway was asked it): a move that carries
//      stored choices, the right asked for the agent as a MOVE leaves it,
//      and a reset beside a move; the refusal approval_unavailable at
//      set.profile, set.labels and set.labels_remove, and for a request
//      that another class than tool choices would hold; a create refused
//      for its own right, and the read of a profile for a caller who may
//      create no agent; a create of several agents (which one a refusal
//      names; one of several refusing all); the member refused before the
//      family reads a request it would itself refuse or cannot read; a
//      right GIVEN by a profile (a profile was seen in a deny only); the
//      read's same kind where the rule names no one person to approve;
//      a label key only the gateway writes on a create; a family a host
//      attached itself; and what this note says is not acted.
//      NOT IN THE SCRIPT, and seen: a caller the access rules do not let
//      VIEW an agent is answered identity_unknown at `name` (-32058) by
//      the read of its tools, by a change of it and by the read of its
//      record, as if no agent had the name. The script has no such
//      caller: a row that needs that answer scripts it.
//
// THREE WORKING DEFAULTS, AS THE GATEWAY HAS THEM. Three things here are
// working defaults of this code and not settled decisions.
// The gateway in this tree acts each of them out, and the script follows
// it; none of them is this script's to decide:
//   (a) a stored choice reaches an agent at its next build and nothing is
//       revoked at the next call [A4];
//   (b) nobody enables shared work items or team management for one agent
//       [A1];
//   (c) a record without a choice keeps the bytes it had, and a reset
//       takes the member off the record.

// The tool families of a mob, in the order the read lists them: the order
// a profile's tool configuration lists its switches.
const TOOL_FAMILIES = ["builtins", "shell", "comms", "memory", "workgraph", "mob", "schedule", "image_generation"];
// What a profile gives where the script says nothing else.
const DEFAULT_PROFILE_TOOLS = {
  builtins: true, shell: false, memory: true, schedule: false, image_generation: false, workgraph: false, mob: false, comms: true,
};
// The grants that come with a family.
// [A7] source: the two tokens.
const TOOL_GRANTS = { workgraph: ["workgraph_namespace"], mob: ["spawn_profiles"] };
// The tool names of a family, listed for a unit an agent's build has,
// running or recorded.
const TOOL_NAMES = {
  builtins: ["read_file", "list_files"],
  shell: ["shell"],
  memory: ["memory_search", "memory_write"],
  schedule: ["schedule_create", "schedule_list"],
  image_generation: ["generate_image"],
  workgraph: ["workgraph_claim", "workgraph_close"],
  mob: ["mob_spawn_member", "mob_wire"],
  comms: ["send_message"],
};
const TOOL_CHOICES = ["enable", "disable"];
// [A2] stated, document: the code, the data and that it goes by the
// member's presence.
// The gateway's own refusal of a caller who may not make a call: no
// refusal of the family, and no member of its vocabulary.
const ACCESS_DENIED_CODE = -32030;
// The permission a change of an agent's tool choices needs.
const TOOLS_ACTION = "agent.tool_grants.manage";
// The permissions an update and a create need of their own.
const MANAGE_ACTION = "agent.identity.manage";
const CREATE_ACTION = "agent.identity.create";
// How long a decision of a change is open where the host's rules name no
// time of their own: four hours, and a day for a new agent.
// [A23] seen for an update, for a new agent and for their plans; source
// for an archive, an unarchive and a removal.
const DECISION_MS = 4 * 60 * 60 * 1000;
const CREATE_DECISION_MS = 24 * 60 * 60 * 1000;

// The gateway's refusal of a caller who may not change tool choices. It
// names the permission and the agent the change was for (none on a create),
// and its sentence names the permission too, as a gateway's does.
function accessDenied(resource) {
  return accessDeniedFor(TOOLS_ACTION, resource);
}

// The gateway's refusal of a caller its access rules give no `action` on
// `resource` (an agent's name; none for a create).
function accessDeniedFor(action, resource) {
  return { code: ACCESS_DENIED_CODE, message: `access denied: ${action}`, data: { kind: "access_denied", action, resource: resource ?? null } };
}

// The families of a stored value that hold a choice, in the order of their
// names: the one spelling a record and a digest are written in.
function chosenTools(families) {
  const chosen = {};
  for (const family of Object.keys(families || {}).sort()) {
    if (TOOL_CHOICES.includes(families[family])) chosen[family] = families[family];
  }
  return chosen;
}

function refusal(kind, field, members = {}, detail) {
  return {
    kind,
    ...(field ? { field } : {}),
    retryable: RETRYABLE.has(kind),
    detail: detail || SENTENCES[kind] || "The change was refused.",
    ...members,
  };
}

function stable(value) {
  if (Array.isArray(value)) return `[${value.map(stable).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value).sort().map(key => `${JSON.stringify(key)}:${stable(value[key])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

function sha256(text) {
  return `sha256:${crypto.createHash("sha256").update(text).digest("hex")}`;
}

const NAME = /^[a-z][a-z0-9-]{0,62}$/;

/**
 * The family. `options.requester` is the console caller as the gateway
 * attributes it (`{kind: "human", id}` for a signed-in person, `{kind:
 * "host", id: "console"}` otherwise); `options.now` a clock.
 */
function createScriptedIdentityFamily(options = {}) {
  const requester = options.requester || { kind: "human", id: "principal:[\"human\",\"example\",\"dana\"]" };
  const now = options.now || (() => Date.now());
  const flags = { available: true, can_create: true, can_change: true, can_remove: true, ...(options.flags || {}) };
  // Per agent: the two affordances the experience read carries. Absent
  // means both true.
  const affordances = new Map();
  const profiles = options.profiles || [
    { profile: "worker", verdict: "allowed" },
    { profile: "reviewer", verdict: "needs_decision", lines: ["A person decides each new reviewer."] },
    { profile: "operator", verdict: "not_allowed", cause: "rule_denies" },
  ];
  // Who the caller is for the host's rules, as the directory says it: a
  // person by the kind alone, the host with its surface.
  const directoryRequester = requester.kind === "host"
    ? { kind: "host", surface: requester.id }
    : { kind: requester.kind };
  const agents = new Map();
  // What the host's rules give a change of an agent's profile to one
  // profile (`allow`, `require_approval`, `deny`), and what the directory
  // says of naming one agent as a peer. Absent means allowed.
  const profileChanges = new Map();
  const peerVerdicts = new Map();
  // What the host's rules give a change of who reaches an agent or of how
  // it runs: `allow` or `require_approval`.
  let capabilityChange = "allow";
  // The team's schedules, by the agent each targets: `{schedule_id, name?,
  // state}` with state `active`, `paused_by_name` (somebody paused it) or
  // `paused_for_target` (its agent's archive paused it). A family that is
  // given no schedules says nothing of them in any answer.
  const schedules = new Map();
  let givesSchedules = options.schedules === true;
  // Per agent: how many schedules the next pass can change before one
  // cannot be read. That pass answers `incomplete`; the pass after it
  // follows the rest.
  const scheduleFaults = new Map();
  // Tools. What each profile gives per family (`DEFAULT_PROFILE_TOOLS` where
  // the script names none), which families a profile's tool grant gate
  // names, which families the host composes for this mob, what the host's
  // rules give a change of an agent's tool choices (`allow`, `require_approval` or
  // `deny`: for every agent, and for the agents of one profile where the
  // script names a rule for it), and what the console lets the caller do.
  const profileTools = new Map();
  const toolGates = new Map();
  let offeredTools = new Set(TOOL_FAMILIES);
  let toolsChange = "allow";
  // The rules that select: `{profile?, label?: [key, value], rule}`.
  const toolsRules = [];
  // The label keys the host's rules select an agent by.
  // [A20] source.
  let authorityLabels = new Set();
  // What the host's rules give a person's change of such a label:
  // `require_approval` (a rule has a person decide it), `deny` (a rule
  // denies it), or `unruled` (no rule names the class: what the host's
  // rules give a change no rule names decides).
  // [A20] source, seen.
  let authorityChange = "unruled";
  // What the host's rules give a change that no rule of theirs names:
  // `deny`, which is a host's answer where it sets no other, or `allow`.
  // The script reads it for the class of a label's change alone; its
  // other classes have an answer of their own each.
  // [A20] seen.
  let changeDefault = "deny";
  // The rules that hold a person's create of an agent that carries a label
  // the rules select by: `{label: [key, value]}`.
  // [A20] seen.
  const createRules = [];
  const authorityOf = labels => Object.fromEntries(Object.entries(labels || {}).filter(([key]) => authorityLabels.has(key)));
  // An agent as the rules select it: its profile, and of its labels the
  // ones they select by.
  const selectedAs = (profile, labels) => ({ profile, labels: authorityOf(labels) });
  // What the rules give a change of tools for `target`: the strictest
  // answer of the rules that select it, and the rule for every agent
  // where none does.
  // [A19] [A20] source: a rule selects an agent by what it is.
  const toolsRuleOn = (target) => {
    const selecting = toolsRules.filter(entry => (entry.profile === undefined || entry.profile === target.profile)
      && (entry.label === undefined || target.labels[entry.label[0]] === entry.label[1]));
    return selecting.length > 0 ? strictest(selecting.map(entry => entry.rule)) : toolsChange;
  };
  // Whether an answer of the rules refuses a change of tools: a rule that
  // denies it, or no rule that names the class at all ("unruled").
  // [A21] source: only a rule that names the class admits a change of it.
  const refusesTools = rule => rule === "deny" || rule === "unruled";
  // The strictest of the rules' answers: a refusal, then a decision.
  const strictest = rules => (rules.includes("deny") ? "deny" : rules.includes("require_approval") ? "require_approval" : "allow");
  let toolsCaller = { can_change: true };
  // Whose tools the console's access rules give the caller, where the
  // console judges a change of tools by that: rules that each select
  // agents by a name, a profile, a label, or several of them. Null where
  // the console does not judge by it (it judges nothing, or refuses the
  // caller every change of tools: `toolsCaller`).
  // [A24] seen for a right given by a name and by a label, and for a
  // deny by a profile; by source for a right given by a profile.
  let toolsRights = null;
  // Which agents the caller may change at all (an update's own right), by
  // the same kind of rules; null for every agent. And whether the caller
  // may create an agent.
  // [A24] seen for a caller who may only view; by source for a caller
  // who may create no agent.
  let manageRights = null;
  let createRight = true;
  const RIGHT_SELECTORS = ["agent", "profile", "label"];
  // A rule gives by the selectors it names; or it selects none and gives
  // every agent (`every: true`, alone); or it names selectors and denies
  // (`deny: true`): an agent a deny selects is given by no rule.
  const rightsOf = (rules) => rules.map((rule) => {
    const { every, deny, ...selectors } = rule;
    const named = Object.keys(selectors);
    const selectsNone = every === true && named.length === 0 && deny === undefined;
    const bySelectors = every === undefined && named.length > 0 && (deny === undefined || deny === true);
    if (named.some(key => !RIGHT_SELECTORS.includes(key)) || !(selectsNone || bySelectors)) {
      throw new Error("a right is given by agent, profile or label: name at least one of them, and nothing else; or `every: true` alone; `deny: true` beside a selector denies");
    }
    return { ...rule };
  });
  // Whether `rule` selects `target` (`{name, profile, labels}`): every
  // selector it names must hold; a rule that names none selects all.
  const selects = (rule, target) => (rule.agent === undefined || rule.agent === target.name)
    && (rule.profile === undefined || rule.profile === target.profile)
    && (rule.label === undefined || (target.labels || {})[rule.label[0]] === rule.label[1]);
  // Whether `rules` give `target`: a rule that gives selects it, and no
  // rule that denies does.
  const rightGiven = (rules, target) => rules.some(rule => !rule.deny && selects(rule, target))
    && !rules.some(rule => rule.deny && selects(rule, target));
  // Whether `rules` give whatever the agent: a rule that selects none
  // does. A rule that names a selector, a deny too, answers no question
  // that names no agent.
  const givenWhateverTheAgent = rules => rules.some(rule => rule.every === true);
  const asItStands = agent => ({ name: agent.name, profile: agent.profile, labels: agent.labels });
  const mayChangeTools = target => toolsRights === null || rightGiven(toolsRights, target);
  const mayManage = agent => manageRights === null || rightGiven(manageRights, asItStands(agent));
  // The team's members that are no long-term agent of their own.
  const members = [];
  const tombstones = new Set();
  const operations = new Map();
  const held = new Map();
  const calls = [];
  const scripted = [];
  let decisions = 0;

  // Working default (c), not a decision: a record without a choice has the
  // digest it always had, and the member enters the digest only with a
  // choice.
  function digestOf(agent) {
    const tools = chosenTools(agent.tool_overrides.families);
    return sha256(stable({
      name: agent.name, profile: agent.profile, display_name: agent.display_name ?? null,
      ...(agent.model_override ? { model: agent.model_override } : {}),
      ...(agent.presentation_group ? { presentation_group: agent.presentation_group } : {}),
      instructions: agent.instructions, context: agent.context ?? null, labels: agent.labels, peers: agent.peers,
      addressability: agent.addressability, runtime_mode_override: agent.runtime_mode_override ?? null,
      // Written only where the agent has a choice of its own: an agent
      // without one has the digest it always had.
      ...(Object.keys(tools).length ? { tool_overrides: { families: tools } } : {}),
    }));
  }

  function seed(agent) {
    const record = {
      name: agent.name,
      display_name: agent.display_name,
      profile: agent.profile || "worker",
      model_override: agent.model_override,
      spec_revision: agent.spec_revision ?? 1,
      archived: agent.archived === true,
      readiness: agent.readiness || (agent.archived ? "unseated" : "dormant"),
      provenance: agent.provenance,
      open_operations: agent.open_operations || [],
      instructions: agent.instructions || [],
      context: agent.context,
      labels: agent.labels || {},
      presentation_group: agent.presentation_group,
      peers: agent.peers || [],
      // Who reaches it (`addressable` or `internal_only`) and how it runs
      // (`autonomous_host`, `turn_driven`, or nothing: as its profile says).
      addressability: agent.addressability || "addressable",
      runtime_mode_override: agent.runtime_mode_override,
      // Whether the host's configuration lists this name while the agent is
      // served from its record. The gateway writes it only when it is true;
      // a test may set another value to see how it is read.
      roster_listing_superseded: agent.roster_listing_superseded,
      // Scripted only, never written: a change of this agent is refused
      // `owner_read_only`.
      configured: agent.configured === true,
      // Scripted only, never written: the host's configuration places this
      // agent on another host, or binds it to a runtime outside this one.
      // Its row holds no tool choices.
      placed: agent.placed === true,
      // The agent's own tool choices: a family and `enable` or `disable`. A
      // family that is not named follows the profile.
      tool_overrides: { families: chosenTools(agent.tool_overrides && agent.tool_overrides.families) },
      // Scripted only: what the agent's last build mounted and whether it
      // is running (`buildAgent`, `stopAgent`). An agent that was never
      // built has no record of a build: the read says source `none`.
      // [A5] source: source `none` for an agent never built.
      tools_build: { source: "none" },
      // Scripted only: whether the agent can use a family it has, where
      // that is another answer than the lock gives (`setToolUsable`).
      tools_usable: {},
    };
    agents.set(record.name, record);
    return record;
  }

  for (const agent of options.agents || [
    { name: "helper", display_name: "Helper", profile: "worker", configured: true, instructions: ["Help the team."] },
    {
      name: "warden", display_name: "The warden", profile: "worker",
      instructions: ["Guard the records.", "Answer in one paragraph."],
      labels: { team: "records" }, peers: ["helper"],
      provenance: { entered: "created", requester_kind: "agent", requester: "helper", at_ms: 1_762_000_000_000, consent: { form: "allowed" } },
    },
  ]) seed(agent);

  function operationId(requestId) {
    const namespace = crypto.createHash("sha256").update(`${requester.kind}:${requester.id}`).digest("hex").slice(0, 32);
    return `${requester.kind}.${namespace}.${requestId}`;
  }

  function summary(agent) {
    return {
      name: agent.name,
      // The display name is written only where the agent has one.
      ...(agent.display_name ? { display_name: agent.display_name } : {}),
      profile: agent.profile,
      ...(agent.presentation_group ? { presentation_group: agent.presentation_group } : {}),
      spec_digest: digestOf(agent),
      spec_revision: agent.spec_revision,
      archived: agent.archived,
      readiness: agent.readiness,
      ...(agent.provenance ? { provenance: agent.provenance } : {}),
      ...(agent.open_operations.length ? { open_operations: agent.open_operations } : {}),
      // Each is written only when it is not the default: an addressable
      // agent, and one that runs as its profile says, say nothing.
      ...(agent.addressability === "internal_only" ? { addressability: "internal_only" } : {}),
      ...(agent.runtime_mode_override ? { runtime_mode_override: agent.runtime_mode_override } : {}),
      // Written only when the host's configuration also lists the name.
      ...(agent.roster_listing_superseded !== undefined && agent.roster_listing_superseded !== false
        ? { roster_listing_superseded: agent.roster_listing_superseded }
        : {}),
    };
  }

  const ADDRESSABILITY = ["addressable", "internal_only"];
  const RUNTIME_MODES = ["autonomous_host", "turn_driven"];

  // A refusal of a value the wire does not know for one of the two members,
  // at the path `prefix` gives them; null when both are fine.
  function capabilityRefusal(spec, prefix) {
    if (spec.addressability !== undefined && !ADDRESSABILITY.includes(spec.addressability)) {
      return refusal("invalid_request", `${prefix}addressability`, { problem: "malformed" }, "addressability is addressable or internal_only.");
    }
    if (spec.runtime_mode_override !== undefined && !RUNTIME_MODES.includes(spec.runtime_mode_override)) {
      return refusal("invalid_request", `${prefix}runtime_mode_override`, { problem: "malformed" }, "runtime_mode_override is autonomous_host or turn_driven.");
    }
    return null;
  }

  // A schedule as an answer names it: its id, and its name where it has one.
  function namedSchedule(schedule) {
    return { schedule_id: schedule.schedule_id, ...(schedule.name ? { name: schedule.name } : {}) };
  }

  // Have the schedules that target `name` follow a change of it, as the
  // launch's schedule owner does after the change committed, and answer
  // the ones it was done to: an archive pauses the active ones for their
  // target, an unarchive resumes exactly those, a removal ends every one.
  // Asked again it changes nothing where nothing is left to do.
  function followSchedules(name, effect) {
    const all = schedules.get(name) || [];
    const due = all.filter(schedule =>
      effect === "paused" ? schedule.state === "active"
        : effect === "resumed" ? schedule.state === "paused_for_target"
          : true);
    const limit = scheduleFaults.get(name);
    scheduleFaults.delete(name);
    const done = limit === undefined ? due : due.slice(0, limit);
    for (const schedule of done) {
      if (effect === "paused") schedule.state = "paused_for_target";
      else if (effect === "resumed") schedule.state = "active";
    }
    if (effect === "ended") schedules.set(name, all.filter(schedule => !done.includes(schedule)));
    const reported = effect === "ended" ? done : all.filter(schedule =>
      schedule.state === (effect === "paused" ? "paused_for_target" : "active"));
    return {
      effect,
      count: reported.length,
      schedules: reported.map(namedSchedule),
      ...(done.length < due.length ? { incomplete: true } : {}),
    };
  }

  // The schedules a change of `name` would take with it, as they are now,
  // for a plan: an archive and an unarchive would move the ones that are
  // active or paused for their target and leave a pause somebody asked for
  // by name; a removal would end every one. Nothing is changed by asking,
  // and no scripted fault of a pass is used up.
  function plannedSchedules(name, effect) {
    const due = (schedules.get(name) || []).filter(schedule =>
      effect === "ended" || schedule.state === "active" || schedule.state === "paused_for_target");
    return { effect, count: due.length, schedules: due.map(namedSchedule) };
  }

  // Working default (c), not a decision: the member is written only where
  // the agent has a choice, so a reset takes it off the record.
  function record(agent) {
    const tools = chosenTools(agent.tool_overrides.families);
    const model = agent.model_override ?? profiles.find(entry => entry.profile === agent.profile)?.model;
    return {
      ...summary(agent),
      ...(model ? { model } : {}),
      ...(agent.model_override ? { model_override: agent.model_override } : {}),
      instructions: agent.instructions,
      ...(agent.context !== undefined ? { context: agent.context } : {}),
      labels: agent.labels,
      peers: agent.peers,
      // Written only where the agent has a choice of its own.
      ...(Object.keys(tools).length ? { tool_overrides: { families: tools } } : {}),
    };
  }

  // What a profile says of a family: `on`, `off`, or `not_known` for a
  // family the script's profile does not name.
  function presetOf(profile, family) {
    const given = (profileTools.get(profile) || DEFAULT_PROFILE_TOOLS)[family];
    return given === true ? "on" : given === false ? "off" : "not_known";
  }

  // Whether the tool grant gate of `profile` names `family`.
  function gatedBy(profile, family) {
    return (toolGates.get(profile) || new Set()).has(family);
  }

  // The families the team's definition bounds: each is offered to an
  // agent's enable while a profile of the team has its switch on.
  // [A6] source.
  const DEFINITION_BOUNDED = ["shell", "image_generation", "workgraph"];

  // Whether the team's definition offers a family to an agent's enable:
  // the script's set, and for a family the definition bounds also a
  // profile of the team that has it on.
  // [A6] source for the rule; script for the set.
  function definitionOffers(family) {
    if (offeredTools.has(family)) return true;
    return DEFINITION_BOUNDED.includes(family) && profiles.some(entry => presetOf(entry.profile, family) === "on");
  }

  // The profiles whose agents the host gives no memory of their own.
  // [A22] source, document.
  const memoryBound = new Set();

  // Whether an enable of a family is offered to an agent of `profile`:
  // what the definition offers, and for the memory tools not where the
  // host gives the profile's agents no memory of their own.
  // [A6] [A22] source.
  function offeredToAnEnable(profile, family) {
    return !(family === "memory" && memoryBound.has(profile)) && definitionOffers(family);
  }

  // What a build would mount of a family, and what holds whatever the
  // switch says. No member is built without messaging. A family of the
  // profile's grant gate is mounted closed whatever the profile's switch
  // says and whatever the team offers to an enable, unless the agent
  // disables it (a disable takes the family out with its gate). Then the
  // stored switch (an enable of a family the team's definition does not
  // offer is not taken; the host's answer on agent memory is no bound on
  // a build), then the profile's. A family the build is known not to
  // mount, that is offered to no enable of the agent's, says so as its
  // lock: no enable of the agent's mounts it. Where what the build mounts
  // is not known, there is no lock.
  // [A13] [A22] source.
  function resolvedOf(profile, family, override) {
    if (family === "comms") return { state: "on" };
    if (gatedBy(profile, family) && override !== "disable") return { state: "on", lock: "grant_required" };
    const state = override === "enable" && definitionOffers(family) ? "on" : override === "disable" ? "off" : presetOf(profile, family);
    if (state === "off" && !offeredToAnEnable(profile, family)) return { state: "off", lock: "not_offered_by_host" };
    return { state };
  }

  // Whether a switch only restates what a build on the profile runs on
  // already: it is then not stored, and the agent keeps following its
  // profile in that family. A disable of a family the profile's grant gate
  // names restates nothing.
  // [A9] source, document; the rule is the script's short form of the
  // build's.
  function restates(profile, family, choice) {
    const preset = presetOf(profile, family);
    if (choice === "enable") return preset === "on";
    return preset === "off" && !gatedBy(profile, family);
  }

  // Why a switch cannot be stored for a family, as the feature its refusal
  // names; nothing for a switch an agent's record may hold. The read's
  // `switchable` and a write's refusal answer by this one rule.
  // [A1] [A6] source.
  function notSwitchable(profile, family, choice) {
    if (family === "comms") return "tool_family_always_on";
    if (choice !== "enable") return null;
    if (family === "mob" || family === "workgraph") return "tool_family_grants_authority";
    if (!offeredToAnEnable(profile, family)) return "tool_family_not_offered_by_host";
    return gatedBy(profile, family) ? "tool_family_grant_required" : null;
  }

  // The shape of `tool_overrides`. A value that is no JSON object is
  // refused at the member; a member beside the families, or families that
  // are no object, is refused by the request's parser, with no field.
  // [A8] document for the first, stated for the second.
  function parseToolOverrides(value, at) {
    const malformed = (detail, field) => ({ refused: refusal("invalid_request", field, { problem: "malformed" }, detail) });
    if (value === null || typeof value !== "object" || Array.isArray(value)) return malformed("tool_overrides: expected an object.", at);
    for (const key of Object.keys(value)) {
      if (key !== "families") return malformed(`tool_overrides: unknown member ${key}.`);
    }
    const families = value.families === undefined ? {} : value.families;
    if (families === null || typeof families !== "object" || Array.isArray(families)) return malformed("tool_overrides.families: expected an object.");
    return { families };
  }

  // What a request's `tool_overrides` comes to, in the order the gateway
  // judges it. `agent` is the agent the change is for (none on a create),
  // `leaves` the agent as the request leaves it, as the rules select it
  // (its profile is the one the choices are fitted to), `prefix` the path
  // of the member's parent in the request.
  // [A12] source for the family's part, stated for the console's refusal
  // first.
  // The fit of a request's tool choices to the agent they are for, an
  // agent of `profile` once the request is carried out: the member's
  // shape, a placed agent, and a switch a family does not take, each
  // refused at its field; a switch that only restates the profile is left
  // out. The gateway fits the choices before all of the request's later
  // checks.
  // [A12] [A21] source.
  function fitTools(value, agent, profile, prefix) {
    const at = `${prefix}tool_overrides`;
    const parsed = parseToolOverrides(value, at);
    if (parsed.refused) return parsed;
    const written = parsed.families;
    const names = Object.keys(written).sort();
    // [A1] source: an agent its host's configuration places elsewhere holds
    // none; an empty value stores nothing and is not refused.
    if (agent && agent.placed && names.length > 0) {
      return { refused: refusal("unsupported", at, { feature: "tool_overrides_of_a_placed_agent" }) };
    }
    // A switch the family does not take, at the family's field; a switch
    // that only restates the profile is left out. A name that is no family
    // and a value that is no switch are passed over here and refused next.
    // [A12] source: a family written with the value the record holds is
    // no new write where the update does not move the agent: carried as
    // it is, neither judged nor left out.
    const stored = agent && profile === agent.profile ? agent.tool_overrides.families : {};
    const families = {};
    for (const family of names) {
      if (!TOOL_FAMILIES.includes(family) || !TOOL_CHOICES.includes(written[family])) continue;
      if (stored[family] === written[family]) {
        families[family] = written[family];
        continue;
      }
      const feature = notSwitchable(profile, family, written[family]);
      if (feature) return { refused: refusal("unsupported", `${at}.families.${family}`, { feature }) };
      if (!restates(profile, family, written[family])) families[family] = written[family];
    }
    return { written, families };
  }

  // A name that is no family, or a value that is neither enable nor
  // disable (inherit is the absent key), in what a request writes: the
  // refusal at that family's field, or nothing.
  // [A1] source: invalid_request (malformed).
  function unknownSwitch(written, at) {
    for (const family of Object.keys(written).sort()) {
      if (!TOOL_FAMILIES.includes(family) || !TOOL_CHOICES.includes(written[family])) {
        return refusal("invalid_request", `${at}.families.${family}`, { problem: "malformed" });
      }
    }
    return null;
  }

  function judgeTools(value, agent, leaves, prefix) {
    const at = `${prefix}tool_overrides`;
    // [A2] the console's own refusal: it asks only whether the member is
    // there, so it comes before the request is parsed and for any value.
    if (!toolsCaller.can_change) return { gateway: accessDenied(agent ? agent.name : null) };
    const fitted = fitTools(value, agent, leaves.profile, prefix);
    if (fitted.refused) return fitted;
    const { families } = fitted;
    const malformed = unknownSwitch(fitted.written, at);
    if (malformed) return { refused: malformed };
    // [A10] document: the class is judged on a difference from what is
    // stored, after the restated switches are left out.
    const held = agent ? agent.tool_overrides.families : {};
    const changed = TOOL_FAMILIES.filter(family => (held[family] ?? "inherit") !== (families[family] ?? "inherit"));
    // An update whose member comes to what the record holds is no change of
    // tools. A create is read before the profile is: a member that names a
    // family is tool choices of the request whatever the profile gives, so
    // the rules for tool choices are asked of it also where every switch it
    // names only restates the profile (and none is then stored).
    const named = !agent && Object.keys(fitted.written).length > 0;
    if (changed.length === 0 && !named) return { families, rule: "allow", changed, named: false };
    // [A19] source: which agent the class is asked for. A reset leaves the
    // agent holding no choice, and is asked for the agent as it is alone;
    // choices of the update's own are asked for the agent as it is and as
    // the update leaves it (`leaves`), and the strictest answer stands. A
    // new agent is one target.
    const asItIs = agent ? selectedAs(agent.profile, agent.labels) : leaves;
    const asked = Object.keys(families).length === 0 ? [toolsRuleOn(asItIs)] : [toolsRuleOn(asItIs), toolsRuleOn(leaves)];
    // A tools class the host's rules deny, or never ruled on: the refusal
    // of the class, which names no field.
    // [A1] source, document: change_denied for the class, with no field.
    if (asked.some(refusesTools)) return { refused: refusal("change_denied", undefined, { change: "tools" }) };
    return { families, rule: strictest(asked), changed, named: true };
  }

  // A committed change of an agent's tool choices is stored, and nothing
  // else happens: it reaches the agent at its next build, a running agent
  // keeps what it has mounted until then, and the outcome of the change
  // says nothing of tools.
  // [A4] document.
  function commitTools(agent, families) {
    agent.tool_overrides = { families };
  }

  // `meta/identity/tools`: the tool units of an agent, or of a profile
  // alone (New agent, before there is one). With both, the agent as it
  // would stand on that profile.
  // [A11] source, document: the read's top-level members, with the digest
  // and the revision of the agent's row.
  function toolsRead(params) {
    // [A15] document: the read's own refusals, their kinds and their
    // fields.
    const named = typeof params.name === "string" && params.name;
    const agent = named ? agents.get(params.name) : null;
    if (named && !agent) return { error: refusal("identity_unknown", "name") };
    const profile = typeof params.profile === "string" && params.profile ? params.profile : agent && agent.profile;
    if (!profile) return { error: refusal("invalid_request", "name", { problem: "empty" }, "Name an agent, a profile, or both.") };
    if (!profiles.some(entry => entry.profile === profile) && !(agent && agent.profile === profile)) {
      return { error: refusal("profile_unknown", "profile", { profile }) };
    }
    // Whether the caller may change these tools, whatever a change stores:
    // the first standing reason it would be refused for.
    // [A3] source: the order and the kinds. [A16] an agent of the host's
    // configuration is told of its declaration before the host's rules are
    // asked.
    // [A3] source: the class is asked for the agent on the profile the
    // read names, its own where it names none, with the labels it has.
    // [A24] seen, but for a caller who may create no agent (by source):
    // where the console judges by the caller's right, the
    // read says it of the agent it names, as its record stands (also where
    // the read names another profile for it): no right on its tools, or no
    // right to change it at all, is `access_denied`. A read of a profile
    // alone names no agent: the caller may choose a new agent's tools only
    // where the caller may create an agent and is given the tools whatever
    // the agent; the right on a new agent's tools is judged at the create.
    // Last, where the rule for tool choices would have a person decide: a
    // change asked under a right is not held, and the read says so.
    const noRight = agent
      ? !mayManage(agent) || !mayChangeTools(asItStands(agent))
      : !createRight || !(toolsRights === null || givenWhateverTheAgent(toolsRights));
    const toolsRule = toolsRuleOn(selectedAs(profile, agent ? agent.labels : {}));
    const refusedBy = !toolsCaller.can_change ? (toolsCaller.change_refusal || { kind: "access_denied" })
      : noRight ? { kind: "access_denied" }
      : agent && agent.configured ? { kind: "owner_read_only" }
        : agent && agent.placed ? { kind: "unsupported", feature: "tool_overrides_of_a_placed_agent" }
          : refusesTools(toolsRule) ? { kind: "change_denied", change: "tools" }
            : toolsRights !== null && toolsRule === "require_approval" ? { kind: "approval_unavailable" }
              : null;
    const build = agent ? agent.tools_build : null;
    const live = Boolean(build && build.source === "live");
    const units = TOOL_FAMILIES.map((family) => {
      // What is stored is an agent's: a read for a profile alone says none.
      const override = agent ? (agent.tool_overrides.families[family] ?? "inherit") : undefined;
      const resolved = resolvedOf(profile, family, override);
      const has = build && build.built ? build.built[family] === true : undefined;
      // What the agent's member has mounted, and whether it can be used. A
      // read for a profile alone states neither.
      // [A5] source: an agent never built answers not_known from `none`.
      const active = has === undefined ? { state: "not_known", source: build ? build.source : "none" }
        : { state: has ? "on" : "off", source: build.source, ...(build.source === "recorded" ? { as_of_ms: build.as_of_ms } : {}) };
      const scripted = agent ? agent.tools_usable[family] : undefined;
      // [A13] source for a member that is not running (what is off or
      // locked at its next build is not usable, the rest is not known
      // until a build); script for a running one.
      const usable = live && has === true ? (scripted || (resolved.lock ? { state: "no", reason: resolved.lock } : { state: "yes" }))
        : live && has === false ? { state: "no", ...(resolved.lock ? { reason: resolved.lock } : {}) }
          : resolved.state === "off" || resolved.lock ? { state: "no", ...(resolved.lock ? { reason: resolved.lock } : {}) }
            : { state: "not_known" };
      // Which switches a change may store for the family, whoever asks,
      // and why not where one is not taken. Whether this caller may change
      // anything is `can_change`.
      // [A6] source.
      const refusal = notSwitchable(profile, family, "enable") || notSwitchable(profile, family, "disable");
      const switchable = {
        enable: !notSwitchable(profile, family, "enable"),
        disable: !notSwitchable(profile, family, "disable"),
        ...(refusal ? { reason: refusal.replace(/^tool_family_/, "") } : {}),
      };
      return {
        kind: "family",
        id: family,
        preset: presetOf(profile, family),
        ...(override ? { override } : {}),
        resolved,
        ...(agent ? { active, usable } : {}),
        switchable,
        ...(TOOL_GRANTS[family] ? { grants: TOOL_GRANTS[family] } : {}),
        // The family's tools the agent's build has, running or recorded.
        ...(has === true ? { tools: TOOL_NAMES[family] } : {}),
      };
    });
    return {
      result: {
        profile,
        // The agent's row: the digest the record carries and an update
        // names. A change of the tool choices alone moves it.
        ...(agent ? { spec_digest: digestOf(agent), spec_revision: agent.spec_revision } : {}),
        can_change: !refusedBy,
        ...(refusedBy ? { change_refusal: refusedBy } : {}),
        // Stated (the contract of the read's page members, not read in the
        // gateway's source): the host's access configuration lists someone
        // who can add a tool. The script stands for a host that lists an
        // admin; a row that needs a host that lists none, or an answer that
        // does not say, lays that over this answer.
        access_configured: true,
        units,
      },
    };
  }

  // The id of an agent's session, as a gateway's outcome carries it: one
  // id for the agent from its creation on. The console does not read it.
  function sessionIdOf(agent) {
    const hex = sha256(`session of ${agent.name}`).replace(/^sha256:/, "");
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20, 32)}`;
  }

  // One agent of an outcome. An agent that is committed (by a create, by
  // an update, in the read of an operation) carries the id of its session
  // beside its record's digest and revision, as a gateway's does. An agent
  // whose host's preparation is still pending carries none here: no
  // gateway's answer that was compared had one in that state (the member
  // is optional in the gateway's source). What an archive's, an
  // unarchive's and a removal's carry of it was not seen either, and the
  // script gives them none.
  // [A23] seen for a committed agent.
  function outcomeOf(agent, state, extra = {}) {
    const made = state === "committed";
    return {
      name: agent.name,
      state,
      ...(state === "removed" ? {} : { spec_digest: digestOf(agent), spec_revision: agent.spec_revision }),
      ...(made ? { session_id: sessionIdOf(agent) } : {}),
      ...extra,
    };
  }

  // How a new agent came to be: `consent` is `allowed` where a rule let
  // the create through, `decided` where a person decided it (seen for a
  // create held over a label; by source for the others).
  function provenance(consent = "allowed") {
    return {
      entered: "created",
      requester_kind: requester.kind,
      requester: requester.id,
      at_ms: now(),
      consent: { form: consent },
    };
  }

  // The agent a change of one agent names, at the digest it read; a refusal
  // otherwise.
  function target(params) {
    const agent = agents.get(params.name);
    if (!agent) return { refused: refusal("identity_unknown", "name") };
    // An agent its host configures is changed there. A request that
    // carries tool choices is told so only after the family's field
    // refusals and the class.
    // [A16] stated: that order.
    if (agent.configured) {
      const set = params.set || {};
      if (set.tool_overrides != null) {
        const judged = judgeTools(set.tool_overrides, agent, selectedAs(agent.profile, agent.labels), "set.");
        if (judged.refused || judged.gateway) return judged;
      }
      return { refused: refusal("owner_read_only", "name") };
    }
    const current = digestOf(agent);
    if (params.expected_spec_digest !== current) {
      return {
        refused: refusal("stale_spec", "expected_spec_digest", {
          current_digest: current, current_revision: agent.spec_revision,
        }),
      };
    }
    return { agent };
  }

  // What a create comes to, checked before anything is written: a
  // refusal, or what the host's rules give it (`allow` or
  // `require_approval`), the class a plan names, and the write itself.
  function judgeCreate(params) {
    const specs = Array.isArray(params.agents) ? params.agents : [];
    // [A24] seen for the tools right of the agent a create would make;
    // by source for the create's own right and for a create of several
    // agents: a create's own right is asked first; then, where
    // the console judges by the caller's right on an agent's tools, that
    // right for each agent the create would make WITH tool choices, by its
    // name, its profile and its labels, before the family reads the
    // create. One agent the caller has no right on refuses the whole
    // create, and the refusal names no agent. An agent made without tool
    // choices is asked nothing of it.
    if (!createRight) return { gateway: accessDeniedFor(CREATE_ACTION, null) };
    if (toolsRights !== null && specs.some(spec => spec && spec.tool_overrides != null
      && !mayChangeTools({ name: spec.name, profile: spec.profile, labels: spec.labels || {} }))) {
      return { gateway: accessDenied(null) };
    }
    if (specs.length === 0) return { refused: refusal("invalid_request", "agents", { problem: "empty" }, "The request names no agent.") };
    // What the rules give the tool choices the request names, where an
    // agent's member names any family: also one the profile gives already.
    const toolsAsked = [];
    // The tool choices each new agent's row will hold.
    const kept = new Map();
    for (const [index, spec] of specs.entries()) {
      if (typeof spec.name !== "string" || !NAME.test(spec.name)) return { refused: refusal("invalid_name", `agents[${index}].name`) };
      if (tombstones.has(spec.name)) return { refused: refusal("name_taken", `agents[${index}].name`, { by: "removed" }) };
      if (agents.has(spec.name)) return { refused: refusal("name_taken", `agents[${index}].name`, { by: "identity" }) };
      const profile = profiles.find(entry => entry.profile === spec.profile);
      if (!profile) return { refused: refusal("profile_unknown", `agents[${index}].profile`, { profile: spec.profile }) };
      if (profile.verdict === "not_allowed") return { refused: refusal("change_denied", `agents[${index}].profile`, { change: "create" }) };
      const capability = capabilityRefusal(spec, `agents[${index}].`);
      if (capability) return { refused: capability };
      // [A14] stated: a member that is null is no member, and no caller
      // is refused over it.
      if (spec.tool_overrides != null) {
        const judged = judgeTools(spec.tool_overrides, null, selectedAs(spec.profile, spec.labels), `agents[${index}].`);
        if (judged.refused || judged.gateway) return judged;
        if (judged.named) toolsAsked.push(judged.rule);
        // What is stored is what is left once the restated switches are
        // out.
        kept.set(spec.name, judged.families);
      }
      for (const [peerIndex, peer] of (spec.peers || []).entries()) {
        if (!agents.has(peer) && !specs.some(other => other.name === peer)) {
          return { refused: refusal("peer_unknown", `agents[${index}].peers[${peerIndex}]`) };
        }
      }
    }
    // What the rules give the create itself: a person's decision where
    // the profile's verdict says so, or where a rule holds the create of an
    // agent that carries a label it selects by.
    const createRule = specs.some(spec => profiles.find(entry => entry.profile === spec.profile)?.verdict === "needs_decision"
      || createRules.some(entry => authorityOf(spec.labels)[entry.label[0]] === entry.label[1]))
      ? "require_approval" : "allow";
    // The rules for tool choices are the host's own, beside the create's:
    // what they give the choices the request names is answered by itself
    // (`tools_outcome`), and the request gets the stricter of the two. They
    // never change the class a plan names: a create is planned as a create.
    const toolsOutcome = toolsAsked.length ? strictest(toolsAsked) : undefined;
    const given = createRule === "require_approval" || toolsOutcome === "require_approval" ? "require_approval" : "allow";
    // Whose decision it is, for the time it is open: the tools rules' where
    // they alone have a person decide; the create's otherwise, also where
    // both do.
    const toolsDecide = toolsOutcome === "require_approval" && createRule !== "require_approval";
    // [A20] seen: a new agent with a label the rules select by is made only
    // by a person's decision. Where the rules do not hold the request for
    // one, it is refused, for the first such label, with no field. What the
    // rules give a CHANGE of such a label has no part in it.
    if (given !== "require_approval") {
      for (const spec of specs) {
        const key = Object.keys(authorityOf(spec.labels)).sort()[0];
        if (key !== undefined) return { refused: refusal("authority_field_needs_approval", undefined, { key }) };
      }
    }
    // [A24] seen where the rule for tool choices would hold the create;
    // by source where the profile's own rule would, and for which agent
    // of several is named: a create that names tool choices, asked under the
    // caller's right, is not held. Where the rules would have a person
    // decide it, for the create itself or for its tool choices, it is
    // refused at the first agent that names some, and nothing is held.
    const rightAskedAt = specs.findIndex(spec => spec && spec.tool_overrides != null);
    if (toolsRights !== null && given === "require_approval" && rightAskedAt !== -1) {
      return { refused: refusal("approval_unavailable", `agents[${rightAskedAt}].tool_overrides`, {}, NOT_HELD_UNDER_A_RIGHT) };
    }
    const commit = (preparation, consent) => specs.map((spec) => {
      const agent = seed({
        name: spec.name, display_name: spec.display_name, profile: spec.profile,
        model_override: spec.model,
        instructions: spec.instructions || [], context: spec.context, labels: spec.labels || {},
        presentation_group: spec.presentation_group,
        peers: spec.peers || [], provenance: provenance(consent),
        addressability: spec.addressability, runtime_mode_override: spec.runtime_mode_override,
        tool_overrides: kept.has(spec.name) ? { families: kept.get(spec.name) } : undefined,
        readiness: preparation ? "preparation_pending" : "dormant",
      });
      // A first message that did not start leaves the seat owed; the script
      // says so with a first message that begins with "owed:".
      const owed = typeof spec.first_message === "string" && spec.first_message.startsWith("owed:");
      if (owed) agent.readiness = "unseated";
      return outcomeOf(agent, preparation ? "pending_preparation" : "committed", { seat: owed ? "owed" : "seated" });
    });
    return {
      rule: given,
      change: "create",
      ...(toolsOutcome ? { toolsOutcome } : {}),
      timeoutMs: toolsDecide ? DECISION_MS : CREATE_DECISION_MS,
      preparation: given !== "require_approval" && specs.some(spec => spec.labels && spec.labels.preparation === "host"),
      commit,
    };
  }

  function create(params) {
    const judged = judgeCreate(params);
    if (judged.refused || judged.gateway) return judged;
    // An agent a person's decision made says so in its record.
    // [A20] seen for a create held over a label; by source for every
    // other create a person decided (a held change is committed under the
    // decision's consent, whatever held it).
    // The decision is open as long as one of whichever decided is: the
    // create's, or the tools rules' where they alone hold the request.
    if (judged.rule === "require_approval") {
      return { hold: () => ({ agents: judged.commit(false, "decided") }), timeoutMs: judged.timeoutMs };
    }
    if (judged.preparation) return { preparation: judged.commit(true, "allowed") };
    return { agents: judged.commit(false, "allowed") };
  }

  // What the host's rules give a change of an agent's profile, checked
  // before anything is written: a refusal, or what the rules give it
  // (`allow`, or `require_approval`). The rules of a profile change are
  // their own, not a create's: the script's answer per profile, `allow`
  // where it has none.
  function judgeUpdate(params) {
    const set = params.set || {};
    // [A24] seen: an update's own right is asked first. A caller the
    // access rules do not let change the agent at all is refused for that,
    // with tool choices or without.
    const namedAgent = agents.get(params.name);
    if (namedAgent && !mayManage(namedAgent)) return { gateway: accessDeniedFor(MANAGE_ACTION, namedAgent.name) };
    // [A2] [A12] the console's own refusal of the caller comes first, on
    // the request as it was written: before the agent is looked up.
    if (set.tool_overrides != null && !toolsCaller.can_change) {
      return { gateway: accessDenied(typeof params.name === "string" ? params.name : null) };
    }
    // [A24] seen for a member the family would take; by source that it
    // stands before the family's own refusals of a request: where the
    // console judges by the caller's right on
    // the agent, an update that carries the member needs the right on the
    // agent it names, as it stands, before the family reads the request:
    // whatever the member holds, and before a record that changed since.
    if (set.tool_overrides != null && namedAgent && !mayChangeTools(asItStands(namedAgent))) {
      return { gateway: accessDenied(namedAgent.name) };
    }
    // [A21] source: what the request says wrongly of its own labels is
    // read before the choices are fitted, and the choices are fitted
    // before all of the request's later checks: a record that changed
    // since, a profile or a peer the team does not have. An agent its
    // host configures is answered by its own order [A16].
    const named = agents.get(params.name);
    if (named && !named.configured) {
      for (const key of set.labels_remove || []) {
        if (set.labels && Object.hasOwn(set.labels, key)) {
          return { refused: refusal("invalid_request", "set.labels_remove", { problem: "conflicting" }, "A label is both set and removed.") };
        }
      }
      if (set.tool_overrides != null) {
        const fitted = fitTools(set.tool_overrides, named, set.profile !== undefined ? set.profile : named.profile, "set.");
        if (fitted.refused) return fitted;
      }
    }
    const found = target(params);
    if (found.refused || found.gateway) return found;
    // [A21] source: a name that is no family, or a value that is no
    // switch, is answered once the record is known to be the one the
    // request was made on, and before a profile the team does not have.
    if (set.tool_overrides != null) {
      const written = parseToolOverrides(set.tool_overrides, "set.tool_overrides");
      const malformed = written.refused ? null : unknownSwitch(written.families, "set.tool_overrides");
      if (malformed) return { refused: malformed };
    }
    if (set.profile !== undefined && !profiles.some(entry => entry.profile === set.profile)) {
      return { refused: refusal("profile_unknown", "set.profile", { profile: set.profile }) };
    }
    const rule = set.profile !== undefined ? profileChanges.get(set.profile) || "allow" : "allow";
    const capability = capabilityRefusal(set, "set.");
    if (capability) return { refused: capability };
    // Who reaches an agent and how it runs are a change class of their
    // own, under the script's rule for it.
    const capabilityRule = set.addressability !== undefined || set.runtime_mode_override !== undefined ? capabilityChange : "allow";
    for (const [index, peer] of (params.peers_add || []).entries()) {
      if (!agents.has(peer)) return { refused: refusal("peer_unknown", `peers_add[${index}]`) };
    }
    // The agent as the update leaves it, as the rules select it: on the
    // profile it is moved to, with the labels the update leaves it.
    // [A20] source: the labels after the update are the ones it has, less
    // the ones taken off, with the ones set.
    const labelsAfter = { ...found.agent.labels, ...(set.labels || {}) };
    for (const key of set.labels_remove || []) delete labelsAfter[key];
    const leaves = selectedAs(set.profile !== undefined ? set.profile : found.agent.profile, labelsAfter);
    const moves = leaves.profile !== found.agent.profile;
    const relabels = stable(leaves.labels) !== stable(authorityOf(found.agent.labels));
    // [A2] source: a caller the console takes no tool choices from cannot
    // carry one. A request that names the member was refused above, so
    // what is left is an update that names none and would carry the ones
    // the record holds. Asked once the request's own faults are answered,
    // and before the host's rules.
    if (!toolsCaller.can_change && (moves || relabels) && Object.keys(found.agent.tool_overrides.families).length > 0) {
      return { gateway: accessDenied(found.agent.name) };
    }
    // [A24] seen for a change of labels of an agent that stores choices;
    // by source for a move and for a reset beside one: where the console
    // judges by the caller's right on
    // the agent, an update that names tool choices, or carries the stored
    // ones (a move, or a change of the labels the rules select by), is
    // asked that right for the agent as its record stands AND as the
    // update leaves it: on the profile it is moved to, with every label it
    // then has. A caller can neither change the tools of an agent it has no
    // right on, nor cause a set to stand on one. An update that leaves the
    // agent no choice of its own (a reset) leaves no set to stand: it is
    // asked for the agent as it is alone. Asked here, once the request's
    // own faults are answered and before the host's rules. (The script
    // reads "no choice left" off the member as it is written: it does not
    // first drop a switch that only restates the profile.)
    // So is ANY change of the labels of an agent whose record stores
    // choices, whichever labels they are: a right is given by any label,
    // and an update neither leaves a set standing where its caller has no
    // right, nor takes an agent the caller has no right on out from under
    // a rule. (The host's rules for tool choices are asked of a move and of
    // a change of the labels they select by only, as before.)
    const namesTools = set.tool_overrides != null;
    const stores = Object.keys(found.agent.tool_overrides.families).length > 0;
    const carriesStored = (moves || relabels) && stores;
    const namesLabels = Object.keys(set.labels || {}).length > 0 || (set.labels_remove || []).length > 0;
    const relabelsAHolder = namesLabels && stores;
    // The member the right is asked at: the one that names tool choices;
    // or the move; or the member the change of labels was sent in.
    let rightAskedAt = null;
    if (toolsRights !== null && (namesTools || carriesStored || relabelsAHolder)) {
      const left = namesTools ? chosenTools(set.tool_overrides && set.tool_overrides.families) : found.agent.tool_overrides.families;
      const targets = Object.keys(left).length === 0
        ? [asItStands(found.agent)]
        : [asItStands(found.agent), { name: found.agent.name, profile: leaves.profile, labels: labelsAfter }];
      if (!targets.every(mayChangeTools)) return { gateway: accessDenied(found.agent.name) };
      rightAskedAt = namesTools ? "set.tool_overrides"
        : moves ? "set.profile"
          : Object.keys(set.labels || {}).length === 0 ? "set.labels_remove" : "set.labels";
    }
    // An agent's tool choices are a change class of their own: the member
    // replaces the stored value whole, and is judged on what it changes.
    let tools;
    // [A14] stated: a member that is null is no member.
    if (set.tool_overrides != null) {
      // The choices are fitted to the profile the same request moves the
      // agent to.
      // [A18] source, document: an update's tool choices are fitted to the
      // profile the agent is of after the update.
      // [A19] source: which agent the class is asked for.
      const judged = judgeTools(set.tool_overrides, found.agent, leaves, "set.");
      if (judged.refused || judged.gateway) return judged;
      // The class is judged on a difference from what is stored. A member
      // that comes to what the record holds is no tools change. Alone, it
      // leaves an update that changes nothing, which is refused as any
      // empty update is.
      // [A10] document.
      if (judged.changed.length > 0) {
        tools = { families: judged.families, rule: judged.rule };
      } else if (Object.keys(set).length === 1 && !(params.peers_add || []).length && !(params.peers_remove || []).length) {
        // [A23] seen: the kind's one sentence.
        return { refused: refusal("invalid_request", "set", { problem: "empty" }) };
      }
    }
    // [A18] [A20] source: a move, or a change of the labels the rules
    // select by, that changes nothing of the tool choices (it names none,
    // or names the ones the record holds), of an agent whose record holds
    // some, carries them: it is also a change of tools, asked for the
    // agent as the update leaves it alone. The stored choices themselves
    // are kept by an update that is made. An update that names the profile
    // the agent is of already is no move.
    const carries = (moves || relabels) && !tools && Object.keys(found.agent.tool_overrides.families).length > 0;
    const carriedRule = carries ? toolsRuleOn(leaves) : "allow";
    // [A21] source: where the host never ruled on tool choices, a set the
    // update carries is refused as soon as its class is reached, whatever
    // the rules give the move.
    if (carriedRule === "unruled") return { refused: refusal("change_denied", undefined, { change: "tools" }) };
    // [A20] source, seen: a change of the labels the rules select by is a
    // change of a class of its own. A rule holds it for a person or denies
    // it; where no rule names the class, what the host's rules give a
    // change no rule names decides: refused where they deny it, admitted
    // where they allow it. Its class is asked after tool choices the
    // update names and before the move.
    const labelRule = relabels ? (authorityChange === "unruled" ? changeDefault : authorityChange) : "allow";
    if (labelRule === "deny") return { refused: refusal("change_denied", undefined, { change: "authority" }) };
    // [A21] source: the host's rule for the move itself is asked after
    // its rules for tool choices the update names (refused above), and
    // before a rule that denies a set the update only carries. The
    // refusal of a class names no field.
    if (rule === "deny") return { refused: refusal("change_denied", undefined, { change: "profile" }) };
    if (carriedRule === "deny") return { refused: refusal("change_denied", undefined, { change: "tools" }) };
    // What the rules give the update is the strictest answer of its classes
    // and of the tools rules, where it changes or carries tool choices. The
    // class a plan names is the first of the classes that got their
    // strictest answer, in the order they are asked in: the agent's text
    // and its other labels, who reaches it and how it runs, its peers, the
    // labels the rules select by, the move.
    const describes = set.display_name !== undefined || set.instructions !== undefined || set.context !== undefined
      || set.presentation_group !== undefined || set.clear_presentation_group === true
      || Object.keys(set.labels || {}).some(key => !authorityLabels.has(key))
      || (set.labels_remove || []).some(key => !authorityLabels.has(key));
    // The classes the update touches, in the order they are asked in. Tool
    // choices are not among them: the host's rules for them are their own,
    // answered by themselves beside the classes.
    const classes = [
      ...(describes ? [["descriptive", "allow"]] : []),
      ...(set.addressability !== undefined || set.runtime_mode_override !== undefined ? [["capability", capabilityRule]] : []),
      ...((params.peers_add || []).length || (params.peers_remove || []).length ? [["peers", "allow"]] : []),
      ...(relabels ? [["authority", labelRule]] : []),
      ...(set.profile !== undefined ? [["profile", rule]] : []),
    ];
    // What the tools rules give the choices the update names, or the stored
    // ones it carries; undefined where the update has no tools in it.
    const toolsAnswer = tools ? tools.rule : carries ? carriedRule : undefined;
    const classGiven = classes.some(([, answer]) => answer === "require_approval") ? "require_approval" : "allow";
    // The update gets the stricter of the two.
    const given = classGiven === "require_approval" || toolsAnswer === "require_approval" ? "require_approval" : "allow";
    // The class a plan names: of an update of tool choices alone, tool
    // choices; of any other, the first of its classes that got their
    // strictest answer, exactly as the same update without tools would be
    // named. The tools rules never change it.
    const decidedBy = classes.length === 0
      ? (toolsAnswer !== undefined ? "tools" : "descriptive")
      : (classes.find(([, answer]) => answer === classGiven) || ["descriptive"])[0];
    // What the tools rules gave by themselves, said beside the class of an
    // update that touches a class and changes or carries tool choices.
    const toolsOutcome = classes.length > 0 ? toolsAnswer : undefined;
    // [A20] seen: a label the rules select by is SET only by a person's
    // decision. An update that changes those labels and leaves the agent
    // carrying one, which the rules do not hold for a person, is refused
    // for the first such label, with no field. An update that takes the
    // last one off leaves none to set, and is not refused so.
    if (relabels && given !== "require_approval") {
      const key = Object.keys(leaves.labels).sort()[0];
      if (key !== undefined) return { refused: refusal("authority_field_needs_approval", undefined, { key }) };
    }
    // A profile whose agents the host prepares before their first use
    // takes no agent that was not prepared for it: the move is refused
    // when it is asked, and its plan answers the same.
    // [A21] source: last of all, once nothing else refuses the update,
    // and before anything is held for a person's decision.
    if (rule === "prepared") {
      return {
        refused: refusal("unsupported", "set.profile", { feature: "move_into_prepared_profile" },
          "An agent is not moved into a profile its host prepares: the host prepares an agent of that profile before its first use, and this agent was not. Create the agent in that profile instead. Nothing was changed."),
      };
    }
    // [A24] seen at set.tool_overrides; by source at the move and the
    // labels, and where another class than tool choices holds the request:
    // a change of tools asked under the caller's right is
    // not held. Where the rules would have a person decide the request,
    // for whichever of its classes, it is refused at the member the right
    // was asked at, and nothing is held or written.
    if (rightAskedAt !== null && given === "require_approval") {
      return { refused: refusal("approval_unavailable", rightAskedAt, {}, NOT_HELD_UNDER_A_RIGHT) };
    }
    return { agent: found.agent, rule: given, change: decidedBy, ...(toolsOutcome ? { toolsOutcome } : {}), ...(tools ? { tools } : {}) };
  }

  function update(params) {
    const judged = judgeUpdate(params);
    if (judged.refused || judged.gateway) return judged;
    const agent = judged.agent;
    const set = params.set || {};
    const apply = () => {
      const before = stable(agent.instructions);
      if (set.display_name !== undefined) agent.display_name = set.display_name;
      if (set.instructions !== undefined) agent.instructions = set.instructions;
      if (set.context !== undefined) agent.context = set.context;
      if (set.presentation_group !== undefined) agent.presentation_group = set.presentation_group;
      if (set.clear_presentation_group === true) delete agent.presentation_group;
      if (set.labels !== undefined) agent.labels = { ...agent.labels, ...set.labels };
      for (const key of set.labels_remove || []) delete agent.labels[key];
      if (set.profile !== undefined) agent.profile = set.profile;
      if (set.addressability !== undefined) agent.addressability = set.addressability;
      if (set.runtime_mode_override !== undefined) agent.runtime_mode_override = set.runtime_mode_override;
      agent.peers = [...agent.peers.filter(peer => !(params.peers_remove || []).includes(peer)), ...(params.peers_add || []).filter(peer => !agent.peers.includes(peer))];
      agent.spec_revision += 1;
      // What became of an instructions change: the script's answer for this
      // agent, the next run by default, `unchanged` for the same text.
      const instructions = set.instructions === undefined
        ? undefined
        : before === stable(agent.instructions)
          ? { kind: "unchanged" }
          : (agent.instruction_outcome || { kind: "applies_at_next_run" });
      // The tool choices, where the update changed them: stored, and the
      // outcome says nothing of them.
      if (judged.tools) commitTools(agent, judged.tools.families);
      return [outcomeOf(agent, "committed", { ...(instructions ? { instructions } : {}) })];
    };
    if (judged.rule !== "require_approval") return { agents: apply() };
    // A held update is carried out when a person approves it, and a
    // gateway judges its tool choices again then: a switch that a family
    // no longer takes ends the approved change refused, and nothing of it
    // is written.
    // [A17] seen for an enable of a family the team stopped offering;
    // nothing else is judged again here.
    const carryOut = () => {
      if (set.tool_overrides != null) {
        const fitted = fitTools(set.tool_overrides, agent, set.profile !== undefined ? set.profile : agent.profile, "set.");
        if (fitted.refused) return { refused: fitted.refused };
      }
      return { agents: apply() };
    };
    return { hold: carryOut, about: agent };
  }

  // What a change of a whole agent does to the schedules that target it.
  const SCHEDULE_EFFECTS = { archive: "paused", unarchive: "resumed", remove: "ended" };

  // `meta/identity/plan`: the outcome a change would get. Nothing is held
  // and nothing is written. The script plans a create, an update, and an
  // archive, an unarchive and a removal, whose plan also says which
  // schedules the change would take with it, on a family that is given
  // them. It plans no adoption.
  function plan(params) {
    const { change: planned, request_id: requestId, ...body } = params;
    if (typeof requestId !== "string" || !requestId) {
      return { error: refusal("invalid_request", "request_id", { problem: "empty" },
        "A change names its operation: send a request_id, and the same one again to read the change's result.") };
    }
    if (Object.hasOwn(SCHEDULE_EFFECTS, planned)) {
      // Judged as the change would be, at the digest it names.
      const found = target(body);
      if (found.refused) return { error: found.refused };
      if (planned === "unarchive" && !found.agent.archived) return { error: refusal("not_archived", "name") };
      const rendering = `${planned[0].toUpperCase()}${planned.slice(1)} ${found.agent.name}`;
      return {
        result: {
          outcome: "allow",
          change: planned,
          timeout_ms: DECISION_MS,
          request_digest: sha256(stable(body)),
          subject_digest: sha256(rendering),
          rendering,
          ...(givesSchedules ? { schedules: plannedSchedules(found.agent.name, SCHEDULE_EFFECTS[planned]) } : {}),
        },
      };
    }
    // The plan of a create answers what the create would get: the same
    // refusal, or what the rules give it, its class (a create), what the
    // rules for tool choices give where it names some, and the time a
    // decision of whichever decided is open.
    if (planned === "create") {
      const judged = judgeCreate(body);
      if (judged.gateway) return { gateway: judged.gateway };
      if (judged.refused) return { error: judged.refused };
      const rendering = `Create ${(body.agents || []).map(spec => spec.name).join(", ")}`;
      return {
        result: {
          outcome: judged.rule,
          change: judged.change,
          // What the tools rules give by themselves, where the create names
          // tool choices.
          ...(judged.toolsOutcome ? { tools_outcome: judged.toolsOutcome } : {}),
          ...(judged.rule === "require_approval" ? { approver_id: "owner" } : {}),
          timeout_ms: judged.timeoutMs,
          request_digest: sha256(stable(body)),
          subject_digest: sha256(rendering),
          rendering,
        },
      };
    }
    if (planned !== "update") {
      return { error: refusal("invalid_request", "change", { problem: "malformed" },
        "Name the change to plan: change is create, update, archive, unarchive, remove or adopt, beside that change's own params.") };
    }
    const judged = judgeUpdate(body);
    if (judged.gateway) return { gateway: judged.gateway };
    if (judged.refused) return { error: judged.refused };
    // Script: a title. A gateway's rendering is the whole text of the
    // request as a person who decides it is shown it.
    const rendering = `Update ${judged.agent.name}`;
    return {
      result: {
        outcome: judged.rule,
        // The class the plan names: tool choices for an update of them
        // alone, else the first of the update's classes that got their
        // strictest answer.
        change: judged.change,
        // What the tools rules give by themselves, where the update touches
        // a class and changes or carries tool choices.
        ...(judged.toolsOutcome ? { tools_outcome: judged.toolsOutcome } : {}),
        ...(judged.rule === "require_approval" ? { approver_id: "owner" } : {}),
        timeout_ms: DECISION_MS,
        request_digest: sha256(stable(body)),
        subject_digest: sha256(rendering),
        rendering,
        // [A23] seen: the plan of an update of an agent the host's
        // configuration still lists says so, as the agent's record does.
        ...(judged.agent.roster_listing_superseded === true ? { roster_listing_superseded: true } : {}),
      },
    };
  }

  function whole(params, change) {
    const found = target(params);
    if (found.refused) return found;
    const agent = found.agent;
    // A schedule report belongs to this attempt.
    const followed = () => (givesSchedules ? { schedules: followSchedules(agent.name, SCHEDULE_EFFECTS[change]) } : {});
    if (change === "archive") {
      agent.archived = true;
      agent.readiness = "unseated";
      return { agents: [outcomeOf(agent, "archived", followed())] };
    }
    if (change === "unarchive") {
      if (!agent.archived) return { refused: refusal("not_archived", "name") };
      agent.archived = false;
      agent.readiness = "dormant";
      return { agents: [outcomeOf(agent, "restored", followed())] };
    }
    agents.delete(agent.name);
    tombstones.add(agent.name);
    for (const other of agents.values()) other.peers = other.peers.filter(peer => peer !== agent.name);
    return { agents: [outcomeOf(agent, "removed", followed())] };
  }

  // The stored identity receipt carries no schedule observations.
  function replayOf(outcome) {
    if (!Array.isArray(outcome.agents)) return outcome;
    return { ...outcome, agents: outcome.agents.map(({ schedules: _schedules, ...agent }) => agent) };
  }

  function change(method, params) {
    const { request_id: requestId, ...body } = params;
    if (typeof requestId !== "string" || !requestId) {
      return { error: refusal("invalid_request", "request_id", { problem: "empty" },
        "A change names its operation: send a request_id, and the same one again to read the change's result.") };
    }
    const id = operationId(requestId);
    const fingerprint = stable({ method, body });
    const known = operations.get(id);
    if (known) {
      // [A17] seen: a gateway judges a request that is sent again as a new
      // request before it compares it with the one it holds. A held update
      // whose tool choices a family no longer takes is so answered that
      // family's refusal, while its operation still waits.
      const waits = held.get(id);
      if (waits && waits.about && method === "meta/identity/update" && body.set && body.set.tool_overrides != null) {
        const fitted = fitTools(body.set.tool_overrides, waits.about, body.set.profile !== undefined ? body.set.profile : waits.about.profile, "set.");
        if (fitted.refused) return { error: fitted.refused };
      }
      if (known.fingerprint !== fingerprint) return { error: refusal("operation_reused", "request_id") };
      // Apply the schedule follow only while the change still stands.
      const effect = SCHEDULE_EFFECTS[method.slice("meta/identity/".length)];
      const current = agents.get(body.name);
      const stands = effect === "paused" ? current?.archived
        : effect === "resumed" ? current && !current.archived
          : effect === "ended" && !current;
      if (givesSchedules && stands && known.outcome.outcome === "done") {
        const result = {
          ...known.outcome,
          agents: known.outcome.agents.map(agent => agent.name === body.name
            ? { ...agent, schedules: followSchedules(body.name, effect) } : agent),
        };
        return { result, replayed: true };
      }
      return { result: known.outcome, replayed: true };
    }
    const done = method === "meta/identity/create" ? create(body)
      : method === "meta/identity/update" ? update(body)
        : whole(body, method.slice("meta/identity/".length));
    if (done.gateway) return { gateway: done.gateway };
    if (done.refused) return { error: done.refused };
    let outcome;
    if (done.hold) {
      decisions += 1;
      const decisionId = `decision-${decisions}`;
      // [A23] seen: how long a decision is open, where the host's rules
      // name no time of their own: four hours for an update, a day for a
      // new agent.
      const deadlineMs = now() + (done.timeoutMs ?? DECISION_MS);
      outcome = { outcome: "pending_decision", operation_id: id, decision_id: decisionId, deadline_ms: deadlineMs };
      held.set(id, { decisionId, deadlineMs, kind: `identity.${method.slice("meta/identity/".length)}`, commit: done.hold, about: done.about });
      // [A23] seen: while a change of an agent waits, the agent's record
      // names its operation.
      if (done.about) done.about.open_operations = [...done.about.open_operations, id];
    } else if (done.preparation) {
      outcome = { outcome: "pending_preparation", operation_id: id, agents: done.preparation };
    } else {
      outcome = { outcome: "done", operation_id: id, agents: done.agents };
    }
    operations.set(id, { fingerprint, outcome: replayOf(outcome) });
    return { result: outcome };
  }

  function operationOf(params) {
    if (typeof params.request_id === "string" && params.operation_id === undefined) return operationId(params.request_id);
    if (typeof params.operation_id === "string" && params.request_id === undefined) return params.operation_id;
    return null;
  }

  // A held change that waits no longer: its agent's record stops naming
  // its operation.
  function closeOperation(decision, id) {
    if (decision.about) decision.about.open_operations = decision.about.open_operations.filter(open => open !== id);
  }

  // The held changes nobody decided before their deadline end there: the
  // read of such an operation answers the closed decision, expired. The
  // clock is the one the script is given, read whenever the script is
  // asked anything; no timer runs.
  // [A17] seen.
  function expire() {
    for (const [id, decision] of held) {
      if (now() < decision.deadlineMs) continue;
      held.delete(id);
      closeOperation(decision, id);
      operations.get(id).outcome = closedDecision("expired");
    }
  }

  // A page of a read: one stable order that `after` continues. The order is
  // the one the agents came to exist in, not name order, as the gateway's
  // own order is none a caller can compute.
  function page(entries, after, key) {
    const rest = after ? entries.slice(entries.findIndex(entry => entry[key] === after) + 1) : entries;
    const size = options.pageSize || 100;
    const shown = rest.slice(0, size);
    return { shown, next: rest.length > size ? shown[shown.length - 1][key] : undefined };
  }

  function answer(method, params) {
    switch (method) {
      case "meta/identity/create":
      case "meta/identity/update":
      case "meta/identity/archive":
      case "meta/identity/unarchive":
      case "meta/identity/remove":
        return change(method, params);
      case "meta/identity/withdraw": {
        const id = operationOf(params);
        const decision = id && held.get(id);
        if (!decision) return { error: refusal("decision_not_found") };
        held.delete(id);
        closeOperation(decision, id);
        // [A17] seen: the read of the operation then answers the closed
        // decision, withdrawn.
        operations.get(id).outcome = closedDecision("withdrawn");
        return { result: { operation_id: id, decision_id: decision.decisionId } };
      }
      case "meta/identity/operation": {
        const id = operationOf(params);
        if (!id) return { error: refusal("invalid_request", "request_id", { problem: "conflicting" }, "Name the operation by request_id or by operation_id.") };
        const known = operations.get(id);
        return { result: known ? known.outcome : { outcome: "unknown", operation_id: id } };
      }
      case "meta/identity/get": {
        const agent = agents.get(params.name);
        return agent ? { result: record(agent) } : { error: refusal("identity_unknown", "name") };
      }
      case "meta/identity/list": {
        const listed = [...agents.values()]
          .filter(agent => params.include_archived === true || !agent.archived)
          .filter(agent => !params.profile || agent.profile === params.profile)
          .map(summary);
        const { shown, next } = page(listed, params.after, "name");
        return { result: { agents: shown, ...(next ? { next } : {}) } };
      }
      case "meta/identity/directory": {
        const peers = [...agents.values()]
          .filter(agent => !agent.archived)
          .map(agent => ({
            name: agent.name,
            ...(agent.display_name ? { display_name: agent.display_name } : {}),
            profile: agent.profile,
            ...(peerVerdicts.get(agent.name) || { verdict: "allowed" }),
          }));
        const { shown, next } = page(peers, params.after, "name");
        return { result: { requester: directoryRequester, profiles: params.after ? [] : profiles, peers: shown, ...(next ? { next } : {}) } };
      }
      case "meta/identity/plan":
        return plan(params);
      case "meta/identity/tools":
        return toolsRead(params);
      default:
        return null;
    }
  }

  return {
    IDENTITY_REFUSED_CODE,
    /** The code of the gateway's own refusal of a caller who may not make
     * a call (access denied): no refusal of the family. */
    ACCESS_DENIED_CODE,
    flags,
    calls,
    agents,
    /** The methods this family serves, as `meta/capabilities` lists them. */
    methods: [
      "meta/identity/create", "meta/identity/update", "meta/identity/archive", "meta/identity/unarchive",
      "meta/identity/remove", "meta/identity/withdraw", "meta/identity/operation", "meta/identity/get",
      "meta/identity/list", "meta/identity/directory", "meta/identity/plan", "meta/identity/tools",
    ],
    /** The tool families of the mob, in the order the read lists them. */
    TOOL_FAMILIES,
    seed,
    /**
     * A member of the team that is no long-term agent of its own (a side
     * chat of an agent, a helper an agent started): a roster row, and no
     * record in the family. `row` gives its `identity`, `label` and what
     * marks it (`side_chat_of`, or `labels.spawned_by`). Its two
     * affordances are false; a row that names `affordances` gives its own
     * (`undefined` for a row that carries none).
     */
    seedMember(row) {
      members.push({
        agent_id: row.identity,
        member_id: row.identity,
        kind: "identity",
        role: "worker",
        state: "active",
        addressable: true,
        affordances: { can_send_message: true, can_change_identity: false, can_remove_identity: false },
        ...row,
      });
    },
    /** Set one agent's two affordances as the experience read carries them. */
    setAffordances(name, value) { affordances.set(name, value); },
    /** What the host's rules give a change of an agent's profile to
     * `profile`: `allow`, `require_approval` or `deny`; `prepared` for a
     * profile whose agents the host prepares, which takes no move. */
    setProfileChange(profile, rule) { profileChanges.set(profile, rule); },
    /** What the directory says of naming `name` as a peer: `{verdict,
     * reason?, lines?}`. */
    setPeerVerdict(name, verdict) { peerVerdicts.set(name, verdict); },
    /** What the host's rules give a change of who reaches an agent or of
     * how it runs: `allow` or `require_approval`. */
    setCapabilityChange(rule) { capabilityChange = rule; },
    /**
     * The schedules that target `name`: `[{schedule_id, name?, state?}]`,
     * state `active` (the default), `paused_by_name` or
     * `paused_for_target`. Giving any makes this a family that is given
     * its launch's schedules. Each attempt at an archive, an unarchive
     * and a removal then says what became of them.
     */
    setSchedules(name, list) {
      givesSchedules = true;
      schedules.set(name, list.map(schedule => ({ state: "active", ...schedule })));
    },
    /** The schedules that target `name`, as they stand. */
    schedulesOf(name) { return (schedules.get(name) || []).map(schedule => ({ ...schedule })); },
    /** The next pass over the schedules of `name` changes `count` of them
     * and then cannot read one: it answers `incomplete`. */
    failSchedulesAfter(name, count) { scheduleFaults.set(name, count); },
    /** What `profile` gives per tool family: `{family: true | false}`; a
     * family that is not named reads `not_known`. The shared profile: no
     * change of an agent writes it. */
    setProfileTools(profile, tools) { profileTools.set(profile, { ...tools }); },
    /** What `profile` gives per tool family, as it stands. */
    profileToolsOf(profile) { return { ...(profileTools.get(profile) || DEFAULT_PROFILE_TOOLS) }; },
    /** The families the tool grant gate of `profile` names: its agents
     * mount them closed until a grant opens them, whatever its switch
     * says, and no agent enables one for itself. */
    setToolGate(profile, families) { toolGates.set(profile, new Set(families)); },
    /** The tool families the team's definition offers to an agent's
     * enable. A family it bounds (the shell, image generation, shared work
     * items) is offered also while a profile of the team has it on. [A6] */
    setToolsOffered(families) { offeredTools = new Set(families); },
    /** What the host's rules give a change of an agent's tool choices:
     * `allow`, `require_approval` or `deny`; or `unruled` where the host
     * never ruled on them (no rule names the class: refused like a denial,
     * and as soon as the class is reached). With `{profile}`, the rule
     * for the agents of that profile; with `{label: [key, value]}`, the
     * rule for the agents that carry that label (a key the rules select
     * by: setAuthorityLabels); without either, the rule for every agent
     * that no such rule selects. A rule named again replaces the one
     * before. [A19] [A20] */
    setToolsChange(rule, { profile, label } = {}) {
      if (profile === undefined && label === undefined) {
        toolsChange = rule;
        return;
      }
      // "unruled" is the absence of any rule that names the class: it is
      // said of every agent, and a rule that selects some agents is a rule.
      if (rule === "unruled") throw new Error("a rule that selects agents is a rule: \"unruled\" is set for every agent");
      const same = entry => entry.profile === profile && stable(entry.label ?? null) === stable(label ?? null);
      const at = toolsRules.findIndex(same);
      if (at >= 0) toolsRules[at].rule = rule;
      else toolsRules.push({ profile, label, rule });
    },
    /** Whether the host gives the agents of `profile` no memory of their
     * own: an enable of the memory tools is then not taken for one. [A22] */
    setMemoryBound(profile, bound = true) {
      if (bound) memoryBound.add(profile);
      else memoryBound.delete(profile);
    },
    /** The label keys the host's rules select an agent by. [A20] */
    setAuthorityLabels(keys) { authorityLabels = new Set(keys); },
    /** What the host's rules give a person's change of a label they select
     * by (one set, set to another value, or taken off): `require_approval`
     * (a rule has a person decide it), `deny` (a rule denies it), or
     * `unruled`, the script's state where it is told nothing: no rule
     * names the class, and what the host's rules give a change no rule
     * names decides (setChangeDefault). No other answer: a gateway does
     * not start with a rule that would let such a change through without a
     * person. [A20] */
    setAuthorityChange(rule) {
      if (rule !== "deny" && rule !== "require_approval" && rule !== "unruled") {
        throw new Error("a change of a label the rules select by is denied or held for a person by a rule, or no rule names it: a gateway does not start with a rule that lets it through without a person");
      }
      authorityChange = rule;
    },
    /** What the host's rules give a change that no rule of theirs names:
     * `deny` (the script's answer where it is told nothing, and a host's
     * where it sets no other) or `allow`. The script reads it for the
     * class of a label's change alone: under `allow`, a label the rules
     * select by that is taken off is made at once, and one that is set is
     * refused, since only a person's decision sets one. The script has
     * these two answers and no other. [A20] */
    setChangeDefault(outcome) {
      if (outcome !== "deny" && outcome !== "allow") throw new Error("the script's answer for a change no rule names is deny or allow");
      changeDefault = outcome;
    },
    /** What the host's rules give a person's CREATE of an agent that
     * carries the label `[key, value]` (a key the rules select by):
     * `require_approval`, a rule that has a person decide it, or `allow`,
     * no such rule. Without one, a new agent with such a label is refused:
     * only a person's decision makes it. [A20] */
    setCreateChange(rule, { label }) {
      const at = createRules.findIndex(entry => stable(entry.label) === stable(label));
      if (at >= 0) createRules.splice(at, 1);
      if (rule === "require_approval") createRules.push({ label });
      else if (rule !== "allow") throw new Error("a create is held for a person (require_approval) or not (allow)");
    },
    /** What the console lets the caller do with tool choices:
     * `{can_change, change_refusal?}`. A caller it does not let is told so
     * in the read (`change_refusal`, `access_denied` where the script
     * names none) and is refused a write that carries the member, whatever
     * its value. WHO such a caller is is the gateway's and its host's
     * access rules: in the first build of the gateway only the
     * administrators of the access configuration set tool choices, which
     * is a limit of that build and not the rule. [A2] */
    setToolsCaller(caller) {
      toolsCaller = { can_change: true, ...caller };
      toolsRights = null;
    },
    /** The agents whose tools the console's access rules give the caller,
     * on a console that judges a change of tools by that right: rules that
     * each select agents by `agent` (a name), `profile`, `label` (`[key,
     * value]`), or several of them, which must all hold; the rules add up,
     * and no rule gives no agent's. `{every: true}` is a rule that selects
     * none and gives every agent's; `deny: true` beside a selector takes
     * the agents it selects from what the others give. The read then says per agent whether
     * the caller may change its tools, and a change is refused by the
     * right on the agent it is about. It replaces what setToolsCaller
     * said, and setToolsCaller replaces it. [A24] seen in part: the note
     * at the head says which answers. */
    setToolsRight(rules) {
      toolsRights = rightsOf(rules);
      toolsCaller = { can_change: true };
    },
    /** The agents the access rules let the caller change at all (an
     * update's own right), by the same kind of rules; every agent where
     * the script is told nothing. [A24] seen for a caller who may only
     * view. */
    setManageRight(rules) { manageRights = rightsOf(rules); },
    /** Whether the access rules let the caller create an agent. [A24] by
     * source: no gateway was asked by a caller who may create no agent. */
    setCreateRight(may = true) { createRight = may; },
    /** Whether the host's configuration places `name`'s agent on another
     * host, or binds it to a runtime outside this one. */
    setAgentPlaced(name, placed = true) { agents.get(name).placed = placed; },
    /** Build `name`'s agent now: it mounts what its record and its profile
     * resolve to, and is running (`live`, the default) or stopped after
     * the build. */
    buildAgent(name, { live = true } = {}) {
      const agent = agents.get(name);
      const built = {};
      for (const family of TOOL_FAMILIES) {
        built[family] = resolvedOf(agent.profile, family, agent.tool_overrides.families[family] ?? "inherit").state === "on";
      }
      agent.tools_build = { source: live ? "live" : "recorded", as_of_ms: now(), built };
    },
    /** Stop `name`'s agent: what it had is its last build's record. */
    stopAgent(name) { Object.assign(agents.get(name).tools_build, { source: "recorded" }); },
    /** Whether `name`'s running agent can use `family`: `{state, reason?}`,
     * or nothing to answer as the lock says again. */
    setToolUsable(name, family, usable) {
      if (usable) agents.get(name).tools_usable[family] = usable;
      else delete agents.get(name).tools_usable[family];
    },
    /** What became of the next instructions change of `name`. */
    setInstructionOutcome(name, outcome) { agents.get(name).instruction_outcome = outcome; },
    /**
     * Script the next call of `method`: `{refuse: {kind, field?, detail?,
     * ...}}` answers that refusal and writes nothing, `{fail: "after"}`
     * carries the call out and then loses the answer, `{fail: "before"}`
     * loses the call.
     */
    scriptNext(method, script) { scripted.push({ method, script }); },
    /** Decide a held change as a person would: approved, it is carried
     * out, and it commits or ends refused there; not approved, it ends
     * rejected. A decision that ended (it was decided, withdrawn, or
     * nobody decided it before its deadline) is none to decide.
     * [A17] seen: a gateway judges an approved change of tools again when
     * it carries it out, and one it then refuses ends
     * `{outcome: refused, kind: decision_closed, state: execution_refused}`
     * with nothing written; a rejected one ends in the state `rejected`. */
    decide(decisionId, approve = true) {
      expire();
      for (const [id, decision] of held) {
        if (decision.decisionId !== decisionId) continue;
        held.delete(id);
        closeOperation(decision, id);
        const known = operations.get(id);
        if (!approve) {
          known.outcome = closedDecision("rejected");
          return true;
        }
        const carried = decision.commit();
        known.outcome = carried.refused
          ? closedDecision("execution_refused", `The approved change was refused when it was carried out (${carried.refused.kind}).`)
          : { outcome: "done", operation_id: id, agents: carried.agents };
        return true;
      }
      return false;
    },
    /**
     * The held changes as `meta/decisions/list` answers them to their
     * requester: a status row each (where the decision stands, never what
     * it holds).
     */
    decisionStatuses() {
      expire();
      return [...held.values()].map(decision => ({
        decision_id: decision.decisionId,
        kind: decision.kind,
        phase: "open",
        deadline_at_ms: decision.deadlineMs,
      }));
    },
    /**
     * One call, as the console RPC answers it: `{result}`, `{error: {code,
     * message, data}}`, `{lost: true}` for a scripted transport loss, or
     * null for a method outside the family.
     */
    handle(method, params = {}) {
      if (!method.startsWith("meta/identity/")) return null;
      // The console transport names its caller on every command; the
      // gateway takes that member out before the strict parse.
      const { expected_caller_scope: _scope, ...own } = params;
      calls.push({ method, params: own });
      expire();
      const index = scripted.findIndex(entry => entry.method === method);
      const script = index >= 0 ? scripted.splice(index, 1)[0].script : null;
      if (script?.fail === "before") return { lost: true };
      // Another answer of the gateway than the family's own refusal (access
      // denied, a read-only console, a candidate launch): given whole.
      if (script?.error) return { error: script.error };
      if (script?.refuse) {
        const { kind, field, detail, ...members } = script.refuse;
        const data = refusal(kind, field, members, detail);
        return { error: { code: IDENTITY_REFUSED_CODE, message: data.detail, data } };
      }
      const answered = answer(method, own);
      if (!answered) return null;
      if (script?.fail === "after") return { lost: true };
      if (answered.gateway) return { error: answered.gateway };
      if (answered.error) return { error: { code: IDENTITY_REFUSED_CODE, message: answered.error.detail, data: answered.error } };
      return { result: answered.result };
    },
    /**
     * The roster rows of the family's agents with a member (not archived),
     * and of the team's other members (`seedMember`).
     *
     * The two affordances are true only for an agent whose record the team
     * keeps at run time: false for an agent the host's configuration
     * declares, and for a member that is no long-term agent of its own (a
     * side chat, a helper). The script can say otherwise per agent
     * (`setAffordances`), so a row can turn one input off, or on.
     */
    experienceAgents() {
      // An archived agent has no member, and neither has one that still
      // waits for its host's preparation: the roster has no row for them.
      const own = [...agents.values()].filter(agent => !agent.archived && agent.readiness !== "preparation_pending").map((agent) => {
        const scripted = affordances.get(agent.name) || {};
        const offered = !agent.configured;
        return {
          agent_id: agent.name,
          member_id: agent.name,
          identity: agent.name,
          label: agent.display_name || agent.name,
          kind: "identity",
          profile: agent.profile,
          role: agent.profile,
          ...(agent.presentation_group ? { presentation_group: agent.presentation_group } : {}),
          state: "active",
          addressable: true,
          affordances: {
            can_send_message: true,
            can_change_identity: scripted.can_change_identity ?? offered,
            can_remove_identity: scripted.can_remove_identity ?? offered,
          },
        };
      });
      return [...own, ...members];
    },
    /** The section the experience read carries: each flag as scripted. */
    experienceSection() {
      return {
        available: flags.available,
        can_create: flags.can_create,
        can_change: flags.can_change,
        can_remove: flags.can_remove,
      };
    },
  };
}

module.exports = { createScriptedIdentityFamily, IDENTITY_REFUSED_CODE, ACCESS_DENIED_CODE, TOOL_FAMILIES };
