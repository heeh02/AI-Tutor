"""Install the independently pinned wasm-bindgen executable in a task-owned directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tarfile
import tempfile
from urllib.error import HTTPError
import urllib.request
import uuid

from release_artifacts import ArtifactError, checked_path, check_hash, hash_file, read_json, safe_name


def open_release_archive(url):
    request = url
    for attempt in range(2):
        try:
            return urllib.request.urlopen(request, timeout=45)
        except HTTPError as error:
            error.close()
            if attempt == 1 or error.code != 618 or error.reason != 'jwt:expired':
                raise
            # The public release may have served a cached, expired signed
            # redirect. Reopen the pinned entry with a fresh cache key.
            request = urllib.request.Request(url + '?download_retry=' + uuid.uuid4().hex,
                                             headers={'Cache-Control': 'no-cache', 'Pragma': 'no-cache'})


def prepare(root, output):
    root = checked_path(root, directory=True)
    spec, spec_pin = read_json(root/'scripts/validation/release_tools_v1.json')
    host = 'windows' if os.name == 'nt' else 'linux'
    if platform.machine().lower() not in ('amd64', 'x86_64') or spec.get('schema_version') != 1:
        raise ArtifactError('only the pinned x64 build tools are supported')
    entry = spec['platforms'][host]
    release = 'https://github.com/rustwasm/wasm-bindgen/releases/download/'+spec['wasm_bindgen']+'/'
    url = entry['url']
    if not url.startswith(release) or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]*', url[len(release):]):
        raise ArtifactError('build tool URL differs from pinned version')
    safe_name(entry['member'])
    output = Path(os.path.abspath(output))
    checked_path(output.parent, directory=True)
    if not output.exists():
        output.mkdir()
    checked_path(output, directory=True)
    dest = output/('wasm-bindgen.exe' if os.name == 'nt' else 'wasm-bindgen')
    if os.path.lexists(dest):
        check_hash(dest.name, entry['binary_sha256'], hash_file(dest))
    else:
        with tempfile.TemporaryDirectory(prefix='pinned-bindgen-') as temp:
            archive = Path(temp)/'tool.tar.gz'
            size = 0
            with open_release_archive(url) as response, archive.open('xb') as stream:
                while chunk := response.read(1024*1024):
                    size += len(chunk)
                    if size > 64*1024*1024:
                        raise ArtifactError('bindgen archive exceeds 64 MiB')
                    stream.write(chunk)
            check_hash('bindgen archive', entry['archive_sha256'], hash_file(archive))
            with tarfile.open(archive) as tar:
                members = [x for x in tar.getmembers() if x.name == entry['member']]
                if len(members) != 1 or not members[0].isfile() or members[0].size > 64*1024*1024:
                    raise ArtifactError('missing, redirected or duplicate bindgen executable')
                body = tar.extractfile(members[0]).read()
            check_hash(dest.name, entry['binary_sha256'], hashlib.sha256(body).hexdigest())
            check_hash('build tool policy', spec_pin, hash_file(root/'scripts/validation/release_tools_v1.json'))
            with tempfile.NamedTemporaryFile(dir=output, delete=False) as stream:
                staged = Path(stream.name)
                stream.write(body)
                stream.flush()
                os.fsync(stream.fileno())
            try:
                staged.chmod(0o755)
                if os.name == 'nt':
                    staged.rename(dest)
                else:
                    os.link(staged, dest)
            finally:
                staged.unlink(missing_ok=True)
    check_hash('build tool policy', spec_pin, hash_file(root/'scripts/validation/release_tools_v1.json'))
    check_hash(dest.name, entry['binary_sha256'], hash_file(dest))
    version = subprocess.check_output([str(dest), '--version'], text=True, timeout=30).strip()
    if version != 'wasm-bindgen '+spec['wasm_bindgen']:
        raise ArtifactError('downloaded tool reported a different version')
    check_hash('build tool policy', spec_pin, hash_file(root/'scripts/validation/release_tools_v1.json'))
    check_hash(dest.name, entry['binary_sha256'], hash_file(dest))
    return {'schema_version': 1, 'bin_dir': str(output), 'wasm_bindgen': str(dest), 'version': version,
            'binary_sha256': hash_file(dest), 'policy_sha256': spec_pin}


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--root', type=Path, default=Path.cwd())
    p.add_argument('--directory', type=Path, required=True)
    a = p.parse_args()
    try:
        print(json.dumps(prepare(a.root, a.directory)))
    except (ArtifactError, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        p.exit(1, str(error)+'\n')
