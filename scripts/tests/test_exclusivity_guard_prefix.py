import importlib.util
import contextlib
import hashlib
import io
from unittest import mock
import json
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("guard_prefix_driver", Path(__file__).parents[1] / "verify-exclusivity-guard-prefix.py")
driver = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(driver)
DotError, compare, normalize = driver.DotError, driver.compare, driver.normalize
classify, check_config_text = driver.classify, driver.check_config_text

def graph(a='1', b='2', c='3', value='1', edge=None, initial=None, extra=''):
    init = a if initial is None else initial
    rows = [('0', a), (value, b), ('2', c)]
    body = []
    for number, node in rows:
        state = '/\\ n = ' + number + '\n/\\ chosen = "line 1 col 2"'
        label = state.replace('\\', '\\\\').replace('"', '\\"').strip().replace('\n', '\\n')
        attrs = 'label="' + label + '"'
        attrs += ',style = filled' if node == init else ',tooltip="' + label + '"'
        body.append(node + ' [' + attrs + '];')
    body.extend([a + ' -> ' + b + ' [label="",color="black",fontcolor="black"];',
                 (edge or b + ' -> ' + c) + ';'])
    return 'strict digraph DiskGraph {\nnode [shape=box,style=rounded]\nnodesep=0.35;\nsubgraph cluster_graph {\ncolor="white";\n' + '\n'.join(body) + '\n{rank = same; ' + a + ';}\n' + extra + '\n}}'


class Contract(unittest.TestCase):
    def test_node_ids_and_rank_order_only(self):
        self.assertTrue(compare(graph(), graph('71', '-93', '4'))['equal'])

    def test_changed_state_equal_counts(self):
        left=normalize(graph()); right=normalize(graph(value='8'))
        self.assertEqual(left['counts'],right['counts']); self.assertNotEqual(left,right)

    def test_changed_edge_equal_counts(self):
        left=normalize(graph()); right=normalize(graph(edge='1 -> 3'))
        self.assertEqual(left['counts'],right['counts']); self.assertNotEqual(left,right)

    def test_initial_marker(self):
        self.assertFalse(compare(graph(),graph(initial='2'))['equal'])

    def test_source_like_value_is_preserved(self):
        self.assertFalse(compare(graph(),graph().replace('line 1 col 2','line 8 col 2'))['equal'])

    def test_state_field_cannot_disappear(self):
        self.assertFalse(compare(graph(),graph().replace('chosen','other_field'))['equal'])

    def test_payload_value_cannot_change(self):
        self.assertFalse(compare(graph(),graph().replace('line 1 col 2','other binding'))['equal'])

    def test_meaningful_edge_label(self):
        self.assertFalse(compare(graph(),graph().replace('label="",color','label="OtherAction",color'))['equal'])

    def test_duplicate_identical_edges_are_relation(self):
        self.assertTrue(compare(graph(),graph(extra='2 -> 3;'))['equal'])

    def test_truncation(self):
        with self.assertRaises(DotError): normalize(graph()[:-1])

    def test_trailing_content(self):
        with self.assertRaises(DotError): normalize(graph()+'garbage')

    def test_bad_escape_or_quote(self):
        with self.assertRaises(DotError): normalize('digraph DiskGraph { 0 [label="unfinished\\')

    def test_duplicate_labels(self):
        with self.assertRaises(DotError): normalize(graph(value='0'))

    def test_undeclared_node(self):
        with self.assertRaises(DotError): normalize(graph(edge='2 -> 99'))

    def test_unknown_node_attribute(self):
        with self.assertRaises(DotError): normalize(graph().replace('style = filled','style = filled,mystery=1'))

    def test_projected_label_vs_tooltip(self):
        with self.assertRaises(DotError): normalize(graph().replace('tooltip="','tooltip="unexpected ',1))

    def test_initial_marker_required(self):
        with self.assertRaises(DotError): normalize(graph().replace(',style = filled',''))



INIT='Parsing file model.tla\nSemantic processing of module model\nFinished computing initial states: 1 distinct state generated.\n'
PASS=INIT+'Model checking completed. No error has been found.\n4 states generated, 3 distinct states found, 0 states left on queue.\n'


def row(kind,text=''):return {'expected_kind':kind,'expected_text':text}


class Verdicts(unittest.TestCase):
    def test_pass_requires_search_and_empty_queue(self):
        self.assertTrue(classify(row('pass'),0,PASS,'')['ok'])
        self.assertFalse(classify(row('pass'),0,PASS.replace('0 states left','1 states left'),'')['ok'])

    def test_pass_requires_zero_exit(self):
        self.assertFalse(classify(row('pass'),12,PASS,'')['ok'])

    def test_exact_invariant(self):
        text=INIT+'Error: Invariant NoAmbiguousTransition is violated.\nError: The behavior up to this point is:\n'
        self.assertTrue(classify(row('invariant','NoAmbiguousTransition'),12,text,'')['ok'])
        self.assertFalse(classify(row('invariant','NoAmbiguousTransition'),12,text.replace('NoAmbiguousTransition','Other'),'')['ok'])
        self.assertFalse(classify(row('invariant','NoAmbiguousTransition'),1,text,'')['ok'])

    def test_first_error_is_not_later_matching_error(self):
        text=INIT+'Error: Wrong earlier failure.\nError: Intended failure.\n'
        self.assertFalse(classify(row('error','Intended'),75,text,'')['ok'])

    def test_parse_error_not_runtime(self):
        text='Error: Intended failure.\n'+INIT
        self.assertFalse(classify(row('error','Intended'),1,text,'')['ok'])
        self.assertFalse(classify(row('error','Semantic errors'),1,INIT+'Error: Semantic errors: invalid\n','')['ok'])

    def test_incomplete_cannot_match_expected_error(self):
        text=INIT+'Error: Intended failure.\n'
        self.assertFalse(classify(row('error','Intended'),75,text,'',timed_out=True)['ok'])
        self.assertFalse(classify(row('error','Intended'),75,text,'',resource_pause=True)['ok'])
        self.assertFalse(classify(row('error','Intended'),-9,text,'')['ok'])

    def test_oom_cannot_match_expected_error(self):
        self.assertFalse(classify(row('error','Java'),1,INIT+'Error: Java heap space\n','')['ok'])

    def test_setup_in_stderr_is_not_ignored(self):
        self.assertFalse(classify(row('pass'),0,PASS,'java.lang.OutOfMemoryError')['ok'])

    def test_projection_directives_rejected_but_operator_aliases_allowed(self):
        cfg='INIT ExclusivityInit\nNEXT ExclusivityNext\n'
        check_config_text(cfg)
        for directive in ('ALIAS Projection','VIEW Projection','SYMMETRY Symm'):
            with self.assertRaises(AssertionError):check_config_text(cfg+directive+'\n')

    def test_exact_canonical_specification(self):
        cfg = 'SPECIFICATION ExclusivitySpec\n'
        body = r'ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars'
        check_config_text(cfg, body, body)

    def test_specification_requires_both_exact_bodies(self):
        cfg = 'SPECIFICATION ExclusivitySpec\n'
        body = r'ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars'
        for executed, incoming in [(None, body), (body, None), ('', body), (body, ''),
                                   (body.replace('ExclusivityNext', 'OtherNext'), body),
                                   (body, body.replace('ExclusivityInit', 'OtherInit'))]:
            with self.assertRaises(AssertionError):
                check_config_text(cfg, executed, incoming)

    def test_specification_mixed_or_unknown_is_rejected(self):
        body = r'ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars'
        for cfg in ['SPECIFICATION Other\n', 'SPECIFICATION ExclusivitySpec\nINIT Init\nNEXT Next\n',
                    'SPECIFICATION ExclusivitySpec\nSPECIFICATION ExclusivitySpec\n']:
            with self.assertRaises(AssertionError):
                check_config_text(cfg, body, body)


class Inventory(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for name, metadata in driver.EXPECTED_CASES.items():
            case = self.root / name
            case.mkdir()
            (case / 'control.tsv').write_text('\t'.join((name, *metadata)) + '\n')
            for side in driver.SIDES:
                path = case / side; path.mkdir()
                for file, text in [('model.tla', 'model'), ('exclusivity.tla', 'companion'),
                                   ('incoming-exclusivity.tla', 'companion'),
                                   ('ci.cfg', 'INIT Init\nNEXT Next\n')]:
                    (path / file).write_text(text)
                (path / 'decision.json').write_text(json.dumps({
                    'schema': 'GuardPrefixProbeMachine', 'side': side, 'reason': 'fixture',
                    'admission': 'original_reference' if side == 'reference' else 'fallback',
                    'admitted_transitions': {}, 'domain_recipes': {}}))

    def test_exact_twenty_seven_named_pairs(self):
        self.assertEqual(len(driver.load_inventory(self.root)), 27)
        self.assertEqual(sum(v[0] == 'pass' for v in driver.EXPECTED_CASES.values()), 16)
        self.assertEqual(sum(v[0] == 'deadlock' for v in driver.EXPECTED_CASES.values()), 1)
        self.assertEqual(sum(v[0] == 'error' for v in driver.EXPECTED_CASES.values()), 8)
        self.assertEqual(sum(v[0] == 'invariant' for v in driver.EXPECTED_CASES.values()), 2)

    def test_missing_case_is_not_silently_omitted(self):
        (self.root / 'quantified_outer_domain/control.tsv').unlink()
        with self.assertRaisesRegex(AssertionError, 'twenty-seven'):
            driver.load_inventory(self.root)

    def test_changed_negative_expectation_is_rejected(self):
        (self.root / 'ast_widening/control.tsv').write_text('ast_widening\tpass\t\tyes\n')
        with self.assertRaisesRegex(AssertionError, 'expectation'):
            driver.load_inventory(self.root)

    def test_changed_model_and_cfg_do_not_compare_as_optimizer(self):
        for name in ('model.tla', 'ci.cfg'):
            path = self.root / 'numeric_graph/candidate' / name
            previous = path.read_text(); path.write_text(previous + '\n')
            with self.assertRaisesRegex(AssertionError, 'model/config'):
                driver.load_inventory(self.root)
            path.write_text(previous)

    def test_fallback_must_retain_actual_incoming(self):
        (self.root / 'numeric_graph/candidate/incoming-exclusivity.tla').write_text('different')
        with self.assertRaises(AssertionError):
            driver.load_inventory(self.root)

    def test_unretained_local_import_is_rejected(self):
        (self.root / 'numeric_graph/candidate/unrecorded.tla').write_text('unknown')
        with self.assertRaisesRegex(AssertionError, 'unexpected'):
            driver.load_inventory(self.root)


DEADLOCK_ROW = {'name': 'false_forced_membership', 'expected_kind': 'deadlock',
                'expected_text': 'Deadlock reached', 'compare_graphs': 'yes'}
DEADLOCK_LOG = INIT + ('Error: Deadlock reached.\nError: The behavior up to this point is:\n'
    '1 states generated, 1 distinct states found, 0 states left on queue.\n'
    'The depth of the complete state graph search is 1.\n')
DEADLOCK_DOT = r'''strict digraph DiskGraph {
node [shape=box,style=rounded]
1 [label="/\\ phase = \"Active\"\n/\\ model_step_count = 0\n/\\ ambiguous_transition = FALSE\n/\\ seen_x = FALSE\n/\\ seen_y = 0",style=filled];
}'''


class NamedDeadlock(unittest.TestCase):
    def test_exact_initial_deadlock_and_full_state(self):
        self.assertTrue(classify(DEADLOCK_ROW, 11, DEADLOCK_LOG, '')['ok'])
        driver.validate_deadlock_graph(DEADLOCK_ROW, normalize(DEADLOCK_DOT))

    def test_wrong_exit_and_other_case_are_rejected(self):
        self.assertFalse(classify(DEADLOCK_ROW, 0, DEADLOCK_LOG, '')['ok'])
        self.assertFalse(classify(dict(DEADLOCK_ROW, name='numeric_graph'), 11, DEADLOCK_LOG, '')['ok'])

    def test_deadlock_after_progress_is_rejected(self):
        for log in [DEADLOCK_LOG.replace('1 states generated', '2 states generated'),
                    DEADLOCK_LOG.replace('search is 1.', 'search is 2.'),
                    DEADLOCK_LOG.replace(INIT, ''),
                    'Error: Deadlock reached.\n' + DEADLOCK_LOG]:
            self.assertFalse(classify(DEADLOCK_ROW, 11, log, '')['ok'])

    def test_setup_and_incomplete_remain_failures(self):
        self.assertFalse(classify(DEADLOCK_ROW, 11, DEADLOCK_LOG, 'OutOfMemoryError')['ok'])
        self.assertFalse(classify(DEADLOCK_ROW, 11, DEADLOCK_LOG, '', timed_out=True)['ok'])
        self.assertFalse(classify(DEADLOCK_ROW, 11, DEADLOCK_LOG.replace(INIT, 'Semantic errors:\n'), '')['ok'])

    def test_missing_extra_or_changed_state_field_is_rejected(self):
        variants = [DEADLOCK_DOT.replace(r'\n/\\ seen_y = 0', ''),
                    DEADLOCK_DOT.replace(r'/\\ seen_y = 0', r'/\\ seen_y = 0\n/\\ hidden = 1'),
                    DEADLOCK_DOT.replace('seen_x = FALSE', 'seen_x = TRUE'),
                    DEADLOCK_DOT.replace('model_step_count = 0', 'model_step_count = 1'),
                    DEADLOCK_DOT.replace('ambiguous_transition = FALSE', 'ambiguous_transition = TRUE')]
        for dot in variants:
            with self.assertRaises(AssertionError):
                driver.validate_deadlock_graph(DEADLOCK_ROW, normalize(dot))

    def test_edge_or_missing_initial_marker_is_rejected(self):
        with self.assertRaises(AssertionError):
            driver.validate_deadlock_graph(DEADLOCK_ROW, normalize(DEADLOCK_DOT.replace('}', '1 -> 1;\n}')))
        with self.assertRaises(DotError):
            normalize(DEADLOCK_DOT.replace(',style=filled', ''))

    def test_initial_full_state_pair_comparison_is_explicit(self):
        self.assertTrue(compare(DEADLOCK_DOT, DEADLOCK_DOT.replace('1 [label', '71 [label'))['equal'])
        self.assertFalse(compare(DEADLOCK_DOT, DEADLOCK_DOT.replace('seen_y = 0', 'seen_y = 1'))['equal'])

PARTIAL_FIELDS = {
    'false_guard_partial_suffix': 'suffix_missing',
    'false_guard_lazy_partial_suffix': 'lazy_missing',
    'partial_domain_error_order': 'first_missing',
    'false_forced_membership_after_partial_domain': 'domain_before_forced',
}


def partial_row(name='false_forced_membership_after_partial_domain'):
    return {'name': name, 'expected_kind': 'error', 'expected_text': PARTIAL_FIELDS[name]}


def wrapped_error(field='domain_before_forced'):
    return (INIT + 'Error: TLC threw an unexpected exception.\n'
            'This was probably caused by an error in the spec or model.\n'
            'See the User Output or TLC Console for clues to what happened.\n'
            'The exception was a java.lang.RuntimeException\n'
            ': Attempted to select nonexistent field "' + field + '" from the record\n'
            '[ok |-> 0]\nline 5, col 24 to line 5, col 54 of module model\n'
            'Error: The behavior up to this point is:\nState 1: <Initial predicate>\nseen = 0\n'
            'Error: The error occurred when TLC was evaluating the nested\nexpressions at the following positions:\n')


class PartialFieldDiagnostics(unittest.TestCase):
    def test_four_named_first_causal_fields(self):
        for name, field in PARTIAL_FIELDS.items():
            with self.subTest(name=name):
                self.assertTrue(classify(partial_row(name), 75, wrapped_error(field), '')['ok'])

    def test_wrong_exit_is_rejected(self):
        for code in (0, 1, 11, 12, 74, -9):
            self.assertFalse(classify(partial_row(), code, wrapped_error(), '')['ok'])

    def test_wrong_first_field_and_later_matching_error_are_rejected(self):
        text = wrapped_error('wrong_first') + wrapped_error()
        self.assertFalse(classify(partial_row(), 75, text, '')['ok'])
        text = wrapped_error('wrong_first') + '\nTrace mentions domain_before_forced\n'
        self.assertFalse(classify(partial_row(), 75, text, '')['ok'])
        self.assertFalse(classify(partial_row('partial_domain_error_order'), 75, wrapped_error('second_missing'), '')['ok'])

    def test_class_header_or_causal_payload_mismatch_is_rejected(self):
        for old, new in (
            ('java.lang.RuntimeException', 'java.lang.IllegalArgumentException'),
            ('Error: TLC threw an unexpected exception.', 'Error: Different earlier diagnostic.'),
            ('The exception was a java.lang.RuntimeException\n', 'Expected field appears later\nThe exception was a java.lang.RuntimeException\n'),
            ('Attempted to select nonexistent field', 'Some unrelated message mentioning field'),
            ('"domain_before_forced"', '"domain_before_forced_extra"'),
            ('[ok |-> 0]', '[other |-> 0]'),
            ('of module model', 'of module unrelated'),
        ):
            with self.subTest(old=old, new=new):
                self.assertFalse(classify(partial_row(), 75, wrapped_error().replace(old, new), '')['ok'])

    def test_unknown_case_or_altered_expected_field_is_rejected(self):
        for update in ({'name': 'numeric_graph'}, {'name': 'unlisted'}, {'expected_text': 'wrong_first'}):
            changed = partial_row() | update
            self.assertFalse(classify(changed, 75, wrapped_error(changed['expected_text']), '')['ok'])

    def test_no_init_or_init_after_error_is_rejected(self):
        text = wrapped_error().replace(INIT, '')
        for candidate in (text, text + INIT, wrapped_error().replace('1 distinct state', '0 distinct state')):
            self.assertFalse(classify(partial_row(), 75, candidate, '')['ok'])

    def test_setup_resource_and_incomplete_remain_failures(self):
        for marker in ('OutOfMemoryError', 'StackOverflowError', 'Semantic errors:', 'Fatal errors while parsing'):
            self.assertFalse(classify(partial_row(), 75, wrapped_error(), marker)['ok'])
        self.assertFalse(classify(partial_row(), 75, wrapped_error(), '', timed_out=True)['ok'])
        self.assertFalse(classify(partial_row(), 75, wrapped_error(), '', resource_pause=True)['ok'])

    def test_truncated_or_earlier_error_block_is_rejected(self):
        text = wrapped_error()
        self.assertFalse(classify(partial_row(), 75, text[:text.index('[ok |-> 0]')], '')['ok'])
        self.assertFalse(classify(partial_row(), 75, INIT + 'Error: Wrong earlier failure.\n' + text, '')['ok'])
        self.assertFalse(classify(partial_row(), 75, text.replace('The exception was', 'Error: The exception was'), '')['ok'])

    def test_causal_block_cannot_hide_a_second_exception(self):
        text = wrapped_error().replace('line 5, col', 'Caused by: java.lang.RuntimeException: other failure\nline 5, col')
        self.assertFalse(classify(partial_row(), 75, text, '')['ok'])


def scalar_graph(lines, node='1', initial=True, edge=''):
    text = '\n'.join(lines)
    label = text.replace('\\', '\\\\').replace('"', '\\"').replace('\n', '\\n')
    return ('strict digraph DiskGraph {\nnode [shape=box,style=rounded]\n'
            'nodesep=0.35;\nsubgraph cluster_graph {\ncolor="white";\n'
            + node + ' [label="' + label + '"'
            + (',style = filled' if initial else ',tooltip="' + label + '"')
            + '];\n' + edge + '\n}}')


class StateBindingOrder(unittest.TestCase):
    fields = [r'/\ phase = "Active"', r'/\ model_step_count = 0',
              r'/\ ambiguous_transition = FALSE', r'/\ seen_x = 0', r'/\ seen_y = 0']

    def test_permuted_complete_top_level_fields_are_equal(self):
        self.assertTrue(compare(scalar_graph(self.fields), scalar_graph(list(reversed(self.fields)), node='92'))['equal'])

    def test_field_value_or_name_change_remains_unequal(self):
        original = scalar_graph(self.fields)
        for changed in ([*self.fields[:-1], r'/\ seen_y = 1'],
                        [*self.fields[:-1], r'/\ other_y = 0'],
                        [*self.fields[:-1], r'/\ seen_y = FALSE']):
            self.assertFalse(compare(original, scalar_graph(changed))['equal'])

    def test_missing_and_extra_bindings_remain_unequal(self):
        original = scalar_graph(self.fields)
        self.assertFalse(compare(original, scalar_graph(self.fields[:-1]))['equal'])
        self.assertFalse(compare(original, scalar_graph(self.fields + [r'/\ additional = 0']))['equal'])

    def test_duplicate_fields_and_reordered_duplicate_states_are_refused(self):
        with self.assertRaises(DotError):
            normalize(scalar_graph(self.fields + [r'/\ seen_y = 0']))
        label = r'/\\ chosen = \"line 1 col 2\"\n/\\ n = 0'
        changed = graph().replace(r'/\\ n = 1\n/\\ chosen = \"line 1 col 2\"', label)
        with self.assertRaises(DotError):
            normalize(changed)

    def test_nested_or_multiline_values_are_refused_not_reordered(self):
        for value in ('[a |-> 0, b |-> 1]', '{0, 1}', '<<0, 1>>',
                      '[a |-> 0,\n b |-> 1]', '"first\nsecond"', 'unknown_symbol', ''):
            with self.subTest(value=value), self.assertRaises(DotError):
                normalize(scalar_graph([r'/\ value = ' + value]))

    def test_string_contents_and_escape_order_remain_exact(self):
        value = r'"first\n/\\ pretend = 9\t\"quoted\""'
        fields = [r'/\ text = ' + value, r'/\ count = 0']
        result = compare(scalar_graph(fields), scalar_graph(list(reversed(fields))))
        self.assertTrue(result['equal'])
        self.assertEqual(result['reference']['states'][0]['state_bindings']['text'], value)
        self.assertFalse(compare(scalar_graph(fields), scalar_graph([fields[0].replace('first', 'second'), fields[1]]))['equal'])

    def test_unknown_binding_syntax_is_refused(self):
        for line in ('/\\ n==0', '/\\ n = 00', '/\\ n = 0 trailing', '/\\ n = TRUE /\\ other = FALSE', ''):
            with self.subTest(line=line), self.assertRaises(DotError):
                normalize(scalar_graph([line]))
        with self.assertRaises(DotError):
            normalize(scalar_graph(['n = 0', '/\\ other = 1']))

    def test_single_variable_tlc_form_retains_the_binding(self):
        row = normalize(scalar_graph(['seen = 0']))
        self.assertEqual(row['states'][0]['state_bindings'], {'seen': '0'})

    def test_state_order_cannot_hide_edge_or_initial_changes(self):
        original = scalar_graph(self.fields, edge='1 -> 1 [label="",color="black",fontcolor="black"];')
        changed = scalar_graph(list(reversed(self.fields)), edge='1 -> 1 [label="other",color="black",fontcolor="black"];')
        self.assertFalse(compare(original, changed)['equal'])
        self.assertFalse(compare(original, scalar_graph(list(reversed(self.fields))))['equal'])
        self.assertFalse(compare(graph(), graph(initial='2'))['equal'])



NONE_RECORD = '[tag |-> "none", value |-> "none"]'


def permutation_row(name):
    kind, text, graphs = driver.PERMUTATION_CASES[name]
    return {'name': name, 'expected_kind': kind, 'expected_text': text, 'compare_graphs': graphs}


def permutation_error(field, record=NONE_RECORD):
    return wrapped_error(field).replace('[ok |-> 0]', record)


class PermutationDiagnostics(unittest.TestCase):
    def test_exact_single_guard_and_action_failures(self):
        for name, field in [('permutation_single_guard_error', 'guard_missing'),
                            ('permutation_action_error', 'action_missing')]:
            for record in (NONE_RECORD, '[value |-> "none", tag |-> "none"]'):
                result = classify(permutation_row(name), 75, permutation_error(field, record), '')
                self.assertTrue(result['ok'])
                self.assertEqual(result['first_causal_field'], field)

    def test_only_named_multi_tuple_case_accepts_either_first_cause(self):
        for field in ('tuple_a_missing', 'tuple_b_missing'):
            result = classify(permutation_row('permutation_multi_tuple_error'), 75, permutation_error(field), '')
            self.assertTrue(result['ok'])
            self.assertEqual(result['first_causal_field'], field)
        changed = permutation_row('permutation_multi_tuple_error') | {'name': 'permutation_action_error'}
        self.assertFalse(classify(changed, 75, permutation_error('tuple_a_missing'), '')['ok'])
        changed = permutation_row('permutation_multi_tuple_error') | {'expected_text': 'tuple_a_missing,arbitrary'}
        self.assertFalse(classify(changed, 75, permutation_error('arbitrary'), '')['ok'])

    def test_multi_error_is_not_a_success_deadlock_or_invariant_waiver(self):
        target = permutation_row('permutation_multi_tuple_error')
        for code, text in [(0, PASS), (11, DEADLOCK_LOG),
                           (12, INIT + 'Error: Invariant NoAmbiguousTransition is violated.\n'),
                           (0, permutation_error('tuple_a_missing')), (1, permutation_error('tuple_a_missing'))]:
            self.assertFalse(classify(target, code, text, '')['ok'])

    def test_wrong_first_cause_cannot_be_repaired_by_later_allowed_cause(self):
        target = permutation_row('permutation_multi_tuple_error')
        bad = permutation_error('unrelated') + permutation_error('tuple_a_missing')
        self.assertFalse(classify(target, 75, bad, '')['ok'])
        for name in ('permutation_single_guard_error', 'permutation_action_error'):
            self.assertFalse(classify(permutation_row(name), 75, permutation_error('tuple_a_missing'), '')['ok'])

    def test_none_record_is_exact_and_original_record_contract_is_unchanged(self):
        target = permutation_row('permutation_action_error')
        for record in ('[ok |-> 0]', '[tag |-> "none"]', '[value |-> "none"]',
                       '[tag |-> "some", value |-> "none"]', '[tag |-> "none", value |-> 0]',
                       '[tag |-> "none", value |-> "none", extra |-> 0]',
                       '[tag |-> "none", tag |-> "none"]'):
            self.assertFalse(classify(target, 75, permutation_error('action_missing', record), '')['ok'])
        self.assertFalse(classify(partial_row(), 75, permutation_error('domain_before_forced'), '')['ok'])

    def test_wrong_class_setup_incomplete_or_init_remain_failures(self):
        target = permutation_row('permutation_multi_tuple_error')
        text = permutation_error('tuple_b_missing')
        for bad in (text.replace('java.lang.RuntimeException', 'java.lang.IllegalArgumentException'),
                    text.replace(INIT, ''), text.replace('1 distinct state', '0 distinct state'),
                    text.replace('of module model', 'of module unknown'),
                    INIT + 'Error: Earlier error.\n' + text):
            self.assertFalse(classify(target, 75, bad, '')['ok'])
        for stderr in ('OutOfMemoryError', 'Semantic errors:', 'StackOverflowError'):
            self.assertFalse(classify(target, 75, text, stderr)['ok'])
        self.assertFalse(classify(target, 75, text, '', timed_out=True)['ok'])
        self.assertFalse(classify(target, 75, text, '', resource_pause=True)['ok'])


class PermutationInventory(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for name, metadata in driver.PERMUTATION_CASES.items():
            case = self.root / name
            case.mkdir()
            (case / 'control.tsv').write_text('\t'.join((name, *metadata)) + '\n')
            for side in driver.SIDES:
                path = case / side; path.mkdir()
                for file, text in [('model.tla', 'model'), ('exclusivity.tla', 'companion'),
                                   ('incoming-exclusivity.tla', 'companion'), ('ci.cfg', 'INIT Init\nNEXT Next\n')]:
                    (path / file).write_text(text)
                (path / 'decision.json').write_text(json.dumps({
                    'schema': 'GuardPrefixProbeMachine', 'side': side, 'reason': 'fixture',
                    'admission': 'original_reference' if side == 'reference' else 'optimized',
                    'admitted_transitions': {'PickZero': ['Dx', 'Dy', 'Dz']}, 'domain_recipes': {},
                    'binding_orders': {'PickZero': ['y', 'x', 'z']}}))

    def mutate_decision(self, update):
        path = self.root / 'permutation_graph/candidate/decision.json'
        data = json.loads(path.read_text()); update(data); path.write_text(json.dumps(data))

    def test_exact_nine_and_default_twenty_seven_remains_separate(self):
        rows = driver.load_inventory(self.root, 'guard-permutation')
        self.assertEqual(len(rows), 9)
        self.assertEqual([sum(row['expected_kind'] == kind for row in rows)
                          for kind in ('pass', 'error', 'multi-error', 'invariant')], [4, 2, 1, 2])
        with self.assertRaisesRegex(AssertionError, 'twenty-seven'):
            driver.load_inventory(self.root)

    def test_missing_case_and_changed_multi_contract_are_refused(self):
        path = self.root / 'permutation_multi_tuple_error/control.tsv'
        original = path.read_text()
        path.write_text(original.replace('tuple_b_missing', 'arbitrary'))
        with self.assertRaisesRegex(AssertionError, 'expectation'):
            driver.load_inventory(self.root, 'guard-permutation')
        path.unlink()
        with self.assertRaisesRegex(AssertionError, 'nine'):
            driver.load_inventory(self.root, 'guard-permutation')

    def test_binding_order_cannot_omit_or_duplicate_payload(self):
        path = self.root / 'permutation_graph/candidate/decision.json'
        original = path.read_text()
        for order in (['y', 'x'], ['y', 'x', 'x'], ['y', 'x', 4], []):
            self.mutate_decision(lambda d: d.update(binding_orders={'PickZero': order}))
            with self.assertRaises(AssertionError):
                driver.load_inventory(self.root, 'guard-permutation')
            path.write_text(original)

    def test_binding_order_cannot_reference_another_arm_or_fallback(self):
        path = self.root / 'permutation_graph/candidate/decision.json'
        original = path.read_text()
        for update in (lambda d: d.update(binding_orders={'Other': ['y', 'x', 'z']}),
                       lambda d: d.update(admission='fallback')):
            self.mutate_decision(update)
            with self.assertRaises(AssertionError):
                driver.load_inventory(self.root, 'guard-permutation')
            path.write_text(original)

    def test_shared_mutant_requires_retained_pristine_and_named_case(self):
        path = self.root / 'permutation_shared_widening/candidate'
        data = json.loads((path / 'decision.json').read_text())
        data['post_generation_mutation'] = 'shared predicate widened'
        (path / 'decision.json').write_text(json.dumps(data))
        with self.assertRaises(AssertionError):
            driver.load_inventory(self.root, 'guard-permutation')
        (path / 'pristine-optimized-exclusivity.tla').write_text('pristine')
        self.assertEqual(len(driver.load_inventory(self.root, 'guard-permutation')), 9)
        other = self.root / 'permutation_graph/candidate'
        (other / 'pristine-optimized-exclusivity.tla').write_text('pristine')
        data = json.loads((other / 'decision.json').read_text())
        data['post_generation_mutation'] = 'unlisted mutation'
        (other / 'decision.json').write_text(json.dumps(data))
        with self.assertRaises(AssertionError):
            driver.load_inventory(self.root, 'guard-permutation')

class JarAdmission(unittest.TestCase):
    def test_bad_or_missing_explicit_jar_is_clear_and_never_starts_java(self):
        for missing in (False, True):
            with self.subTest(missing=missing), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                exports, output = root / 'exports', root / 'output'
                exports.mkdir()
                jar = root / 'chosen jar.jar'
                if not missing:
                    jar.write_bytes(b'wrong jar')
                stderr = io.StringIO()
                with mock.patch.object(driver.subprocess, 'Popen') as spawn, \
                        mock.patch.object(driver, 'load_inventory') as inventory, \
                        contextlib.redirect_stderr(stderr), self.assertRaises(SystemExit) as caught:
                    driver.main(['--exports', str(exports), '--output', str(output), '--jar', str(jar)])
                self.assertEqual(caught.exception.code, 2)
                message = stderr.getvalue()
                self.assertIn(str(jar), message)
                self.assertIn('--jar', message)
                self.assertNotIn('Traceback', message)
                if missing:
                    self.assertIn('cannot read TLC jar', message)
                else:
                    self.assertIn('TLC jar pin mismatch', message)
                    self.assertIn(driver.TLC_JAR_SHA256, message)
                    self.assertIn(hashlib.sha256(b'wrong jar').hexdigest(), message)
                spawn.assert_not_called()
                inventory.assert_not_called()
                self.assertFalse(output.exists())

    def test_matching_explicit_jar_reaches_inventory_without_launch(self):
        # Stop at the next existing boundary; this control never needs Java or
        # replaces the real pinned hash outside its scoped mock.
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            exports = root / 'exports'
            exports.mkdir()
            jar = root / 'explicit.jar'
            jar.write_bytes(b'jar control bytes')
            with mock.patch.object(driver, 'TLC_JAR_SHA256', hashlib.sha256(jar.read_bytes()).hexdigest()), \
                    mock.patch.object(driver, 'load_inventory', side_effect=RuntimeError('inventory boundary')) as inventory, \
                    mock.patch.object(driver.subprocess, 'Popen') as spawn:
                with self.assertRaisesRegex(RuntimeError, 'inventory boundary'):
                    driver.main(['--exports', str(exports), '--output', str(root / 'output'), '--jar', str(jar)])
                inventory.assert_called_once_with(exports.resolve(), 'guard-prefix')
                spawn.assert_not_called()
                self.assertFalse((root / 'output').exists())


RECORDED_MULTI_REFERENCE = 'Finished computing initial states: 1 distinct state generated at 2026-12-10 01:57:23.\nError: TLC threw an unexpected exception.\nThis was probably caused by an error in the spec or model.\nSee the User Output or TLC Console for clues to what happened.\nThe exception was a java.lang.RuntimeException\n: Attempted to select nonexistent field "tuple_a_missing" from the record\n[tag |-> "none", value |-> "none"]\nline 46, col 39 to line 46, col 58 of module model\n'
RECORDED_MULTI_CANDIDATE = 'Finished computing initial states: 1 distinct state generated at 2026-12-10 01:57:23.\nError: TLC threw an unexpected exception.\nThis was probably caused by an error in the spec or model.\nSee the User Output or TLC Console for clues to what happened.\nThe exception was a java.lang.RuntimeException\n: Attempted to select nonexistent field "tuple_b_missing" from the record\n[tag |-> "none", value |-> "none"]\nline 12, col 126 to line 12, col 145 of module exclusivity\n'

class GeneratedGuardDiagnosticLocations(unittest.TestCase):
    def test_recorded_reference_and_candidate_causal_blocks(self):
        target = permutation_row('permutation_multi_tuple_error')
        for text, field in ((RECORDED_MULTI_REFERENCE, 'tuple_a_missing'),
                            (RECORDED_MULTI_CANDIDATE, 'tuple_b_missing')):
            result = classify(target, 75, text, '')
            self.assertTrue(result['ok'], result)
            self.assertEqual(result['first_causal_field'], field)

    def test_named_single_guard_can_fail_in_the_shared_companion(self):
        text = RECORDED_MULTI_CANDIDATE.replace('tuple_b_missing', 'guard_missing')
        target = permutation_row('permutation_single_guard_error')
        self.assertTrue(classify(target, 75, text, '')['ok'])
        self.assertTrue(classify(target, 75, text.replace('module exclusivity', 'module model'), '')['ok'])

    def test_action_and_original_domain_errors_stay_model_only(self):
        text = RECORDED_MULTI_CANDIDATE.replace('tuple_b_missing', 'action_missing')
        self.assertFalse(classify(permutation_row('permutation_action_error'), 75, text, '')['ok'])
        for field in ('suffix_missing', 'lazy_missing', 'first_missing', 'domain_before_forced'):
            text = wrapped_error(field).replace('module model', 'module exclusivity')
            original = next(name for name, contract in driver.EXPECTED_CASES.items()
                            if contract == ('error', field, 'no'))
            target = {'name': original, 'expected_kind': 'error', 'expected_text': field, 'compare_graphs': 'no'}
            self.assertFalse(classify(target, 75, text, '')['ok'])

    def test_recorded_candidate_rejects_other_module_field_class_or_record(self):
        target = permutation_row('permutation_multi_tuple_error')
        for old, new in (('module exclusivity', 'module unrelated'),
                         ('tuple_b_missing', 'other_missing'),
                         ('java.lang.RuntimeException', 'java.lang.IllegalArgumentException'),
                         ('[tag |-> "none", value |-> "none"]', '[ok |-> 0]'),
                         ('line 12, col 126', 'line 0, col 126')):
            self.assertFalse(classify(target, 75, RECORDED_MULTI_CANDIDATE.replace(old, new), '')['ok'])

    def test_recorded_candidate_keeps_exit_init_and_resource_requirements(self):
        target = permutation_row('permutation_multi_tuple_error')
        for code in (0, 1, 11, 12):
            self.assertFalse(classify(target, code, RECORDED_MULTI_CANDIDATE, '')['ok'])
        self.assertFalse(classify(target, 75, RECORDED_MULTI_CANDIDATE.split('\n', 1)[1], '')['ok'])
        self.assertFalse(classify(target, 75, RECORDED_MULTI_CANDIDATE, 'OutOfMemoryError')['ok'])
        self.assertFalse(classify(target, 75, RECORDED_MULTI_CANDIDATE, '', timed_out=True)['ok'])
        self.assertFalse(classify(target, 75, RECORDED_MULTI_CANDIDATE, '', resource_pause=True)['ok'])

    def test_later_allowed_companion_cause_cannot_mask_an_earlier_wrong_cause(self):
        target = permutation_row('permutation_multi_tuple_error')
        earlier = RECORDED_MULTI_CANDIDATE.replace('tuple_b_missing', 'other_missing')
        self.assertFalse(classify(target, 75, earlier + RECORDED_MULTI_CANDIDATE, '')['ok'])




class ScalarMapControls(unittest.TestCase):
    @staticmethod
    def encoded(present, key, value):
        return scalar_graph([r'/\ seen_y_present = ' + ('TRUE' if present else 'FALSE'),
                             r'/\ seen_y_key = ' + ('TRUE' if key else 'FALSE'),
                             r'/\ seen_y_value = ' + str(value)])

    def test_complete_finite_map_encoding_is_injective(self):
        # Empty and all six Boolean->0..2 singletons have distinct full states.
        payloads = [(False, False, 0)] + [(True, k, v) for k in (False, True) for v in range(3)]
        graphs = [normalize(self.encoded(*payload)) for payload in payloads]
        self.assertEqual(len({json.dumps(graph, sort_keys=True) for graph in graphs}), 7)
        for i, left in enumerate(graphs):
            for j, right in enumerate(graphs):
                self.assertEqual(left == right, i == j)

    def test_only_named_erasure_control_requires_a_graph_difference(self):
        negative = {'name': 'scalar_map_erased_payload', 'expected_kind': 'pass', 'compare_graphs': 'different'}
        def proof(payloads):
            return {'states': [{'state_bindings': dict(zip(
                ('model_step_count', 'seen_y_present', 'seen_y_key', 'seen_y_value'), ('1', *payload)))}
                for payload in payloads]}
        empty = [('FALSE', 'FALSE', '0')]
        left = proof(empty + [('TRUE', key, value) for key in ('FALSE', 'TRUE') for value in ('0', '1', '2')])
        right = proof(empty)
        driver.require_graph_relation(negative, left, right)
        for a, b in ((left, left), (right, right)):
            with self.assertRaises(AssertionError): driver.require_graph_relation(negative, a, b)
        for bad in (negative | {'name': 'numeric_graph'}, negative | {'expected_kind': 'error'}):
            with self.assertRaises(AssertionError): driver.require_graph_relation(bad, left, right)
        positive = {'name': 'scalar_map_graph', 'expected_kind': 'pass', 'compare_graphs': 'yes'}
        with self.assertRaises(AssertionError): driver.require_graph_relation(positive, left, right)

    def test_exact_map_guard_and_partial_domain_diagnostics(self):
        for name, field in [('scalar_map_first_guard_error', 'map_first_missing'),
                            ('partial_map_key_suffix', 'map_key_missing'),
                            ('partial_map_value_suffix', 'map_value_missing'),
                            ('lazy_partial_map_value_suffix', 'lazy_map_missing')]:
            kind, expected, graphs = driver.EXPECTED_CASES[name]
            case = {'name': name, 'expected_kind': kind, 'expected_text': expected, 'compare_graphs': graphs}
            text = permutation_error(field) if name == 'scalar_map_first_guard_error' else wrapped_error(field)
            self.assertTrue(classify(case, 75, text, '')['ok'])
            self.assertFalse(classify(case, 0, text, '')['ok'])
            self.assertFalse(classify(case, 75, text.replace(field, 'wrong_first'), '')['ok'])
            self.assertFalse(classify(case, 75, text.replace('module model', 'module unrelated'), '')['ok'])
            self.assertFalse(classify(case, 75, wrapped_error('wrong_first') + text, '')['ok'])
            expected_in_companion = name == 'scalar_map_first_guard_error'
            self.assertEqual(classify(case, 75, text.replace('module model', 'module exclusivity'), '')['ok'], expected_in_companion)

    def test_empty_component_maps_require_actual_successor(self):
        for name in ('empty_map_keys_graph', 'empty_map_values_graph'):
            row = {'name': name, 'expected_kind': 'pass', 'compare_graphs': 'yes'}
            fields = [r'/\ seen_y_present = FALSE', r'/\ seen_y_key = FALSE', r'/\ seen_y_value = 0']
            initial = normalize(scalar_graph([r'/\ model_step_count = 0', *fields]))
            with self.assertRaises(AssertionError): driver.require_graph_relation(row, initial, initial)
            successor = normalize(scalar_graph([r'/\ model_step_count = 1', *fields]))
            driver.require_graph_relation(row, successor, successor)



class DeadBindingControls(unittest.TestCase):
    def test_exact_inventory_and_typed_outcomes(self):
        cases = driver.DEAD_BINDING_CASES
        self.assertEqual(len(cases), 10)
        self.assertEqual(set(cases), set(driver.DEAD_BINDING_PROOFS))
        self.assertEqual(sum(v[0] == 'pass' for v in cases.values()), 7)
        self.assertEqual(sum(v[0] == 'error' for v in cases.values()), 2)
        self.assertEqual(sum(v[0] == 'invariant' for v in cases.values()), 1)
        self.assertFalse(set(cases) & (set(driver.EXPECTED_CASES) | set(driver.PERMUTATION_CASES)))

    def test_domain_and_action_first_causes_have_distinct_exact_records(self):
        for name, constructor in [('dead_partial_domain_error', wrapped_error),
                                  ('dead_independent_action_error', permutation_error)]:
            kind, field, graphs = driver.DEAD_BINDING_CASES[name]
            case = {'name': name, 'expected_kind': kind, 'expected_text': field, 'compare_graphs': graphs}
            text = constructor(field)
            self.assertTrue(classify(case, 75, text, '')['ok'])
            for bad in (text.replace('module model', 'module exclusivity'),
                        text.replace(field, 'wrong_first'),
                        text.replace('java.lang.RuntimeException', 'java.lang.IllegalArgumentException'),
                        text.replace(INIT, ''), constructor('wrong_first') + text):
                self.assertFalse(classify(case, 75, bad, '')['ok'])
            for code in (0, 1, 11, 12, -9):
                self.assertFalse(classify(case, code, text, '')['ok'])
            for marker in ('OutOfMemoryError', 'Semantic errors:'):
                self.assertFalse(classify(case, 75, text, marker)['ok'])
            wrong_record = text.replace('[ok |-> 0]', NONE_RECORD) if name == 'dead_partial_domain_error' else text.replace(NONE_RECORD, '[ok |-> 0]')
            self.assertFalse(classify(case, 75, wrong_record, '')['ok'])

    def test_erasure_requires_the_full_live_payload_discriminator(self):
        def toy(values):
            return {'states': [{'state_bindings': {'model_step_count': '1', 'seen_x': x}} for x in values]}
        negative = {'name': 'dead_payload_erasure', 'expected_kind': 'pass', 'compare_graphs': 'different'}
        full, erased = toy(['0', '1', '2']), toy(['0'])
        driver.require_graph_relation(negative, full, erased)
        for left, right in [(full, full), (toy(['0', '1']), erased), (full, toy(['1']))]:
            with self.assertRaises(AssertionError): driver.require_graph_relation(negative, left, right)
        with self.assertRaises(AssertionError):
            driver.require_graph_relation({**negative, 'name': 'dead_all_graph'}, full, erased)

    def test_missing_dead_binding_suite_cannot_silently_run_subset(self):
        with tempfile.TemporaryDirectory() as root:
            with self.assertRaisesRegex(AssertionError, 'ten named'):
                driver.load_inventory(Path(root), 'dead-binding')

    def test_dead_binding_metadata_preserves_original_domain_and_scope(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            for filename, text in [('model.tla', 'model'), ('exclusivity.tla', 'optimized'),
                                   ('incoming-exclusivity.tla', 'original'), ('ci.cfg', 'INIT Init\nNEXT Next\n')]:
                (path / filename).write_text(text)
            decision = {'side': 'candidate', 'schema': 'GuardPrefixProbeMachine', 'reason': 'fixture',
                        'admission': 'optimized', 'admitted_transitions': {'PickZero': ['0..2', '0..2']},
                        'domain_recipes': {}, 'binding_orders': {'PickZero': ['x', 'y']},
                        'dead_bindings': {'PickZero': ['y']},
                        'evaluation_scope': 'complete labelled states, initial states and distinct successor relation; Checked definitions separately unchanged; no tuple multiplicity or runtime effect equivalence claim'}
            def check(value):
                (path / 'decision.json').write_text(json.dumps(value))
                return driver.inspect_side(path, 'candidate', 'dead_mixed_graph')
            check(decision)
            for changed in ({'dead_bindings': {'PickZero': ['x', 'y']}},
                            {'admission': 'fallback'}, {'binding_orders': {'PickZero': ['x']}},
                            {'evaluation_scope': 'every tuple unchanged'},
                            {'admitted_transitions': {'PickZero': ['0..2']}}):
                with self.assertRaises(AssertionError): check({**decision, **changed})


if __name__ == '__main__':
    unittest.main()
