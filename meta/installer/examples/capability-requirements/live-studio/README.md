# Live arcade

Run two workflows on one local colony. **Daily prototype** creates a
new game. **Improve** asks the producer to revise the most visited game
from a fresh analytics report. A playtester reviews the proposed source
in both workflows. Each delivery needs separate operator approval.

The studio runs privately. Supply aggregate counts from your own analytics.
There is no player tracking, external deployment or automatic publishing.
The producer's model can see all approved reports and the source of each
selected game. Check your data sharing rules before using this example.

## Open the studio

Use the [local operator](../../../../../connect/crates/meerkat-connect/examples/portable_team/README.md)
and the [Forge development environment](../../../DEVELOPMENT.md) on Unix.
From `meta/installer`, inspect the [Blueprint](blueprint.json), then export it.

```sh
studio=examples/capability-requirements/live-studio
mkdir -m 700 "$HOME/arcade-reports"
reports=$(cd "$HOME/arcade-reports" && pwd -P)
python -m launchkit.portable_distribution export "$studio/blueprint.json" live.team.json
printf '%s\n' "$reports/usage.json"
portable_team open live.team.json
```

1. Confirm the exported team's review line. For this version the line is
   `live-arcade 3baf8ba046703de919eba265165c414ee93e25049e0ce8c50d0bde873bd82b8f`.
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
`reports` paths as above. Prepare a UTF-8 CSV with this header and one row
per game. The rows below show the field order with placeholder values.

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
