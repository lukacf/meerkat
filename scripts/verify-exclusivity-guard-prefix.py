#!/usr/bin/env python3
"""Check every exported guard-prefix control against the original state relation.

The Make lane generates fresh Rust exports through repo-cargo/nextest first.
The default suite runs twenty-seven guard-prefix reference/candidate pairs. The
guard-permutation suite runs its nine additional named pairs; dead-binding runs
ten additional named pairs. Full logs and DOT
are retained in a fresh output directory. It never builds or changes source.

Plain DOT writer contract: tlaplus1813307068bbc5759a441df820f3f548948d6b7a,
TLC jar pinned below (same as .github/actions/setup-tlc-ci). No dot,strict,
VIEW, ALIAS, SYMMETRY, or difftrace: complete escaped state values, initial
markers and directed relation are compared. Action labels are retained if
present; this is not a proof of arbitrary same-successor action identity.
"""
import argparse
import csv
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import shutil
import signal
import subprocess
import time

TLC_JAR_SHA256 = "c2fe4e56e43bde19f213b4a7e441d037297fda733e503579623e859b79348239"
SIDES = ("reference", "candidate")
EXECUTED = ("model.tla", "exclusivity.tla", "ci.cfg")
EXPECTED_CASES = {
    "numeric_graph": ("pass", "", "yes"),
    "ordered_partial_guard": ("pass", "", "yes"),
    "all_forced": ("pass", "", "yes"),
    "false_forced_membership": ("deadlock", "Deadlock reached", "yes"),
    "two_arms_graph": ("pass", "", "yes"),
    "shared_prefix_widening": ("invariant", "NoAmbiguousTransition", "no"),
    "ast_widening": ("invariant", "NoAmbiguousTransition", "no"),
    "false_guard_empty_suffix": ("pass", "", "yes"),
    "true_guard_empty_suffix": ("pass", "", "yes"),
    "false_guard_total_suffix": ("pass", "", "yes"),
    "true_guard_total_suffix": ("pass", "", "yes"),
    "false_guard_partial_suffix": ("error", "suffix_missing", "no"),
    "false_guard_lazy_partial_suffix": ("error", "lazy_missing", "no"),
    "empty_first_skips_partial_suffix": ("pass", "", "yes"),
    "partial_domain_error_order": ("error", "first_missing", "no"),
    "false_forced_membership_after_partial_domain": ("error", "domain_before_forced", "no"),
    "wrong_phase_skips_partial_domain": ("pass", "", "yes"),
    "quantified_fresh_local": ("pass", "", "yes"),
    "quantified_outer_domain": ("pass", "", "yes"),
    "scalar_map_graph": ("pass", "", "yes"),
    "scalar_map_erased_payload": ("pass", "", "different"),
    "empty_map_keys_graph": ("pass", "", "yes"),
    "empty_map_values_graph": ("pass", "", "yes"),
    "scalar_map_first_guard_error": ("error", "map_first_missing", "no"),
    "partial_map_key_suffix": ("error", "map_key_missing", "no"),
    "partial_map_value_suffix": ("error", "map_value_missing", "no"),
    "lazy_partial_map_value_suffix": ("error", "lazy_map_missing", "no"),
}


PERMUTATION_CASES = {
    "permutation_graph": ("pass", "", "yes"),
    "permutation_stable_tie": ("pass", "", "yes"),
    "permutation_helper_barrier": ("pass", "", "yes"),
    "permutation_two_arms": ("pass", "", "yes"),
    "permutation_single_guard_error": ("error", "guard_missing", "no"),
    "permutation_action_error": ("error", "action_missing", "no"),
    "permutation_multi_tuple_error": ("multi-error", "tuple_a_missing,tuple_b_missing", "no"),
    "permutation_shared_widening": ("invariant", "NoAmbiguousTransition", "no"),
    "permutation_ast_widening": ("invariant", "NoAmbiguousTransition", "no"),
}
DEAD_BINDING_CASES = {
    "dead_all_graph": ("pass", "", "yes"),
    "dead_mixed_graph": ("pass", "", "yes"),
    "dead_guard_graph": ("pass", "", "yes"),
    "dead_overlap_invariant": ("invariant", "NoAmbiguousTransition", "no"),
    "dead_helper_refusal": ("pass", "", "yes"),
    "dead_quantifier_refusal": ("pass", "", "yes"),
    "dead_empty_domain": ("pass", "", "yes"),
    "dead_partial_domain_error": ("error", "dead_domain_missing", "no"),
    "dead_independent_action_error": ("error", "dead_body_missing", "no"),
    "dead_payload_erasure": ("pass", "", "different"),
}
DEAD_BINDING_PROOFS = {
    "dead_all_graph": {"PickZero": ["x", "y"]},
    "dead_mixed_graph": {"PickZero": ["y"]},
    "dead_guard_graph": {"PickZero": ["y"]},
    "dead_overlap_invariant": {"PickZero": ["y"], "Sibling": ["y"]},
    "dead_helper_refusal": {}, "dead_quantifier_refusal": {},
    "dead_empty_domain": {}, "dead_partial_domain_error": {},
    "dead_independent_action_error": {"PickZero": ["x", "y"]},
    "dead_payload_erasure": {"PickZero": ["y"]},
}
SUITES = {"guard-prefix": EXPECTED_CASES, "guard-permutation": PERMUTATION_CASES,
          "dead-binding": DEAD_BINDING_CASES}

class DotError(ValueError):
    pass


def tokens(text):
    result = []
    i = 0
    while i < len(text):
        if text[i].isspace():
            i += 1
        elif text.startswith('//', i):
            end = text.find('\n', i); i = len(text) if end < 0 else end + 1
        elif text.startswith('/*', i):
            end = text.find('*/', i + 2)
            if end < 0: raise DotError('unterminated comment')
            i = end + 2
        elif text.startswith('->', i):
            result.append(('symbol', '->')); i += 2
        elif text[i] in '{}[]=,;':
            result.append(('symbol', text[i])); i += 1
        elif text[i] == '"':
            begin = i; i += 1
            while i < len(text):
                if text[i] == '\\':
                    if i + 1 >= len(text): raise DotError('unterminated escape')
                    i += 2
                elif text[i] == '"':
                    result.append(('quoted', text[begin + 1:i])); i += 1; break
                else: i += 1
            else: raise DotError('unterminated quoted label')
        else:
            match = re.match(r'(?:[A-Za-z_][A-Za-z_0-9]*|-?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))', text[i:])
            if not match: raise DotError('unsupported DOT token at offset ' + str(i))
            value = match.group(); result.append(('id', value)); i += len(value)
    return result


def canonical_state_label(label):
    """Order complete top-level scalar bindings; retain every literal value.

    This is deliberately not a general TLA value parser. These finite fixtures
    use Boolean, integer and quoted-string state values. Nested/multiline values
    or unknown syntax fail closed instead of being split, sorted or projected.
    Raw DOT remains the primary retained output.
    """
    def escape(text):
        return text.replace('\\', '\\\\').replace('"', '\\"').replace('\n', '\\n')

    try:
        text = json.loads('"' + label + '"')
    except (ValueError, TypeError) as error:
        raise DotError('unsupported state-label escaping') from error
    if escape(text) != label:
        raise DotError('noncanonical state-label escaping')
    lines = text.split('\n')
    scalar = r'(?:TRUE|FALSE|-?(?:0|[1-9][0-9]*)|"(?:[^"\\\r\n]|\\["\\ntfr])*")'
    bindings = {}
    for line in lines:
        if line.startswith('/\\ '):
            line = line[3:]
        elif len(lines) != 1:
            raise DotError('multiline state must contain only complete top-level bindings')
        match = re.fullmatch(r'([A-Za-z_][A-Za-z_0-9]*) = (' + scalar + ')', line)
        if not match:
            raise DotError('unsupported or malformed scalar state binding')
        name, value = match.groups()
        if name in bindings:
            raise DotError('duplicate state field ' + name)
        bindings[name] = value
    canonical = '\n'.join('/\\ ' + name + ' = ' + bindings[name] for name in sorted(bindings))
    return escape(canonical), dict(sorted(bindings.items()))


class Parser:
    def __init__(self, text):
        self.ts = tokens(text); self.pos = 0
        self.nodes = {}; self.edges = []; self.rank_refs = []

    def peek(self):
        return self.ts[self.pos] if self.pos < len(self.ts) else ('eof', '')

    def take(self, expected=None):
        token = self.peek()
        if token[0] == 'eof' or (expected is not None and token[1] != expected):
            raise DotError('expected ' + repr(expected) + ', got ' + repr(token))
        self.pos += 1; return token

    def value(self):
        token = self.take()
        if token[0] not in ('id', 'quoted'): raise DotError('expected identifier/string')
        return token[1]

    def attrs(self):
        result = {}
        self.take('[')
        while self.peek()[1] != ']':
            key = self.value(); self.take('='); value = self.take()
            if value[0] not in ('id', 'quoted'): raise DotError('invalid attribute value')
            if key in result: raise DotError('duplicate attribute ' + key)
            result[key] = value[1]
            if self.peek()[1] in (',', ';'): self.take()
        self.take(']'); return result

    def block(self, rank_only=False):
        self.take('{')
        while self.peek()[1] != '}':
            if self.peek()[0] == 'eof': raise DotError('truncated DOT block')
            if self.peek()[1] == ';': self.take(); continue
            if self.peek()[1] == '{':
                self.block(rank_only=True); continue
            first = self.value()
            if first == 'subgraph':
                if self.value() != 'cluster_graph': raise DotError('unsupported subgraph')
                self.block(); continue
            if self.peek()[1] == '=':
                self.take('='); value = self.value()
                allowed = {'nodesep': '0.35', 'color': 'white', 'rank': 'same'}
                if first not in allowed or value != allowed[first]:
                    raise DotError('unsupported graph/layout assignment ' + first)
                if first == 'rank' and not rank_only: raise DotError('rank outside rank block')
            elif first in ('node', 'edge', 'graph') and self.peek()[1] == '[':
                attrs = self.attrs()
                if first != 'node' or attrs != {'shape': 'box', 'style': 'rounded'}:
                    raise DotError('unsupported graph default attributes')
            elif self.peek()[1] == '->':
                if rank_only: raise DotError('edge in rank-only block')
                self.take('->'); target = self.value()
                attrs = self.attrs() if self.peek()[1] == '[' else {}
                # Plain TLC DOT can mark visualization stuttering; preserving
                # its full attributes avoids silently turning it into an edge
                # with a different meaning. No action metadata is dropped.
                if set(attrs) - {'label', 'style', 'color', 'fontcolor'}:
                    raise DotError('unsupported edge attributes')
                self.edges.append((first, target, attrs))
            elif self.peek()[1] == '[':
                if rank_only: raise DotError('node declaration in rank-only block')
                attrs = self.attrs()
                if 'label' not in attrs or set(attrs) - {'label', 'tooltip', 'style', 'fillcolor'}:
                    raise DotError('missing state label or unsupported node attributes')
                if 'tooltip' in attrs and attrs['tooltip'] != attrs['label']:
                    raise DotError('state label differs from full-state tooltip: projection/diff unsupported')
                if first in self.nodes: raise DotError('duplicate state node identifier')
                if attrs.get('style') not in (None, 'filled'): raise DotError('unsupported node style')
                if attrs.get('fillcolor') not in (None, 'lightyellow'): raise DotError('unsupported node fill color')
                self.nodes[first] = attrs
            elif rank_only:
                self.rank_refs.append(first)
            else:
                raise DotError('unsupported bare DOT statement ' + first)
            if self.peek()[1] == ';': self.take(';')
        self.take('}')

    def parse(self):
        if self.peek()[1] == 'strict': self.take('strict')
        self.take('digraph'); self.take('DiskGraph'); self.block()
        if self.peek()[0] != 'eof': raise DotError('trailing content after graph')
        if not self.nodes: raise DotError('empty graph is not a qualifying state graph')
        if any(node not in self.nodes for node in self.rank_refs): raise DotError('unknown ranked state')
        bindings = {}
        for node, attrs in self.nodes.items():
            label, fields = canonical_state_label(attrs['label'])
            attrs['label'] = label
            if 'tooltip' in attrs:
                attrs['tooltip'] = label
            bindings[node] = fields
        labels = [attrs['label'] for attrs in self.nodes.values()]
        if len(set(labels)) != len(labels): raise DotError('duplicate state values: cannot safely identify states')
        states = []
        for node, attrs in self.nodes.items():
            states.append({'state_label_escaped': attrs['label'],
                           'state_bindings': bindings[node],
                           'initial': attrs.get('style') == 'filled' and 'fillcolor' not in attrs,
                           'attributes': attrs})
        if not any(row['initial'] for row in states): raise DotError('no initial marker')
        edges = []
        for source, target, attrs in self.edges:
            if source not in self.nodes or target not in self.nodes: raise DotError('edge references undeclared state')
            edges.append({'source': self.nodes[source]['label'], 'target': self.nodes[target]['label'], 'attributes': attrs})
        # Duplicate identical edges are collapsed as a relation, not counted as
        # separate action invocations. Distinct edge labels remain distinct.
        unique = {json.dumps(row, sort_keys=True): row for row in edges}
        return {'format': 'tlc-plain-dot-state-relation-v2',
                'relation': 'unlabeled (s,s-prime); emitted edge attributes retained if present',
                'state_label_policy': 'complete scalar bindings ordered by field name; exact literal values retained; unsupported values refused',
                'states': sorted(states, key=lambda row: row['state_label_escaped']),
                'edges': [unique[key] for key in sorted(unique)],
                'counts': {'states': len(states), 'edges': len(unique)}}


def normalize(text):
    return Parser(text).parse()


def compare(reference, candidate):
    left = normalize(reference); right = normalize(candidate)
    return {'equal': left == right, 'reference': left, 'candidate': right}



def require_graph_relation(row, left, right):
    if row['compare_graphs'] == 'different':
        assert row['name'] in ('scalar_map_erased_payload', 'dead_payload_erasure') and row['expected_kind'] == 'pass', 'unnamed graph mismatch waiver'
        assert left != right, 'named payload erasure mutant failed to change the state relation'
    else:
        assert left == right, 'state relation differs: ' + row['name']
    if row['name'] in ('dead_mixed_graph', 'dead_payload_erasure'):
        def live_values(graph):
            return {state['state_bindings']['seen_x'] for state in graph['states']
                    if state['state_bindings'].get('model_step_count') == '1'}
        assert live_values(left) == {'0', '1', '2'}, 'reference lost live x payload values'
        assert live_values(right) == ({'0'} if row['name'] == 'dead_payload_erasure' else {'0', '1', '2'}), 'candidate live x payload coverage differs'
    def payloads(graph):
        return {(state['state_bindings']['seen_y_present'], state['state_bindings']['seen_y_key'],
                 state['state_bindings']['seen_y_value']) for state in graph['states']
                if state['state_bindings'].get('model_step_count') == '1'}
    empty = {('FALSE', 'FALSE', '0')}
    if row['name'] in ('scalar_map_graph', 'scalar_map_erased_payload'):
        complete = empty | {('TRUE', key, value) for key in ('FALSE', 'TRUE') for value in ('0', '1', '2')}
        assert payloads(left) == complete, 'reference did not retain all seven finite maps'
        assert payloads(right) == (empty if row['name'] == 'scalar_map_erased_payload' else complete), 'candidate map payload coverage differs'
    if row['name'] in ('empty_map_keys_graph', 'empty_map_values_graph'):
        # A map with empty K or V is a singleton domain, not an empty domain.
        for graph in (left, right):
            assert payloads(graph) == empty, 'empty function was not explored exactly'


def utc(): return datetime.datetime.now(datetime.timezone.utc).isoformat()

def sha(path): return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def save(path, value):
    with Path(path).open('x') as stream:
        stream.write(json.dumps(value, indent=2) + '\n'); stream.flush(); os.fsync(stream.fileno())

def check_config_text(text, companion=None, incoming=None):
    # INIT/NEXT operator aliases are allowed. TLC's display/fingerprint
    # projections are forbidden; labels must be complete original states.
    text = re.sub(r'\(\*.*?\*\)', '', text, flags=re.S)
    text = re.sub(r'\\\*[^\n]*', '', text)
    assert not re.search(r'(?m)^\s*(ALIAS|VIEW|SYMMETRY)\b', text), 'state projection is forbidden'
    specs = re.findall(r'(?m)^\s*SPECIFICATION\s+(\w+)\s*$', text)
    init = re.findall(r'(?m)^\s*INIT\s+(\w+)\s*$', text)
    nxt = re.findall(r'(?m)^\s*NEXT\s+(\w+)\s*$', text)
    if specs:
        assert specs == ['ExclusivitySpec'] and not init and not nxt, 'mixed or unsupported specification'
        expected = r'ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars'
        assert companion is not None and incoming is not None, 'both companion bodies required'
        for model in (companion, incoming):
            lines = [line.strip() for line in model.splitlines() if re.match(r'^\s*ExclusivitySpec\s*==', line)]
            assert lines == [expected], 'wrong or missing canonical specification body'
    else:
        assert len(init) == len(nxt) == 1, 'one INIT/NEXT pair required'

def classify(row, code, stdout, stderr, timed_out=False, resource_pause=False):
    combined = stdout + '\n' + stderr
    errors = []
    first_causal_field = None
    if timed_out or resource_pause or code < 0: return {'ok': False, 'reason': 'incomplete/interrupted', 'exit_code': code}
    for forbidden in ('OutOfMemoryError', 'Java ran out of memory', 'Java heap space', 'StackOverflowError',
                      'Fatal errors while parsing', 'Parsing or semantic analysis failed', 'Semantic errors:',
                      'Cannot find source file', 'Could not find or load main class', 'UnsupportedClassVersionError'):
        if forbidden in combined: errors.append('setup/resource failure: ' + forbidden)
    # TLC diagnostics use one stdout channel; stderr remains raw and is
    # checked for setup/resource failures. The informational trace heading
    # is not itself a second failure diagnostic.
    diagnostic_lines = [line.strip() for line in stdout.splitlines()
                        if line.startswith('Error:') and line.strip() != 'Error: The behavior up to this point is:']
    first = diagnostic_lines[0] if diagnostic_lines else ''
    kind = row['expected_kind']; expected = row['expected_text']
    if kind == 'pass':
        if code != 0 or 'Model checking completed. No error has been found.' not in combined or diagnostic_lines:
            errors.append('expected completed successful search')
        if not re.search(r'0 states left on queue', combined): errors.append('completed queue evidence missing')
        if expected and expected not in combined: errors.append('expected success text missing')
    elif kind == 'invariant':
        target = 'Error: Invariant ' + expected + ' is violated.'
        if code != 12 or first != target: errors.append('wrong invariant/exit/first diagnostic')
    elif kind == 'deadlock':
        if row.get('name') != 'false_forced_membership' or expected != 'Deadlock reached':
            errors.append('deadlock is permitted only for the named false-forced fixture')
        if code != 11 or diagnostic_lines != ['Error: Deadlock reached.']:
            errors.append('wrong deadlock exit or diagnostic')
        initial = re.search(r'Finished computing initial states: 1 distinct state generated', stdout)
        if not initial or (first and initial.start() > stdout.index(first)):
            errors.append('deadlock lacks the expected successful singleton Init')
        if not re.search(r'(?m)^1 states generated, 1 distinct states found, 0 states left on queue\.$', stdout):
            errors.append('deadlock followed state generation/progress')
        if 'The depth of the complete state graph search is 1.' not in stdout:
            errors.append('deadlock was not at initial depth')
    elif kind in ('error', 'multi-error'):
        # Original four controls select from [ok |-> 0]. New permutation
        # controls select from the exact generated None record. Keep these
        # contracts separate and match only the first complete causal block.
        contract = EXPECTED_CASES.get(row.get('name'))
        permutation_contract = PERMUTATION_CASES.get(row.get('name'))
        dead_contract = DEAD_BINDING_CASES.get(row.get('name'))
        dead_error = kind == 'error' and dead_contract == ('error', expected, 'no')
        dead_domain_error = dead_error and row.get('name') == 'dead_partial_domain_error'
        map_guard_error = row.get('name') == 'scalar_map_first_guard_error' and contract == (kind, expected, 'no')
        original_error = kind == 'error' and contract == ('error', expected, 'no') and not map_guard_error
        permutation_error = permutation_contract == (kind, expected, 'no') and kind in ('error', 'multi-error')
        if not original_error and not permutation_error and not map_guard_error and not dead_error:
            errors.append('runtime error is permitted only for a named partial-field fixture')
        if kind == 'multi-error' and row.get('name') != 'permutation_multi_tuple_error':
            errors.append('multiple first causes are permitted only for the named multi-invalid-tuple fixture')
        allowed_fields = expected.split(',') if permutation_error else [expected]
        records = ('[ok |-> 0]',) if original_error or dead_domain_error else (
            '[tag |-> "none", value |-> "none"]',
            '[value |-> "none", tag |-> "none"]',
        )
        blocks = re.findall(r'(?ms)^Error:.*?(?=^Error:|\Z)', stdout)
        causal = blocks[0].strip() if blocks else ''
        prefix = (
            'Error: TLC threw an unexpected exception.\n'
            'This was probably caused by an error in the spec or model.\n'
            'See the User Output or TLC Console for clues to what happened.\n'
            'The exception was a java.lang.RuntimeException\n'
        )
        # These named guard defects may be evaluated by a shared GuardPrefix
        # in the bound generated companion. Action/update and original domain
        # defects must still originate in model; no arbitrary module is allowed.
        guard_location = map_guard_error or (permutation_error and row.get('name') in (
            'permutation_single_guard_error', 'permutation_multi_tuple_error'))
        module = r'(?:model|exclusivity)' if guard_location else 'model'
        location = (r'line [1-9][0-9]*, col [1-9][0-9]* to line [1-9][0-9]*, col [1-9][0-9]* of module '
                    + module)
        for field in allowed_fields:
            for record in records:
                payload = ': Attempted to select nonexistent field "' + field + '" from the record\n' + record + '\n'
                if re.fullmatch(re.escape(prefix + payload) + location, causal):
                    first_causal_field = field
        if code != 75 or first_causal_field is None:
            errors.append('wrong runtime exit/class/first causal missing-field diagnostic')
        initial = re.search(r'(?m)^Finished computing initial states: 1 distinct state generated(?:\.| at [^\n]+\.)$', stdout)
        if not initial or not first or initial.start() > stdout.index(first):
            errors.append('runtime error lacks successful singleton Init before Next evaluation')
    else:
        errors.append('unknown expected outcome kind')
    return {'ok': not errors, 'exit_code': code, 'expected_kind': kind, 'first_diagnostic': first,
            'first_causal_field': first_causal_field, 'errors': errors}


def validate_deadlock_graph(row, graph):
    """Only the deliberately excluded forced action may stop at exact Init."""
    assert row['name'] == 'false_forced_membership' and row['expected_kind'] == 'deadlock'
    assert graph['counts'] == {'states': 1, 'edges': 0} and graph['edges'] == []
    assert len(graph['states']) == 1 and graph['states'][0]['initial'] is True
    expected = {r'/\\ phase = \"Active\"', r'/\\ model_step_count = 0',
                r'/\\ ambiguous_transition = FALSE', r'/\\ seen_x = FALSE', r'/\\ seen_y = 0'}
    fields = graph['states'][0]['state_label_escaped'].split(r'\n')
    assert len(fields) == len(expected) and set(fields) == expected, 'deadlock initial state differs'


def input_names(directory):
    names = (*EXECUTED, 'incoming-exclusivity.tla', 'decision.json')
    if (directory / 'pristine-optimized-exclusivity.tla').exists():
        names += ('pristine-optimized-exclusivity.tla',)
    return names


def inspect_side(directory, side, case_name=None):
    names = input_names(directory)
    assert {p.name for p in directory.iterdir()} == set(names), 'unexpected or missing side input'
    assert all((directory / n).is_file() and not (directory / n).is_symlink() for n in names)
    decision = json.loads((directory / 'decision.json').read_text())
    assert decision['side'] == side and decision['schema'] == 'GuardPrefixProbeMachine'
    assert isinstance(decision['reason'], str) and decision['reason']
    assert isinstance(decision['admitted_transitions'], dict)
    assert isinstance(decision['domain_recipes'], dict)
    if (case_name or directory.parent.name) in PERMUTATION_CASES:
        if side == 'candidate':
            assert decision['admission'] == 'optimized', 'permutation candidate unexpectedly fell back'
        orders = decision['binding_orders']
        assert isinstance(orders, dict) and orders, 'permutation binding order missing'
        assert set(orders) == set(decision['admitted_transitions']), 'binding/domain arm inventory differs'
        for arm, order in orders.items():
            assert isinstance(order, list) and order and all(isinstance(name, str) and name for name in order)
            assert len(order) == len(set(order)), 'duplicate binding in permutation'
            domains = decision['admitted_transitions'][arm]
            assert isinstance(domains, list) and len(order) == len(domains), 'binding/domain arity differs'
            assert all(isinstance(domain, str) and domain for domain in domains)
        # This validates metadata shape only. Native controls pin original
        # argument positions and the actual rendered nonidentity order.
    name = case_name or directory.parent.name
    if name in DEAD_BINDING_CASES:
        assert decision.get('dead_bindings') == DEAD_BINDING_PROOFS[name], 'dead-binding proof changed'
        assert isinstance(decision.get('binding_orders'), dict), 'binding order proof missing'
        assert decision.get('evaluation_scope') == 'complete labelled states, initial states and distinct successor relation; Checked definitions separately unchanged; no tuple multiplicity or runtime effect equivalence claim', 'dead-binding scope changed'
        if side == 'candidate' and DEAD_BINDING_PROOFS[name]:
            assert decision['admission'] == 'optimized', 'dead-binding candidate unexpectedly fell back'
        for arm, dead in decision['dead_bindings'].items():
            order = decision['binding_orders'].get(arm)
            assert isinstance(order, list) and len(order) == len(set(order)), 'invalid full binding order'
            assert set(dead) <= set(order), 'dead binding absent from quantifier order'
            assert len(decision['admitted_transitions'].get(arm, [])) == len(order), 'original domain arity changed'
    if side == 'reference':
        assert decision['admission'] == 'original_reference'
        assert (directory / 'exclusivity.tla').read_bytes() == (directory / 'incoming-exclusivity.tla').read_bytes()
    else:
        assert decision['admission'] in ('optimized', 'fallback')
        if decision['admission'] == 'fallback':
            assert (directory / 'exclusivity.tla').read_bytes() == (directory / 'incoming-exclusivity.tla').read_bytes()
    mutant = 'post_generation_mutation' in decision
    assert mutant == ('pristine-optimized-exclusivity.tla' in names)
    if mutant:
        assert side == 'candidate' and (case_name or directory.parent.name) in ('shared_prefix_widening', 'permutation_shared_widening', 'scalar_map_erased_payload', 'dead_payload_erasure')
        assert decision['admission'] == 'optimized' and decision['post_generation_mutation']
    check_config_text((directory / 'ci.cfg').read_text(),
                      (directory / 'exclusivity.tla').read_text(),
                      (directory / 'incoming-exclusivity.tla').read_text())
    return decision


def load_inventory(root, suite='guard-prefix'):
    expected_cases = SUITES[suite]
    paths = sorted(root.glob('*/control.tsv'))
    assert {p.parent.name for p in paths} == set(expected_cases), ({'guard-prefix': 'twenty-seven named controls required', 'guard-permutation': 'nine named permutation controls required', 'dead-binding': 'ten named dead-binding controls required'}[suite])
    assert {p.name for p in root.iterdir()} <= set(expected_cases) | {'canonical-meerkat'}, 'unexpected export entry'
    rows = []
    for path in paths:
        assert not path.is_symlink()
        lines = path.read_text().splitlines()
        assert len(lines) == 1, 'one metadata row per case required'
        values = next(csv.reader(lines, delimiter='\t', quoting=csv.QUOTE_NONE))
        assert len(values) == 4 and values[0] == path.parent.name
        assert tuple(values[1:]) == expected_cases[values[0]], 'control expectation changed'
        assert {p.name for p in path.parent.iterdir()} == {'control.tsv', *SIDES}
        for side in SIDES:
            assert not (path.parent / side).is_symlink()
            inspect_side(path.parent / side, side)
        for name in ('model.tla', 'ci.cfg'):
            assert (path.parent / 'reference' / name).read_bytes() == (path.parent / 'candidate' / name).read_bytes(), 'model/config changed across pair'
        rows.append(dict(zip(('name', 'expected_kind', 'expected_text', 'compare_graphs'), values)))
    return rows


def hashes(root):
    result = {}
    for path in sorted(root.rglob('*')):
        assert not path.is_symlink(), 'input symlinks are not supported'
        if path.is_file():
            result[str(path.relative_to(root))] = sha(path)
    return result


def frozen(root, expected, tools):
    assert hashes(root) == expected, 'export changed during verification'
    for path, digest in tools.items():
        assert sha(path) == digest, 'TLC tool changed during verification'


def execute_side(args, root, exports_hashes, tools, row, side, output):
    frozen(root, exports_hashes, tools)
    original = root / row['name'] / side
    directory = output / row['name'] / side
    directory.mkdir(parents=True, exist_ok=False)
    inputs = directory / 'inputs'; inputs.mkdir()
    for name in input_names(original):
        with (inputs / name).open('xb') as stream:
            stream.write((original / name).read_bytes()); stream.flush(); os.fsync(stream.fileno())
    decision = inspect_side(inputs, side, row['name'])
    scratch = args.scratch / row['name'] / side
    scratch.mkdir(parents=True, mode=0o700, exist_ok=False)
    for name in ('tmp', 'states'):
        (scratch / name).mkdir(mode=0o700)
    (directory / 'te').mkdir()
    command = [str(args.java), '-jar', str(args.jar), '-workers', str(args.workers),
        '-metadir', str(scratch / 'states'), '-dump', 'dot', str(directory / 'graph.dot'),
        '-teSpecOutDir', str(directory / 'te'), '-config', str(inputs / 'ci.cfg'),
        str(inputs / 'exclusivity.tla')]
    env = {k: os.environ[k] for k in ('HOME', 'USER', 'LANG', 'PATH', 'SYSTEMROOT') if k in os.environ}
    env.update({'JAVA_TOOL_OPTIONS': f'-Xmx{args.heap_mib}m -Xss256m -XX:+UseParallelGC -XX:ActiveProcessorCount={args.workers}',
        'JDK_JAVA_OPTIONS': '-Xss256m -Djava.io.tmpdir=' + str(scratch / 'tmp'),
        'TMPDIR': str(scratch / 'tmp')})
    input_hashes = hashes(inputs)
    save(directory / 'BEFORE-JVM.json', {'utc': utc(), 'case': row, 'side': side,
        'command': command, 'cwd': str(inputs), 'environment': env, 'tool_hashes': tools,
        'input_hashes': input_hashes, 'decision': decision,
        'admission_binding': {'model_sha256': input_hashes['model.tla'],
            'config_sha256': input_hashes['ci.cfg'],
            'incoming_companion_sha256': input_hashes['incoming-exclusivity.tla'],
            'executed_companion_sha256': input_hashes['exclusivity.tla'],
            'decision_sha256': input_hashes['decision.json'],
            'pristine_optimized_sha256': input_hashes.get('pristine-optimized-exclusivity.tla')},
        'cap_seconds': args.run_cap_secs})
    frozen(root, exports_hashes, tools)
    started = time.monotonic(); timed_out = False; child = None; terminal_at = None
    selector = selectors.DefaultSelector(); streams = {}; eof = {}
    try:
        print(f"TLC {row['name']}/{side}", flush=True)
        child = subprocess.Popen(command, cwd=inputs, env=env, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, start_new_session=True)
        save(directory / 'PROCESS.json', {'utc': utc(), 'pid': child.pid, 'pgrp': child.pid})
        for name, pipe in [('stdout', child.stdout), ('stderr', child.stderr)]:
            os.set_blocking(pipe.fileno(), False)
            selector.register(pipe, selectors.EVENT_READ, name)
            streams[name] = (directory / (name + '.log')).open('xb')
        while child.poll() is None or selector.get_map():
            if child.poll() is None and time.monotonic() - started > args.run_cap_secs:
                timed_out = True; os.killpg(child.pid, signal.SIGKILL)
            if child.poll() is not None:
                terminal_at = terminal_at or time.monotonic()
                assert time.monotonic() - terminal_at < 10, 'collector EOF did not drain'
            for key, _ in selector.select(0.1):
                name = key.data; chunk = os.read(key.fileobj.fileno(), 65536)
                if chunk:
                    streams[name].write(chunk); streams[name].flush()
                else:
                    selector.unregister(key.fileobj); key.fileobj.close()
                    streams[name].flush(); os.fsync(streams[name].fileno()); streams[name].close()
                    eof[name] = {'utc': utc(), 'bytes': (directory / (name + '.log')).stat().st_size,
                                 'sha256': sha(directory / (name + '.log'))}
                    save(directory / (name + '-EOF.json'), eof[name])
        code = child.wait()
    except BaseException as error:
        if child and child.poll() is None:
            os.killpg(child.pid, signal.SIGKILL); child.wait()
        save(directory / 'EXECUTION-ERROR.json', {'utc': utc(), 'error': repr(error),
            'actual_exit_code': child.returncode if child else None, 'incomplete': True})
        raise
    finally:
        selector.close()
        for stream in streams.values():
            if not stream.closed:
                stream.close()
    result = classify(row, code, (directory / 'stdout.log').read_text(errors='replace'),
                      (directory / 'stderr.log').read_text(errors='replace'), timed_out)
    result.update({'utc': utc(), 'seconds': time.monotonic() - started,
                   'timed_out': timed_out, 'eof': eof, 'inputs_after': hashes(inputs)})
    assert result['inputs_after'] == input_hashes, 'executed inputs changed'
    dot = directory / 'graph.dot'
    result['dot'] = {'sha256': sha(dot), 'bytes': dot.stat().st_size} if dot.exists() else None
    if result['ok'] and not dot.exists():
        result['ok'] = False; result.setdefault('errors', []).append('DOT dump missing')
    if result['ok'] and (row['compare_graphs'] in ('yes', 'different') or row['expected_kind'] == 'deadlock'):
        try:
            graph = normalize(dot.read_text())
            if row['expected_kind'] == 'deadlock':
                validate_deadlock_graph(row, graph)
            save(directory / 'NORMALIZED-GRAPH.json', graph)
            result['graph_sha256'] = sha(directory / 'NORMALIZED-GRAPH.json')
        except (AssertionError, DotError) as error:
            result['ok'] = False; result.setdefault('errors', []).append(str(error))
    save(directory / 'RESULT.json', result)
    frozen(root, exports_hashes, tools)
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--suite', choices=tuple(SUITES), default='guard-prefix')
    parser.add_argument('--exports', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--scratch', type=Path, help='fresh state/TMP root; defaults to OUTPUT/scratch')
    parser.add_argument('--jar', type=Path, default=Path.home() / '.local/lib/tla2tools.jar')
    parser.add_argument('--java', type=Path, default=Path(shutil.which('java') or 'java'))
    parser.add_argument('--workers', type=int, default=2)
    parser.add_argument('--heap-mib', type=int, default=2048)
    parser.add_argument('--run-cap-secs', type=int, default=180)
    args = parser.parse_args(argv)
    assert min(args.workers, args.heap_mib, args.run_cap_secs) > 0
    root, output = args.exports.resolve(), args.output.resolve()
    args.scratch = (args.scratch or output / 'scratch').resolve()
    args.java, args.jar = args.java.resolve(), args.jar.resolve()
    assert root.is_dir() and not output.exists() and not output.is_relative_to(root)
    assert not args.scratch.exists() and not args.scratch.is_relative_to(root)
    assert args.scratch != output and not output.is_relative_to(args.scratch)
    try:
        actual_jar_sha256 = sha(args.jar)
    except OSError as error:
        parser.error(f"cannot read TLC jar {args.jar}: {error}; select the pinned jar with --jar")
    if actual_jar_sha256 != TLC_JAR_SHA256:
        parser.error(f"TLC jar pin mismatch at {args.jar}: expected {TLC_JAR_SHA256}, "
                     f"got {actual_jar_sha256}; select the pinned jar with --jar")
    rows = load_inventory(root, args.suite)
    expected_pairs = len(SUITES[args.suite])
    expected_jvms = 2 * expected_pairs
    exports_hashes = hashes(root)
    tools = {str(args.jar): TLC_JAR_SHA256, str(args.java): sha(args.java)}
    output.mkdir(parents=True)
    args.scratch.mkdir(parents=True, mode=0o700)
    source = {'driver_sha256': sha(Path(__file__)), 'exports': str(root),
              'scratch': str(args.scratch),
              'export_hashes': exports_hashes, 'tools': tools,
              'suite': args.suite, 'expected_pairs': expected_pairs,
              'scope': 'complete selected exported suite; other suites and original twelve controls are separate'}
    save(output / 'INPUT-MANIFEST.json', source)
    results = []; ok = False
    try:
        for row in rows:
            pair = {}
            for side in SIDES:
                pair[side] = execute_side(args, root, exports_hashes, tools, row, side, output)
                results.append({'case': row['name'], 'side': side, 'ok': pair[side]['ok']})
                assert pair[side]['ok'], f"unexpected TLC outcome: {row['name']}/{side}"
            if row['compare_graphs'] in ('yes', 'different') or row['expected_kind'] == 'deadlock':
                left = json.loads((output / row['name'] / 'reference/NORMALIZED-GRAPH.json').read_text())
                right = json.loads((output / row['name'] / 'candidate/NORMALIZED-GRAPH.json').read_text())
                save(output / row['name'] / 'COMPARISON.json', {'equal': left == right,
                    'reference_counts': left['counts'], 'candidate_counts': right['counts']})
                require_graph_relation(row, left, right)
        ok = len(results) == expected_jvms
    finally:
        save(output / 'SUMMARY.json', {'utc': utc(), 'ok': ok, 'suite': args.suite, 'expected_pairs': expected_pairs,
            'expected_jvms': expected_jvms, 'completed_jvms': len(results),
            'attempted_jvms': sum((output / row['name'] / side / 'PROCESS.json').exists()
                                  for row in rows for side in SIDES), 'results': results,
            'not_run': [{'case': row['name'], 'side': side} for row in rows for side in SIDES
                        if not (output / row['name'] / side / 'PROCESS.json').exists()],
            'scope': 'finite exported state relations and intended diagnostics; no full Deep/Ci claim'})
    print(f'{args.suite} controls: {len(results)}/{expected_jvms} JVM outcomes, {expected_pairs} pairs passed; {output}')
    return 0 if ok else 1


if __name__ == '__main__':
    raise SystemExit(main())
