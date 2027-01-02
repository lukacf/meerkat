# Render a Mob identity audit from ci.cfg in one pass. Arguments after the
# input path are the spec, extra properties, extra invariants, then literal
# pairs of source line and replacement text for this run's domains. Read
# ARGV directly so awk does not interpret backslashes in the replacements.
function fail(message) {
    print "error: " message > "/dev/stderr"
    failed = 1
    exit 1
}

function replace_line(from, to) {
    if (from in edits)
        fail("duplicate edit for '" from "'")
    order[++count] = from
    edits[from] = to
}

BEGIN {
    if (ARGC < 7 || (ARGC - 5) % 2)
        fail("expected a config, spec, properties, invariants and line pairs")
    for (i = 5; i < ARGC; i += 2)
        replace_line(ARGV[i], ARGV[i+1])
    replace_line("SPECIFICATION Spec", "SPECIFICATION " ARGV[2])
    replace_line("INVARIANTS", "PROPERTIES" ARGV[3] "\nINVARIANTS")
    # TLC reports the first broken invariant. Keep the generated ones first
    # so a seeded defect still fails for the intended reason.
    replace_line("CONSTRAINTS", ARGV[4] "\nVIEW AuditView\nCONSTRAINTS")
    replace_line("  CiStateConstraint", "  AuditStateConstraint")
    ARGC = 2
}

inside && /^[A-Z]/ { next_section = $0; inside = 0 }
$0 == "INVARIANTS" { inside = 1 }

{
    if ($0 in edits) {
        seen[$0]++
        print edits[$0]
    } else {
        print
    }
}

END {
    if (failed) exit 1
    for (i = 1; i <= count; i++) {
        key = order[i]
        if (key == "CONSTRAINTS" && next_section != "CONSTRAINTS")
            fail("expected the CONSTRAINTS section right after INVARIANTS in " FILENAME ", found '" next_section "'")
        if (seen[key] != 1)
            fail("expected exactly one line '" key "' in " FILENAME ", found " (seen[key] + 0))
    }
    print "CHECK_DEADLOCK FALSE"
}
