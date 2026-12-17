import unittest
from types import SimpleNamespace as Row

from transfer import EDITOR, REVIEWER, verify


class TransferChecks(unittest.TestCase):
    def setUp(self):
        self.item = Row(id='w', title='task', status='completed',
                        evidence_refs=[{'id': 'finding1', 'kind': 'finding', 'summary': 'checked'}])
        self.order = Row(id='o', kind='transfer', state='closed', subject={'item': {'item_id': 'w'}},
                         decisions=[{'input': 'offer'}, {'input': 'accept', 'item_revision_before': 2,
                                    'item_revision_after': 4}, {'input': 'close'}],
                         closure={'outcome': 'completed', 'result': 'checked',
                                  'evidence': [{'kind': 'item', 'evidence_id': 'finding1'}]})
        self.events = [Row(item_id='w', kind='claimed', payload={'item': {'revision': rev,
                       'claim': {'owner': {'key': key}}}}) for rev, key in [(2, EDITOR), (4, REVIEWER)]]
        self.events[1].payload['transfer'] = {'order_id': 'o', 'from_owner': EDITOR, 'to_owner': REVIEWER}

    def check(self, answer='READBACK o checked'):
        verify(self.order, self.item, self.events, answer, 'task', 'checked')

    def test_correlated_transfer(self):
        self.check()

    def test_different_item(self):
        self.item.id = 'replacement'
        with self.assertRaises(ValueError):
            self.check()

    def test_offer_is_not_acceptance(self):
        self.order.decisions.pop(1)
        with self.assertRaises(ValueError):
            self.check()

    def test_acceptance_must_move_the_claim(self):
        self.order.decisions[1]['item_revision_after'] = 5
        with self.assertRaises(ValueError):
            self.check()

    def test_profile_is_not_the_recipient(self):
        profile_key = {'kind': 'agent', 'id': 'mob/note-transfer/agent/reviewer'}
        self.events[1].payload['item']['claim']['owner']['key'] = profile_key
        self.events[1].payload['transfer']['to_owner'] = profile_key
        with self.assertRaises(ValueError):
            self.check()

    def test_evidence_must_be_cited(self):
        self.order.closure['evidence'] = []
        with self.assertRaises(ValueError):
            self.check()

    def test_sender_must_report_result(self):
        with self.assertRaises(ValueError):
            self.check('Finished!')
