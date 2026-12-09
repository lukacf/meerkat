"""The witness checker must reject a missing receipt or the old phase mismatch."""

import unittest
from audit_admission_trace import admission_aliases, admission_receipts

TRACE = r'''State 1: <Initial predicate>
/\ phase = "Idle"
/\ audit_admission = [tag |-> "none", value |-> "none"]
State 2: <AuditNext>
/\ phase = "Idle"
/\ audit_admission = [arm |-> "ResolveAdmissionPlanRequestedQueueIdle",
  phase |-> "Idle", running |-> FALSE, boundary |-> FALSE]
'''


class AdmissionTraceTest(unittest.TestCase):
    def test_exact_action_and_runtime_observation(self):
        receipt, = admission_receipts(TRACE)
        self.assertEqual(receipt["arm"], "ResolveAdmissionPlanRequestedQueueIdle")
        self.assertFalse(receipt["runtime_running"])
        self.assertEqual(receipt["pre_phase"], "Idle")

    def test_old_lowering_mismatch_is_refused(self):
        with self.assertRaisesRegex(ValueError, "kernel-refused"):
            admission_receipts(TRACE.replace("running |-> FALSE", "running |-> TRUE"))

    def test_missing_receipt_is_not_a_witness(self):
        with self.assertRaisesRegex(ValueError, "no actual admission"):
            admission_receipts(TRACE.split("State 2:")[0])

    def test_receipt_must_name_predecessor_and_arm(self):
        with self.assertRaisesRegex(ValueError, "predecessor phase"):
            admission_receipts(TRACE.replace('phase |-> "Idle"', 'phase |-> "Running"'))
        with self.assertRaisesRegex(ValueError, "source phase"):
            admission_receipts(TRACE.replace("RequestedQueueIdle", "RequestedQueueRunning"))

    def test_label_must_name_the_actual_wrapped_operator(self):
        source = 'AuditAdmit(ResolveAdmissionPlanRequestedQueueIdle, "ResolveAdmissionPlanRequestedQueueIdle", p)'
        self.assertEqual(len(admission_receipts(TRACE, admission_aliases(source))), 1)
        with self.assertRaisesRegex(ValueError, "invoked operators"):
            admission_aliases(source.replace(', "ResolveAdmissionPlanRequestedQueueIdle"', ', "ResolveAdmissionPlanOperationIdle"'))
        with self.assertRaisesRegex(ValueError, "without a receipt"):
            admission_aliases(source + "\nResolveAdmissionPlanRequestedQueueIdle(input)")

    def test_reservation_only_goal_can_have_no_admissions(self):
        reservation = TRACE.split("State 2:")[0] + r'''/\ audit_step = "init"
State 2: <AuditReserve>
/\ phase = "Idle"
/\ audit_admission = [tag |-> "none", value |-> "none"]
/\ audit_step = "reserve"
'''
        self.assertEqual(admission_receipts(reservation, allow_empty=True), [])
        with self.assertRaisesRegex(ValueError, "no actual admission"):
            admission_receipts(reservation)
        with self.assertRaisesRegex(ValueError, "no actual state transition"):
            admission_receipts(TRACE.split("State 2:")[0], allow_empty=True)
        with self.assertRaisesRegex(ValueError, "unclassified audit step"):
            admission_receipts(reservation.replace('/\\ audit_step = "init"\n', ''), allow_empty=True)
        for step in ("job_end", "other"):
            with self.subTest(step=step), self.assertRaisesRegex(ValueError, "step has no actual receipt"):
                admission_receipts(reservation.replace('"reserve"', f'"{step}"'), allow_empty=True)

    def test_reservation_policy_still_checks_actual_admission(self):
        self.assertEqual(len(admission_receipts(TRACE, allow_empty=True)), 1)
        with self.assertRaisesRegex(ValueError, "kernel-refused"):
            admission_receipts(TRACE.replace("running |-> FALSE", "running |-> TRUE"), allow_empty=True)


if __name__ == "__main__":
    unittest.main()
