"""Explicit compile-only environments and checked, content-pinned Windows receipts."""
import os
from pathlib import Path
import sys

from release_acceptance import RunnerError, checked_compile_receipt, cargo_argv_digest
from release_artifacts import hash_file, read_json
from release_source import selected_binary


def ordinary_environment(environ=None):
    env = dict(os.environ if environ is None else environ)
    for key in ('AI_TUTOR_COMPILE_RECEIPT', 'AI_TUTOR_COMPILE_PYTHON', 'AI_TUTOR_UI_COMPILE_ARGUMENTS'):
        env.pop(key, None)
    return env


def compile_environment(root, receipt, environ=None):
    env = ordinary_environment(environ)
    env.update(AI_TUTOR_COMPILE_RECEIPT=str(Path(receipt).absolute()),
               AI_TUTOR_COMPILE_PYTHON=sys.executable,
               AI_TUTOR_BUILD_CARGO=str(selected_binary('cargo', root)))
    return env


def compile_evidence(path, kind, code, env, arguments=None):
    value, sha = read_json(path)
    # The supervisor returns 3 on lifecycle errors, even when Cargo exited
    # successfully. A completed Cargo launch must match its wrapper exit exactly.
    lifecycle_error = value.get('status') == 'ERROR'
    if type(code) is not int or (lifecycle_error and code != 3):
        raise RunnerError('compiler supervisor exit differs from lifecycle receipt')
    checked_compile_receipt(value, expected_kind=kind, expected_exit=None if lifecycle_error else code,
                            expected_cargo_sha256=hash_file(Path(env['AI_TUTOR_BUILD_CARGO'])),
                            expected_argv_sha256=cargo_argv_digest(arguments) if arguments is not None else None)
    return {'sha256': sha, 'receipt': value}
