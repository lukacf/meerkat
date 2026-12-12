---
name: Task Workflow
description: How to use builtin task tools for private lightweight work tracking
requires_capabilities: [builtins]
---

# Task Workflow

Use builtin task tools for lightweight project work tracking. A configured
store may persist them, but they remain scratch structure: they are not a
claim-safe shared record of work.

## Operating Rules

- Use `task_create` for planning, checklists, or local project tasks that do
  not need realm-wide claims, evidence, or cross-agent readiness.
- Use clear imperative subjects and descriptions with acceptance criteria.
- Read an exact task with `task_get`, and use `task_update` to move it to
  `in_progress` when you start and `completed` only when it is actually done.
- Use `task_list` after completing a task to find the next local item.
- Keep dependencies simple. Builtin tasks do not coordinate multiple agents
  and are not shared truth that survives compaction or restarts; do not rely
  on them for that.

## What Builtin Tasks Are Not

- Builtin tasks: lightweight project task lists and simple progress tracking;
  no claims, leases, revisions, or evidence authority.
- A peer message, a prompt, or a task-list projection does not authorize a
  shared claim or prove that shared work completed.
- Builtin tasks are not time-based wakeups or recurrence, and not recalled
  knowledge: they hold live local task state only.
