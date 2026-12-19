# Write a local Excel workbook on demand

An agent can request a writer when the conversation calls for an Excel
file. This package builds a self-contained Node MCP server. It takes a
table of literal values and writes `output/report.xlsx` in a directory
chosen by the host. It needs no network service or Microsoft account.

## Use the built-in writer

Use Linux or macOS, a trusted Node 22.2+ executable and the
[standalone Connect agent](../connect_agent/README.md). Set `MODEL_CONFIG`
and `MODEL` for a real tool-capable model and `NODE` to the absolute
executable path. Inputs and results can reach the provider and incur charges.
Review the [manifest](manifest.json), [operation](tool.json),
[write policy](save.mjs), [XLSX encoder](xlsx.mjs) and [server](stdio.mjs).
The server runs as your OS user.

```sh
reports=$(mktemp -d)
reports=$(cd "$reports" && pwd -P)
meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" \
  --node "$NODE" --workbook-output "$reports" --continue-after-approval
```

Try “Create an Excel workbook with a row for each region. North shipped
42 units, South shipped 37, and Central shipped 81. Add a total for units.”

Use `/list`, then `/review N` for the writer's candidate number. Check the
archive digest, destination, ten-minute grant and operation. Enter
`approve excel`, `install excel` and `launch excel` at their respective
prompts. The same agent can now finish the task. Open `$reports/report.xlsx`
and verify the three rows and total of 160. The file survives `/quit`.

To let the agent propose the writer during a conversation, start with
`--node` and omit `--workbook-output`. Ask for a spreadsheet. Check
`/list` for the setup suggestion. Type `/workbook` and enter the absolute canonical path
to an existing private directory you own with no `report.xlsx`. Confirm
`offer excel and continue` to resume the task or `offer excel` to wait for
the next turn. Offering alone grants no access. Connect builds an inert
package in a temporary directory and discards it if you cancel. A
[retained installation](../connect_agent/README.md#keep-installed-tools-for-another-session)
keeps the same destination and needs a new grant in each session.

## Require a faithful copy of public text

For public data only, start the agent with `--public-result-digests` and
omit both `--workbook-output` and `--keep-installed`. Ask for each original
line in a `Source` column.
If the first line is a heading, you can ask for it in a separate `Heading`
column repeated on every row. Ask the agent to pass JSON `null` in those
cells. The writer fills them from the approved text. Keep a row for each
blank line, including a final empty line after a trailing LF. This format requires LF line
endings, at most 1,000 lines of up to 4,096 UTF-16 units each and a
complete table of at most 512 KiB as JSON.

After a successful pinned, account-free HTTP read, use `/workbook` before
another model turn. At the directory prompt, enter `/verify`. Check the
tool name and SHA-256 against the public result you want. Only the last
successful single text result from a pinned public read in that turn can
be selected. If it does not fit, Connect still reports its digest.

Confirm the exact digest, then choose your directory. This stages the
public text in a private session file alongside the temporary package.
Cancellation or normal shutdown removes the file. An interrupted host
can leave temporary files behind. Public settings and process arguments
include the file path and digest. Anyone who can see the digest can test
guesses about the content.

The checked writer rejects a different copy before creating a file. The
agent can correct the rows and retry from the same snapshot. Check any
other columns, calculations and interpretations separately. Entering the
directory directly still selects the ordinary writer.

## Build a separate recipe with Python

For an independently packaged recipe, review the Python 3
[packager](package.py) and choose a new directory in a trusted location.
Both packagers use the same manifest and server sources. ZIP headers
differ, so verify the digest for the packager you use. Run from the
workspace root.

```sh
writer=connect/crates/meerkat-connect/examples/workbook
work="$HOME/meerkat-report"
python3 -I -B "$writer/package.py" "$work"
```

The builder prints the archive path and recipe digest. Check `excel.json`,
including the destination, archive digest, write effect, operation and
ten-minute grant duration. Verify the archive against your reviewed build.
The archive is reproducible across directories. The recipe includes local
paths and changes when the destination changes. Use the SHA-256 of the
reviewed recipe as `EXCEL_PIN`.

```sh
meerkat-connect agent --config "$MODEL_CONFIG" --model "$MODEL" \
  --node "$NODE" --mirror "$work/mirror" --continue-after-approval \
  --recipe "$work/excel.json" "$EXCEL_PIN"
```

Follow the same review steps. The report is at `$work/output/report.xlsx`.

To offer the writer later, omit the `--recipe` pair but keep `--node`
and `--mirror`. During the conversation type `/offer`, enter the absolute
recipe path and its reviewed digest, check the settings and confirm
`offer excel`. The next turn can discover the writer. Offering alone
does not run the package or grant access.

## What the write covers

- The grant covers every valid table. It does not require approval of each
  row. Use this only when the agent may choose the workbook contents.
- Each call creates one sheet called Report, with 1–26 unique nonempty
  headers, 1–1,000 rows and an optional totals row. Every row must match
  the header width. Serialized tool arguments are limited to 512 KiB.
  Model and transport limits can be smaller.
- Strings stay literal, including formula-like text. Use text for IDs
  with leading zeros. Numbers must fit 15 significant digits and six
  fractional places. Totals use decimal arithmetic on received numbers
  and require every cell in the selected columns to be numeric. Booleans
  and nulls are supported in other columns.
- The operator controls the output directory. The agent cannot choose
  paths. The writer publishes a completed private file without replacing
  an existing entry. To write another report, move the old file first
  or build a new recipe in a different directory. Inspect the output if
  a write is interrupted before retrying.

## Verify

Run `node --test connect/crates/meerkat-connect/examples/workbook/verify-source.test.mjs` to check source fidelity offline.

The [live provider exercises](../connect_agent/README.md#verify-a-workbook)
check the writer with a simulated Slack channel or live Microsoft Learn.
To test the packaged server locally with an independent spreadsheet
reader, run the following with `uv`. Only this check needs openpyxl.

```sh
uv run --no-project --with openpyxl python -B connect/crates/meerkat-connect/examples/workbook/check_workbook.py -v
```
