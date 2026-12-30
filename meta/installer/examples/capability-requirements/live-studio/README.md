# Live arcade

Run two workflows on one local colony. **Daily prototype** creates a
new game. **Improve** asks the producer to revise the most visited game
from a fresh analytics report. A playtester reviews the proposed source
in both workflows. Each delivery needs separate operator approval.

In Forge, you can also revise a privately saved **Daily prototype**.
Under **Private builds**, choose **Revise build** beside its completed
run. Review the feedback and full HTML before choosing **Run revision
once**. Both members receive the source. Use a normal **Improve** run
for analytics-driven changes. That workflow always takes its source from
a fresh report and ignores source supplied in the inputs.

The studio runs privately. Let people choose games on one supervised
computer or use aggregate counts from your own analytics. The example
keeps no player identities and makes no public or automatic deliveries.
The producer's model can see all approved reports and the source of each
selected game. Check your data sharing rules before using this example.

## Try the improvement workflow with a real model

From the workspace root on Unix, review the [live exercise](../../../../../connect/crates/meerkat-connect/examples/portable_team/live_arcade.py)
and the [Blueprint](blueprint.json). Use a trusted local colony binary
and a configured model. Both members send turns to the provider and
can incur charges. The exercise checks the default export against
[review.txt](review.txt) before assigning your provider and model to
both members. It prints the digest of this separate test team.

```sh
meta/installer/.venv/bin/python -B connect/crates/meerkat-connect/examples/portable_team/live_arcade.py \
  /absolute/path/to/meerkat-colony /path/to/new-private-directory \
  --config /path/to/trusted/meerkat.toml --provider "$PROVIDER" --model "$MODEL"
```

The same two members handle three reports with example visits. Orbit
Relay leads first, Reef Riddle leads next, then both have 85 visits.
The check compares each tool result with the report for that turn,
looks for the selected title and answers in a changed game, and checks
that the tester received the exact proposal. A tie should produce an
explanation without a game. The operator rejects both private saves.
The exercise leaves the reports and transcripts in the new directory.
It never runs the HTML and cannot establish that a change improves play.

## Open the studio

Use the [`meerkat-colony` host](../../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#build-the-local-host)
and the [Forge development environment](../../../DEVELOPMENT.md) on Unix.
From `meta/installer`, inspect the [Blueprint](blueprint.json), then export it.

```sh
studio=examples/capability-requirements/live-studio
mkdir -m 700 "$HOME/arcade-reports"
reports=$(cd "$HOME/arcade-reports" && pwd -P)
python -m launchkit.portable_distribution export "$studio/blueprint.json" live.team.json
printf '%s\n' "$reports/usage.json"
meerkat-colony open live.team.json
```

1. Compare the exported team's review line with the [reviewed project
   and digest](review.txt) for this version. Type the matching line to
   open the team. If you changed the models or prompts, review the new
   export separately before accepting its new digest.
2. For the producer's `analytics.read`, enter `/report`, then `usage`, then
   the absolute path printed above. Choose the maximum report age in
   seconds. For daily data you might allow 90,000 seconds. Check the
   path and the scope before entering `live-arcade`. This permits future
   reports at that one path. There is no report yet.
3. Run `/run prototype` twice. Inspect each result with `/status RUN_ID build`
   and `/status RUN_ID review`. Use `/publish 1 RUN_ID build` for each
   private build you want to keep. Read the full proposal before
   confirming. Save the printed paths. These commands never run the HTML.
4. For daily production you can use `/daily 09:00 UTC prototype`. Review the
   time and operating cost. Leave the team running or use
   [background mode](../../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#run-without-a-terminal).

## Refresh the evidence

Choose two builds that you may share with the producer's model. In another
terminal, set `A` and `B` to their exact paths. Use the same `studio` and
`reports` paths as above. Choose one source per report directory.

### Let players choose

Inspect the HTML and approve each game for local execution. Start with the
original files from `/publish`, with their SHA-256 filenames intact. Run
on a trusted, single-user computer in a disposable environment. Only let
people you trust use this computer and choose games. The browser frame
limits what a game can do. It cannot isolate untrusted code from the OS.

```sh
python "$studio/arcade.py" "$reports" --build moon-post "$A" --build sun-garden "$B"
```

Open the printed address in one tab on that computer. The server only
listens on loopback. Keep the address private. Pick a game, try **Replay**
and use **All games** to choose again. Ask the producer to improve a game
with `/run improve` once one game leads. The report updates automatically
while the colony runs. No CSV or browser automation is needed.

- Choose 2 to 16 different builds. The arcade keeps a snapshot of their
  bytes. Each game needs a distinct lowercase name with optional digits
  and single hyphens between words, up to 48 characters.
- The arcade counts accepted launches, even if the browser then fails to
  display the game. The first accepted **Replay** per launch counts once.
  Additional replays start the game over locally. Counts describe choices
  on this screen. Layout and repeated visits by one person can affect them.
- The report holds cumulative totals for this lineup. A tie removes the
  selected source. The timestamp reflects the last counted action. Several
  actions in a second can share a timestamp. Reload the full report on
  each read. Opening the arcade never makes old data appear fresh.
- Press Ctrl+C to stop. The same command resumes the totals, with no
  game in progress. For a new period or lineup, stop the arcade and move
  `usage.json` to private storage outside the directory before restarting.
  An existing approval covers future reports at this path. Only supply
  games you have approved for that same producer.

### Use an existing analytics export

Prepare a UTF-8 CSV with this header and one row per game. The rows below
show the field order with placeholder values.

```csv
as_of_unix,game,content_sha256,visits,replays
WINDOW_END,moon,SHA256_A,370,19
WINDOW_END,garden,SHA256_B,90,19
```

Use the same reporting window and exposure rules for all games. Replace
`WINDOW_END` with its end time in Unix seconds. Preserve the analytics
system's original timestamp when re-exporting. Match each row to the
SHA-256 of the actual version played. Count a visit with one or more
replays once in `replays`. Omit user identifiers, individual events and
any additional columns. Use short lower-case game names.

```sh
python "$studio/arcade_usage.py" counts.csv "$reports" --build moon "$A" --build garden "$B"
```

The publisher checks every build digest, ranks by visits, includes only the
most visited source and replaces `usage.json` atomically. Ties and periods
without visits supersede the previous report with no selection. The report
including its source must fit in 64 KiB. A malformed export leaves the last
valid file in place. If it should no longer be read, move it out of the
report directory. A read already in flight or recorded in history can
still expose previous data.

## Review a revision

Run `/run improve`. Check the result and playtester feedback. Compare the
revision to the intended original before accepting a new private delivery.
A new report can select a different title on the next run without a restart.
You can schedule `improve` after your analytics job finishes.

Connect checks the scope and age on every tool read. The workflow prompt
asks the producer to obtain fresh evidence and stop on missing data. A
model can still ignore its instructions. A visit count measures observed
traffic during one window. It cannot establish retention or a causal lift.
Use a separate [private comparison](../../../../../connect/crates/meerkat-connect/examples/portable_team/README.md#compare-two-private-games-with-players)
for a controlled play session with the original and the revision.
