# Released supervisor rotation records

These four records were written through the production supervisor
bind/submit/revoke/publish APIs of source builds of Meerkat 0.9.17 and 0.9.21.
Only private `cfg(test)` writer harnesses were added to those released sources.
They are not records captured from a published gateway binary.

Each release contributes a pending previous-revoke record and a pending
next-publish record, both retaining a completed operation with a different ID.
The original SQLite stores were copied before extraction. `provenance.json`
records the source commits, source trees, producer seals, database digests,
runtime IDs and exact stored-row digests.

Each JSON carrier adds one final LF so ordinary text-file hooks can run. The
test removes exactly that LF and checks the original row digest before writing
the bytes into a fresh SQLite runtime store. The carrier digest is recorded
separately. No field or stored byte is otherwise changed in the released
positive controls.

The tests also construct explicitly labelled terminal-current combinations
and malformed variants from copies of these records. Those variants are not
claimed to have been written by the released versions. The positive historical
scope is lifecycle-row decoding and cold recovery, not an upgrade of the
released database's entire schema or session transcript.
