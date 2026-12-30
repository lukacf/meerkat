# The first start of the published Meta 0.9.21 gateway

`state.tar.gz` is the state directory the published 0.9.21 `rpc_gateway`
left after one start and a clean stop. It is the input of the row
`a_candidate_launch_over_a_published_first_start_makes_no_store_and_changes_no_row`
in `tests/mob_announcements_delivery_process.rs`: a candidate launch of the
build under test runs over it with the agent memory store and mob
announcements enabled, and may change the sidecar files of its SQLite
stores and nothing else.

The directory is a release's own, not this build's, so the row meets what a
state directory written by this build cannot show: a schema step this build
would apply to a store of the release, and a store the release's start
never made.

## What made it

The published `rpc_gateway` 0.9.21 binary (release `meta-v0.9.21`, archive
`meta-rpc-gateway-0.9.21-x86_64-unknown-linux-gnu.tar.gz`, sha256
`721934d067a38bba8875f8cddb9069f4f1a033836231cbf0284ee4817a32f15c`, the
checksum the release lists; the binary in it has sha256
`e80deef8a5d66d54d1a2f72fa77c1d9962697736bd203b40869e0f4389af4dde`), driven
by `mint_released_0_9_21_first_start.py` beside this file: `meta/init` with
a mob of one profile and a roster of one member, the gateway's offline test
client (`demo_llm`), `meta/wait_identity_bootstrap`, `meta/shutdown`. No
provider key was involved, and the gateway ran with an environment of its
own. Agent memory and mob announcements were left off.

## What the archive holds

40 files under `state/`, 39,348 bytes packed, sha256
`03c62d10820ba2ebd239d4651b09c7175d9cca2adb2bda20a744603de7ba3a49`:

- the SQLite stores of a first start, each with the sidecar, fence, custody
  and presence files the gateway left beside it: `runtime.sqlite`,
  `event_log.sqlite3` (the mob store, with its composition record),
  `council.sqlite3`, `mobs/realm_profiles.db`, `continuity.sqlite3`,
  `meta_metadata.sqlite3`, `meta_console.sqlite3`, `schedule.sqlite`,
  `workgraph.sqlite3` and `meta/jobs.sqlite3`;
- three lock files.

It is a whole state directory of a synthetic mob (`first-start-fixture`,
one member, `agent:worker`). No free text of a person is in it. The mob
store holds the supervisor record of that mob, which has a `secret_key`
field; the record was made by this start for this directory and is used
nowhere else. The gateway's own signing key file (`peer_key.ed25519`) is
left out of the archive: a repository keeps no private key file, and a
launch over a state directory without one is a case the gateway handles.

No row was edited. The packing is deterministic (sorted names, mode 0644,
owner 0, time 0, `gzip` level 9 without a name or a time), so the same
directory packs to the same bytes; a new mint is another directory and
another archive.

## By hand

The comparison the row makes was also run by hand with the published
gateway on both sides of the candidate: the published gateway's first
start, a candidate launch of a later build over it, and the published
gateway started again, which resumed its member. That was done for the
published 0.9.18, 0.9.19, 0.9.20 and 0.9.21 gateways; only the 0.9.21
directory is kept here.
