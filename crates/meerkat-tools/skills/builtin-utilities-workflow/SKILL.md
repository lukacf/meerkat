---
name: builtin-utilities-workflow
description: How to use Meerkat built-in utility tools safely and productively
requires_capabilities: [builtins]
---

# Builtin Utilities Workflow

Use builtin utility tools for local, concrete actions that support the current
turn. They are not a durable planning system by themselves.

## Operating Rules

- Use `datetime` when relative dates, local time, deadlines, or schedule inputs
  need grounding.
- Use `no_action` when something woke you (a peer's message, a schedule, a
  work item), you have looked at it, and the right thing is to do nothing.
  Give the one reason that fits: `nothing_to_do`, `already_done`,
  `not_addressed_to_me`, `waiting_on_another` or `superseded`. The call ends
  your turn at once and you are not asked again, so put anything you want on
  record in the same reply. Do not answer in prose instead: a caller can read
  the declared reason as typed data, and cannot read it out of prose. Do not
  call it when you did act or still owe an answer. A prompt a person or a
  caller sent you is owed an answer: answer it in prose, also when the answer
  is that nothing needs doing. If the call's answer says
  `"recorded": false`, the turn has not ended: its `refusal` says why (the
  turn is suspended for an external result, the run owes an answer in a
  required form, the turn answers a prompt a person or a caller sent, or the
  call was not made in a round of a turn), so go on accordingly.
- Use `apply_patch` for intentional source edits and keep patches scoped.
- `apply_patch` and `blob_save_file` never write the engine's own directory
  (`.rkat/` at the project root or in any directory under it) or the other
  files the host keeps its state and configuration in: such a call returns
  `invalid_arguments`, and a patch that names one such path applies none of
  its operations. `blob_load_file` and `view_image` do not read those paths
  either and answer `invalid_arguments` the same way. Do not retry it through
  another path. Engine configuration
  (MCP servers, hooks, skills, auth profiles) is changed by the operator
  with the `rkat` CLI or by editing the files, not by an agent's file tools.
- Use `view_image` when the user references a local image or when visual
  verification matters.
- Use `generate_image` only when the runtime exposes image generation and the
  task genuinely asks for new or edited imagery.
- Use `blob_load_file` to import a project file into the realm blob store,
  `blob_save_file` to write a blob into the project, and `blob_inspect` to read
  blob metadata/content. Do not use blob tools as a replacement for normal
  text inspection.
- Use `tool_catalog_search` and `tool_catalog_load` when deferred tool entries
  exist and the current visible tool list is not enough. Search reads the
  catalog; load requests visibility at the next admitted tool boundary and can
  be refused by session filters or missing scope authority.

## Boundaries

- Builtin task tools are private/local task tracking; WorkGraph is the shared
  durable commitment graph.
- Shell has separate operational safety guidance in `shell-patterns`.
- Some utility tools are model, store, profile, or runtime conditional. If a
  tool is not visible, do not assume the underlying capability exists.
- Read-only tool policy admits only tools explicitly classified read-only.
  Shell, patching, image generation, blob writes, and undeclared tools remain
  unavailable under that policy.
- A host can gate tools behind time-bounded grants. A gated tool stays hidden
  until a grant opens it, and a call the gate refuses returns `policy_denied`
  with the code `tool_grant_required`, `tool_grant_expired`,
  `tool_grant_revoked`, or `tool_grant_unavailable`. Do not retry such a call:
  the tool needs a grant from the host first.
