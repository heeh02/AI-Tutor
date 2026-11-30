"""Decide candidate admission from independently pinned, re-audited evidence.

No CI success badge or prior candidate label is accepted as a substitute for the
actual frozen run. This command does not publish or install anything.
"""
import argparse
from collections import Counter
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import subprocess
import sys

from release_acceptance import audit_run, load_freeze, new_file, require
from release_artifacts import checked_path, hash_file, read_json


INTERNAL = {
    'f.toolchain.fixtures', 'f.install.portable', 'f.release.python_fixtures',
    'b.rig_interruption', 'a.motion_lifecycle', 'c.capability_evidence', 'c.teaching_fallback',
    'd.visible_delivery', 'e.learning_memory', 'ab.m1.wave_stay', 'de.m1.story',
    'f.release.http', 'f.release.webgl', 'f.windows.frozen_install',
    'd.windows.ui_tests', 'f.windows.wasm_check',
}


def evaluate(freeze, summary, policy, expected_source, canonical):
    require(policy in ('internal-software-trial', 'full-release'), 'unknown admission policy')
    require(re.fullmatch('[0-9a-f]{40}', expected_source or '') is not None, 'require an exact expected source commit')
    require(freeze['source_sha'] == summary['source_sha'] == expected_source, 'candidate is not the requested source commit')
    require(freeze['candidate_manifest_sha256'] == summary['candidate_manifest_sha256'], 'candidate package changed')
    definitions = canonical['cases']
    require(definitions and any(c['required'] for c in definitions), 'canonical catalog has no required cases')
    require([c['case_id'] for c in definitions] == freeze['case_order']
            and all(freeze['cases'].get(c['case_id'], {}).get('definition') == c for c in definitions),
            'admission requires the complete canonical catalog at the requested source commit')
    rows = summary['cases']
    names = [r['case_id'] for r in rows]
    require(len(names) == len(set(names)) and set(names) == set(freeze['case_order']), 'candidate evidence has missing or duplicate rows')
    required = {name for name, snapshot in freeze['cases'].items() if snapshot['definition']['required']}
    if policy == 'internal-software-trial':
        require(INTERNAL <= set(names), 'internal admission matrix is missing a required software/product path')
        required = set(INTERNAL)
    failures = [{'case_id': r['case_id'], 'reason': r['reason'], 'owner': freeze['cases'][r['case_id']]['definition']['owner']}
                for r in rows if r['status'] == 'FAIL']
    pending = [{'case_id': r['case_id'], 'reason': r['reason'], 'owner': freeze['cases'][r['case_id']]['definition']['owner']}
               for r in rows if r['case_id'] in required and r['status'] != 'PASS']
    provenance = summary.get('native_provenance', {})
    if provenance.get('source_input_attestation') != 'MATCHED':
        pending.append({'case_id': 'native-build-source', 'reason': 'CONTENT_LEVEL_BUILD_PROVENANCE_REQUIRED', 'owner': 'F'})
    errors = list(summary.get('runner_errors', []))+list(summary.get('integrity_errors', []))
    counts = dict(Counter(r['status'] for r in rows))
    reasons = dict(Counter(r['reason'] for r in rows if r['status'] == 'NOT_RUN'))
    if errors:
        decision, code = 'BLOCKED_EVIDENCE_ERROR', 3
    elif failures:
        decision, code = 'BLOCKED_ASSERTION_FAILURE', 1
    elif pending:
        decision, code = 'BLOCKED_INCOMPLETE', 2
    else:
        decision, code = ('READY_FOR_RELEASE' if policy == 'full-release' else 'INTERNAL_SOFTWARE_TRIAL_ONLY'), 0
    return {'schema_version': 1, 'kind': 'candidate_admission', 'policy': policy, 'decision': decision,
            'exit_code': code, 'source_sha': expected_source, 'candidate_manifest_sha256': freeze['candidate_manifest_sha256'],
            'run_id': summary['run_id'], 'run_sha256': summary['run_sha256'], 'freeze_sha256': summary['freeze_sha256'],
            'native_source_attestation': provenance.get('source_input_attestation', 'UNVERIFIED'),
            'required_cases': sorted(required), 'counts': counts, 'not_run_reasons': reasons,
            'failures': failures, 'pending': pending, 'errors': errors,
            'remaining_cases': [{'case_id': r['case_id'], 'status': r['status'], 'reason': r['reason']}
                                for r in rows if r['case_id'] not in required and r['status'] != 'PASS'],
            'scope': ('Complete required frozen catalog' if policy == 'full-release' else
                      'Installed software and scripted product paths; real model, physical device and learning-effect evidence remains separate'),
            'evaluated_at': datetime.now(timezone.utc).isoformat()}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--freeze', type=Path, required=True)
    p.add_argument('--freeze-sha256', required=True)
    p.add_argument('--run', type=Path, required=True)
    p.add_argument('--run-sha256', required=True)
    p.add_argument('--expected-source', required=True)
    p.add_argument('--policy', choices=('internal-software-trial', 'full-release'), default='full-release')
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--at', type=Path, help='Relocated root/exe/ui/manifest/build-report locations (same bytes only)')
    a = p.parse_args()
    try:
        require(re.fullmatch('[0-9a-f]{40}', a.expected_source) is not None, 'require an exact expected source commit')
        locations = read_json(a.at)[0] if a.at else None
        freeze, digest = load_freeze(a.freeze, a.freeze_sha256, locations=locations)
        summary = audit_run(a.run, freeze, digest, a.run_sha256)
        root = Path(freeze['paths']['root'])
        require(Path(__file__).resolve() == (root/'scripts/validation/release_admission.py').resolve(),
                'run the admission policy from the frozen candidate source checkout')
        policy_bytes = subprocess.check_output(['git', '-C', str(root), 'show', a.expected_source+':scripts/validation/release_admission.py'], stderr=subprocess.PIPE)
        require(policy_bytes == Path(__file__).read_bytes(), 'admission policy differs from the requested source commit')
        raw = subprocess.check_output(['git', '-C', str(root), 'show', a.expected_source+':scripts/validation/release_cases_v1.json'], stderr=subprocess.PIPE)
        canonical = json.loads(raw)
        result = evaluate(freeze, summary, a.policy, a.expected_source, canonical)
        result['canonical_catalog_git_blob_sha256'] = __import__('hashlib').sha256(raw).hexdigest()
        result['decision_program_sha256'] = hash_file(Path(__file__).resolve())
        checked_path(a.output.absolute().parent, directory=True)
        new_file(a.output, result)
        print(json.dumps({'decision': result['decision'], 'exit_code': result['exit_code'], 'output': str(a.output)}))
        return result['exit_code']
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        p.exit(3, f'Candidate admission could not verify evidence: {error}\n')


if __name__ == '__main__':
    sys.exit(main())
