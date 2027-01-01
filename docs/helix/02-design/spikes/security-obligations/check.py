import json
import subprocess
import sys
from pathlib import Path

CASES = (
    ('required_source_cannot_be_uncovered', 'unsat'),
    ('stale_only_cover_cannot_publish', 'unsat'),
    ('refused_prerequisite_cannot_settle_consumer', 'unsat'),
    ('unverified_prerequisite_cannot_settle_consumer', 'unsat'),
    ('two_node_dependency_cycle_refuses', 'unsat'),
    ('unowned_semantic_source_refuses', 'unsat'),
    ('valid_chain_with_joint_coverage_exists', 'sat'),
    ('weak_all_declared_enforced_misses_authority_source', 'sat'),
    ('accepted_flags_alone_do_not_prove_native_enforcement', 'sat'),
)


def main():
    model = Path(__file__).resolve().with_name('model.py')
    if not model.is_file():
        print(f'missing model: {model}', file=sys.stderr)
        return 2
    proc = subprocess.run([sys.executable, '-I', str(model)], capture_output=True, text=True)
    if proc.returncode != 0:
        if proc.stderr:
            sys.stderr.write(proc.stderr)
            if not proc.stderr.endswith('\n'):
                sys.stderr.write('\n')
        print(f'model failed with exit {proc.returncode}', file=sys.stderr)
        return proc.returncode or 1
    if not proc.stdout.strip():
        print('model output is empty', file=sys.stderr)
        return 1
    try:
        payload = json.loads(proc.stdout)
    except json.JSONDecodeError:
        print('model output is not the expected format', file=sys.stderr)
        return 1
    observations = payload.get('observations') if isinstance(payload, dict) else None
    if not isinstance(observations, list):
        print('model output is not the expected format', file=sys.stderr)
        return 1
    if not observations:
        print('model output is empty', file=sys.stderr)
        return 1
    seen = {}
    for item in observations:
        if not isinstance(item, dict):
            print('model output is not the expected format', file=sys.stderr)
            return 1
        name = item.get('name')
        observed = item.get('observed')
        if not isinstance(name, str) or not isinstance(observed, str):
            print('model output is not the expected format', file=sys.stderr)
            return 1
        if name in seen:
            print(f'extra case: {name}', file=sys.stderr)
            return 1
        seen[name] = observed
    expected = dict(CASES)
    failed = False
    for name in expected:
        if name not in seen:
            print(f'missing case: {name}', file=sys.stderr)
            failed = True
    for name in seen:
        if name not in expected:
            print(f'extra case: {name}', file=sys.stderr)
            failed = True
    for name, outcome in expected.items():
        if name in seen and seen[name] != outcome:
            print(
                f'wrong outcome for {name}: expected {outcome}, observed {seen[name]}',
                file=sys.stderr,
            )
            failed = True
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
