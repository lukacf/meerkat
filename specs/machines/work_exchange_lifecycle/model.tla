---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkExchangeLifecycleMachine.

CONSTANTS BooleanValues, NatValues, SetOfStringValues, StringValues, WorkExchangeApplyOutcomeValues, WorkExchangeDeclarationVerdictValues, WorkExchangeGraphReadingValues, WorkExchangeLaunchRefusalValues, WorkExchangeLaunchStandingValues, WorkExchangeLifecycleInvalidValues, WorkExchangeLifecycleRefusalValues, WorkExchangeOfferersValues, WorkExchangeRecordReadingValues, WorkExchangeRouteValues, WorkExchangeRowStandingValues, WorkExchangeUsageValues, WorkExchangeWriteEndValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

MapStringStringValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in StringValues }
MapStringU64Values == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in NatValues }
MapStringWorkExchangeOfferersValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in WorkExchangeOfferersValues }
MapStringWorkExchangeRouteValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in WorkExchangeRouteValues }
OptionU64Values == {None} \cup {Some(x) : x \in NatValues}
MapStringSetStringValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in SetOfStringValues }

MapLookup(map, key) == IF key \in DOMAIN map THEN map[key] ELSE None
MapSet(map, key, value) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN value ELSE map[x]]
MapIncrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) + amount ELSE map[x]]
MapDecrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) - amount ELSE map[x]]
MapRemove(map, key) == [x \in DOMAIN map \ {key} |-> map[x]]
StartsWith(seq, prefix) == /\ Len(prefix) <= Len(seq) /\ SubSeq(seq, 1, Len(prefix)) = prefix
SeqElements(seq) == {seq[i] : i \in 1..Len(seq)}
Count(seq, value) == Cardinality({i \in DOMAIN seq : seq[i] = value})
RECURSIVE SeqRemove(_, _)
SeqRemove(seq, value) == IF Len(seq) = 0 THEN <<>> ELSE IF Head(seq) = value THEN SeqRemove(Tail(seq), value) ELSE <<Head(seq)>> \o SeqRemove(Tail(seq), value)
RECURSIVE SeqRemoveAll(_, _)
SeqRemoveAll(seq, values) == IF Len(values) = 0 THEN seq ELSE SeqRemoveAll(SeqRemove(seq, Head(values)), Tail(values))

VARIABLES phase, model_step_count, speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name

vars == << phase, model_step_count, speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>

row_lets_offer(kinds, members, row, name) == (IF ((IF (row \in DOMAIN kinds) THEN Some((IF row \in DOMAIN kinds THEN kinds[row] ELSE "None")) ELSE None) = Some("EveryMember")) THEN TRUE ELSE (((IF (row \in DOMAIN kinds) THEN Some((IF row \in DOMAIN kinds THEN kinds[row] ELSE "None")) ELSE None) = Some("Members")) /\ (name \in (IF "value" \in DOMAIN (IF (row \in DOMAIN members) THEN Some((IF row \in DOMAIN members THEN members[row] ELSE {})) ELSE None) THEN (IF (row \in DOMAIN members) THEN Some((IF row \in DOMAIN members THEN members[row] ELSE {})) ELSE None)["value"] ELSE None))))
lets_offer(offering_mobs, kinds, members, routes, skip, mob, name) == (\E known \in DOMAIN offering_mobs : (~((known \in skip)) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN offering_mobs) THEN Some((IF known \in DOMAIN offering_mobs THEN offering_mobs[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN offering_mobs) THEN Some((IF known \in DOMAIN offering_mobs THEN offering_mobs[known] ELSE "None")) ELSE None)["value"] ELSE None) = mob) /\ (IF (((IF (known \in DOMAIN kinds) THEN Some((IF known \in DOMAIN kinds THEN kinds[known] ELSE "None")) ELSE None) = Some("Members")) /\ ((IF (known \in DOMAIN routes) THEN Some((IF known \in DOMAIN routes THEN routes[known] ELSE "None")) ELSE None) # Some("FromGateway")) /\ (name \in (IF "value" \in DOMAIN (IF (known \in DOMAIN members) THEN Some((IF known \in DOMAIN members THEN members[known] ELSE {})) ELSE None) THEN (IF (known \in DOMAIN members) THEN Some((IF known \in DOMAIN members THEN members[known] ELSE {})) ELSE None)["value"] ELSE None))) THEN TRUE ELSE (((IF (known \in DOMAIN kinds) THEN Some((IF known \in DOMAIN kinds THEN kinds[known] ELSE "None")) ELSE None) = Some("EveryMember")) /\ ((IF (known \in DOMAIN routes) THEN Some((IF known \in DOMAIN routes THEN routes[known] ELSE "None")) ELSE None) = Some("SameHost"))))))
names_acceptor(accepting_mobs, acceptors, routes, skip, mob, name) == (\E known \in DOMAIN acceptors : (~((known \in skip)) /\ ((IF (known \in DOMAIN routes) THEN Some((IF known \in DOMAIN routes THEN routes[known] ELSE "None")) ELSE None) # Some("ToGateway")) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN accepting_mobs) THEN Some((IF known \in DOMAIN accepting_mobs THEN accepting_mobs[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN accepting_mobs) THEN Some((IF known \in DOMAIN accepting_mobs THEN accepting_mobs[known] ELSE "None")) ELSE None)["value"] ELSE None) = mob) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN acceptors) THEN Some((IF known \in DOMAIN acceptors THEN acceptors[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN acceptors) THEN Some((IF known \in DOMAIN acceptors THEN acceptors[known] ELSE "None")) ELSE None)["value"] ELSE None) = name)))
same_authority(offering_mobs, accepting_mobs, kinds, members, acceptors, routes, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor) == (((IF (row \in DOMAIN offering_mobs) THEN Some((IF row \in DOMAIN offering_mobs THEN offering_mobs[row] ELSE "None")) ELSE None) = Some(arg_offering_mob)) /\ ((IF (row \in DOMAIN accepting_mobs) THEN Some((IF row \in DOMAIN accepting_mobs THEN accepting_mobs[row] ELSE "None")) ELSE None) = Some(arg_accepting_mob)) /\ ((IF (row \in DOMAIN kinds) THEN Some((IF row \in DOMAIN kinds THEN kinds[row] ELSE "None")) ELSE None) = Some(offerers)) /\ ((IF (row \in DOMAIN members) THEN Some((IF row \in DOMAIN members THEN members[row] ELSE {})) ELSE None) = Some(offerer_members)) /\ ((IF (row \in DOMAIN acceptors) THEN Some((IF row \in DOMAIN acceptors THEN acceptors[row] ELSE "None")) ELSE None) = Some(acceptor)) /\ ((IF (row \in DOMAIN routes) THEN Some((IF row \in DOMAIN routes THEN routes[row] ELSE "None")) ELSE None) = Some("SameHost")))
table_within(generations, withdrawn_at, settled, arg_revision) == ((\A known \in DOMAIN generations : ((IF "value" \in DOMAIN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None) THEN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None)["value"] ELSE None) <= arg_revision)) /\ (\A known \in DOMAIN withdrawn_at : ((IF "value" \in DOMAIN (IF (known \in DOMAIN withdrawn_at) THEN Some((IF known \in DOMAIN withdrawn_at THEN withdrawn_at[known] ELSE 0)) ELSE None) THEN (IF (known \in DOMAIN withdrawn_at) THEN Some((IF known \in DOMAIN withdrawn_at THEN withdrawn_at[known] ELSE 0)) ELSE None)["value"] ELSE None) <= arg_revision)) /\ (\A known \in DOMAIN settled : ((IF "value" \in DOMAIN (IF (known \in DOMAIN settled) THEN Some((IF known \in DOMAIN settled THEN settled[known] ELSE 0)) ELSE None) THEN (IF (known \in DOMAIN settled) THEN Some((IF known \in DOMAIN settled THEN settled[known] ELSE 0)) ELSE None)["value"] ELSE None) <= arg_revision)))
entry_is_new(pairs, generations, settled, row, pair, generation) == (~((pair \in DOMAIN settled)) /\ (generation >= 1) /\ ~((row \in DOMAIN pairs)) /\ ~((\E known \in DOMAIN pairs : (((IF "value" \in DOMAIN (IF (known \in DOMAIN pairs) THEN Some((IF known \in DOMAIN pairs THEN pairs[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN pairs) THEN Some((IF known \in DOMAIN pairs THEN pairs[known] ELSE "None")) ELSE None)["value"] ELSE None) = pair) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None) THEN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None)["value"] ELSE None) = generation)))))
settled_at_or_above(settled, pair, generation) == ((generation >= 1) /\ (pair \in DOMAIN settled) /\ (generation <= (IF "value" \in DOMAIN (IF (pair \in DOMAIN settled) THEN Some((IF pair \in DOMAIN settled THEN settled[pair] ELSE 0)) ELSE None) THEN (IF (pair \in DOMAIN settled) THEN Some((IF pair \in DOMAIN settled THEN settled[pair] ELSE 0)) ELSE None)["value"] ELSE None)))
above_settled(settled, pair, generation) == (IF ~((pair \in DOMAIN settled)) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (pair \in DOMAIN settled) THEN Some((IF pair \in DOMAIN settled THEN settled[pair] ELSE 0)) ELSE None) THEN (IF (pair \in DOMAIN settled) THEN Some((IF pair \in DOMAIN settled THEN settled[pair] ELSE 0)) ELSE None)["value"] ELSE None) < generation))
off_settled(settled, pair, generation) == (IF ~((pair \in DOMAIN settled)) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (pair \in DOMAIN settled) THEN Some((IF pair \in DOMAIN settled THEN settled[pair] ELSE 0)) ELSE None) THEN (IF (pair \in DOMAIN settled) THEN Some((IF pair \in DOMAIN settled THEN settled[pair] ELSE 0)) ELSE None)["value"] ELSE None) # generation))
pinned_row_names_acceptor(accepting_mobs, acceptors, routes, generations, in_force, arg_pinned_revision, mob, name) == (\E known \in in_force : (((IF (known \in DOMAIN routes) THEN Some((IF known \in DOMAIN routes THEN routes[known] ELSE "None")) ELSE None) # Some("ToGateway")) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN accepting_mobs) THEN Some((IF known \in DOMAIN accepting_mobs THEN accepting_mobs[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN accepting_mobs) THEN Some((IF known \in DOMAIN accepting_mobs THEN accepting_mobs[known] ELSE "None")) ELSE None)["value"] ELSE None) = mob) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN acceptors) THEN Some((IF known \in DOMAIN acceptors THEN acceptors[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN acceptors) THEN Some((IF known \in DOMAIN acceptors THEN acceptors[known] ELSE "None")) ELSE None)["value"] ELSE None) = name) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None) THEN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None)["value"] ELSE None) <= arg_pinned_revision)))
in_force_names_acceptor(accepting_mobs, acceptors, routes, in_force, mob, name) == (\E known \in in_force : (((IF (known \in DOMAIN routes) THEN Some((IF known \in DOMAIN routes THEN routes[known] ELSE "None")) ELSE None) # Some("ToGateway")) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN accepting_mobs) THEN Some((IF known \in DOMAIN accepting_mobs THEN accepting_mobs[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN accepting_mobs) THEN Some((IF known \in DOMAIN accepting_mobs THEN accepting_mobs[known] ELSE "None")) ELSE None)["value"] ELSE None) = mob) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN acceptors) THEN Some((IF known \in DOMAIN acceptors THEN acceptors[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN acceptors) THEN Some((IF known \in DOMAIN acceptors THEN acceptors[known] ELSE "None")) ELSE None)["value"] ELSE None) = name)))
launch_declaration_stands(arg_record, arg_launch, arg_launch_revision, arg_revision) == ((arg_record = "Read") /\ (IF (arg_launch = "Applied") THEN TRUE ELSE (arg_launch = "SameAsApplied")) /\ (arg_launch_revision = Some(arg_revision)))
row_admits(offering_mobs, accepting_mobs, kinds, members, acceptors, routes, row, mob, usage, member, counterpart) == (((IF (row \in DOMAIN routes) THEN Some((IF row \in DOMAIN routes THEN routes[row] ELSE "None")) ELSE None) = Some("SameHost")) /\ ((IF (row \in DOMAIN offering_mobs) THEN Some((IF row \in DOMAIN offering_mobs THEN offering_mobs[row] ELSE "None")) ELSE None) # (IF (row \in DOMAIN accepting_mobs) THEN Some((IF row \in DOMAIN accepting_mobs THEN accepting_mobs[row] ELSE "None")) ELSE None)) /\ (IF ((IF (usage = "Offers") THEN TRUE ELSE (usage = "CarriedBack")) /\ ((IF (row \in DOMAIN offering_mobs) THEN Some((IF row \in DOMAIN offering_mobs THEN offering_mobs[row] ELSE "None")) ELSE None) = Some(mob)) /\ row_lets_offer(kinds, members, row, member) /\ ((IF (row \in DOMAIN acceptors) THEN Some((IF row \in DOMAIN acceptors THEN acceptors[row] ELSE "None")) ELSE None) = Some(counterpart))) THEN TRUE ELSE (IF ((usage = "CarriedIn") /\ ((IF (row \in DOMAIN accepting_mobs) THEN Some((IF row \in DOMAIN accepting_mobs THEN accepting_mobs[row] ELSE "None")) ELSE None) = Some(mob)) /\ row_lets_offer(kinds, members, row, counterpart)) THEN TRUE ELSE ((usage = "Holds") /\ ((IF (row \in DOMAIN accepting_mobs) THEN Some((IF row \in DOMAIN accepting_mobs THEN accepting_mobs[row] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (row \in DOMAIN acceptors) THEN Some((IF row \in DOMAIN acceptors THEN acceptors[row] ELSE "None")) ELSE None) = Some(member)) /\ row_lets_offer(kinds, members, row, counterpart)))))
raises_the_entry(settled, pairs, generations, row) == above_settled(settled, (IF "value" \in DOMAIN (IF (row \in DOMAIN pairs) THEN Some((IF row \in DOMAIN pairs THEN pairs[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN pairs) THEN Some((IF row \in DOMAIN pairs THEN pairs[row] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (row \in DOMAIN generations) THEN Some((IF row \in DOMAIN generations THEN generations[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN generations) THEN Some((IF row \in DOMAIN generations THEN generations[row] ELSE 0)) ELSE None)["value"] ELSE None))
row_is_new(pairs, generations, settled, row, pair, generation) == (~((row \in DOMAIN pairs)) /\ off_settled(settled, pair, generation) /\ (generation >= 1) /\ ~((\E known \in DOMAIN pairs : (((IF "value" \in DOMAIN (IF (known \in DOMAIN pairs) THEN Some((IF known \in DOMAIN pairs THEN pairs[known] ELSE "None")) ELSE None) THEN (IF (known \in DOMAIN pairs) THEN Some((IF known \in DOMAIN pairs THEN pairs[known] ELSE "None")) ELSE None)["value"] ELSE None) = pair) /\ ((IF "value" \in DOMAIN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None) THEN (IF (known \in DOMAIN generations) THEN Some((IF known \in DOMAIN generations THEN generations[known] ELSE 0)) ELSE None)["value"] ELSE None) = generation)))))
declared_in_this_run(arg_record, arg_pinned_revision, arg_launch, arg_launch_revision, arg_revision) == (IF ((arg_record = "Read") /\ (arg_pinned_revision >= 1) /\ (arg_pinned_revision = arg_revision)) THEN TRUE ELSE launch_declaration_stands(arg_record, arg_launch, arg_launch_revision, arg_revision))

Init ==
    /\ phase = "Closed"
    /\ model_step_count = 0
    /\ speaks = FALSE
    /\ keeps_document = FALSE
    /\ withdrawn_limit = 0
    /\ record = "NotRead"
    /\ read_malformed = FALSE
    /\ revision = 0
    /\ row_pair = [x \in {} |-> None]
    /\ row_generation = [x \in {} |-> None]
    /\ row_offering_mob = [x \in {} |-> None]
    /\ row_accepting_mob = [x \in {} |-> None]
    /\ row_offerers = [x \in {} |-> None]
    /\ row_offerer_members = [x \in {} |-> None]
    /\ row_acceptor = [x \in {} |-> None]
    /\ row_route = [x \in {} |-> None]
    /\ row_route_name = [x \in {} |-> None]
    /\ row_withdrawn_at = [x \in {} |-> None]
    /\ in_force_set = {}
    /\ withdrawn_set = {}
    /\ staged_set = {}
    /\ in_force_row = [x \in {} |-> None]
    /\ settled_generation = [x \in {} |-> None]
    /\ launch = "Absent"
    /\ launch_revision = None
    /\ pinned_revision = 0
    /\ staged_revision = 0
    /\ for_launch = FALSE
    /\ declared_pairs = {}
    /\ declaration_differs = FALSE
    /\ to_withdraw = {}
    /\ content_changed = {}
    /\ staged_naming = {}
    /\ staged_naming_mobs = {}
    /\ staged_naming_mob = [x \in {} |-> None]
    /\ staged_naming_name = [x \in {} |-> None]
    /\ marked_rows = {}
    /\ naming = {}
    /\ naming_mobs = {}
    /\ naming_mob = [x \in {} |-> None]
    /\ naming_name = [x \in {} |-> None]
    /\ settling = {}
    /\ accepting_seat = [x \in {} |-> None]
    /\ accepting_mob = [x \in {} |-> None]
    /\ accepting_name = [x \in {} |-> None]
    /\ offering_seat = [x \in {} |-> None]
    /\ offering_mob = [x \in {} |-> None]
    /\ offering_name = [x \in {} |-> None]

TerminalStutter ==
    /\ phase = "Refused"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_0040fe1898876900 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, for_launch, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling >>
UnchangedFrame_073bebe8bfbe958b == UNCHANGED << speaks, keeps_document, withdrawn_limit, launch, launch_revision, pinned_revision, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_07ea8282db8a78cd == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_0dc51c62738c5cf8 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, settled_generation, launch_revision, pinned_revision, declaration_differs, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_0f9a0c98c984d175 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, declared_pairs, declaration_differs, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_11cb1dae7dd3387e == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_1f771c9fed767f26 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declaration_differs, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_2642337cdf0081e0 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling >>
UnchangedFrame_2904648f7eb962c9 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, in_force_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_32faa054ad167a18 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_33fee7a6240ef54b == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declaration_differs, to_withdraw, content_changed, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_4329601807ae52f5 == UNCHANGED << speaks, keeps_document, withdrawn_limit, read_malformed, staged_set, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_46e0c6839bce9d98 == UNCHANGED << speaks, keeps_document, withdrawn_limit, read_malformed, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_4d6e517d659b4c0b == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_withdrawn_at, withdrawn_set, staged_set, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_57004def3927cc24 == UNCHANGED << speaks, keeps_document, withdrawn_limit, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_65a555afcc779ff7 == UNCHANGED << speaks, keeps_document, withdrawn_limit, read_malformed, staged_set, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling >>
UnchangedFrame_67d3194c106bf03e == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, for_launch, declaration_differs, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_6e3cbb362d6356a6 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_6e8417f204554735 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, in_force_row, settled_generation, launch_revision, pinned_revision, declaration_differs, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_8b12657702672960 == UNCHANGED << speaks, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_9168f75180a7cbdc == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, pinned_revision, declared_pairs, declaration_differs, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_97da4d90824db1e4 == UNCHANGED << speaks, keeps_document, withdrawn_limit, read_malformed, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling >>
UnchangedFrame_a80e3d20bb36a463 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, in_force_set, staged_set, in_force_row, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name >>
UnchangedFrame_ae1cf3c1a6e7b3a8 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_bbbf777f5f49c2f4 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, settled_generation, launch, launch_revision, for_launch, declaration_differs, settling >>
UnchangedFrame_c284e4d219bfaa85 == UNCHANGED << record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_d4fa1e238dea0de8 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch_revision, pinned_revision, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_d7141cf513817b08 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_dbf444bcf30ff7d2 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_e7531ff00def336c == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, staged_revision, for_launch, declared_pairs, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_f19f72c5db8ab3ff == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, in_force_row, settled_generation, launch, launch_revision, pinned_revision, for_launch, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>
UnchangedFrame_fa6cd5f3e13de0d0 == UNCHANGED << speaks, keeps_document, withdrawn_limit, record, read_malformed, revision, row_pair, row_generation, row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row_route_name, row_withdrawn_at, in_force_set, withdrawn_set, staged_set, in_force_row, settled_generation, launch_revision, pinned_revision, declaration_differs, to_withdraw, content_changed, staged_naming, staged_naming_mobs, staged_naming_mob, staged_naming_name, marked_rows, naming, naming_mobs, naming_mob, naming_name, settling, accepting_seat, accepting_mob, accepting_name, offering_seat, offering_mob, offering_name >>

RECURSIVE EndRecordRead_ForEach0_accepting_mob(_, _)
EndRecordRead_ForEach0_accepting_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(names_acceptor(row_accepting_mob, row_acceptor, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN EndRecordRead_ForEach0_accepting_mob(next_acc, remaining \ {item})

RECURSIVE EndRecordRead_ForEach0_accepting_name(_, _)
EndRecordRead_ForEach0_accepting_name(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(names_acceptor(row_accepting_mob, row_acceptor, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN EndRecordRead_ForEach0_accepting_name(next_acc, remaining \ {item})

RECURSIVE EndRecordRead_ForEach0_accepting_seat(_, _)
EndRecordRead_ForEach0_accepting_seat(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(names_acceptor(row_accepting_mob, row_acceptor, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN EndRecordRead_ForEach0_accepting_seat(next_acc, remaining \ {item})

RECURSIVE EndRecordRead_ForEach1_offering_mob(_, _)
EndRecordRead_ForEach1_offering_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN EndRecordRead_ForEach1_offering_mob(next_acc, remaining \ {item})

RECURSIVE EndRecordRead_ForEach1_offering_name(_, _)
EndRecordRead_ForEach1_offering_name(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN EndRecordRead_ForEach1_offering_name(next_acc, remaining \ {item})

RECURSIVE EndRecordRead_ForEach1_offering_seat(_, _)
EndRecordRead_ForEach1_offering_seat(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN EndRecordRead_ForEach1_offering_seat(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_accepting_mob(_, _)
AbandonDeclaration_ForEach2_row_accepting_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_accepting_mob(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_acceptor(_, _)
AbandonDeclaration_ForEach2_row_acceptor(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_acceptor(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_generation(_, _)
AbandonDeclaration_ForEach2_row_generation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_generation(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_offerer_members(_, _)
AbandonDeclaration_ForEach2_row_offerer_members(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_offerer_members(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_offerers(_, _)
AbandonDeclaration_ForEach2_row_offerers(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_offerers(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_offering_mob(_, _)
AbandonDeclaration_ForEach2_row_offering_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_offering_mob(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_pair(_, _)
AbandonDeclaration_ForEach2_row_pair(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_pair(next_acc, remaining \ {item})

RECURSIVE AbandonDeclaration_ForEach2_row_route(_, _)
AbandonDeclaration_ForEach2_row_route(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN AbandonDeclaration_ForEach2_row_route(next_acc, remaining \ {item})

RECURSIVE MarkApply_ForEach3_marked_rows(_, _)
MarkApply_ForEach3_marked_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == (acc \cup {unkept}) IN MarkApply_ForEach3_marked_rows(next_acc, remaining \ {item})

RECURSIVE MarkApply_ForEach4_marked_rows(_, _)
MarkApply_ForEach4_marked_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET changed == item IN LET next_acc == (acc \cup {changed}) IN MarkApply_ForEach4_marked_rows(next_acc, remaining \ {item})

RECURSIVE PinUnchanged_ForEach5_accepting_mob(_, _, _, _, _, _, _)
PinUnchanged_ForEach5_accepting_mob(acc, remaining, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN PinUnchanged_ForEach5_accepting_mob(next_acc, remaining \ {item}, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at)

RECURSIVE PinUnchanged_ForEach5_accepting_name(_, _, _, _, _, _, _)
PinUnchanged_ForEach5_accepting_name(acc, remaining, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN PinUnchanged_ForEach5_accepting_name(next_acc, remaining \ {item}, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at)

RECURSIVE PinUnchanged_ForEach5_accepting_seat(_, _, _, _, _, _, _)
PinUnchanged_ForEach5_accepting_seat(acc, remaining, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_accepting) THEN Some((IF member \in DOMAIN outer_accepting THEN outer_accepting[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_accepting) THEN Some((IF member \in DOMAIN outer_accepting THEN outer_accepting[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN PinUnchanged_ForEach5_accepting_seat(next_acc, remaining \ {item}, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at)

RECURSIVE PinUnchanged_ForEach6_offering_mob(_, _, _, _, _, _, _)
PinUnchanged_ForEach6_offering_mob(acc, remaining, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN PinUnchanged_ForEach6_offering_mob(next_acc, remaining \ {item}, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at)

RECURSIVE PinUnchanged_ForEach6_offering_name(_, _, _, _, _, _, _)
PinUnchanged_ForEach6_offering_name(acc, remaining, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN PinUnchanged_ForEach6_offering_name(next_acc, remaining \ {item}, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at)

RECURSIVE PinUnchanged_ForEach6_offering_seat(_, _, _, _, _, _, _)
PinUnchanged_ForEach6_offering_seat(acc, remaining, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_offering) THEN Some((IF member \in DOMAIN outer_offering THEN outer_offering[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_offering) THEN Some((IF member \in DOMAIN outer_offering THEN outer_offering[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN PinUnchanged_ForEach6_offering_seat(next_acc, remaining \ {item}, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at)

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_accepting_mob(_, _)
LaunchTooManyWithdrawn_ForEach7_row_accepting_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_accepting_mob(next_acc, remaining \ {item})

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_acceptor(_, _)
LaunchTooManyWithdrawn_ForEach7_row_acceptor(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_acceptor(next_acc, remaining \ {item})

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_generation(_, _)
LaunchTooManyWithdrawn_ForEach7_row_generation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_generation(next_acc, remaining \ {item})

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_offerer_members(_, _)
LaunchTooManyWithdrawn_ForEach7_row_offerer_members(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_offerer_members(next_acc, remaining \ {item})

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_offerers(_, _)
LaunchTooManyWithdrawn_ForEach7_row_offerers(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_offerers(next_acc, remaining \ {item})

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_offering_mob(_, _)
LaunchTooManyWithdrawn_ForEach7_row_offering_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_offering_mob(next_acc, remaining \ {item})

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_pair(_, _)
LaunchTooManyWithdrawn_ForEach7_row_pair(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_pair(next_acc, remaining \ {item})

RECURSIVE LaunchTooManyWithdrawn_ForEach7_row_route(_, _)
LaunchTooManyWithdrawn_ForEach7_row_route(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN LaunchTooManyWithdrawn_ForEach7_row_route(next_acc, remaining \ {item})

RECURSIVE LaunchMarked_ForEach8_marked_rows(_, _)
LaunchMarked_ForEach8_marked_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == (acc \cup {unkept}) IN LaunchMarked_ForEach8_marked_rows(next_acc, remaining \ {item})

RECURSIVE LaunchMarked_ForEach9_marked_rows(_, _)
LaunchMarked_ForEach9_marked_rows(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET changed == item IN LET next_acc == (acc \cup {changed}) IN LaunchMarked_ForEach9_marked_rows(next_acc, remaining \ {item})

RECURSIVE ApplyWritten_ForEach10_in_force_row(_, _)
ApplyWritten_ForEach10_in_force_row(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == MapRemove(acc, (IF "value" \in DOMAIN (IF (unkept \in DOMAIN row_pair) THEN Some((IF unkept \in DOMAIN row_pair THEN row_pair[unkept] ELSE "None")) ELSE None) THEN (IF (unkept \in DOMAIN row_pair) THEN Some((IF unkept \in DOMAIN row_pair THEN row_pair[unkept] ELSE "None")) ELSE None)["value"] ELSE None)) IN ApplyWritten_ForEach10_in_force_row(next_acc, remaining \ {item})

RECURSIVE ApplyWritten_ForEach10_in_force_set(_, _)
ApplyWritten_ForEach10_in_force_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == (acc \ {unkept}) IN ApplyWritten_ForEach10_in_force_set(next_acc, remaining \ {item})

RECURSIVE ApplyWritten_ForEach10_row_withdrawn_at(_, _)
ApplyWritten_ForEach10_row_withdrawn_at(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == MapSet(acc, unkept, staged_revision) IN ApplyWritten_ForEach10_row_withdrawn_at(next_acc, remaining \ {item})

RECURSIVE ApplyWritten_ForEach10_withdrawn_set(_, _)
ApplyWritten_ForEach10_withdrawn_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == (acc \cup {unkept}) IN ApplyWritten_ForEach10_withdrawn_set(next_acc, remaining \ {item})

RECURSIVE ApplyWritten_ForEach11_in_force_row(_, _)
ApplyWritten_ForEach11_in_force_row(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapSet(acc, (IF "value" \in DOMAIN (IF (staged \in DOMAIN row_pair) THEN Some((IF staged \in DOMAIN row_pair THEN row_pair[staged] ELSE "None")) ELSE None) THEN (IF (staged \in DOMAIN row_pair) THEN Some((IF staged \in DOMAIN row_pair THEN row_pair[staged] ELSE "None")) ELSE None)["value"] ELSE None), staged) IN ApplyWritten_ForEach11_in_force_row(next_acc, remaining \ {item})

RECURSIVE ApplyWritten_ForEach11_in_force_set(_, _)
ApplyWritten_ForEach11_in_force_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == (acc \cup {staged}) IN ApplyWritten_ForEach11_in_force_set(next_acc, remaining \ {item})

RECURSIVE ApplyWritten_ForEach12_accepting_mob(_, _, _, _, _, _, _)
ApplyWritten_ForEach12_accepting_mob(acc, remaining, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN ApplyWritten_ForEach12_accepting_mob(next_acc, remaining \ {item}, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at)

RECURSIVE ApplyWritten_ForEach12_accepting_name(_, _, _, _, _, _, _)
ApplyWritten_ForEach12_accepting_name(acc, remaining, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN ApplyWritten_ForEach12_accepting_name(next_acc, remaining \ {item}, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at)

RECURSIVE ApplyWritten_ForEach12_accepting_seat(_, _, _, _, _, _, _)
ApplyWritten_ForEach12_accepting_seat(acc, remaining, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_accepting) THEN Some((IF member \in DOMAIN outer_accepting THEN outer_accepting[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_accepting) THEN Some((IF member \in DOMAIN outer_accepting THEN outer_accepting[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN ApplyWritten_ForEach12_accepting_seat(next_acc, remaining \ {item}, outer_accepting, outer_member_mob, outer_member_name, outer_now, outer_read_at)

RECURSIVE ApplyWritten_ForEach13_offering_mob(_, _, _, _, _, _, _)
ApplyWritten_ForEach13_offering_mob(acc, remaining, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN ApplyWritten_ForEach13_offering_mob(next_acc, remaining \ {item}, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at)

RECURSIVE ApplyWritten_ForEach13_offering_name(_, _, _, _, _, _, _)
ApplyWritten_ForEach13_offering_name(acc, remaining, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN ApplyWritten_ForEach13_offering_name(next_acc, remaining \ {item}, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at)

RECURSIVE ApplyWritten_ForEach13_offering_seat(_, _, _, _, _, _, _)
ApplyWritten_ForEach13_offering_seat(acc, remaining, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((member \in DOMAIN outer_member_mob) /\ (member \in DOMAIN outer_member_name) /\ ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) /\ ((IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_now THEN outer_now[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None) = (IF ((IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at) THEN Some((IF (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN outer_read_at THEN outer_read_at[(IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE 0)) ELSE None)) /\ lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_mob) THEN Some((IF member \in DOMAIN outer_member_mob THEN outer_member_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_member_name) THEN Some((IF member \in DOMAIN outer_member_name THEN outer_member_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapSet(acc, member, (IF "value" \in DOMAIN (IF (member \in DOMAIN outer_offering) THEN Some((IF member \in DOMAIN outer_offering THEN outer_offering[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN outer_offering) THEN Some((IF member \in DOMAIN outer_offering THEN outer_offering[member] ELSE "None")) ELSE None)["value"] ELSE None)) ELSE acc IN ApplyWritten_ForEach13_offering_seat(next_acc, remaining \ {item}, outer_member_mob, outer_member_name, outer_now, outer_offering, outer_read_at)

RECURSIVE LaunchWritten_ForEach14_in_force_row(_, _)
LaunchWritten_ForEach14_in_force_row(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == MapRemove(acc, (IF "value" \in DOMAIN (IF (unkept \in DOMAIN row_pair) THEN Some((IF unkept \in DOMAIN row_pair THEN row_pair[unkept] ELSE "None")) ELSE None) THEN (IF (unkept \in DOMAIN row_pair) THEN Some((IF unkept \in DOMAIN row_pair THEN row_pair[unkept] ELSE "None")) ELSE None)["value"] ELSE None)) IN LaunchWritten_ForEach14_in_force_row(next_acc, remaining \ {item})

RECURSIVE LaunchWritten_ForEach14_in_force_set(_, _)
LaunchWritten_ForEach14_in_force_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == (acc \ {unkept}) IN LaunchWritten_ForEach14_in_force_set(next_acc, remaining \ {item})

RECURSIVE LaunchWritten_ForEach14_row_withdrawn_at(_, _)
LaunchWritten_ForEach14_row_withdrawn_at(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == MapSet(acc, unkept, staged_revision) IN LaunchWritten_ForEach14_row_withdrawn_at(next_acc, remaining \ {item})

RECURSIVE LaunchWritten_ForEach14_withdrawn_set(_, _)
LaunchWritten_ForEach14_withdrawn_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET unkept == item IN LET next_acc == (acc \cup {unkept}) IN LaunchWritten_ForEach14_withdrawn_set(next_acc, remaining \ {item})

RECURSIVE LaunchWritten_ForEach15_in_force_row(_, _)
LaunchWritten_ForEach15_in_force_row(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapSet(acc, (IF "value" \in DOMAIN (IF (staged \in DOMAIN row_pair) THEN Some((IF staged \in DOMAIN row_pair THEN row_pair[staged] ELSE "None")) ELSE None) THEN (IF (staged \in DOMAIN row_pair) THEN Some((IF staged \in DOMAIN row_pair THEN row_pair[staged] ELSE "None")) ELSE None)["value"] ELSE None), staged) IN LaunchWritten_ForEach15_in_force_row(next_acc, remaining \ {item})

RECURSIVE LaunchWritten_ForEach15_in_force_set(_, _)
LaunchWritten_ForEach15_in_force_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == (acc \cup {staged}) IN LaunchWritten_ForEach15_in_force_set(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_accepting_mob(_, _)
ApplyNotWritten_ForEach16_row_accepting_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_accepting_mob(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_acceptor(_, _)
ApplyNotWritten_ForEach16_row_acceptor(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_acceptor(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_generation(_, _)
ApplyNotWritten_ForEach16_row_generation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_generation(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_offerer_members(_, _)
ApplyNotWritten_ForEach16_row_offerer_members(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_offerer_members(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_offerers(_, _)
ApplyNotWritten_ForEach16_row_offerers(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_offerers(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_offering_mob(_, _)
ApplyNotWritten_ForEach16_row_offering_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_offering_mob(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_pair(_, _)
ApplyNotWritten_ForEach16_row_pair(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_pair(next_acc, remaining \ {item})

RECURSIVE ApplyNotWritten_ForEach16_row_route(_, _)
ApplyNotWritten_ForEach16_row_route(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET staged == item IN LET next_acc == MapRemove(acc, staged) IN ApplyNotWritten_ForEach16_row_route(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach17_settled_generation(_, _)
SettleWritten_ForEach17_settled_generation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == IF raises_the_entry(acc, row_pair, row_generation, settled) THEN MapSet(acc, (IF "value" \in DOMAIN (IF (settled \in DOMAIN row_pair) THEN Some((IF settled \in DOMAIN row_pair THEN row_pair[settled] ELSE "None")) ELSE None) THEN (IF (settled \in DOMAIN row_pair) THEN Some((IF settled \in DOMAIN row_pair THEN row_pair[settled] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (settled \in DOMAIN row_generation) THEN Some((IF settled \in DOMAIN row_generation THEN row_generation[settled] ELSE 0)) ELSE None) THEN (IF (settled \in DOMAIN row_generation) THEN Some((IF settled \in DOMAIN row_generation THEN row_generation[settled] ELSE 0)) ELSE None)["value"] ELSE None)) ELSE acc IN SettleWritten_ForEach17_settled_generation(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach18_accepting_mob(_, _)
SettleWritten_ForEach18_accepting_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN SettleWritten_ForEach18_accepting_mob(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach18_accepting_name(_, _)
SettleWritten_ForEach18_accepting_name(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN SettleWritten_ForEach18_accepting_name(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach18_accepting_seat(_, _)
SettleWritten_ForEach18_accepting_seat(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(names_acceptor(row_accepting_mob, row_acceptor, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN SettleWritten_ForEach18_accepting_seat(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach19_offering_mob(_, _)
SettleWritten_ForEach19_offering_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN SettleWritten_ForEach19_offering_mob(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach19_offering_name(_, _)
SettleWritten_ForEach19_offering_name(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN SettleWritten_ForEach19_offering_name(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach19_offering_seat(_, _)
SettleWritten_ForEach19_offering_seat(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ~(lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, settling, (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) THEN MapRemove(acc, member) ELSE acc IN SettleWritten_ForEach19_offering_seat(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_accepting_mob(_, _)
SettleWritten_ForEach20_row_accepting_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_accepting_mob(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_acceptor(_, _)
SettleWritten_ForEach20_row_acceptor(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_acceptor(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_generation(_, _)
SettleWritten_ForEach20_row_generation(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_generation(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_offerer_members(_, _)
SettleWritten_ForEach20_row_offerer_members(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_offerer_members(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_offerers(_, _)
SettleWritten_ForEach20_row_offerers(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_offerers(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_offering_mob(_, _)
SettleWritten_ForEach20_row_offering_mob(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_offering_mob(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_pair(_, _)
SettleWritten_ForEach20_row_pair(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_pair(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_route(_, _)
SettleWritten_ForEach20_row_route(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_route(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_route_name(_, _)
SettleWritten_ForEach20_row_route_name(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_route_name(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_row_withdrawn_at(_, _)
SettleWritten_ForEach20_row_withdrawn_at(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == MapRemove(acc, settled) IN SettleWritten_ForEach20_row_withdrawn_at(next_acc, remaining \ {item})

RECURSIVE SettleWritten_ForEach20_withdrawn_set(_, _)
SettleWritten_ForEach20_withdrawn_set(acc, remaining) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET settled == item IN LET next_acc == (acc \ {settled}) IN SettleWritten_ForEach20_withdrawn_set(next_acc, remaining \ {item})

RECURSIVE MobLoadBeganIdle_ForEach21_accepting_mob(_, _, _)
MobLoadBeganIdle_ForEach21_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganIdle_ForEach21_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganIdle_ForEach21_accepting_name(_, _, _)
MobLoadBeganIdle_ForEach21_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganIdle_ForEach21_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganIdle_ForEach21_accepting_seat(_, _, _)
MobLoadBeganIdle_ForEach21_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganIdle_ForEach21_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganIdle_ForEach22_offering_mob(_, _, _)
MobLoadBeganIdle_ForEach22_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganIdle_ForEach22_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganIdle_ForEach22_offering_name(_, _, _)
MobLoadBeganIdle_ForEach22_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganIdle_ForEach22_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganIdle_ForEach22_offering_seat(_, _, _)
MobLoadBeganIdle_ForEach22_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganIdle_ForEach22_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganReading_ForEach23_accepting_mob(_, _, _)
MobLoadBeganReading_ForEach23_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganReading_ForEach23_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganReading_ForEach23_accepting_name(_, _, _)
MobLoadBeganReading_ForEach23_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganReading_ForEach23_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganReading_ForEach23_accepting_seat(_, _, _)
MobLoadBeganReading_ForEach23_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganReading_ForEach23_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganReading_ForEach24_offering_mob(_, _, _)
MobLoadBeganReading_ForEach24_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganReading_ForEach24_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganReading_ForEach24_offering_name(_, _, _)
MobLoadBeganReading_ForEach24_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganReading_ForEach24_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganReading_ForEach24_offering_seat(_, _, _)
MobLoadBeganReading_ForEach24_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganReading_ForEach24_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganDeclaring_ForEach25_accepting_mob(_, _, _)
MobLoadBeganDeclaring_ForEach25_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganDeclaring_ForEach25_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganDeclaring_ForEach25_accepting_name(_, _, _)
MobLoadBeganDeclaring_ForEach25_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganDeclaring_ForEach25_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganDeclaring_ForEach25_accepting_seat(_, _, _)
MobLoadBeganDeclaring_ForEach25_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganDeclaring_ForEach25_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganDeclaring_ForEach26_offering_mob(_, _, _)
MobLoadBeganDeclaring_ForEach26_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganDeclaring_ForEach26_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganDeclaring_ForEach26_offering_name(_, _, _)
MobLoadBeganDeclaring_ForEach26_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganDeclaring_ForEach26_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganDeclaring_ForEach26_offering_seat(_, _, _)
MobLoadBeganDeclaring_ForEach26_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganDeclaring_ForEach26_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganMarked_ForEach27_accepting_mob(_, _, _)
MobLoadBeganMarked_ForEach27_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganMarked_ForEach27_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganMarked_ForEach27_accepting_name(_, _, _)
MobLoadBeganMarked_ForEach27_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganMarked_ForEach27_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganMarked_ForEach27_accepting_seat(_, _, _)
MobLoadBeganMarked_ForEach27_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganMarked_ForEach27_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganMarked_ForEach28_offering_mob(_, _, _)
MobLoadBeganMarked_ForEach28_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganMarked_ForEach28_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganMarked_ForEach28_offering_name(_, _, _)
MobLoadBeganMarked_ForEach28_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganMarked_ForEach28_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganMarked_ForEach28_offering_seat(_, _, _)
MobLoadBeganMarked_ForEach28_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganMarked_ForEach28_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganUnresolved_ForEach29_accepting_mob(_, _, _)
MobLoadBeganUnresolved_ForEach29_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganUnresolved_ForEach29_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganUnresolved_ForEach29_accepting_name(_, _, _)
MobLoadBeganUnresolved_ForEach29_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganUnresolved_ForEach29_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganUnresolved_ForEach29_accepting_seat(_, _, _)
MobLoadBeganUnresolved_ForEach29_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganUnresolved_ForEach29_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganUnresolved_ForEach30_offering_mob(_, _, _)
MobLoadBeganUnresolved_ForEach30_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganUnresolved_ForEach30_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganUnresolved_ForEach30_offering_name(_, _, _)
MobLoadBeganUnresolved_ForEach30_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganUnresolved_ForEach30_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganUnresolved_ForEach30_offering_seat(_, _, _)
MobLoadBeganUnresolved_ForEach30_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganUnresolved_ForEach30_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganSettling_ForEach31_accepting_mob(_, _, _)
MobLoadBeganSettling_ForEach31_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganSettling_ForEach31_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganSettling_ForEach31_accepting_name(_, _, _)
MobLoadBeganSettling_ForEach31_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganSettling_ForEach31_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganSettling_ForEach31_accepting_seat(_, _, _)
MobLoadBeganSettling_ForEach31_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganSettling_ForEach31_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganSettling_ForEach32_offering_mob(_, _, _)
MobLoadBeganSettling_ForEach32_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganSettling_ForEach32_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganSettling_ForEach32_offering_name(_, _, _)
MobLoadBeganSettling_ForEach32_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganSettling_ForEach32_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadBeganSettling_ForEach32_offering_seat(_, _, _)
MobLoadBeganSettling_ForEach32_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadBeganSettling_ForEach32_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedIdle_ForEach33_accepting_mob(_, _, _)
MobLoadedIdle_ForEach33_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedIdle_ForEach33_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedIdle_ForEach33_accepting_name(_, _, _)
MobLoadedIdle_ForEach33_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedIdle_ForEach33_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedIdle_ForEach33_accepting_seat(_, _, _)
MobLoadedIdle_ForEach33_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedIdle_ForEach33_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedIdle_ForEach34_offering_mob(_, _, _)
MobLoadedIdle_ForEach34_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedIdle_ForEach34_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedIdle_ForEach34_offering_name(_, _, _)
MobLoadedIdle_ForEach34_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedIdle_ForEach34_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedIdle_ForEach34_offering_seat(_, _, _)
MobLoadedIdle_ForEach34_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedIdle_ForEach34_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedReading_ForEach35_accepting_mob(_, _, _)
MobLoadedReading_ForEach35_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedReading_ForEach35_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedReading_ForEach35_accepting_name(_, _, _)
MobLoadedReading_ForEach35_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedReading_ForEach35_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedReading_ForEach35_accepting_seat(_, _, _)
MobLoadedReading_ForEach35_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedReading_ForEach35_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedReading_ForEach36_offering_mob(_, _, _)
MobLoadedReading_ForEach36_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedReading_ForEach36_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedReading_ForEach36_offering_name(_, _, _)
MobLoadedReading_ForEach36_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedReading_ForEach36_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedReading_ForEach36_offering_seat(_, _, _)
MobLoadedReading_ForEach36_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedReading_ForEach36_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedDeclaring_ForEach37_accepting_mob(_, _, _)
MobLoadedDeclaring_ForEach37_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedDeclaring_ForEach37_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedDeclaring_ForEach37_accepting_name(_, _, _)
MobLoadedDeclaring_ForEach37_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedDeclaring_ForEach37_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedDeclaring_ForEach37_accepting_seat(_, _, _)
MobLoadedDeclaring_ForEach37_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedDeclaring_ForEach37_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedDeclaring_ForEach38_offering_mob(_, _, _)
MobLoadedDeclaring_ForEach38_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedDeclaring_ForEach38_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedDeclaring_ForEach38_offering_name(_, _, _)
MobLoadedDeclaring_ForEach38_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedDeclaring_ForEach38_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedDeclaring_ForEach38_offering_seat(_, _, _)
MobLoadedDeclaring_ForEach38_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedDeclaring_ForEach38_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedMarked_ForEach39_accepting_mob(_, _, _)
MobLoadedMarked_ForEach39_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedMarked_ForEach39_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedMarked_ForEach39_accepting_name(_, _, _)
MobLoadedMarked_ForEach39_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedMarked_ForEach39_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedMarked_ForEach39_accepting_seat(_, _, _)
MobLoadedMarked_ForEach39_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedMarked_ForEach39_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedMarked_ForEach40_offering_mob(_, _, _)
MobLoadedMarked_ForEach40_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedMarked_ForEach40_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedMarked_ForEach40_offering_name(_, _, _)
MobLoadedMarked_ForEach40_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedMarked_ForEach40_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedMarked_ForEach40_offering_seat(_, _, _)
MobLoadedMarked_ForEach40_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedMarked_ForEach40_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedUnresolved_ForEach41_accepting_mob(_, _, _)
MobLoadedUnresolved_ForEach41_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedUnresolved_ForEach41_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedUnresolved_ForEach41_accepting_name(_, _, _)
MobLoadedUnresolved_ForEach41_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedUnresolved_ForEach41_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedUnresolved_ForEach41_accepting_seat(_, _, _)
MobLoadedUnresolved_ForEach41_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedUnresolved_ForEach41_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedUnresolved_ForEach42_offering_mob(_, _, _)
MobLoadedUnresolved_ForEach42_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedUnresolved_ForEach42_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedUnresolved_ForEach42_offering_name(_, _, _)
MobLoadedUnresolved_ForEach42_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedUnresolved_ForEach42_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedUnresolved_ForEach42_offering_seat(_, _, _)
MobLoadedUnresolved_ForEach42_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedUnresolved_ForEach42_offering_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedSettling_ForEach43_accepting_mob(_, _, _)
MobLoadedSettling_ForEach43_accepting_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedSettling_ForEach43_accepting_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedSettling_ForEach43_accepting_name(_, _, _)
MobLoadedSettling_ForEach43_accepting_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedSettling_ForEach43_accepting_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedSettling_ForEach43_accepting_seat(_, _, _)
MobLoadedSettling_ForEach43_accepting_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedSettling_ForEach43_accepting_seat(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedSettling_ForEach44_offering_mob(_, _, _)
MobLoadedSettling_ForEach44_offering_mob(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN acc) THEN Some((IF member \in DOMAIN acc THEN acc[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedSettling_ForEach44_offering_mob(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedSettling_ForEach44_offering_name(_, _, _)
MobLoadedSettling_ForEach44_offering_name(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedSettling_ForEach44_offering_name(next_acc, remaining \ {item}, outer_mob)

RECURSIVE MobLoadedSettling_ForEach44_offering_seat(_, _, _)
MobLoadedSettling_ForEach44_offering_seat(acc, remaining, outer_mob) == IF remaining = {} THEN acc ELSE LET item == CHOOSE x \in remaining : TRUE IN LET member == item IN LET next_acc == IF ((IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) = Some(outer_mob)) THEN MapRemove(acc, member) ELSE acc IN MobLoadedSettling_ForEach44_offering_seat(next_acc, remaining \ {item}, outer_mob)

OpenSpeaking(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Closed"
    /\ arg_speaks
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ speaks' = TRUE
    /\ keeps_document' = arg_keeps_document
    /\ withdrawn_limit' = arg_withdrawn_limit
    /\ UnchangedFrame_c284e4d219bfaa85


OpenCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Closed"
    /\ (arg_speaks = FALSE)
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ keeps_document' = arg_keeps_document
    /\ withdrawn_limit' = arg_withdrawn_limit
    /\ UnchangedFrame_8b12657702672960


OpenAgainCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


OpenAgainRefused(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


OpenAgainIdle(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


OpenAgainReading(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


OpenAgainDeclaring(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


OpenAgainMarked(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


OpenAgainUnresolved(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


OpenAgainSettling(arg_speaks, arg_keeps_document, arg_withdrawn_limit) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginRecordReadIdle ==
    /\ phase = "Idle"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ record' = "NotRead"
    /\ read_malformed' = FALSE
    /\ revision' = 0
    /\ row_pair' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ row_offering_mob' = [x \in {} |-> None]
    /\ row_accepting_mob' = [x \in {} |-> None]
    /\ row_offerers' = [x \in {} |-> None]
    /\ row_offerer_members' = [x \in {} |-> None]
    /\ row_acceptor' = [x \in {} |-> None]
    /\ row_route' = [x \in {} |-> None]
    /\ row_route_name' = [x \in {} |-> None]
    /\ row_withdrawn_at' = [x \in {} |-> None]
    /\ in_force_set' = {}
    /\ withdrawn_set' = {}
    /\ staged_set' = {}
    /\ in_force_row' = [x \in {} |-> None]
    /\ settled_generation' = [x \in {} |-> None]
    /\ UnchangedFrame_57004def3927cc24


BeginRecordReadUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ record' = "NotRead"
    /\ read_malformed' = FALSE
    /\ revision' = 0
    /\ row_pair' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ row_offering_mob' = [x \in {} |-> None]
    /\ row_accepting_mob' = [x \in {} |-> None]
    /\ row_offerers' = [x \in {} |-> None]
    /\ row_offerer_members' = [x \in {} |-> None]
    /\ row_acceptor' = [x \in {} |-> None]
    /\ row_route' = [x \in {} |-> None]
    /\ row_route_name' = [x \in {} |-> None]
    /\ row_withdrawn_at' = [x \in {} |-> None]
    /\ in_force_set' = {}
    /\ withdrawn_set' = {}
    /\ staged_set' = {}
    /\ in_force_row' = [x \in {} |-> None]
    /\ settled_generation' = [x \in {} |-> None]
    /\ staged_revision' = 0
    /\ for_launch' = FALSE
    /\ declared_pairs' = {}
    /\ declaration_differs' = FALSE
    /\ to_withdraw' = {}
    /\ content_changed' = {}
    /\ staged_naming' = {}
    /\ staged_naming_mobs' = {}
    /\ staged_naming_mob' = [x \in {} |-> None]
    /\ staged_naming_name' = [x \in {} |-> None]
    /\ marked_rows' = {}
    /\ naming' = {}
    /\ naming_mobs' = {}
    /\ naming_mob' = [x \in {} |-> None]
    /\ naming_name' = [x \in {} |-> None]
    /\ UnchangedFrame_073bebe8bfbe958b


BeginRecordReadCandidate ==
    /\ phase = "Candidate"
    /\ (record = "NotRead")
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = FALSE
    /\ UnchangedFrame_11cb1dae7dd3387e


BeginRecordReadCandidateAgain ==
    /\ phase = "Candidate"
    /\ (record # "NotRead")
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginRecordReadOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginRecordReadOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginRecordReadOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginRecordReadOutOfOrderDeclaring ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginRecordReadOutOfOrderMarked ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginRecordReadOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowInForce(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Reading"
    /\ (standing = "InForce")
    /\ row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)
    /\ ~((pair \in DOMAIN in_force_row))
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ row_pair' = MapSet(row_pair, row, pair)
    /\ row_generation' = MapSet(row_generation, row, generation)
    /\ row_offering_mob' = MapSet(row_offering_mob, row, arg_offering_mob)
    /\ row_accepting_mob' = MapSet(row_accepting_mob, row, arg_accepting_mob)
    /\ row_offerers' = MapSet(row_offerers, row, offerers)
    /\ row_offerer_members' = MapSet(row_offerer_members, row, offerer_members)
    /\ row_acceptor' = MapSet(row_acceptor, row, acceptor)
    /\ row_route' = MapSet(row_route, row, route)
    /\ row_route_name' = IF (route # "SameHost") THEN MapSet(row_route_name, row, route_name) ELSE row_route_name
    /\ in_force_set' = (in_force_set \cup {row})
    /\ in_force_row' = MapSet(in_force_row, pair, row)
    /\ UnchangedFrame_4d6e517d659b4c0b


AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Reading"
    /\ (standing = "Withdrawn")
    /\ row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)
    /\ (withdrawn_at > generation)
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ row_pair' = MapSet(row_pair, row, pair)
    /\ row_generation' = MapSet(row_generation, row, generation)
    /\ row_offering_mob' = MapSet(row_offering_mob, row, arg_offering_mob)
    /\ row_accepting_mob' = MapSet(row_accepting_mob, row, arg_accepting_mob)
    /\ row_offerers' = MapSet(row_offerers, row, offerers)
    /\ row_offerer_members' = MapSet(row_offerer_members, row, offerer_members)
    /\ row_acceptor' = MapSet(row_acceptor, row, acceptor)
    /\ row_route' = MapSet(row_route, row, route)
    /\ row_route_name' = IF (route # "SameHost") THEN MapSet(row_route_name, row, route_name) ELSE row_route_name
    /\ row_withdrawn_at' = MapSet(row_withdrawn_at, row, withdrawn_at)
    /\ withdrawn_set' = (withdrawn_set \cup {row})
    /\ UnchangedFrame_2904648f7eb962c9


AdoptRowInForceMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Reading"
    /\ (standing = "InForce")
    /\ (IF ~(row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)) THEN TRUE ELSE (pair \in DOMAIN in_force_row))
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = TRUE
    /\ UnchangedFrame_11cb1dae7dd3387e


AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Reading"
    /\ (standing = "Withdrawn")
    /\ (IF ~(row_is_new(row_pair, row_generation, settled_generation, row, pair, generation)) THEN TRUE ELSE (withdrawn_at <= generation))
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = TRUE
    /\ UnchangedFrame_11cb1dae7dd3387e


AdoptRowOutOfOrderClosed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowOutOfOrderCandidate(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowOutOfOrderRefused(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowOutOfOrderIdle(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowOutOfOrderDeclaring(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowOutOfOrderMarked(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowOutOfOrderUnresolved(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptRowOutOfOrderSettling(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettled(row, pair, generation) ==
    /\ phase = "Reading"
    /\ entry_is_new(row_pair, row_generation, settled_generation, row, pair, generation)
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ settled_generation' = MapSet(settled_generation, pair, generation)
    /\ UnchangedFrame_ae1cf3c1a6e7b3a8


AdoptSettledMalformed(row, pair, generation) ==
    /\ phase = "Reading"
    /\ ~(entry_is_new(row_pair, row_generation, settled_generation, row, pair, generation))
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ read_malformed' = TRUE
    /\ UnchangedFrame_11cb1dae7dd3387e


AdoptSettledOutOfOrderClosed(row, pair, generation) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettledOutOfOrderCandidate(row, pair, generation) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettledOutOfOrderRefused(row, pair, generation) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettledOutOfOrderIdle(row, pair, generation) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettledOutOfOrderDeclaring(row, pair, generation) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettledOutOfOrderMarked(row, pair, generation) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettledOutOfOrderUnresolved(row, pair, generation) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AdoptSettledOutOfOrderSettling(row, pair, generation) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordRead(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ speaks
    /\ (readable /\ (read_malformed = FALSE) /\ table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ record' = "Read"
    /\ revision' = arg_revision
    /\ accepting_seat' = EndRecordRead_ForEach0_accepting_seat(accepting_seat, DOMAIN accepting_seat)
    /\ accepting_mob' = EndRecordRead_ForEach0_accepting_mob(accepting_mob, DOMAIN accepting_seat)
    /\ accepting_name' = EndRecordRead_ForEach0_accepting_name(accepting_name, DOMAIN accepting_seat)
    /\ offering_seat' = EndRecordRead_ForEach1_offering_seat(offering_seat, DOMAIN offering_seat)
    /\ offering_mob' = EndRecordRead_ForEach1_offering_mob(offering_mob, DOMAIN offering_seat)
    /\ offering_name' = EndRecordRead_ForEach1_offering_name(offering_name, DOMAIN offering_seat)
    /\ UnchangedFrame_97da4d90824db1e4


EndRecordReadCandidate(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ (speaks = FALSE)
    /\ (readable /\ (read_malformed = FALSE) /\ table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ record' = "Read"
    /\ revision' = arg_revision
    /\ UnchangedFrame_46e0c6839bce9d98


EndRecordReadUnreadable(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ speaks
    /\ (IF (readable = FALSE) THEN TRUE ELSE (IF read_malformed THEN TRUE ELSE ~(table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ record' = "Unreadable"
    /\ revision' = 0
    /\ row_pair' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ row_offering_mob' = [x \in {} |-> None]
    /\ row_accepting_mob' = [x \in {} |-> None]
    /\ row_offerers' = [x \in {} |-> None]
    /\ row_offerer_members' = [x \in {} |-> None]
    /\ row_acceptor' = [x \in {} |-> None]
    /\ row_route' = [x \in {} |-> None]
    /\ row_route_name' = [x \in {} |-> None]
    /\ row_withdrawn_at' = [x \in {} |-> None]
    /\ in_force_set' = {}
    /\ withdrawn_set' = {}
    /\ in_force_row' = [x \in {} |-> None]
    /\ settled_generation' = [x \in {} |-> None]
    /\ accepting_seat' = [x \in {} |-> None]
    /\ accepting_mob' = [x \in {} |-> None]
    /\ accepting_name' = [x \in {} |-> None]
    /\ offering_seat' = [x \in {} |-> None]
    /\ offering_mob' = [x \in {} |-> None]
    /\ offering_name' = [x \in {} |-> None]
    /\ UnchangedFrame_65a555afcc779ff7


EndRecordReadUnreadableCandidate(arg_revision, readable) ==
    /\ phase = "Reading"
    /\ (speaks = FALSE)
    /\ (IF (readable = FALSE) THEN TRUE ELSE (IF read_malformed THEN TRUE ELSE ~(table_within(row_generation, row_withdrawn_at, settled_generation, arg_revision))))
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ record' = "Unreadable"
    /\ revision' = 0
    /\ row_pair' = [x \in {} |-> None]
    /\ row_generation' = [x \in {} |-> None]
    /\ row_offering_mob' = [x \in {} |-> None]
    /\ row_accepting_mob' = [x \in {} |-> None]
    /\ row_offerers' = [x \in {} |-> None]
    /\ row_offerer_members' = [x \in {} |-> None]
    /\ row_acceptor' = [x \in {} |-> None]
    /\ row_route' = [x \in {} |-> None]
    /\ row_route_name' = [x \in {} |-> None]
    /\ row_withdrawn_at' = [x \in {} |-> None]
    /\ in_force_set' = {}
    /\ withdrawn_set' = {}
    /\ in_force_row' = [x \in {} |-> None]
    /\ settled_generation' = [x \in {} |-> None]
    /\ UnchangedFrame_4329601807ae52f5


EndRecordReadOutOfOrderClosed(arg_revision, readable) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordReadOutOfOrderCandidate(arg_revision, readable) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordReadOutOfOrderRefused(arg_revision, readable) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordReadOutOfOrderIdle(arg_revision, readable) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordReadOutOfOrderDeclaring(arg_revision, readable) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordReadOutOfOrderMarked(arg_revision, readable) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordReadOutOfOrderUnresolved(arg_revision, readable) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


EndRecordReadOutOfOrderSettling(arg_revision, readable) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyRouteNotServedCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ (arg_for_launch = FALSE)
    /\ another_gateways_row
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyRouteNotServedIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ another_gateways_row
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyByACandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyRecordsKeepNothing(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ (keeps_document = FALSE)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOverUnreadable(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Unreadable")
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyBeforeARead(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "NotRead")
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWithoutRevision(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Read")
    /\ (arg_revision = 0)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyRollback(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision < revision)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginApply(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ (arg_for_launch = FALSE)
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision >= revision)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ staged_revision' = arg_revision
    /\ for_launch' = FALSE
    /\ to_withdraw' = in_force_set
    /\ UnchangedFrame_0f9a0c98c984d175


LaunchTakenTwiceCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision # None)
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchTakenTwiceIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision # None)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchRouteNotServedCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ another_gateways_row
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchRouteNotServed(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ another_gateways_row
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchBeforeAReadCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "NotRead")
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchBeforeAReadIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "NotRead")
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchOverUnreadableCandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Unreadable")
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ launch' = "NotApplied"
    /\ launch_revision' = Some(arg_revision)
    /\ UnchangedFrame_dbf444bcf30ff7d2


LaunchOverUnreadableIdle(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Unreadable")
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ launch' = "NotApplied"
    /\ launch_revision' = Some(arg_revision)
    /\ UnchangedFrame_dbf444bcf30ff7d2


LaunchByACandidate(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Candidate"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ launch' = "NotAppliedByACandidate"
    /\ launch_revision' = Some(arg_revision)
    /\ UnchangedFrame_dbf444bcf30ff7d2


LaunchWithoutRevision(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")
    /\ (arg_revision = 0)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchOlderThanApplied(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision < revision)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ launch' = "OlderThanApplied"
    /\ launch_revision' = Some(arg_revision)
    /\ UnchangedFrame_dbf444bcf30ff7d2


BeginLaunch(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Idle"
    /\ arg_for_launch
    /\ (launch_revision = None)
    /\ (another_gateways_row = FALSE)
    /\ (record = "Read")
    /\ (arg_revision >= 1)
    /\ (arg_revision >= revision)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ launch_revision' = Some(arg_revision)
    /\ staged_revision' = arg_revision
    /\ for_launch' = TRUE
    /\ to_withdraw' = in_force_set
    /\ UnchangedFrame_9168f75180a7cbdc


BeginDeclarationOutOfOrderClosed(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginDeclarationOutOfOrderRefused(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginDeclarationOutOfOrderReading(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginDeclarationOutOfOrderDeclaring(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginDeclarationOutOfOrderMarked(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginDeclarationOutOfOrderUnresolved(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


BeginDeclarationOutOfOrderSettling(arg_revision, arg_for_launch, another_gateways_row) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowTwice(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Declaring"
    /\ (pair \in declared_pairs)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowAgainstAnotherRow(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ ((pair \in DOMAIN in_force_row) /\ ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowKept(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row))
    /\ same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ declared_pairs' = (declared_pairs \cup {pair})
    /\ to_withdraw' = (to_withdraw \ {row})
    /\ content_changed' = IF (same_content = FALSE) THEN (content_changed \cup {row}) ELSE content_changed
    /\ UnchangedFrame_1f771c9fed767f26


DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ (staged_revision > revision)
    /\ (IF ~((pair \in DOMAIN in_force_row)) THEN TRUE ELSE (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ~(same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor))))
    /\ row_is_new(row_pair, row_generation, settled_generation, new_row, pair, staged_revision)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ row_pair' = MapSet(row_pair, new_row, pair)
    /\ row_generation' = MapSet(row_generation, new_row, staged_revision)
    /\ row_offering_mob' = MapSet(row_offering_mob, new_row, arg_offering_mob)
    /\ row_accepting_mob' = MapSet(row_accepting_mob, new_row, arg_accepting_mob)
    /\ row_offerers' = MapSet(row_offerers, new_row, offerers)
    /\ row_offerer_members' = MapSet(row_offerer_members, new_row, offerer_members)
    /\ row_acceptor' = MapSet(row_acceptor, new_row, acceptor)
    /\ row_route' = MapSet(row_route, new_row, "SameHost")
    /\ staged_set' = (staged_set \cup {new_row})
    /\ declared_pairs' = (declared_pairs \cup {pair})
    /\ staged_naming' = IF ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, arg_accepting_mob, acceptor)) THEN (staged_naming \cup {acceptor_member}) ELSE staged_naming
    /\ staged_naming_mobs' = IF ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, arg_accepting_mob, acceptor)) THEN (staged_naming_mobs \cup {arg_accepting_mob}) ELSE staged_naming_mobs
    /\ staged_naming_mob' = IF ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, arg_accepting_mob, acceptor)) THEN MapSet(staged_naming_mob, acceptor_member, arg_accepting_mob) ELSE staged_naming_mob
    /\ staged_naming_name' = IF ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, arg_accepting_mob, acceptor)) THEN MapSet(staged_naming_name, acceptor_member, acceptor) ELSE staged_naming_name
    /\ UnchangedFrame_33fee7a6240ef54b


DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ (staged_revision > revision)
    /\ (IF ~((pair \in DOMAIN in_force_row)) THEN TRUE ELSE (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ~(same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor))))
    /\ ~(row_is_new(row_pair, row_generation, settled_generation, new_row, pair, staged_revision))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowDiffers(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Declaring"
    /\ ~((pair \in declared_pairs))
    /\ (staged_revision = revision)
    /\ (IF ~((pair \in DOMAIN in_force_row)) THEN TRUE ELSE (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ~(same_authority(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor))))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ declared_pairs' = (declared_pairs \cup {pair})
    /\ declaration_differs' = TRUE
    /\ UnchangedFrame_6e3cbb362d6356a6


DeclareRowOutOfOrderClosed(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowOutOfOrderCandidate(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowOutOfOrderRefused(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowOutOfOrderIdle(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowOutOfOrderReading(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowOutOfOrderMarked(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowOutOfOrderUnresolved(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


DeclareRowOutOfOrderSettling(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeUnchanged ==
    /\ phase = "Declaring"
    /\ (staged_revision = revision)
    /\ ((declaration_differs = FALSE) /\ (Cardinality(to_withdraw) = 0) /\ (Cardinality(content_changed) = 0))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeConflict ==
    /\ phase = "Declaring"
    /\ (staged_revision = revision)
    /\ (IF declaration_differs THEN TRUE ELSE (IF (Cardinality(to_withdraw) > 0) THEN TRUE ELSE (Cardinality(content_changed) > 0)))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeTooManyWithdrawn ==
    /\ phase = "Declaring"
    /\ (staged_revision > revision)
    /\ (Cardinality(staged_set) > 0)
    /\ (withdrawn_limit < (Cardinality(withdrawn_set) + Cardinality(to_withdraw)))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeStep ==
    /\ phase = "Declaring"
    /\ (staged_revision > revision)
    /\ (IF (Cardinality(staged_set) = 0) THEN TRUE ELSE (withdrawn_limit >= (Cardinality(withdrawn_set) + Cardinality(to_withdraw))))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderMarked ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


JudgeDeclarationOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclaration ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ row_pair' = AbandonDeclaration_ForEach2_row_pair(row_pair, staged_set)
    /\ row_generation' = AbandonDeclaration_ForEach2_row_generation(row_generation, staged_set)
    /\ row_offering_mob' = AbandonDeclaration_ForEach2_row_offering_mob(row_offering_mob, staged_set)
    /\ row_accepting_mob' = AbandonDeclaration_ForEach2_row_accepting_mob(row_accepting_mob, staged_set)
    /\ row_offerers' = AbandonDeclaration_ForEach2_row_offerers(row_offerers, staged_set)
    /\ row_offerer_members' = AbandonDeclaration_ForEach2_row_offerer_members(row_offerer_members, staged_set)
    /\ row_acceptor' = AbandonDeclaration_ForEach2_row_acceptor(row_acceptor, staged_set)
    /\ row_route' = AbandonDeclaration_ForEach2_row_route(row_route, staged_set)
    /\ staged_set' = {}
    /\ staged_revision' = 0
    /\ declared_pairs' = {}
    /\ declaration_differs' = FALSE
    /\ to_withdraw' = {}
    /\ content_changed' = {}
    /\ staged_naming' = {}
    /\ staged_naming_mobs' = {}
    /\ staged_naming_mob' = [x \in {} |-> None]
    /\ staged_naming_name' = [x \in {} |-> None]
    /\ UnchangedFrame_f19f72c5db8ab3ff


AbandonLaunchDeclaration ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderMarked ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


AbandonDeclarationOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApply ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision > revision)
    /\ (IF (Cardinality(staged_set) = 0) THEN TRUE ELSE (withdrawn_limit >= (Cardinality(withdrawn_set) + Cardinality(to_withdraw))))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ marked_rows' = MarkApply_ForEach4_marked_rows(MarkApply_ForEach3_marked_rows(marked_rows, to_withdraw), content_changed)
    /\ naming' = staged_naming
    /\ naming_mobs' = staged_naming_mobs
    /\ naming_mob' = staged_naming_mob
    /\ naming_name' = staged_naming_name
    /\ UnchangedFrame_07ea8282db8a78cd


MarkApplyAtTheAppliedRevision ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision = revision)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOverTheLimit ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision > revision)
    /\ (Cardinality(staged_set) > 0)
    /\ (withdrawn_limit < (Cardinality(withdrawn_set) + Cardinality(to_withdraw)))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyForTheLaunch ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderMarked ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MarkApplyOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchanged(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (staged_revision = revision)
    /\ ((declaration_differs = FALSE) /\ (Cardinality(to_withdraw) = 0) /\ (Cardinality(content_changed) = 0))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ pinned_revision' = revision
    /\ staged_revision' = 0
    /\ declared_pairs' = {}
    /\ accepting_seat' = PinUnchanged_ForEach5_accepting_seat([x \in {} |-> None], DOMAIN accepting, accepting, member_mob, member_name, now, read_at)
    /\ accepting_mob' = PinUnchanged_ForEach5_accepting_mob([x \in {} |-> None], DOMAIN accepting, accepting, member_mob, member_name, now, read_at)
    /\ accepting_name' = PinUnchanged_ForEach5_accepting_name([x \in {} |-> None], DOMAIN accepting, accepting, member_mob, member_name, now, read_at)
    /\ offering_seat' = PinUnchanged_ForEach6_offering_seat([x \in {} |-> None], DOMAIN offering, member_mob, member_name, now, offering, read_at)
    /\ offering_mob' = PinUnchanged_ForEach6_offering_mob([x \in {} |-> None], DOMAIN offering, member_mob, member_name, now, offering, read_at)
    /\ offering_name' = PinUnchanged_ForEach6_offering_name([x \in {} |-> None], DOMAIN offering, member_mob, member_name, now, offering, read_at)
    /\ UnchangedFrame_0040fe1898876900


PinUnchangedOverAnotherDeclaration(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ (IF (staged_revision > revision) THEN TRUE ELSE (IF declaration_differs THEN TRUE ELSE (IF (Cardinality(to_withdraw) > 0) THEN TRUE ELSE (Cardinality(content_changed) > 0))))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedForTheLaunch(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderMarked(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


PinUnchangedOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchSameAsApplied ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision = revision)
    /\ ((declaration_differs = FALSE) /\ (Cardinality(to_withdraw) = 0) /\ (Cardinality(content_changed) = 0))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ launch' = "SameAsApplied"
    /\ staged_revision' = 0
    /\ for_launch' = FALSE
    /\ declared_pairs' = {}
    /\ UnchangedFrame_fa6cd5f3e13de0d0


LaunchConflictsWithApplied ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision = revision)
    /\ (IF declaration_differs THEN TRUE ELSE (IF (Cardinality(to_withdraw) > 0) THEN TRUE ELSE (Cardinality(content_changed) > 0)))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ launch' = "ConflictsWithApplied"
    /\ staged_revision' = 0
    /\ for_launch' = FALSE
    /\ declared_pairs' = {}
    /\ declaration_differs' = FALSE
    /\ to_withdraw' = {}
    /\ content_changed' = {}
    /\ UnchangedFrame_d4fa1e238dea0de8


LaunchTooManyWithdrawn ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision > revision)
    /\ (Cardinality(staged_set) > 0)
    /\ (withdrawn_limit < (Cardinality(withdrawn_set) + Cardinality(to_withdraw)))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ row_pair' = LaunchTooManyWithdrawn_ForEach7_row_pair(row_pair, staged_set)
    /\ row_generation' = LaunchTooManyWithdrawn_ForEach7_row_generation(row_generation, staged_set)
    /\ row_offering_mob' = LaunchTooManyWithdrawn_ForEach7_row_offering_mob(row_offering_mob, staged_set)
    /\ row_accepting_mob' = LaunchTooManyWithdrawn_ForEach7_row_accepting_mob(row_accepting_mob, staged_set)
    /\ row_offerers' = LaunchTooManyWithdrawn_ForEach7_row_offerers(row_offerers, staged_set)
    /\ row_offerer_members' = LaunchTooManyWithdrawn_ForEach7_row_offerer_members(row_offerer_members, staged_set)
    /\ row_acceptor' = LaunchTooManyWithdrawn_ForEach7_row_acceptor(row_acceptor, staged_set)
    /\ row_route' = LaunchTooManyWithdrawn_ForEach7_row_route(row_route, staged_set)
    /\ staged_set' = {}
    /\ launch' = "TooManyWithdrawn"
    /\ staged_revision' = 0
    /\ for_launch' = FALSE
    /\ declared_pairs' = {}
    /\ to_withdraw' = {}
    /\ content_changed' = {}
    /\ staged_naming' = {}
    /\ staged_naming_mobs' = {}
    /\ staged_naming_mob' = [x \in {} |-> None]
    /\ staged_naming_name' = [x \in {} |-> None]
    /\ UnchangedFrame_6e8417f204554735


LaunchMarked ==
    /\ phase = "Declaring"
    /\ for_launch
    /\ (staged_revision > revision)
    /\ (IF (Cardinality(staged_set) = 0) THEN TRUE ELSE (withdrawn_limit >= (Cardinality(withdrawn_set) + Cardinality(to_withdraw))))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ marked_rows' = LaunchMarked_ForEach9_marked_rows(LaunchMarked_ForEach8_marked_rows(marked_rows, to_withdraw), content_changed)
    /\ naming' = staged_naming
    /\ naming_mobs' = staged_naming_mobs
    /\ naming_mob' = staged_naming_mob
    /\ naming_name' = staged_naming_name
    /\ UnchangedFrame_07ea8282db8a78cd


ConcludeLaunchForAnApply ==
    /\ phase = "Declaring"
    /\ (for_launch = FALSE)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderMarked ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ConcludeLaunchOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWritten(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = staged_revision
    /\ row_withdrawn_at' = ApplyWritten_ForEach10_row_withdrawn_at(row_withdrawn_at, to_withdraw)
    /\ in_force_set' = ApplyWritten_ForEach11_in_force_set(ApplyWritten_ForEach10_in_force_set(in_force_set, to_withdraw), staged_set)
    /\ withdrawn_set' = ApplyWritten_ForEach10_withdrawn_set(withdrawn_set, to_withdraw)
    /\ staged_set' = {}
    /\ in_force_row' = ApplyWritten_ForEach11_in_force_row(ApplyWritten_ForEach10_in_force_row(in_force_row, to_withdraw), staged_set)
    /\ pinned_revision' = staged_revision
    /\ staged_revision' = 0
    /\ declared_pairs' = {}
    /\ to_withdraw' = {}
    /\ content_changed' = {}
    /\ staged_naming' = {}
    /\ staged_naming_mobs' = {}
    /\ staged_naming_mob' = [x \in {} |-> None]
    /\ staged_naming_name' = [x \in {} |-> None]
    /\ marked_rows' = {}
    /\ naming' = {}
    /\ naming_mobs' = {}
    /\ naming_mob' = [x \in {} |-> None]
    /\ naming_name' = [x \in {} |-> None]
    /\ accepting_seat' = ApplyWritten_ForEach12_accepting_seat([x \in {} |-> None], DOMAIN accepting, accepting, member_mob, member_name, now, read_at)
    /\ accepting_mob' = ApplyWritten_ForEach12_accepting_mob([x \in {} |-> None], DOMAIN accepting, accepting, member_mob, member_name, now, read_at)
    /\ accepting_name' = ApplyWritten_ForEach12_accepting_name([x \in {} |-> None], DOMAIN accepting, accepting, member_mob, member_name, now, read_at)
    /\ offering_seat' = ApplyWritten_ForEach13_offering_seat([x \in {} |-> None], DOMAIN offering, member_mob, member_name, now, offering, read_at)
    /\ offering_mob' = ApplyWritten_ForEach13_offering_mob([x \in {} |-> None], DOMAIN offering, member_mob, member_name, now, offering, read_at)
    /\ offering_name' = ApplyWritten_ForEach13_offering_name([x \in {} |-> None], DOMAIN offering, member_mob, member_name, now, offering, read_at)
    /\ UnchangedFrame_bbbf777f5f49c2f4


ApplyWrittenForTheLaunch(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Marked"
    /\ for_launch
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderDeclaring(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyWrittenOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWritten ==
    /\ phase = "Marked"
    /\ for_launch
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = staged_revision
    /\ row_withdrawn_at' = LaunchWritten_ForEach14_row_withdrawn_at(row_withdrawn_at, to_withdraw)
    /\ in_force_set' = LaunchWritten_ForEach15_in_force_set(LaunchWritten_ForEach14_in_force_set(in_force_set, to_withdraw), staged_set)
    /\ withdrawn_set' = LaunchWritten_ForEach14_withdrawn_set(withdrawn_set, to_withdraw)
    /\ staged_set' = {}
    /\ in_force_row' = LaunchWritten_ForEach15_in_force_row(LaunchWritten_ForEach14_in_force_row(in_force_row, to_withdraw), staged_set)
    /\ launch' = "Applied"
    /\ staged_revision' = 0
    /\ for_launch' = FALSE
    /\ declared_pairs' = {}
    /\ to_withdraw' = {}
    /\ content_changed' = {}
    /\ staged_naming' = {}
    /\ staged_naming_mobs' = {}
    /\ staged_naming_mob' = [x \in {} |-> None]
    /\ staged_naming_name' = [x \in {} |-> None]
    /\ marked_rows' = {}
    /\ naming' = {}
    /\ naming_mobs' = {}
    /\ naming_mob' = [x \in {} |-> None]
    /\ naming_name' = [x \in {} |-> None]
    /\ UnchangedFrame_0dc51c62738c5cf8


LaunchWrittenForAnApply ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderDeclaring ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


LaunchWrittenOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWritten ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ row_pair' = ApplyNotWritten_ForEach16_row_pair(row_pair, staged_set)
    /\ row_generation' = ApplyNotWritten_ForEach16_row_generation(row_generation, staged_set)
    /\ row_offering_mob' = ApplyNotWritten_ForEach16_row_offering_mob(row_offering_mob, staged_set)
    /\ row_accepting_mob' = ApplyNotWritten_ForEach16_row_accepting_mob(row_accepting_mob, staged_set)
    /\ row_offerers' = ApplyNotWritten_ForEach16_row_offerers(row_offerers, staged_set)
    /\ row_offerer_members' = ApplyNotWritten_ForEach16_row_offerer_members(row_offerer_members, staged_set)
    /\ row_acceptor' = ApplyNotWritten_ForEach16_row_acceptor(row_acceptor, staged_set)
    /\ row_route' = ApplyNotWritten_ForEach16_row_route(row_route, staged_set)
    /\ staged_set' = {}
    /\ staged_revision' = 0
    /\ declared_pairs' = {}
    /\ to_withdraw' = {}
    /\ content_changed' = {}
    /\ staged_naming' = {}
    /\ staged_naming_mobs' = {}
    /\ staged_naming_mob' = [x \in {} |-> None]
    /\ staged_naming_name' = [x \in {} |-> None]
    /\ marked_rows' = {}
    /\ naming' = {}
    /\ naming_mobs' = {}
    /\ naming_mob' = [x \in {} |-> None]
    /\ naming_name' = [x \in {} |-> None]
    /\ UnchangedFrame_67d3194c106bf03e


LaunchNotWritten ==
    /\ phase = "Marked"
    /\ for_launch
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderDeclaring ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyNotWrittenOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnown ==
    /\ phase = "Marked"
    /\ (for_launch = FALSE)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ naming_mobs' = {}
    /\ UnchangedFrame_32faa054ad167a18


LaunchOutcomeNotKnown ==
    /\ phase = "Marked"
    /\ for_launch
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderDeclaring ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ApplyOutcomeNotKnownOutOfOrderSettling ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleByACandidate(row, sending_graph, receiving_graph) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleRecordsKeepNothing(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ (keeps_document = FALSE)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleOverUnreadable(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Unreadable")
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleBeforeARead(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "NotRead")
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNoSuchRow(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Read")
    /\ ~((row \in withdrawn_set))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleHoldsOpenHalf(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Read")
    /\ (row \in withdrawn_set)
    /\ (IF (sending_graph = "HoldsOpen") THEN TRUE ELSE (receiving_graph = "HoldsOpen"))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWithdrawn(row, sending_graph, receiving_graph) ==
    /\ phase = "Idle"
    /\ keeps_document
    /\ (record = "Read")
    /\ (row \in withdrawn_set)
    /\ ((sending_graph # "HoldsOpen") /\ (receiving_graph # "HoldsOpen"))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ settling' = (settling \cup {row})
    /\ UnchangedFrame_d7141cf513817b08


SettleWithdrawnOutOfOrderClosed(row, sending_graph, receiving_graph) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWithdrawnOutOfOrderRefused(row, sending_graph, receiving_graph) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWithdrawnOutOfOrderReading(row, sending_graph, receiving_graph) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWithdrawnOutOfOrderDeclaring(row, sending_graph, receiving_graph) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWithdrawnOutOfOrderMarked(row, sending_graph, receiving_graph) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWithdrawnOutOfOrderUnresolved(row, sending_graph, receiving_graph) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWithdrawnOutOfOrderSettling(row, sending_graph, receiving_graph) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWritten ==
    /\ phase = "Settling"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ row_pair' = SettleWritten_ForEach20_row_pair(row_pair, settling)
    /\ row_generation' = SettleWritten_ForEach20_row_generation(row_generation, settling)
    /\ row_offering_mob' = SettleWritten_ForEach20_row_offering_mob(row_offering_mob, settling)
    /\ row_accepting_mob' = SettleWritten_ForEach20_row_accepting_mob(row_accepting_mob, settling)
    /\ row_offerers' = SettleWritten_ForEach20_row_offerers(row_offerers, settling)
    /\ row_offerer_members' = SettleWritten_ForEach20_row_offerer_members(row_offerer_members, settling)
    /\ row_acceptor' = SettleWritten_ForEach20_row_acceptor(row_acceptor, settling)
    /\ row_route' = SettleWritten_ForEach20_row_route(row_route, settling)
    /\ row_route_name' = SettleWritten_ForEach20_row_route_name(row_route_name, settling)
    /\ row_withdrawn_at' = SettleWritten_ForEach20_row_withdrawn_at(row_withdrawn_at, settling)
    /\ withdrawn_set' = SettleWritten_ForEach20_withdrawn_set(withdrawn_set, settling)
    /\ settled_generation' = SettleWritten_ForEach17_settled_generation(settled_generation, settling)
    /\ settling' = {}
    /\ accepting_seat' = SettleWritten_ForEach18_accepting_seat(accepting_seat, DOMAIN accepting_seat)
    /\ accepting_mob' = SettleWritten_ForEach18_accepting_mob(accepting_mob, DOMAIN accepting_seat)
    /\ accepting_name' = SettleWritten_ForEach18_accepting_name(accepting_name, DOMAIN accepting_seat)
    /\ offering_seat' = SettleWritten_ForEach19_offering_seat(offering_seat, DOMAIN offering_seat)
    /\ offering_mob' = SettleWritten_ForEach19_offering_mob(offering_mob, DOMAIN offering_seat)
    /\ offering_name' = SettleWritten_ForEach19_offering_name(offering_name, DOMAIN offering_seat)
    /\ UnchangedFrame_a80e3d20bb36a463


SettleWrittenOutOfOrderClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWrittenOutOfOrderCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWrittenOutOfOrderRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWrittenOutOfOrderIdle ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWrittenOutOfOrderReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWrittenOutOfOrderDeclaring ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWrittenOutOfOrderMarked ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleWrittenOutOfOrderUnresolved ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettled(end) ==
    /\ phase = "Settling"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ settling' = {}
    /\ UnchangedFrame_d7141cf513817b08


SettleNotSettledOutOfOrderClosed(end) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettledOutOfOrderCandidate(end) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettledOutOfOrderRefused(end) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettledOutOfOrderIdle(end) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettledOutOfOrderReading(end) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettledOutOfOrderDeclaring(end) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettledOutOfOrderMarked(end) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


SettleNotSettledOutOfOrderUnresolved(end) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MobLoadBeganIdle(mob) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadBeganIdle_ForEach21_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadBeganIdle_ForEach21_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadBeganIdle_ForEach21_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadBeganIdle_ForEach22_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadBeganIdle_ForEach22_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadBeganIdle_ForEach22_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadBeganReading(mob) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadBeganReading_ForEach23_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadBeganReading_ForEach23_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadBeganReading_ForEach23_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadBeganReading_ForEach24_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadBeganReading_ForEach24_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadBeganReading_ForEach24_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadBeganDeclaring(mob) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadBeganDeclaring_ForEach25_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadBeganDeclaring_ForEach25_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadBeganDeclaring_ForEach25_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadBeganDeclaring_ForEach26_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadBeganDeclaring_ForEach26_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadBeganDeclaring_ForEach26_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadBeganMarked(mob) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadBeganMarked_ForEach27_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadBeganMarked_ForEach27_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadBeganMarked_ForEach27_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadBeganMarked_ForEach28_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadBeganMarked_ForEach28_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadBeganMarked_ForEach28_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadBeganUnresolved(mob) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadBeganUnresolved_ForEach29_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadBeganUnresolved_ForEach29_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadBeganUnresolved_ForEach29_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadBeganUnresolved_ForEach30_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadBeganUnresolved_ForEach30_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadBeganUnresolved_ForEach30_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadBeganSettling(mob) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadBeganSettling_ForEach31_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadBeganSettling_ForEach31_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadBeganSettling_ForEach31_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadBeganSettling_ForEach32_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadBeganSettling_ForEach32_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadBeganSettling_ForEach32_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadBeganUnderACandidate(mob) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MobLoadBeganOutOfOrderClosed(mob) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MobLoadBeganOutOfOrderRefused(mob) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MobLoadedIdle(mob) ==
    /\ phase = "Idle"
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadedIdle_ForEach33_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadedIdle_ForEach33_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadedIdle_ForEach33_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadedIdle_ForEach34_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadedIdle_ForEach34_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadedIdle_ForEach34_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadedReading(mob) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadedReading_ForEach35_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadedReading_ForEach35_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadedReading_ForEach35_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadedReading_ForEach36_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadedReading_ForEach36_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadedReading_ForEach36_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadedDeclaring(mob) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadedDeclaring_ForEach37_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadedDeclaring_ForEach37_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadedDeclaring_ForEach37_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadedDeclaring_ForEach38_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadedDeclaring_ForEach38_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadedDeclaring_ForEach38_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadedMarked(mob) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadedMarked_ForEach39_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadedMarked_ForEach39_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadedMarked_ForEach39_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadedMarked_ForEach40_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadedMarked_ForEach40_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadedMarked_ForEach40_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadedUnresolved(mob) ==
    /\ phase = "Unresolved"
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadedUnresolved_ForEach41_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadedUnresolved_ForEach41_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadedUnresolved_ForEach41_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadedUnresolved_ForEach42_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadedUnresolved_ForEach42_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadedUnresolved_ForEach42_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadedSettling(mob) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ accepting_seat' = MobLoadedSettling_ForEach43_accepting_seat(accepting_seat, DOMAIN accepting_seat, mob)
    /\ accepting_mob' = MobLoadedSettling_ForEach43_accepting_mob(accepting_mob, DOMAIN accepting_seat, mob)
    /\ accepting_name' = MobLoadedSettling_ForEach43_accepting_name(accepting_name, DOMAIN accepting_seat, mob)
    /\ offering_seat' = MobLoadedSettling_ForEach44_offering_seat(offering_seat, DOMAIN offering_seat, mob)
    /\ offering_mob' = MobLoadedSettling_ForEach44_offering_mob(offering_mob, DOMAIN offering_seat, mob)
    /\ offering_name' = MobLoadedSettling_ForEach44_offering_name(offering_name, DOMAIN offering_seat, mob)
    /\ UnchangedFrame_2642337cdf0081e0


MobLoadedUnderACandidate(mob) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MobLoadedOutOfOrderClosed(mob) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


MobLoadedOutOfOrderRefused(mob) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotOpenClosed(row) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotOpenRefused(row) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowWhileReading(row) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowUnderNoTableCandidate(row) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotDeclaredIdle(row) ==
    /\ phase = "Idle"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotDeclaredDeclaring(row) ==
    /\ phase = "Declaring"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotDeclaredMarked(row) ==
    /\ phase = "Marked"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotDeclaredUnresolved(row) ==
    /\ phase = "Unresolved"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotDeclaredSettling(row) ==
    /\ phase = "Settling"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowPendingIdle(row) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowPendingDeclaring(row) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowPendingMarked(row) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowPendingUnresolved(row) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowPendingSettling(row) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (row \in marked_rows)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowInForceIdle(row) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowInForceDeclaring(row) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowInForceMarked(row) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowInForceUnresolved(row) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowInForceSettling(row) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ (row \in in_force_set)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotInForceIdle(row) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotInForceDeclaring(row) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotInForceMarked(row) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotInForceUnresolved(row) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyRowNotInForceSettling(row) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ ~((row \in marked_rows))
    /\ ~((row \in in_force_set))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotOpenClosed(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotOpenRefused(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseWhileReading(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseUnderNoTableCandidate(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotDeclaredIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotDeclaredDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotDeclaredMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotDeclaredUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotDeclaredSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseOfNoRowInForceIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseOfNoRowInForceDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseOfNoRowInForceMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseOfNoRowInForceUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseOfNoRowInForceSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (IF ((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) # Some(row)) THEN TRUE ELSE ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) # Some(generation)))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (IF ~(row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart)) THEN TRUE ELSE ((usage = "Offers") /\ (IF ((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) # Some(seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) # Some(member)) THEN TRUE ELSE (generation > pinned_revision))))))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ (row \in marked_rows)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat) ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ (((IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) = Some(row)) /\ ((IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) = Some(generation)))
    /\ (row_admits(row_offering_mob, row_accepting_mob, row_offerers, row_offerer_members, row_acceptor, row_route, row, mob, usage, member, counterpart) /\ (IF (usage # "Offers") THEN TRUE ELSE (((IF (member_ref \in DOMAIN offering_seat) THEN Some((IF member_ref \in DOMAIN offering_seat THEN offering_seat[member_ref] ELSE "None")) ELSE None) = Some(seat)) /\ ((IF (member_ref \in DOMAIN offering_mob) THEN Some((IF member_ref \in DOMAIN offering_mob THEN offering_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN offering_name) THEN Some((IF member_ref \in DOMAIN offering_name THEN offering_name[member_ref] ELSE "None")) ELSE None) = Some(member)) /\ (generation <= pinned_revision))))
    /\ ~((row \in marked_rows))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotOpenClosed(mob, name, member_ref) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotOpenRefused(mob, name, member_ref) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferWhileReading(mob, name, member_ref) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferUnderNoTableCandidate(mob, name, member_ref) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferOverNoTableIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record # "Read")
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferOverNoTableDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record # "Read")
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferOverNoTableMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record # "Read")
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferOverNoTableUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record # "Read")
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferOverNoTableSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record # "Read")
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotKnownIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotKnownDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotKnownMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotKnownUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotKnownSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ (mob \in naming_mobs)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferMayBeNamedIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferMayBeNamedDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferMayBeNamedMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferMayBeNamedUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferMayBeNamedSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ (member_ref \in naming)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotDeclaredIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotDeclaredMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotDeclaredSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferAppliedIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferAppliedDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferAppliedMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferAppliedUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferAppliedSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ ((member_ref \in DOMAIN accepting_seat) /\ ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) = Some(mob)) /\ ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) = Some(name)) /\ pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name))
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotAppliedIdle(mob, name, member_ref) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotAppliedDeclaring(mob, name, member_ref) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotAppliedMarked(mob, name, member_ref) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotAppliedUnresolved(mob, name, member_ref) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyOfferNotAppliedSettling(mob, name, member_ref) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((mob \in naming_mobs))
    /\ ~((member_ref \in naming))
    /\ in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, mob, name)
    /\ (IF ~((member_ref \in DOMAIN accepting_seat)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_mob) THEN Some((IF member_ref \in DOMAIN accepting_mob THEN accepting_mob[member_ref] ELSE "None")) ELSE None) # Some(mob)) THEN TRUE ELSE (IF ((IF (member_ref \in DOMAIN accepting_name) THEN Some((IF member_ref \in DOMAIN accepting_name THEN accepting_name[member_ref] ELSE "None")) ELSE None) # Some(name)) THEN TRUE ELSE ~(pinned_row_names_acceptor(row_accepting_mob, row_acceptor, row_route, row_generation, in_force_set, pinned_revision, mob, name)))))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverNotOpenClosed(row, pair, generation) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverNotOpenRefused(row, pair, generation) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverWhileReading(row, pair, generation) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeNotOpenClosed(another_gateways_row) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeNotOpenRefused(another_gateways_row) ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeOutOfOrderReading(another_gateways_row) ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeOutOfOrderDeclaring(another_gateways_row) ==
    /\ phase = "Declaring"
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeOutOfOrderMarked(another_gateways_row) ==
    /\ phase = "Marked"
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeOutOfOrderSettling(another_gateways_row) ==
    /\ phase = "Settling"
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeRouteNotServedCandidate(another_gateways_row) ==
    /\ phase = "Candidate"
    /\ another_gateways_row
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeRouteNotServedIdle(another_gateways_row) ==
    /\ phase = "Idle"
    /\ another_gateways_row
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeRouteNotServedUnresolved(another_gateways_row) ==
    /\ phase = "Unresolved"
    /\ another_gateways_row
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeByACandidate(another_gateways_row) ==
    /\ phase = "Candidate"
    /\ (another_gateways_row = FALSE)
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeRecordsKeepNothingIdle(another_gateways_row) ==
    /\ phase = "Idle"
    /\ (another_gateways_row = FALSE)
    /\ (keeps_document = FALSE)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeRecordsKeepNothingUnresolved(another_gateways_row) ==
    /\ phase = "Unresolved"
    /\ (another_gateways_row = FALSE)
    /\ (keeps_document = FALSE)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeMayBeginIdle(another_gateways_row) ==
    /\ phase = "Idle"
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyChangeMayBeginUnresolved(another_gateways_row) ==
    /\ phase = "Unresolved"
    /\ (another_gateways_row = FALSE)
    /\ keeps_document
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverUnderNoTableCandidate(row, pair, generation) ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMayBeAskedIdle(row, pair, generation) ==
    /\ phase = "Idle"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMayBeAskedDeclaring(row, pair, generation) ==
    /\ phase = "Declaring"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMayBeAskedMarked(row, pair, generation) ==
    /\ phase = "Marked"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMayBeAskedUnresolved(row, pair, generation) ==
    /\ phase = "Unresolved"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMayBeAskedSettling(row, pair, generation) ==
    /\ phase = "Settling"
    /\ (record = "Read")
    /\ ~((row \in in_force_set))
    /\ (IF (row \in withdrawn_set) THEN TRUE ELSE settled_at_or_above(settled_generation, pair, generation))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMustNotBeAskedIdle(row, pair, generation) ==
    /\ phase = "Idle"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMustNotBeAskedDeclaring(row, pair, generation) ==
    /\ phase = "Declaring"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMustNotBeAskedMarked(row, pair, generation) ==
    /\ phase = "Marked"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMustNotBeAskedUnresolved(row, pair, generation) ==
    /\ phase = "Unresolved"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifySeverMustNotBeAskedSettling(row, pair, generation) ==
    /\ phase = "Settling"
    /\ (IF (record # "Read") THEN TRUE ELSE (IF (row \in in_force_set) THEN TRUE ELSE (~((row \in withdrawn_set)) /\ ~(settled_at_or_above(settled_generation, pair, generation)))))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableNotOpenClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableNotOpenRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableWhileReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableUnderNoTableCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableNotDeclaredIdle ==
    /\ phase = "Idle"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableNotDeclaredDeclaring ==
    /\ phase = "Declaring"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableNotDeclaredMarked ==
    /\ phase = "Marked"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableNotDeclaredUnresolved ==
    /\ phase = "Unresolved"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableNotDeclaredSettling ==
    /\ phase = "Settling"
    /\ ~(declared_in_this_run(record, pinned_revision, launch, launch_revision, revision))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableDeclaredIdle ==
    /\ phase = "Idle"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableDeclaredDeclaring ==
    /\ phase = "Declaring"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableDeclaredMarked ==
    /\ phase = "Marked"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableDeclaredUnresolved ==
    /\ phase = "Unresolved"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyTableDeclaredSettling ==
    /\ phase = "Settling"
    /\ declared_in_this_run(record, pinned_revision, launch, launch_revision, revision)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchNotOpenClosed ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchNotOpenRefused ==
    /\ phase = "Refused"
    /\ phase' = "Refused"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchWhileReading ==
    /\ phase = "Reading"
    /\ phase' = "Reading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchUnderNoTableCandidate ==
    /\ phase = "Candidate"
    /\ phase' = "Candidate"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchDoesNotStandIdle ==
    /\ phase = "Idle"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchDoesNotStandDeclaring ==
    /\ phase = "Declaring"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchDoesNotStandMarked ==
    /\ phase = "Marked"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchDoesNotStandUnresolved ==
    /\ phase = "Unresolved"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchDoesNotStandSettling ==
    /\ phase = "Settling"
    /\ ~(launch_declaration_stands(record, launch, launch_revision, revision))
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchStandsIdle ==
    /\ phase = "Idle"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)
    /\ phase' = "Idle"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchStandsDeclaring ==
    /\ phase = "Declaring"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)
    /\ phase' = "Declaring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchStandsMarked ==
    /\ phase = "Marked"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)
    /\ phase' = "Marked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchStandsUnresolved ==
    /\ phase = "Unresolved"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)
    /\ phase' = "Unresolved"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


ClassifyLaunchStandsSettling ==
    /\ phase = "Settling"
    /\ launch_declaration_stands(record, launch, launch_revision, revision)
    /\ phase' = "Settling"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e7531ff00def336c


Next ==
    \/ (phase = "Closed") /\ \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenSpeaking(TRUE, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Closed") /\ \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenCandidate(FALSE, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Candidate") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainCandidate(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Refused") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainRefused(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Idle") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainIdle(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Reading") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainReading(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Declaring") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainDeclaring(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Marked") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainMarked(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Unresolved") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainUnresolved(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ (phase = "Settling") /\ \E arg_speaks \in BOOLEAN : \E arg_keeps_document \in BOOLEAN : \E arg_withdrawn_limit \in 0..2 : OpenAgainSettling(arg_speaks, arg_keeps_document, arg_withdrawn_limit)
    \/ BeginRecordReadIdle
    \/ BeginRecordReadUnresolved
    \/ BeginRecordReadCandidate
    \/ BeginRecordReadCandidateAgain
    \/ BeginRecordReadOutOfOrderClosed
    \/ BeginRecordReadOutOfOrderRefused
    \/ BeginRecordReadOutOfOrderReading
    \/ BeginRecordReadOutOfOrderDeclaring
    \/ BeginRecordReadOutOfOrderMarked
    \/ BeginRecordReadOutOfOrderSettling
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowInForce(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowWithdrawn(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowInForceMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowWithdrawnMalformed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderClosed(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderCandidate(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderRefused(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderIdle(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderDeclaring(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderMarked(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderUnresolved(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : \E standing \in WorkExchangeRowStandingValues : \E withdrawn_at \in 0..2 : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E route \in WorkExchangeRouteValues : \E route_name \in StringValues : AdoptRowOutOfOrderSettling(row, pair, generation, standing, withdrawn_at, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, route, route_name)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettled(row, pair, generation)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledMalformed(row, pair, generation)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderClosed(row, pair, generation)
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderCandidate(row, pair, generation)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderRefused(row, pair, generation)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderIdle(row, pair, generation)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderDeclaring(row, pair, generation)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderMarked(row, pair, generation)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderUnresolved(row, pair, generation)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : AdoptSettledOutOfOrderSettling(row, pair, generation)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : EndRecordRead(arg_revision, TRUE)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : EndRecordReadCandidate(arg_revision, TRUE)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadUnreadable(arg_revision, readable)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadUnreadableCandidate(arg_revision, readable)
    \/ (phase = "Closed") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderClosed(arg_revision, readable)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderCandidate(arg_revision, readable)
    \/ (phase = "Refused") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderRefused(arg_revision, readable)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderIdle(arg_revision, readable)
    \/ (phase = "Declaring") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderDeclaring(arg_revision, readable)
    \/ (phase = "Marked") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderMarked(arg_revision, readable)
    \/ (phase = "Unresolved") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderUnresolved(arg_revision, readable)
    \/ (phase = "Settling") /\ \E arg_revision \in 0..2 : \E readable \in BOOLEAN : EndRecordReadOutOfOrderSettling(arg_revision, readable)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : ApplyRouteNotServedCandidate(arg_revision, FALSE, TRUE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : ApplyRouteNotServedIdle(arg_revision, FALSE, TRUE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : ApplyByACandidate(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : ApplyRecordsKeepNothing(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : ApplyOverUnreadable(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : ApplyBeforeARead(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : ApplyWithoutRevision(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : ApplyRollback(arg_revision, FALSE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : BeginApply(arg_revision, FALSE, FALSE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : \E another_gateways_row \in BOOLEAN : LaunchTakenTwiceCandidate(arg_revision, TRUE, another_gateways_row)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : \E another_gateways_row \in BOOLEAN : LaunchTakenTwiceIdle(arg_revision, TRUE, another_gateways_row)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : LaunchRouteNotServedCandidate(arg_revision, TRUE, TRUE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : LaunchRouteNotServed(arg_revision, TRUE, TRUE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : LaunchBeforeAReadCandidate(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : LaunchBeforeAReadIdle(arg_revision, TRUE, FALSE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : LaunchOverUnreadableCandidate(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : LaunchOverUnreadableIdle(arg_revision, TRUE, FALSE)
    \/ (phase = "Candidate") /\ \E arg_revision \in 0..2 : LaunchByACandidate(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : LaunchWithoutRevision(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : LaunchOlderThanApplied(arg_revision, TRUE, FALSE)
    \/ (phase = "Idle") /\ \E arg_revision \in 0..2 : BeginLaunch(arg_revision, TRUE, FALSE)
    \/ (phase = "Closed") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : BeginDeclarationOutOfOrderClosed(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Refused") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : BeginDeclarationOutOfOrderRefused(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Reading") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : BeginDeclarationOutOfOrderReading(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Declaring") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : BeginDeclarationOutOfOrderDeclaring(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Marked") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : BeginDeclarationOutOfOrderMarked(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Unresolved") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : BeginDeclarationOutOfOrderUnresolved(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Settling") /\ \E arg_revision \in 0..2 : \E arg_for_launch \in BOOLEAN : \E another_gateways_row \in BOOLEAN : BeginDeclarationOutOfOrderSettling(arg_revision, arg_for_launch, another_gateways_row)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowTwice(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowAgainstAnotherRow(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowKept(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowStaged(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowStaleReference(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowDiffers(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Closed") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderClosed(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Candidate") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderCandidate(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Refused") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderRefused(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderIdle(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Reading") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderReading(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderMarked(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderUnresolved(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E new_row \in StringValues : \E arg_offering_mob \in StringValues : \E arg_accepting_mob \in StringValues : \E offerers \in WorkExchangeOfferersValues : \E offerer_members \in SetOfStringValues : \E acceptor \in StringValues : \E acceptor_member \in StringValues : \E same_content \in BOOLEAN : DeclareRowOutOfOrderSettling(pair, row, new_row, arg_offering_mob, arg_accepting_mob, offerers, offerer_members, acceptor, acceptor_member, same_content)
    \/ JudgeUnchanged
    \/ JudgeConflict
    \/ JudgeTooManyWithdrawn
    \/ JudgeStep
    \/ JudgeDeclarationOutOfOrderClosed
    \/ JudgeDeclarationOutOfOrderCandidate
    \/ JudgeDeclarationOutOfOrderRefused
    \/ JudgeDeclarationOutOfOrderIdle
    \/ JudgeDeclarationOutOfOrderReading
    \/ JudgeDeclarationOutOfOrderMarked
    \/ JudgeDeclarationOutOfOrderUnresolved
    \/ JudgeDeclarationOutOfOrderSettling
    \/ AbandonDeclaration
    \/ AbandonLaunchDeclaration
    \/ AbandonDeclarationOutOfOrderClosed
    \/ AbandonDeclarationOutOfOrderCandidate
    \/ AbandonDeclarationOutOfOrderRefused
    \/ AbandonDeclarationOutOfOrderIdle
    \/ AbandonDeclarationOutOfOrderReading
    \/ AbandonDeclarationOutOfOrderMarked
    \/ AbandonDeclarationOutOfOrderUnresolved
    \/ AbandonDeclarationOutOfOrderSettling
    \/ MarkApply
    \/ MarkApplyAtTheAppliedRevision
    \/ MarkApplyOverTheLimit
    \/ MarkApplyForTheLaunch
    \/ MarkApplyOutOfOrderClosed
    \/ MarkApplyOutOfOrderCandidate
    \/ MarkApplyOutOfOrderRefused
    \/ MarkApplyOutOfOrderIdle
    \/ MarkApplyOutOfOrderReading
    \/ MarkApplyOutOfOrderMarked
    \/ MarkApplyOutOfOrderUnresolved
    \/ MarkApplyOutOfOrderSettling
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchanged(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOverAnotherDeclaration(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedForTheLaunch(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Closed") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Candidate") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Refused") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Idle") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Reading") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Marked") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderMarked(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Unresolved") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Settling") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : PinUnchangedOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now)
    \/ LaunchSameAsApplied
    \/ LaunchConflictsWithApplied
    \/ LaunchTooManyWithdrawn
    \/ LaunchMarked
    \/ ConcludeLaunchForAnApply
    \/ ConcludeLaunchOutOfOrderClosed
    \/ ConcludeLaunchOutOfOrderCandidate
    \/ ConcludeLaunchOutOfOrderRefused
    \/ ConcludeLaunchOutOfOrderIdle
    \/ ConcludeLaunchOutOfOrderReading
    \/ ConcludeLaunchOutOfOrderMarked
    \/ ConcludeLaunchOutOfOrderUnresolved
    \/ ConcludeLaunchOutOfOrderSettling
    \/ (phase = "Marked") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWritten(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Marked") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenForTheLaunch(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Closed") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderClosed(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Candidate") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderCandidate(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Refused") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderRefused(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Idle") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderIdle(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Reading") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderReading(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Declaring") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderDeclaring(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Unresolved") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderUnresolved(accepting, offering, member_mob, member_name, read_at, now)
    \/ (phase = "Settling") /\ \E accepting \in MapStringStringValues : \E offering \in MapStringStringValues : \E member_mob \in MapStringStringValues : \E member_name \in MapStringStringValues : \E read_at \in MapStringU64Values : \E now \in MapStringU64Values : ApplyWrittenOutOfOrderSettling(accepting, offering, member_mob, member_name, read_at, now)
    \/ LaunchWritten
    \/ LaunchWrittenForAnApply
    \/ LaunchWrittenOutOfOrderClosed
    \/ LaunchWrittenOutOfOrderCandidate
    \/ LaunchWrittenOutOfOrderRefused
    \/ LaunchWrittenOutOfOrderIdle
    \/ LaunchWrittenOutOfOrderReading
    \/ LaunchWrittenOutOfOrderDeclaring
    \/ LaunchWrittenOutOfOrderUnresolved
    \/ LaunchWrittenOutOfOrderSettling
    \/ ApplyNotWritten
    \/ LaunchNotWritten
    \/ ApplyNotWrittenOutOfOrderClosed
    \/ ApplyNotWrittenOutOfOrderCandidate
    \/ ApplyNotWrittenOutOfOrderRefused
    \/ ApplyNotWrittenOutOfOrderIdle
    \/ ApplyNotWrittenOutOfOrderReading
    \/ ApplyNotWrittenOutOfOrderDeclaring
    \/ ApplyNotWrittenOutOfOrderUnresolved
    \/ ApplyNotWrittenOutOfOrderSettling
    \/ ApplyOutcomeNotKnown
    \/ LaunchOutcomeNotKnown
    \/ ApplyOutcomeNotKnownOutOfOrderClosed
    \/ ApplyOutcomeNotKnownOutOfOrderCandidate
    \/ ApplyOutcomeNotKnownOutOfOrderRefused
    \/ ApplyOutcomeNotKnownOutOfOrderIdle
    \/ ApplyOutcomeNotKnownOutOfOrderReading
    \/ ApplyOutcomeNotKnownOutOfOrderDeclaring
    \/ ApplyOutcomeNotKnownOutOfOrderUnresolved
    \/ ApplyOutcomeNotKnownOutOfOrderSettling
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleByACandidate(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleRecordsKeepNothing(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleOverUnreadable(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleBeforeARead(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleNoSuchRow(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleHoldsOpenHalf(row, sending_graph, receiving_graph)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawn(row, sending_graph, receiving_graph)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawnOutOfOrderClosed(row, sending_graph, receiving_graph)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawnOutOfOrderRefused(row, sending_graph, receiving_graph)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawnOutOfOrderReading(row, sending_graph, receiving_graph)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawnOutOfOrderDeclaring(row, sending_graph, receiving_graph)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawnOutOfOrderMarked(row, sending_graph, receiving_graph)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawnOutOfOrderUnresolved(row, sending_graph, receiving_graph)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E sending_graph \in WorkExchangeGraphReadingValues : \E receiving_graph \in WorkExchangeGraphReadingValues : SettleWithdrawnOutOfOrderSettling(row, sending_graph, receiving_graph)
    \/ SettleWritten
    \/ SettleWrittenOutOfOrderClosed
    \/ SettleWrittenOutOfOrderCandidate
    \/ SettleWrittenOutOfOrderRefused
    \/ SettleWrittenOutOfOrderIdle
    \/ SettleWrittenOutOfOrderReading
    \/ SettleWrittenOutOfOrderDeclaring
    \/ SettleWrittenOutOfOrderMarked
    \/ SettleWrittenOutOfOrderUnresolved
    \/ (phase = "Settling") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettled(end)
    \/ (phase = "Closed") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderClosed(end)
    \/ (phase = "Candidate") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderCandidate(end)
    \/ (phase = "Refused") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderRefused(end)
    \/ (phase = "Idle") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderIdle(end)
    \/ (phase = "Reading") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderReading(end)
    \/ (phase = "Declaring") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderDeclaring(end)
    \/ (phase = "Marked") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderMarked(end)
    \/ (phase = "Unresolved") /\ \E end \in WorkExchangeWriteEndValues : SettleNotSettledOutOfOrderUnresolved(end)
    \/ (phase = "Idle") /\ \E mob \in StringValues : MobLoadBeganIdle(mob)
    \/ (phase = "Reading") /\ \E mob \in StringValues : MobLoadBeganReading(mob)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : MobLoadBeganDeclaring(mob)
    \/ (phase = "Marked") /\ \E mob \in StringValues : MobLoadBeganMarked(mob)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : MobLoadBeganUnresolved(mob)
    \/ (phase = "Settling") /\ \E mob \in StringValues : MobLoadBeganSettling(mob)
    \/ (phase = "Candidate") /\ \E mob \in StringValues : MobLoadBeganUnderACandidate(mob)
    \/ (phase = "Closed") /\ \E mob \in StringValues : MobLoadBeganOutOfOrderClosed(mob)
    \/ (phase = "Refused") /\ \E mob \in StringValues : MobLoadBeganOutOfOrderRefused(mob)
    \/ (phase = "Idle") /\ \E mob \in StringValues : MobLoadedIdle(mob)
    \/ (phase = "Reading") /\ \E mob \in StringValues : MobLoadedReading(mob)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : MobLoadedDeclaring(mob)
    \/ (phase = "Marked") /\ \E mob \in StringValues : MobLoadedMarked(mob)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : MobLoadedUnresolved(mob)
    \/ (phase = "Settling") /\ \E mob \in StringValues : MobLoadedSettling(mob)
    \/ (phase = "Candidate") /\ \E mob \in StringValues : MobLoadedUnderACandidate(mob)
    \/ (phase = "Closed") /\ \E mob \in StringValues : MobLoadedOutOfOrderClosed(mob)
    \/ (phase = "Refused") /\ \E mob \in StringValues : MobLoadedOutOfOrderRefused(mob)
    \/ (phase = "Closed") /\ \E row \in StringValues : ClassifyRowNotOpenClosed(row)
    \/ (phase = "Refused") /\ \E row \in StringValues : ClassifyRowNotOpenRefused(row)
    \/ (phase = "Reading") /\ \E row \in StringValues : ClassifyRowWhileReading(row)
    \/ (phase = "Candidate") /\ \E row \in StringValues : ClassifyRowUnderNoTableCandidate(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : ClassifyRowNotDeclaredIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : ClassifyRowNotDeclaredDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : ClassifyRowNotDeclaredMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : ClassifyRowNotDeclaredUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : ClassifyRowNotDeclaredSettling(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : ClassifyRowPendingIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : ClassifyRowPendingDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : ClassifyRowPendingMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : ClassifyRowPendingUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : ClassifyRowPendingSettling(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : ClassifyRowInForceIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : ClassifyRowInForceDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : ClassifyRowInForceMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : ClassifyRowInForceUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : ClassifyRowInForceSettling(row)
    \/ (phase = "Idle") /\ \E row \in StringValues : ClassifyRowNotInForceIdle(row)
    \/ (phase = "Declaring") /\ \E row \in StringValues : ClassifyRowNotInForceDeclaring(row)
    \/ (phase = "Marked") /\ \E row \in StringValues : ClassifyRowNotInForceMarked(row)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : ClassifyRowNotInForceUnresolved(row)
    \/ (phase = "Settling") /\ \E row \in StringValues : ClassifyRowNotInForceSettling(row)
    \/ (phase = "Closed") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotOpenClosed(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Refused") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotOpenRefused(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Reading") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseWhileReading(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Candidate") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseUnderNoTableCandidate(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotDeclaredIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotDeclaredDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotDeclaredMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotDeclaredUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotDeclaredSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseOfNoRowInForceIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseOfNoRowInForceDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseOfNoRowInForceMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseOfNoRowInForceUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseOfNoRowInForceSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseNotAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseUndecidedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseUndecidedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseUndecidedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseUndecidedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseUndecidedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Idle") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseAdmittedIdle(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Declaring") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseAdmittedDeclaring(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Marked") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseAdmittedMarked(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Unresolved") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseAdmittedUnresolved(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Settling") /\ \E pair \in StringValues : \E row \in StringValues : \E generation \in 0..2 : \E mob \in StringValues : \E usage \in WorkExchangeUsageValues : \E member \in StringValues : \E counterpart \in StringValues : \E member_ref \in StringValues : \E seat \in StringValues : ClassifyUseAdmittedSettling(pair, row, generation, mob, usage, member, counterpart, member_ref, seat)
    \/ (phase = "Closed") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotOpenClosed(mob, name, member_ref)
    \/ (phase = "Refused") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotOpenRefused(mob, name, member_ref)
    \/ (phase = "Reading") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferWhileReading(mob, name, member_ref)
    \/ (phase = "Candidate") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferUnderNoTableCandidate(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferOverNoTableIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferOverNoTableDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferOverNoTableMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferOverNoTableUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferOverNoTableSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotKnownIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotKnownDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotKnownMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotKnownUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotKnownSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferMayBeNamedIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferMayBeNamedDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferMayBeNamedMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferMayBeNamedUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferMayBeNamedSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotDeclaredIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotDeclaredDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotDeclaredMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotDeclaredUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotDeclaredSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferAppliedIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferAppliedDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferAppliedMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferAppliedUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferAppliedSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferPinnedUnderAnotherTableIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferPinnedUnderAnotherTableDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferPinnedUnderAnotherTableMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferPinnedUnderAnotherTableUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferPinnedUnderAnotherTableSettling(mob, name, member_ref)
    \/ (phase = "Idle") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotAppliedIdle(mob, name, member_ref)
    \/ (phase = "Declaring") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotAppliedDeclaring(mob, name, member_ref)
    \/ (phase = "Marked") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotAppliedMarked(mob, name, member_ref)
    \/ (phase = "Unresolved") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotAppliedUnresolved(mob, name, member_ref)
    \/ (phase = "Settling") /\ \E mob \in StringValues : \E name \in StringValues : \E member_ref \in StringValues : ClassifyOfferNotAppliedSettling(mob, name, member_ref)
    \/ (phase = "Closed") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverNotOpenClosed(row, pair, generation)
    \/ (phase = "Refused") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverNotOpenRefused(row, pair, generation)
    \/ (phase = "Reading") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverWhileReading(row, pair, generation)
    \/ (phase = "Closed") /\ \E another_gateways_row \in BOOLEAN : ClassifyChangeNotOpenClosed(another_gateways_row)
    \/ (phase = "Refused") /\ \E another_gateways_row \in BOOLEAN : ClassifyChangeNotOpenRefused(another_gateways_row)
    \/ (phase = "Reading") /\ \E another_gateways_row \in BOOLEAN : ClassifyChangeOutOfOrderReading(another_gateways_row)
    \/ (phase = "Declaring") /\ \E another_gateways_row \in BOOLEAN : ClassifyChangeOutOfOrderDeclaring(another_gateways_row)
    \/ (phase = "Marked") /\ \E another_gateways_row \in BOOLEAN : ClassifyChangeOutOfOrderMarked(another_gateways_row)
    \/ (phase = "Settling") /\ \E another_gateways_row \in BOOLEAN : ClassifyChangeOutOfOrderSettling(another_gateways_row)
    \/ ClassifyChangeRouteNotServedCandidate(TRUE)
    \/ ClassifyChangeRouteNotServedIdle(TRUE)
    \/ ClassifyChangeRouteNotServedUnresolved(TRUE)
    \/ ClassifyChangeByACandidate(FALSE)
    \/ ClassifyChangeRecordsKeepNothingIdle(FALSE)
    \/ ClassifyChangeRecordsKeepNothingUnresolved(FALSE)
    \/ ClassifyChangeMayBeginIdle(FALSE)
    \/ ClassifyChangeMayBeginUnresolved(FALSE)
    \/ (phase = "Candidate") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverUnderNoTableCandidate(row, pair, generation)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMayBeAskedIdle(row, pair, generation)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMayBeAskedDeclaring(row, pair, generation)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMayBeAskedMarked(row, pair, generation)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMayBeAskedUnresolved(row, pair, generation)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMayBeAskedSettling(row, pair, generation)
    \/ (phase = "Idle") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMustNotBeAskedIdle(row, pair, generation)
    \/ (phase = "Declaring") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMustNotBeAskedDeclaring(row, pair, generation)
    \/ (phase = "Marked") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMustNotBeAskedMarked(row, pair, generation)
    \/ (phase = "Unresolved") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMustNotBeAskedUnresolved(row, pair, generation)
    \/ (phase = "Settling") /\ \E row \in StringValues : \E pair \in StringValues : \E generation \in 0..2 : ClassifySeverMustNotBeAskedSettling(row, pair, generation)
    \/ ClassifyTableNotOpenClosed
    \/ ClassifyTableNotOpenRefused
    \/ ClassifyTableWhileReading
    \/ ClassifyTableUnderNoTableCandidate
    \/ ClassifyTableNotDeclaredIdle
    \/ ClassifyTableNotDeclaredDeclaring
    \/ ClassifyTableNotDeclaredMarked
    \/ ClassifyTableNotDeclaredUnresolved
    \/ ClassifyTableNotDeclaredSettling
    \/ ClassifyTableDeclaredIdle
    \/ ClassifyTableDeclaredDeclaring
    \/ ClassifyTableDeclaredMarked
    \/ ClassifyTableDeclaredUnresolved
    \/ ClassifyTableDeclaredSettling
    \/ ClassifyLaunchNotOpenClosed
    \/ ClassifyLaunchNotOpenRefused
    \/ ClassifyLaunchWhileReading
    \/ ClassifyLaunchUnderNoTableCandidate
    \/ ClassifyLaunchDoesNotStandIdle
    \/ ClassifyLaunchDoesNotStandDeclaring
    \/ ClassifyLaunchDoesNotStandMarked
    \/ ClassifyLaunchDoesNotStandUnresolved
    \/ ClassifyLaunchDoesNotStandSettling
    \/ ClassifyLaunchStandsIdle
    \/ ClassifyLaunchStandsDeclaring
    \/ ClassifyLaunchStandsMarked
    \/ ClassifyLaunchStandsUnresolved
    \/ ClassifyLaunchStandsSettling
    \/ TerminalStutter

a_row_stands_in_one_place == ((\A row \in DOMAIN row_pair : (IF (row \in in_force_set) THEN TRUE ELSE (IF (row \in withdrawn_set) THEN TRUE ELSE (row \in staged_set)))) /\ (\A row \in in_force_set : ((row \in DOMAIN row_pair) /\ ~((row \in withdrawn_set)) /\ ~((row \in staged_set)))) /\ (\A row \in withdrawn_set : ((row \in DOMAIN row_pair) /\ ~((row \in staged_set)))) /\ (\A row \in staged_set : (row \in DOMAIN row_pair)))
a_row_is_whole == ((DOMAIN row_pair = DOMAIN row_generation) /\ (DOMAIN row_pair = DOMAIN row_offering_mob) /\ (DOMAIN row_pair = DOMAIN row_accepting_mob) /\ (DOMAIN row_pair = DOMAIN row_offerers) /\ (DOMAIN row_pair = DOMAIN row_offerer_members) /\ (DOMAIN row_pair = DOMAIN row_acceptor) /\ (DOMAIN row_pair = DOMAIN row_route) /\ (\A row \in DOMAIN row_route_name : (row \in DOMAIN row_pair)))
withdrawn_rows_say_when == ((\A row \in withdrawn_set : (row \in DOMAIN row_withdrawn_at)) /\ (\A row \in DOMAIN row_withdrawn_at : (row \in withdrawn_set)))
one_row_in_force_for_a_pair == ((\A pair \in DOMAIN in_force_row : (((IF "value" \in DOMAIN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) THEN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None)["value"] ELSE None) \in in_force_set) /\ ((IF ((IF "value" \in DOMAIN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) THEN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN row_pair) THEN Some((IF (IF "value" \in DOMAIN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) THEN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN row_pair THEN row_pair[(IF "value" \in DOMAIN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None) THEN (IF (pair \in DOMAIN in_force_row) THEN Some((IF pair \in DOMAIN in_force_row THEN in_force_row[pair] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE "None")) ELSE None) = Some(pair)))) /\ (\A row \in in_force_set : ((IF ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN in_force_row) THEN Some((IF (IF "value" \in DOMAIN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None)["value"] ELSE None) \in DOMAIN in_force_row THEN in_force_row[(IF "value" \in DOMAIN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None)["value"] ELSE None)] ELSE "None")) ELSE None) = Some(row))))
generations_stand_within_the_revision == (IF (phase = "Reading") THEN TRUE ELSE ((\A row \in in_force_set : (((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) >= 1) /\ ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) <= revision))) /\ (\A row \in withdrawn_set : (((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) >= 1) /\ ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) < (IF "value" \in DOMAIN (IF (row \in DOMAIN row_withdrawn_at) THEN Some((IF row \in DOMAIN row_withdrawn_at THEN row_withdrawn_at[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_withdrawn_at) THEN Some((IF row \in DOMAIN row_withdrawn_at THEN row_withdrawn_at[row] ELSE 0)) ELSE None)["value"] ELSE None)) /\ ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_withdrawn_at) THEN Some((IF row \in DOMAIN row_withdrawn_at THEN row_withdrawn_at[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_withdrawn_at) THEN Some((IF row \in DOMAIN row_withdrawn_at THEN row_withdrawn_at[row] ELSE 0)) ELSE None)["value"] ELSE None) <= revision))) /\ (\A row \in staged_set : ((IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None) = staged_revision))))
no_table_holds_no_row == (IF (phase = "Reading") THEN TRUE ELSE (IF (revision > 0) THEN TRUE ELSE ((Cardinality(in_force_set) = 0) /\ (Cardinality(withdrawn_set) = 0))))
a_settled_row_is_gone == (\A row \in DOMAIN row_pair : off_settled(settled_generation, (IF "value" \in DOMAIN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None) THEN (IF (row \in DOMAIN row_pair) THEN Some((IF row \in DOMAIN row_pair THEN row_pair[row] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None) THEN (IF (row \in DOMAIN row_generation) THEN Some((IF row \in DOMAIN row_generation THEN row_generation[row] ELSE 0)) ELSE None)["value"] ELSE None)))
a_declaration_is_staged_only_inside_an_apply == (IF (phase = "Declaring") THEN TRUE ELSE (IF (phase = "Marked") THEN TRUE ELSE (IF (phase = "Unresolved") THEN TRUE ELSE (IF (phase = "Refused") THEN TRUE ELSE ((Cardinality(staged_set) = 0) /\ (Cardinality(to_withdraw) = 0) /\ (Cardinality(content_changed) = 0) /\ (Cardinality(declared_pairs) = 0) /\ (Cardinality(staged_naming) = 0) /\ (Cardinality(staged_naming_mobs) = 0) /\ (declaration_differs = FALSE) /\ (staged_revision = 0) /\ (for_launch = FALSE))))))
rows_are_marked_only_by_an_apply == ((IF (phase = "Marked") THEN TRUE ELSE (IF (phase = "Unresolved") THEN TRUE ELSE (IF (phase = "Refused") THEN TRUE ELSE ((Cardinality(marked_rows) = 0) /\ (Cardinality(naming) = 0))))) /\ (IF (phase = "Marked") THEN TRUE ELSE (IF (phase = "Refused") THEN TRUE ELSE (Cardinality(naming_mobs) = 0))))
a_newly_named_member_is_named_by_no_standing_row == ((\A member \in naming : ((member \in DOMAIN naming_mob) /\ (member \in DOMAIN naming_name) /\ ~(in_force_names_acceptor(row_accepting_mob, row_acceptor, row_route, in_force_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN naming_mob) THEN Some((IF member \in DOMAIN naming_mob THEN naming_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN naming_mob) THEN Some((IF member \in DOMAIN naming_mob THEN naming_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN naming_name) THEN Some((IF member \in DOMAIN naming_name THEN naming_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN naming_name) THEN Some((IF member \in DOMAIN naming_name THEN naming_name[member] ELSE "None")) ELSE None)["value"] ELSE None))))) /\ (\A member \in DOMAIN naming_mob : (member \in naming)) /\ (\A member \in DOMAIN naming_name : (member \in naming)))
a_write_is_of_a_higher_revision == (IF (phase # "Marked") THEN TRUE ELSE (staged_revision > revision))
a_settle_names_one_withdrawn_row == ((IF (phase # "Settling") THEN TRUE ELSE ((Cardinality(settling) = 1) /\ (\A row \in settling : (row \in withdrawn_set)))) /\ (IF (phase = "Settling") THEN TRUE ELSE (Cardinality(settling) = 0)))
a_candidate_changes_nothing == (IF (phase # "Candidate") THEN TRUE ELSE ((speaks = FALSE) /\ (pinned_revision = 0) /\ (Cardinality(DOMAIN accepting_seat) = 0) /\ (Cardinality(DOMAIN offering_seat) = 0) /\ (Cardinality(marked_rows) = 0)))
a_change_stands_on_a_read_record == (IF ((phase # "Declaring") /\ (phase # "Marked") /\ (phase # "Unresolved") /\ (phase # "Settling")) THEN TRUE ELSE (record = "Read"))
an_apply_is_of_records_that_keep_it == (IF ((phase # "Unresolved") /\ (phase # "Settling")) THEN TRUE ELSE keeps_document)
a_change_is_made_by_a_launch_that_speaks == (IF ((phase # "Idle") /\ (phase # "Declaring") /\ (phase # "Marked") /\ (phase # "Unresolved") /\ (phase # "Settling")) THEN TRUE ELSE speaks)
a_standing_names_its_launch == (IF (launch = "Absent") THEN TRUE ELSE (launch_revision # None))
a_mark_is_whole == ((DOMAIN accepting_seat = DOMAIN accepting_mob) /\ (DOMAIN accepting_seat = DOMAIN accepting_name) /\ (DOMAIN offering_seat = DOMAIN offering_mob) /\ (DOMAIN offering_seat = DOMAIN offering_name))
a_mark_names_a_declared_member == (IF (phase = "Reading") THEN TRUE ELSE ((\A member \in DOMAIN accepting_seat : names_acceptor(row_accepting_mob, row_acceptor, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_mob) THEN Some((IF member \in DOMAIN accepting_mob THEN accepting_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN accepting_name) THEN Some((IF member \in DOMAIN accepting_name THEN accepting_name[member] ELSE "None")) ELSE None)["value"] ELSE None))) /\ (\A member \in DOMAIN offering_seat : lets_offer(row_offering_mob, row_offerers, row_offerer_members, row_route, staged_set, (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_mob) THEN Some((IF member \in DOMAIN offering_mob THEN offering_mob[member] ELSE "None")) ELSE None)["value"] ELSE None), (IF "value" \in DOMAIN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None) THEN (IF (member \in DOMAIN offering_name) THEN Some((IF member \in DOMAIN offering_name THEN offering_name[member] ELSE "None")) ELSE None)["value"] ELSE None)))))

CiStateConstraint == /\ model_step_count <= 7 /\ Cardinality(DOMAIN row_pair) <= 1 /\ Cardinality(DOMAIN row_generation) <= 1 /\ Cardinality(DOMAIN row_offering_mob) <= 1 /\ Cardinality(DOMAIN row_accepting_mob) <= 1 /\ Cardinality(DOMAIN row_offerers) <= 1 /\ Cardinality(DOMAIN row_offerer_members) <= 1 /\ Cardinality(DOMAIN row_acceptor) <= 1 /\ Cardinality(DOMAIN row_route) <= 1 /\ Cardinality(DOMAIN row_route_name) <= 1 /\ Cardinality(DOMAIN row_withdrawn_at) <= 1 /\ Cardinality(in_force_set) <= 1 /\ Cardinality(withdrawn_set) <= 1 /\ Cardinality(staged_set) <= 1 /\ Cardinality(DOMAIN in_force_row) <= 1 /\ Cardinality(DOMAIN settled_generation) <= 1 /\ Cardinality(declared_pairs) <= 1 /\ Cardinality(to_withdraw) <= 1 /\ Cardinality(content_changed) <= 1 /\ Cardinality(staged_naming) <= 1 /\ Cardinality(staged_naming_mobs) <= 1 /\ Cardinality(DOMAIN staged_naming_mob) <= 1 /\ Cardinality(DOMAIN staged_naming_name) <= 1 /\ Cardinality(marked_rows) <= 1 /\ Cardinality(naming) <= 1 /\ Cardinality(naming_mobs) <= 1 /\ Cardinality(DOMAIN naming_mob) <= 1 /\ Cardinality(DOMAIN naming_name) <= 1 /\ Cardinality(settling) <= 1 /\ Cardinality(DOMAIN accepting_seat) <= 1 /\ Cardinality(DOMAIN accepting_mob) <= 1 /\ Cardinality(DOMAIN accepting_name) <= 1 /\ Cardinality(DOMAIN offering_seat) <= 1 /\ Cardinality(DOMAIN offering_mob) <= 1 /\ Cardinality(DOMAIN offering_name) <= 1
DeepStateConstraint == /\ model_step_count <= 8 /\ Cardinality(DOMAIN row_pair) <= 2 /\ Cardinality(DOMAIN row_generation) <= 2 /\ Cardinality(DOMAIN row_offering_mob) <= 2 /\ Cardinality(DOMAIN row_accepting_mob) <= 2 /\ Cardinality(DOMAIN row_offerers) <= 2 /\ Cardinality(DOMAIN row_offerer_members) <= 2 /\ Cardinality(DOMAIN row_acceptor) <= 2 /\ Cardinality(DOMAIN row_route) <= 2 /\ Cardinality(DOMAIN row_route_name) <= 2 /\ Cardinality(DOMAIN row_withdrawn_at) <= 2 /\ Cardinality(in_force_set) <= 2 /\ Cardinality(withdrawn_set) <= 2 /\ Cardinality(staged_set) <= 2 /\ Cardinality(DOMAIN in_force_row) <= 2 /\ Cardinality(DOMAIN settled_generation) <= 2 /\ Cardinality(declared_pairs) <= 2 /\ Cardinality(to_withdraw) <= 2 /\ Cardinality(content_changed) <= 2 /\ Cardinality(staged_naming) <= 2 /\ Cardinality(staged_naming_mobs) <= 2 /\ Cardinality(DOMAIN staged_naming_mob) <= 2 /\ Cardinality(DOMAIN staged_naming_name) <= 2 /\ Cardinality(marked_rows) <= 2 /\ Cardinality(naming) <= 2 /\ Cardinality(naming_mobs) <= 2 /\ Cardinality(DOMAIN naming_mob) <= 2 /\ Cardinality(DOMAIN naming_name) <= 2 /\ Cardinality(settling) <= 2 /\ Cardinality(DOMAIN accepting_seat) <= 2 /\ Cardinality(DOMAIN accepting_mob) <= 2 /\ Cardinality(DOMAIN accepting_name) <= 2 /\ Cardinality(DOMAIN offering_seat) <= 2 /\ Cardinality(DOMAIN offering_mob) <= 2 /\ Cardinality(DOMAIN offering_name) <= 2

Spec == Init /\ [][Next]_vars

THEOREM Spec => []a_row_stands_in_one_place
THEOREM Spec => []a_row_is_whole
THEOREM Spec => []withdrawn_rows_say_when
THEOREM Spec => []one_row_in_force_for_a_pair
THEOREM Spec => []generations_stand_within_the_revision
THEOREM Spec => []no_table_holds_no_row
THEOREM Spec => []a_settled_row_is_gone
THEOREM Spec => []a_declaration_is_staged_only_inside_an_apply
THEOREM Spec => []rows_are_marked_only_by_an_apply
THEOREM Spec => []a_newly_named_member_is_named_by_no_standing_row
THEOREM Spec => []a_write_is_of_a_higher_revision
THEOREM Spec => []a_settle_names_one_withdrawn_row
THEOREM Spec => []a_candidate_changes_nothing
THEOREM Spec => []a_change_stands_on_a_read_record
THEOREM Spec => []an_apply_is_of_records_that_keep_it
THEOREM Spec => []a_change_is_made_by_a_launch_that_speaks
THEOREM Spec => []a_standing_names_its_launch
THEOREM Spec => []a_mark_is_whole
THEOREM Spec => []a_mark_names_a_declared_member

=============================================================================
