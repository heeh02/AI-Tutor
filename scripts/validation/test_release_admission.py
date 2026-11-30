import copy
import unittest

import release_admission as gate


class Admission(unittest.TestCase):
    def setUp(self):
        self.freeze = {'source_sha': 'a'*40, 'candidate_manifest_sha256': 'b'*64,
                       'case_order': sorted(gate.INTERNAL)+['c.real_model'],
                       'cases': {n: {'definition': {'required': True, 'owner': n[0].upper()}} for n in gate.INTERNAL | {'c.real_model'}}}
        self.summary = {'source_sha': 'a'*40, 'candidate_manifest_sha256': 'b'*64, 'run_id': 'c'*32,
                        'run_sha256': 'd'*64, 'freeze_sha256': 'e'*64, 'runner_errors': [], 'integrity_errors': [],
                        'native_provenance': {'source_input_attestation': 'MATCHED'},
                        'cases': [{'case_id': n, 'status': 'PASS', 'reason': None} for n in self.freeze['case_order']]}
        for name, snapshot in self.freeze['cases'].items():
            snapshot['definition']['case_id'] = name
        self.canonical = {'cases': [copy.deepcopy(self.freeze['cases'][n]['definition']) for n in self.freeze['case_order']]}

    def check(self, policy='full-release'):
        return gate.evaluate(self.freeze, self.summary, policy, 'a'*40, self.canonical)

    def test_custom_smaller_catalog_or_optional_required_rows_cannot_certify_release(self):
        for row in self.freeze['cases'].values():
            row['definition']['required'] = False
        with self.assertRaises(ValueError):
            self.check()

    def test_full_requires_every_actual_required_case_and_native_input_link(self):
        self.assertEqual(self.check()['decision'], 'READY_FOR_RELEASE')
        self.summary['cases'][-1].update(status='NOT_RUN', reason='ENV_REQUIRED')
        self.assertEqual(self.check()['exit_code'], 2)
        self.assertEqual(self.check('internal-software-trial')['decision'], 'INTERNAL_SOFTWARE_TRIAL_ONLY')
        self.summary['native_provenance']['source_input_attestation'] = 'LEGACY_BYTES_ONLY'
        self.assertEqual(self.check('internal-software-trial')['exit_code'], 2)

    def test_failure_outside_internal_subset_still_blocks_trial(self):
        self.summary['cases'][-1].update(status='FAIL', reason='PRODUCT_ASSERTION')
        self.assertEqual(self.check('internal-software-trial')['exit_code'], 1)

    def test_new_source_same_file_names_cannot_inherit_acceptance(self):
        self.freeze['source_sha'] = 'f'*40
        with self.assertRaises(ValueError):
            self.check()

    def test_missing_or_duplicate_rows_fail_closed(self):
        original = copy.deepcopy(self.summary)
        self.summary['cases'].pop()
        with self.assertRaises(ValueError):
            self.check()
        self.summary = original
        self.summary['cases'].append(copy.deepcopy(self.summary['cases'][0]))
        with self.assertRaises(ValueError):
            self.check()

    def test_artifact_errors_keep_assertion_failures_in_report(self):
        self.summary['cases'][0].update(status='FAIL', reason='PRODUCT_ASSERTION')
        self.summary['integrity_errors'] = ['missing raw log']
        result = self.check()
        self.assertEqual(result['exit_code'], 3)
        self.assertEqual(len(result['failures']), 1)


if __name__ == '__main__':
    unittest.main()
