# gpt-live replay fixtures

Recorded gpt-live-1 provider streams from green Turbo S runs, scrubbed for
commit. Each fixture is the provider side of one live scenario at the public
Live adapter boundary (`meerkat_openai::public_live`): what Meerkat sent and
what the provider answered, in causal order.

## What is recorded

Every live e2e journal (`tests/integration/tests/gpt_live_public_e2e.rs`)
writes `provider-stream.jsonl` beside its `journal.jsonl` (under
`target/e2e-live-audio-artifacts/<scenario>/<uuid>/` locally, or the test's
undeclared-outputs directory on CI). The recorder is test-only code behind the
`test-realtime-fixtures` feature; production builds do not contain it.

One JSON line per adapter crossing:

| `entry.dir`       | Meaning                                                  |
|-------------------|----------------------------------------------------------|
| `create_request`  | `POST /v1/live/sessions` body (session config, offer)   |
| `create_response` | Its response (session identity, answer)                  |
| `client_event`    | A client event Meerkat sent on the sideband              |
| `server_frame`    | A server frame as the provider sent it (lossless `raw`) |
| `receiver_end`    | The sideband ended (`error` set when it failed)          |
| `marker`          | A test-driven step: `play_at:<fixture>`, `queue:<a,b>`,  |
|                   | `disconnect:<graceful\|hard>`, `play:<fixture>` (a      |
|                   | direct play), `typed_turn`, `playback_complete`,         |
|                   | `truncate`, recorded before it runs                      |

Each line also carries `seq` (global order), `channel_ordinal` (the journal's
channel) and `elapsed_ms` (informational only; replay never keys on time).

Markers make replay causal without a clock: a frame recorded after a client
event is served only once Meerkat sent that event (matched on event type and
deterministic `event_id`), and a frame recorded after a marker only once the
replaying test reached that step. A `typed_turn` made between two channels is
recorded on the closed channel: after its `receiver_end` when the recording
has one, and as the channel's last line, before any end, when it has none (a
host close whose transport was already gone, as on the first channel of the
S104 recording). In both positions no provider frame of that channel follows
it, and that is how a replay knows it: such a marker holds nothing, the
channel's end included, and only tells the replay that a typed turn was made
there. A `typed_turn` followed by provider frames was made while its channel
was up; the replay driver cannot make one yet and stops with an error on such
a tape. Three scenarios type while a channel is up (S98, S99 and S105), so
their captures cannot be replayed until the driver can make such a turn. The
two committed recordings were made before `play`, `typed_turn`,
`playback_complete` and `truncate` existed and do not carry them; for that
reason the driver checks a tape's count of typed turns against the replay
script only when the tape marks one. Once no committed recording predates
the marker, that check should be made exact.

A raw recording that lost a line is renamed `provider-stream.jsonl.incomplete`
at journal finish and is never a fixture.

## Re-capture (one command)

```bash
OPENAI_API_KEY=... scripts/gpt-live-recapture-replay-fixture S104   # any of S97 to S107
```

It builds the live e2e binary, runs the scenario once against the model the
public Live path opens (`gpt-live-1.1`), and
only when the run's journal ends `passed` scrubs the recording into
`<scenario>.provider-stream.jsonl` here. A failed, timed-out or
provider-degraded run writes nothing. Run it on an unloaded host (browser
audio garbles under heavy load), then review the diff and commit.

The committed fixtures were recorded against `gpt-live-1`, and the replay
plays them into a host that pins that model (`RECORDED_LIVE_MODEL` in
`tests/integration/tests/gpt_live_replay.rs`). A re-capture records
`gpt-live-1.1`: when one is committed, set `RECORDED_LIVE_MODEL` to the model
of the committed fixtures, and re-capture both together so one constant
describes them.

## Scrubbing and the secret check

`scripts/gpt-live-scrub-provider-stream scrub IN OUT` replaces:

- whole values under credential-like keys (`sdp`, `client_secret`,
  `authorization`, `api_key`, `token`, ...); the SDP carries ICE credentials
  and host candidates and is never needed for replay;
- credential-shaped strings anywhere (OpenAI keys, ephemeral keys, bearer
  tokens, JWTs), SDP ICE lines, email addresses, home-directory paths and IPv4
  addresses;
- voice audio: every audio payload (`session.input_audio.append` reflected
  uplink, `session.output_audio.delta` model speech) becomes a placeholder
  of its decoded length N, so audio timing and latency accounting are
  preserved. Each frame keeps one bit, no content: `<speech-bytes:N>` if its
  RMS is at least -50 dBFS (`USER_FLOOR_SPEECH_DBFS`), else
  `<silence-bytes:N>`. Replay expands silence to N zero bytes and speech to a
  fixed -12 dBFS tone. The broker ends the user's floor on reflected-input
  silence, and ends the model's response (releasing a result cue deferred
  while it spoke) on model-output silence, so a replay must reproduce where
  the user and the model were speaking;
- the exact values of `OPENAI_API_KEY`, `RKAT_OPENAI_API_KEY` and
  `BUILDBUDDY_API_KEY` when set.

It re-checks its output and refuses to write if anything forbidden remains.
`scripts/gpt-live-scrub-provider-stream check DIR` is the committed-fixture
gate: it exits nonzero on any finding and prints only `file:line: rule`, never
the matched text. It runs as the `gpt-live-replay-fixture-scrubbed`
pre-commit hook on every fixture here. In CI, on the push to `main`,
`gpt_live_replay::replay_fixtures_are_scrubbed` applies the credential, SDP,
home-path and voice-audio rules to every embedded fixture, so an unscrubbed
fixture fails the lane; before the merge the pre-commit hook is the check.

Scenario content (instructions, transcripts, injected context) is synthetic
test fixture text, so it is kept: replay needs it.

## Replay

`tests/integration/tests/gpt_live_replay.rs` (feature `gpt-live-replay`, a
normal non-live target: no provider, no key) replays each fixture against the
same host graph the live scenario drives: RPC server, mob, executor, and the
shared exact-receipt live host with a concurrent bootstrap summary.

```bash
cargo test -p meerkat-integration-tests --features gpt-live-replay --test gpt_live_replay
```

CI runs it as the `gpt-live-replay` integration suite
(`scripts/ci-cargo-lanes.mjs`) on the push to `main`, whenever a package on
the public Live path, this directory or the harness changed. A pull request
does not run it: the suite compiles the mob chain, which the planner leaves
to the push. Run the command above before pushing such a change.

The target also compiles the live gate's own file, so that its judge rows run
keyless. Its eleven live scenarios are there as ignored rows: without a
provider key each stops at its first line, with one it runs against the
provider. No lane runs this target's ignored rows. Never run it with ignored
rows included (`--run-ignored`, `-- --ignored`, `-- --include-ignored`) on a
host that holds a provider key.

Some rows replay a constructed tape instead of a whole recording: a tape
built in memory by a named function (`Fixture::constructed`,
`Fixture::with_step_marked_after`) from the lines of a committed recording,
cut at a test step by its name, with test steps and the host's own close
added and no provider frame invented, reordered or edited. A tape that needs
an invented, reordered or edited provider frame is not built that way: it is
a committed, named file here that states the recording it derives from.

- **Provider:** `support/gpt_live_replay.rs`'s `Cassette` serves the fixture
  as a local public Live API, reached through
  `ExperimentalGptLiveOpenAuthority::with_test_base_url`. Each channel's tape
  is walked in recorded order:
  - a server frame is sent;
  - a recorded client event is awaited until Meerkat sends one with the same
    type and `event_id` (early arrival counts; payloads are not compared);
  - a marker is awaited until the test steps it with `Cassette::release`;
  - the receiver end closes the sideband.

  Nothing waits on a clock.
- **LLMs:** the executor's and the delegation worker's turns are a scripted
  client keyed by purpose:
  - the conversational ordinal;
  - the delegated job (its request carries
    `LIVE_DELEGATION_SPEECH_TRANSCRIPT_NOTE`);
  - the source member's reply to a merged post-close result.

  Answers whose length shapes the client events (an appended reply is split
  into 500-byte fragments, and the fragment index is in the `event_id`) are
  taken from the fixture itself.
- **Summaries** follow each recorded open. The live pre-open summary wait is
  bounded, so a live run seeds the summary only when it was ready in time;
  otherwise the open seeds the recent turns verbatim and the summary follows
  on the thinking lane after the first user turn. Which one happened is live
  timing, so the replay reads it from the tape. The replay summarizer
  returns the recorded summary text at once for an open recorded with a
  seeded summary. For an open recorded with a late one, it holds the text
  until that open's create request has been served, a typed tape state, so
  the open goes ahead without it and the summary arrives late as recorded.
  The recorded text also keeps the late append's fragment `event_id`s
  equal.
- **The driver** (`drive_replay`) reads the steps from the fixture, so a
  re-capture needs no new script:
  - each channel opens, and its markers are stepped in recorded order;
  - a disconnect followed by a recorded client mute is the host's close (the
    provider did not end that channel); otherwise the provider closes it. The
    host closes once the tape reaches that mute, so narration and frames the
    recording shows crossing the channel between the disconnect and the close
    are replayed first;
  - each delegated job's worker turn is released once its channel carried
    the job's "Started voice request" narration, when its result was
    delivered on that channel. When it was not (the channel went down
    first, as in S104's first channel), the turn is released once that
    channel closed.
  - a channel's close is awaited on the session's
    `AgentEvent::LiveChannelClosed` for that channel, then its custody is
    read once (Closed, or the replay fails).
    Jobs are joined to their narrations by the provider delegation id.
- **Scenario-specific steps** are what a recording cannot carry: typed turns
  between channels, and S104's merge gates. The reopen waits for the merged
  job's reply turn to reach the scripted LLM, and that reply commits only
  after channel 2 is up. Nothing waits on a clock: the
  cassette waits on recorded events and the gates on typed states.
- **One allowed difference:** a host close sends the mute, then
  `session.close`. When the recorded transport was already gone, the mute's
  send failed and the close was never attempted, so the recording ends at the
  mute. A replay may send the close after it.
- **Assertions:**
  - the replay records its own provider stream through the same journal hook,
    and its client events per channel must equal the fixture's;
  - S104's opens must match the recorded seed shapes (item roles);
  - the scenario's own contract holds. S104: the merged job's reply reaches
    the reopened channel as runtime work carrying the result token. S106:
    every open carries the summary first, seeded where the recorded open
    seeded it, otherwise as the late thinking append.

A divergence fails with where the tape is parked (the marker or client event
it waits for). `REPLAY_DUMP_REQUESTS=1` prints every scripted LLM request with
its classified purpose.
