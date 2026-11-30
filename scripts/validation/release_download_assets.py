"""Prepare only the three already pinned companion assets, without extracting arbitrary ZIP paths."""
import argparse
import hashlib
import json
from pathlib import Path
import os
import stat
import tempfile
import urllib.parse
import urllib.request
import zipfile

from release_artifacts import ArtifactError, checked_path, check_hash, hash_file, read_json, safe_name


def prepare(root, download=False):
    root = checked_path(root, directory=True)
    spec_path = root/'models/companion/whale-child.json'
    spec, spec_pin = read_json(spec_path)
    entries = [(spec['archive_member'], spec['file'], spec['file_sha256'])]
    entries += [(x['archive_member'], x['file'], x['sha256']) for x in spec['textures']]
    if len(entries) != 3 or len({x[1].casefold() for x in entries}) != 3:
        raise ArtifactError('expected exactly three distinct companion assets')
    missing = []
    for member, name, pin in entries:
        safe_name(member)
        safe_name(name)
        if not name.startswith('models/companion/'):
            raise ArtifactError('companion output outside its model directory')
        path = root/name
        checked_path(path.parent, directory=True)
        if os.path.lexists(path):
            check_hash(name, pin, hash_file(path))
        else:
            missing.append(name)
    result = {'schema_version': 1, 'manifest_sha256': spec_pin, 'downloaded': False,
              'files': {name: pin for _, name, pin in entries}}
    if not missing:
        check_hash('asset source manifest', spec_pin, hash_file(spec_path))
        return result
    if not download:
        raise FileNotFoundError('Missing pinned companion assets: '+', '.join(missing)+'; run with --download')
    url = urllib.parse.urlsplit(spec['download_url'])
    if url.scheme != 'https' or url.hostname != 'github.com' or '/releases/download/' not in url.path or url.query or url.fragment:
        raise ArtifactError('expected the pinned HTTPS GitHub release archive')
    with tempfile.TemporaryDirectory(prefix='companion-download-') as tmp:
        archive = Path(tmp)/'assets.zip'
        digest, size = hashlib.sha256(), 0
        with urllib.request.urlopen(spec['download_url'], timeout=45) as response, archive.open('xb') as out:
            while chunk := response.read(1024*1024):
                size += len(chunk)
                if size > 256*1024*1024:
                    raise ArtifactError('companion archive exceeds the 256 MiB limit')
                digest.update(chunk)
                out.write(chunk)
        check_hash('companion archive', spec['archive_sha256'], digest.hexdigest())
        bodies = {}
        with zipfile.ZipFile(archive) as zipped:
            members = zipped.namelist()
            for member, name, pin in entries:
                info = zipped.getinfo(member) if members.count(member) == 1 else None
                if (info is None or info.is_dir() or stat.S_IFMT(info.external_attr >> 16) not in (0, stat.S_IFREG)
                        or info.file_size > 128*1024*1024):
                    raise ArtifactError('missing, duplicate or oversized pinned ZIP member')
                body = zipped.read(member)
                check_hash(name, pin, hashlib.sha256(body).hexdigest())
                bodies[name] = body
        check_hash('asset source manifest', spec_pin, hash_file(spec_path))
        # O_EXCL prevents another downloader or a new foreign file from being replaced.
        # A partial write is removed by this invocation only; already valid assets stay.
        for name in missing:
            path = root/name
            checked_path(path.parent, directory=True)
            with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
                staged = Path(stream.name)
                stream.write(bodies[name])
                stream.flush()
                os.fsync(stream.fileno())
            try:
                if os.name == 'nt':
                    staged.rename(path)
                else:
                    os.link(staged, path)
            finally:
                staged.unlink(missing_ok=True)
        result['downloaded'] = True
        result['archive_sha256'] = digest.hexdigest()
        check_hash('asset source manifest', spec_pin, hash_file(spec_path))
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--root', type=Path, default=Path.cwd())
    p.add_argument('--download', action='store_true', help='Explicitly allow retrieval of the already pinned public archive')
    a = p.parse_args()
    try:
        print(json.dumps(prepare(a.root, a.download), sort_keys=True))
    except FileNotFoundError as e:
        p.exit(2, str(e)+'\n')
    except (ArtifactError, OSError, KeyError, ValueError) as e:
        p.exit(1, str(e)+'\n')


if __name__ == '__main__':
    main()
