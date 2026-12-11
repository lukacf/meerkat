---
name: meerkat-team-provisioning
description: Plan, apply and verify a Meta team or roster change using native identity and hosted-mob operations. Use for shared or dedicated teams, Console groups, profile/model choices, tools, peers and standing instructions. Not for starting agent work.
---

# Provision or update a Meta team

Start with the developer's authorized host connection, target mob ID and desired end state. A roster change is not a request to run the agents. Do not send a first message, warm a member, create a schedule or run a test turn to prove the configuration worked.

## 1. Read and show the difference before writing

- Choose **shared mob** for a group of agents in an existing mob. A Console group is presentation, not an access boundary. Choose **dedicated mob** only if the developer wants a separate mob. List existing mobs first. For a new dedicated mob, show the proposed ID and definition; `meta/mobs/create` actually creates and starts it. There is no single dry-run transaction for creating the mob and its agents. Do not fall back to the default mob if the named mob is not served.
- Read `meta/capabilities` for the target. Page through `meta/identity/list` and `directory`; read each visible target with `get` and its choices with `tools`. Keep the mob ID, name, `spec_digest`, `spec_revision`, current profile, peer names, labels and complete instruction list. For existing sessions also record the binding and whether work is active. Unknown or inaccessible is not absent: stop on ambiguous ownership. A host-declared identity is normally changed in the roster source, not silently adopted.
- Show **current → desired** for each managed field: membership, Console group label and grouping selector, profile and its configured model, tool additions/hand-backs, peers to add/remove, and the full replacement instruction list. Leave unmanaged fields alone. For a proposed profile move, read `identity/tools` for the name on the proposed profile. A profile supplies the model: an arbitrary per-agent model string is not an identity-update field. A tool selection does not grant runtime permission and cannot take away a tool supplied by the profile.
- For a create or update, pass its exact payload and change kind to `meta/identity/plan`. Show the rendering and outcome, including any tool decision. Plan writes nothing, reserves no name and grants no approval. A stopped mob's `launch_preview` answers a different question about a configured roster; it is not a preview of an identity update.

## 2. Apply only the authorized difference

Create missing agents together where appropriate; name peers explicitly and omit `first_message`. Update existing agents in place with their **observed** `expected_spec_digest`. Keep the request ID and exact payload for retries. A mixed batch of creates and updates is not atomic. After a stale digest, re-read, compare and re-plan rather than substituting the new digest blindly. If desired fields already match, issue **no mutation**. Replaying an old request ID reads an earlier operation; it is not proof of current state.

Do not remove, reset, stop or respawn agents to make a diff disappear. Check active work before any move that reseats a member. If the host cannot keep the current session and active work with that change, stop and report the pending change. Do not change policy, sign-in, grants, shared profiles or protected labels to get past a refusal. A pending decision or host preparation is not success; use the operation readback. An unsupported step stays unsupported.

## 3. Verify what took effect

Re-read the target mob and each agent. Compare peers, group label, complete instruction spec, profile and tool state. Distinguish **stored**, **next build**, **mounted now**, and **usable by this caller**. For an instruction edit, read the instruction outcome/status: a fresh run is not resumption of an interrupted run. Do not manufacture a run to make it effective. Check existing session bindings and active work against the before-read; if the caller cannot see them, say so.

After an authorized restart on the same store, repeat the reads and the diff. In the actual Console, use **Category** for a configured group selector or **Mob** to check dedicated placement. Check both names, not just a group count. Report applied changes, unchanged fields, approval/preparation/next-run work still pending, and what could not be verified. If a restart would disturb live work, leave that check pending rather than restarting it.

[Worked example: provision a team without starting a turn](https://docs.rkat.ai/meta/guides/long-term-agents#provision-a-team-without-starting-a-turn).
