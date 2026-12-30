//! The pinned text of the identity tools: each tool's name, description and
//! argument schema (pretty JSON), exactly as a model reads them.
//!
//! This is product text. A change here is a deliberate change of what an
//! agent is told: `every_identity_tool_text_is_pinned` prints the new pins
//! when run with `UPDATE_IDENTITY_TOOL_GOLDENS=1`.

pub const PINS: &[(&str, &str, &str)] = &[
    (
        "identity_create",
        r#"Create one or more long-term agents in your mob.

A long-term agent is a durable, named member of the mob: it keeps its own conversation and memory across restarts, is addressed by its name, and is the same kind of agent as one the host configured. You are recorded as who asked for it. You do not own it, it does not report to you, and it is not limited to your tools. For a helper that does one task and is discarded, use the worker tools (delegate, fork_off, mob_spawn_member) instead.

Each agent takes a unique `name` and a `profile` of the mob, which gives its model, tools and skills. Call identity_directory first: it lists the profiles you may use and the agents you may name as peers. Optional: `display_name`; `presentation_group` for Console display; `instructions`, its standing brief; `context`, descriptive data about it; `labels`; `peers`, its explicit peers; `first_message`.

`peers`: List your own name to request a direct connection. The agents of one call may name each other. An empty list does not guarantee isolation: applicable profile and orchestrator rules can add peers.

`first_message` runs once, as the new agent's first turn: a kickoff with no requester. It is not a message from you: the agent has nothing to reply to, and reaches you only if you are one of its peers. That turn has the same tools as any other turn of the agent. Write it as the agent's opening task. A create with a first message answers once the new agent's session exists; the first run continues after the answer. Without it the agent is created dormant: nothing runs until something is delivered to it. In a governed realm an agent is created without a first message: a create that gives one is refused, and the agent's first input comes through the host's own ingress.

All agents of one call (1 to 256) are created together or not at all. The host's rules decide what happens, and the result's `outcome` says which:
- `done`: created. `agents` lists each agent's `name`, `spec_digest` and `spec_revision`. `seat: "owed"` on an agent means its first message has not started: the agent exists, and it is seated and its first message runs at its next delivery.
- `pending_decision`: a person must decide (`decision_id`, `deadline_ms`). Nothing is created yet. Do not repeat the call with new arguments: that is a new request. If you are a long-term agent yourself, a notice reaches you when it is decided; in every case the identical call with the same `request_id` returns the current state.
- `pending_preparation`: created, and at least one agent (its `state` is `pending_preparation`) waits for the host to prepare it. Until the host settles that, the agent has no member, takes no message and runs nothing; its first message runs once when it is settled. No tool settles it, and nothing you send speeds it up: identity_list and identity_get read it as `readiness: "preparation_pending"`, and the identical call with the same `request_id` returns where it stands.
- `refused`: nothing was created. `kind` names why, `field` the argument it concerns, `detail` what to send instead. Repeat the same call later only when `retryable` is true.

Pass `request_id` when you may need to ask again: the same id with the same arguments returns the same state and never creates twice, and the same id with other arguments is refused `operation_reused`. Without it, only a retry of this same tool call is recognized as the same request.

A name that was removed is never available again (`name_taken`)."#,
        r#"{
  "additionalProperties": false,
  "properties": {
    "agents": {
      "description": "The agents to create, 1 to 256: all of them are created together, or none is.",
      "items": {
        "additionalProperties": false,
        "properties": {
          "context": {
            "description": "Descriptive data about the agent, any JSON value. It describes the agent and is never authority."
          },
          "display_name": {
            "description": "The name people see for it. It can be changed later; the name cannot.",
            "type": "string"
          },
          "first_message": {
            "description": "Runs once as the agent's first turn: a kickoff with no requester, not a message from you. A create with a first message answers once the new agent's session exists; the first run continues after the answer. Leave it out to create the agent dormant. In a governed realm an agent is created without a first message: a create that gives one is refused, and the agent's first input comes through the host's own ingress.",
            "type": "string"
          },
          "instructions": {
            "description": "The agent's standing brief: who it is and what it is for. One string per section; most agents need one.",
            "items": {
              "type": "string"
            },
            "type": "array"
          },
          "labels": {
            "additionalProperties": {
              "type": "string"
            },
            "description": "Labels, key to value. The host reserves some keys and refuses them.",
            "type": "object"
          },
          "name": {
            "description": "The agent's name: unique in the mob, how it is addressed, never changed, and never available again once the agent is removed.",
            "type": "string"
          },
          "peers": {
            "description": "Explicit peers by name, in this mob or in this call. Applicable profile and orchestrator rules can add peers.",
            "items": {
              "type": "string"
            },
            "type": "array"
          },
          "presentation_group": {
            "description": "Optional Console section. Leaves all labels unchanged.",
            "type": "string"
          },
          "profile": {
            "description": "One of the mob's profiles. It gives the agent's model, tools and skills. identity_directory lists the profiles you may use.",
            "type": "string"
          }
        },
        "required": [
          "name",
          "profile"
        ],
        "type": "object"
      },
      "maxItems": 256,
      "minItems": 1,
      "type": "array"
    },
    "request_id": {
      "description": "Your own id for this request. The same id with the same arguments returns the same state and never creates twice.",
      "type": "string"
    }
  },
  "required": [
    "agents"
  ],
  "type": "object"
}"#,
    ),
    (
        "identity_update",
        r"Change a long-term agent of your mob: its display name, instructions, context, labels, profile or peers.

Send `expected_spec_digest`: the agent's `spec_digest` from identity_list, or from the last result that named it. If the agent changed meanwhile you get `stale_spec` with `current_digest`: read the agent again, then decide whether your change still applies. A `name` that no agent holds, and an agent you are not shown (one private to a person), both answer `identity_unknown`.

`set` names what changes; a member you leave out stays as it is. `instructions` and `context` are replaced whole. `labels` sets each key you give and keeps the others; `labels_remove` removes keys. A label the host reserves stays as it is: an update that would give it another value or remove it is refused `reserved_key` (at `set.labels` or `set.labels_remove`). `profile` moves the agent to that profile's model, tools and skills on the same conversation. The move seats the agent again on that conversation; an agent that created mobs goes on listing and managing them when its new profile has the mob tools. A move into a profile whose agents the host prepares is refused `unsupported` at `set.profile`: create the agent in that profile instead. `peers_add` and `peers_remove` change who it can message.

An instructions change is in the agent's record at once. It reaches the agent at its next run, or later when the result says so; a run that starts within moments of the change may still use the earlier instructions; earlier instructions are never rewritten. The result says what became of it in `agents[0].instructions.kind`: `applies_at_next_run`; `applies_at_next_session` with a `reason` (the change does not reach the agent as it runs now, and applies when it next starts a new conversation); `unchanged`.

You cannot change yourself (`self_change_refused`). An agent that the host's configuration declares is changed there, not here (`owner_read_only`).

The result's `outcome` is `done`, `pending_decision` or `refused`, and `request_id` works, as for identity_create. An update of an agent that waits for its host's preparation changes its record only: the agent still waits.",
        r#"{
  "additionalProperties": false,
  "properties": {
    "expected_spec_digest": {
      "description": "The agent's `spec_digest` as you last read it (identity_list, or the last result that named the agent). A changed agent answers `stale_spec` with `current_digest`.",
      "type": "string"
    },
    "name": {
      "description": "The agent to change.",
      "type": "string"
    },
    "peers_add": {
      "description": "Agents it can message from now on, by name.",
      "items": {
        "type": "string"
      },
      "type": "array"
    },
    "peers_remove": {
      "description": "Agents it can no longer message, by name.",
      "items": {
        "type": "string"
      },
      "type": "array"
    },
    "request_id": {
      "description": "Your own id for this request. The same id with the same arguments returns the same state and never changes twice.",
      "type": "string"
    },
    "set": {
      "additionalProperties": false,
      "description": "What changes. A member you leave out stays as it is.",
      "properties": {
        "clear_presentation_group": {
          "description": "Clear the Console section. Omit presentation_group when clearing it.",
          "type": "boolean"
        },
        "context": {
          "description": "Descriptive data about the agent, replaced whole. Any JSON value."
        },
        "display_name": {
          "description": "The name people see for it.",
          "type": "string"
        },
        "instructions": {
          "description": "The standing brief, replaced whole. One string per section; most agents need one. It reaches the agent at its next run, or later when the result says so; a run that starts within moments of the change may still use the earlier instructions; earlier instructions are never rewritten.",
          "items": {
            "type": "string"
          },
          "type": "array"
        },
        "labels": {
          "additionalProperties": {
            "type": "string"
          },
          "description": "Labels to set: each key takes its value, and the agent's other labels stay. A key the host reserves is refused `reserved_key` unless you send the value the agent has.",
          "type": "object"
        },
        "labels_remove": {
          "description": "Label keys to remove. A key the host reserves is not removed: the update is refused `reserved_key`.",
          "items": {
            "type": "string"
          },
          "type": "array"
        },
        "presentation_group": {
          "description": "Console section. Leaves all labels unchanged.",
          "type": "string"
        },
        "profile": {
          "description": "Another profile of the mob: the agent moves to its model, tools and skills on the same conversation.",
          "type": "string"
        }
      },
      "type": "object"
    }
  },
  "required": [
    "name",
    "expected_spec_digest"
  ],
  "type": "object"
}"#,
    ),
    (
        "identity_archive",
        r"Stop a long-term agent and keep it. Its name, record, conversation and memory stay, and the agent's last conversation is harvested as for any agent that leaves; it has no running member, messages to it are refused, and identity_unarchive brings it back on the same conversation. Use this when the agent may be needed later; identity_remove is for good.

An agent that still owns mobs it created is not archived: the result is `refused` with `kind` `owns_mobs` and `count`, how many mobs it owns, and nothing is changed. An archive would remove those mobs. A mob the host has kept is not counted, and it stays. Ask that agent to destroy its mobs (its mob_destroy tool) and call identity_archive again, or leave the agent as it is.

The schedules that target the agent follow it: an archive pauses its active schedules (`effect` is `paused`, `count` is how many are paused for it), and identity_unarchive resumes exactly those. Each `done` answer that checks schedules reports that attempt in `agents[0].schedules`: `effect` and `count` (how many), never which schedules they are. `incomplete: true` there means one could not be read or changed yet: the identical call with the same `request_id` follows the rest. Where the host connects no schedules to these changes, none is changed and the answer has no `schedules`.

Send the agent's `name` and `expected_spec_digest` (its `spec_digest` from identity_list; a changed agent answers `stale_spec` with `current_digest`). A `name` that no agent holds, and an agent you are not shown (one private to a person), both answer `identity_unknown`. You cannot archive yourself (`self_change_refused`). An agent that the host's configuration declares is changed there, not here (`owner_read_only`).

The result's `outcome` is `done` (the agent's `state` is `archiving` while its member stops, then `archived`), `pending_decision` or `refused`, and `request_id` works, as for identity_create.",
        r#"{
  "additionalProperties": false,
  "properties": {
    "expected_spec_digest": {
      "description": "The agent's `spec_digest` as you last read it (identity_list). A changed agent answers `stale_spec` with `current_digest`.",
      "type": "string"
    },
    "name": {
      "description": "The agent to archive.",
      "type": "string"
    },
    "request_id": {
      "description": "Your own id for this request. The same id with the same arguments returns the same state and never archives twice.",
      "type": "string"
    }
  },
  "required": [
    "name",
    "expected_spec_digest"
  ],
  "type": "object"
}"#,
    ),
    (
        "identity_unarchive",
        r"Bring an archived long-term agent back. It returns on the conversation it had, with its name, memory and current instructions, and takes messages again.

The schedules its archive paused are resumed (`effect` is `resumed`, `count` is how many of its schedules are active after the call); a schedule somebody paused by name stays paused. Each `done` answer that checks schedules reports that attempt in `agents[0].schedules`: `effect` and `count` (how many), never which schedules they are. `incomplete: true` there means one could not be read or changed yet: the identical call with the same `request_id` follows the rest. Where the host connects no schedules to these changes, none is changed and the answer has no `schedules`.

Send the agent's `name` and `expected_spec_digest` (its `spec_digest` from identity_list with `include_archived: true`). An agent that is not archived answers `not_archived`. A `name` that no agent holds, and an agent you are not shown (one private to a person), both answer `identity_unknown`. You cannot unarchive yourself (`self_change_refused`). An agent that the host's configuration declares is changed there, not here (`owner_read_only`).

The result's `outcome` is `done` (the agent's `state` is `restored`), `pending_decision` or `refused`, and `request_id` works, as for identity_create.",
        r#"{
  "additionalProperties": false,
  "properties": {
    "expected_spec_digest": {
      "description": "The agent's `spec_digest` as you last read it (identity_list with `include_archived`). A changed agent answers `stale_spec` with `current_digest`.",
      "type": "string"
    },
    "name": {
      "description": "The archived agent to bring back.",
      "type": "string"
    },
    "request_id": {
      "description": "Your own id for this request. The same id with the same arguments returns the same state and never unarchives twice.",
      "type": "string"
    }
  },
  "required": [
    "name",
    "expected_spec_digest"
  ],
  "type": "object"
}"#,
    ),
    (
        "identity_remove",
        r"Remove a long-term agent for good. Its member stops, its peer links end, and its name can never be used again, by anyone. Its conversation and memory are kept, and nothing can reach them; the agent's last conversation is harvested as for any agent that leaves. This cannot be undone: use identity_archive when the agent may be needed later.

An agent that still owns mobs it created is not removed: the result is `refused` with `kind` `owns_mobs` and `count`, how many mobs it owns, and nothing is changed. A removal would remove those mobs. A mob the host has kept is not counted, and it stays. Ask that agent to destroy its mobs (its mob_destroy tool) and call identity_remove again, or leave the agent as it is.

Every schedule that targets the agent is ended (`effect` is `ended`, `count` is how many). Each `done` answer that checks schedules reports that attempt in `agents[0].schedules`: `effect` and `count` (how many), never which schedules they are. `incomplete: true` there means one could not be read or changed yet: the identical call with the same `request_id` follows the rest. Where the host connects no schedules to these changes, none is changed and the answer has no `schedules`.

Send the agent's `name` and `expected_spec_digest` (its `spec_digest` from identity_list; a changed agent answers `stale_spec` with `current_digest`). A `name` that no agent holds, and an agent you are not shown (one private to a person), both answer `identity_unknown`. You cannot remove yourself (`self_change_refused`). An agent that the host's configuration declares is changed there, not here (`owner_read_only`).

The result's `outcome` is `done` (the agent's `state` is `retiring` while its member stops, then `removed`), `pending_decision` or `refused`, and `request_id` works, as for identity_create.",
        r#"{
  "additionalProperties": false,
  "properties": {
    "expected_spec_digest": {
      "description": "The agent's `spec_digest` as you last read it (identity_list). A changed agent answers `stale_spec` with `current_digest`.",
      "type": "string"
    },
    "name": {
      "description": "The agent to remove for good.",
      "type": "string"
    },
    "request_id": {
      "description": "Your own id for this request. The same id with the same arguments returns the same state and never removes twice.",
      "type": "string"
    }
  },
  "required": [
    "name",
    "expected_spec_digest"
  ],
  "type": "object"
}"#,
    ),
    (
        "identity_list",
        r"List the long-term agents of your mob: every agent that is not private to a person, of any profile, whoever asked for it and however it came to exist. An agent of a profile you may not create agents of is listed too: `identity_directory` says what you may create and name. Read only: it never wakes an agent and loads nothing.

Each entry of `agents` has `name`, `display_name`, optional `presentation_group`, `profile`, `spec_digest` (what a change sends as `expected_spec_digest`), `spec_revision`, `archived` and `readiness`. `readiness` is `dormant` (nothing is loaded; its next delivery wakes it), `live`, `broken`, `preparation_pending` (it waits for its host to prepare it: no member, no message taken, nothing runs until the host settles that; no tool of yours does), `retiring` or `unseated` (archived, or its seat is owed). An entry also has `addressability` when the agent is `internal_only` (who reaches it; an addressable agent says nothing) and `runtime_mode_override` (`autonomous_host` or `turn_driven`) when the agent's record names how it runs instead of its profile. `addressability` and `runtime_mode_override` are read back only: the host sets them, and identity_create and identity_update do not take them.

`profile` narrows the list to one profile; `include_archived` adds archived agents; when the result has `next`, pass it as `after` to read on.",
        r#"{
  "additionalProperties": false,
  "properties": {
    "after": {
      "description": "The previous page's `next`, to read on.",
      "type": "string"
    },
    "include_archived": {
      "description": "Also list archived agents. Default false.",
      "type": "boolean"
    },
    "profile": {
      "description": "Only agents of this profile.",
      "type": "string"
    }
  },
  "type": "object"
}"#,
    ),
    (
        "identity_get",
        r#"Read one long-term agent of your mob by name: what identity_list says of it (`name`, `display_name`, optional `presentation_group`, `profile`, `spec_digest`, `spec_revision`, `archived`, `readiness`, and `addressability` and `runtime_mode_override` when the agent has them) and the rest of what a create or an update sets: its `instructions`, `context`, `labels` and `peers` (the peers its changes listed, among the agents you are shown). An archived agent is read too, and so is your own record. An agent that waits for its host's preparation reads `readiness: "preparation_pending"`: it takes no message until the host settles that. Read only: it never wakes an agent and loads nothing.

You are not shown who asked for the agent, when, or under which consent. A `name` that no agent holds, and an agent you are not shown (one private to a person), both answer `identity_unknown`. `addressability` and `runtime_mode_override` are read back only: the host sets them, and identity_create and identity_update do not take them.

A change of the agent sends its `spec_digest` as `expected_spec_digest`."#,
        r#"{
  "additionalProperties": false,
  "properties": {
    "name": {
      "description": "The agent to read.",
      "type": "string"
    }
  },
  "required": [
    "name"
  ],
  "type": "object"
}"#,
    ),
    (
        "identity_directory",
        r"See what you may name before you create or change a long-term agent: `profiles`, the profiles of your mob, each with whether you may create an agent of it, and `peers`, the agents of your mob that are neither archived nor private to a person, each with whether you may list it as a peer. Read only: it never wakes an agent and loads nothing.

Every entry has a `verdict`: `allowed`; `needs_decision` (a person decides a request that names it, and `lines` is what they are shown); `not_allowed`. A profile's `verdict` is the most generous one the host's rules give a create of any agent of it; the create itself is judged by the name you give it. A peer that is not allowed has a `reason` when the host's rule gives one. A refused profile's `cause` explains the answer for an unlisted name without authority labels: `no_rule` (the default denies it), `rule_denies` (a rule denies it) or `approval_unavailable` (the rules need a person they cannot name). `requester.kind` is how the host's rules read you: `agent`.

`query` keeps the entries whose name or display name contains the text; when the result has `next`, pass it as `after` to read on.",
        r#"{
  "additionalProperties": false,
  "properties": {
    "after": {
      "description": "The previous page's `next`, to read on.",
      "type": "string"
    },
    "query": {
      "description": "Only entries whose name or display name contains this text.",
      "type": "string"
    }
  },
  "type": "object"
}"#,
    ),
];
