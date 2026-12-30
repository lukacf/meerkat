# Independent of release and Deep. Use a single, pinned source snapshot.
LEAN ?= lean
TLAPM ?= tlapm
PYTHON ?= python3

.PHONY: check-jar verify induction reduction replay
verify: induction reduction replay

induction:
	$(PYTHON) ../../scripts/verify-recovery-tlaps.py --tlapm "$(TLAPM)"

check-jar:
	@test -n "$(TLA2TOOLS)" || { echo "Set TLA2TOOLS to the pinned tla2tools.jar" >&2; exit 2; }

reduction: check-jar
	$(PYTHON) ../../scripts/verify-recovery-certificate.py --jar "$(TLA2TOOLS)" --lean "$(LEAN)"

replay: check-jar
	$(PYTHON) ../../scripts/verify-recovery-replay.py --jar "$(TLA2TOOLS)"
