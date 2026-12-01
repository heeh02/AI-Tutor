"""Test pinned asset and tool preparation with archives assembled in memory."""
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import stat
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit
import zipfile

import release_download_assets as assets
import release_prepare_tools as tools
from release_artifacts import ArtifactError


ROOT = Path(__file__).resolve().parents[2]


def digest(data):
    return hashlib.sha256(data).hexdigest()


def save_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2), encoding="utf-8")


class AssetDownloadTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="release asset ")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.manifest = self.root / "models/companion/whale-child.json"
        self.spec = json.loads((ROOT / self.manifest.relative_to(self.root)).read_bytes())
        self.members = [(self.spec["archive_member"], self.spec["file"], b"model")]
        self.spec["file_sha256"] = digest(b"model")
        for index, texture in enumerate(self.spec["textures"]):
            body = f"texture-{index}".encode()
            self.members.append((texture["archive_member"], texture["file"], body))
            texture["sha256"] = digest(body)
        self.archive = self.make_zip()
        self.spec["archive_sha256"] = digest(self.archive)
        save_json(self.manifest, self.spec)

    def make_zip(self, link_member=None):
        stream = io.BytesIO()
        with zipfile.ZipFile(stream, "w") as archive:
            for member, _, body in self.members:
                info = zipfile.ZipInfo(member)
                info.create_system = 3  # Unix ZIP file-type bits.
                kind = stat.S_IFLNK if member == link_member else stat.S_IFREG
                info.external_attr = (kind | 0o644) << 16
                archive.writestr(info, body)
        return stream.getvalue()

    def assert_no_assets(self):
        for _, name, _ in self.members:
            self.assertFalse(os.path.lexists(self.root / name), name)

    def test_pinned_zip_installs_exact_members_and_reuses_verified_files(self):
        with patch.object(assets.urllib.request, "urlopen", return_value=io.BytesIO(self.archive)) as get:
            result = assets.prepare(self.root, download=True)
            cached = assets.prepare(self.root)
        get.assert_called_once()
        self.assertEqual(get.call_args.args[0], self.spec["download_url"])
        self.assertTrue(result["downloaded"])
        self.assertFalse(cached["downloaded"])
        self.assertEqual(result["archive_sha256"], digest(self.archive))
        self.assertEqual(result["manifest_sha256"], digest(self.manifest.read_bytes()))
        self.assertEqual(cached["files"], {name: digest(body) for _, name, body in self.members})
        for _, name, body in self.members:
            self.assertEqual((self.root / name).read_bytes(), body)

    def test_wrong_archive_or_last_member_hash_publishes_no_assets(self):
        for field in ("archive", "last_member"):
            with self.subTest(field=field):
                spec = json.loads(json.dumps(self.spec))
                if field == "archive":
                    spec["archive_sha256"] = "0" * 64
                else:
                    spec["textures"][-1]["sha256"] = "0" * 64
                save_json(self.manifest, spec)
                with patch.object(assets.urllib.request, "urlopen", return_value=io.BytesIO(self.archive)):
                    with self.assertRaises(ArtifactError):
                        assets.prepare(self.root, download=True)
                self.assert_no_assets()

    def test_preexisting_foreign_file_is_preserved_without_downloading(self):
        dest = self.root / self.members[1][1]
        dest.write_bytes(b"existing file")
        with patch.object(assets.urllib.request, "urlopen") as get:
            with self.assertRaises(ArtifactError):
                assets.prepare(self.root, download=True)
        get.assert_not_called()
        self.assertEqual(dest.read_bytes(), b"existing file")
        self.assertFalse((self.root / self.members[0][1]).exists())

    def test_file_appearing_during_download_is_preserved(self):
        dest = self.root / self.members[0][1]

        def concurrent_download(*args, **kwargs):
            dest.write_bytes(b"concurrent file")
            return io.BytesIO(self.archive)

        with patch.object(assets.urllib.request, "urlopen", side_effect=concurrent_download):
            with self.assertRaises((ArtifactError, FileExistsError)):
                assets.prepare(self.root, download=True)
        self.assertEqual(dest.read_bytes(), b"concurrent file")
        self.assertFalse((self.root / self.members[-1][1]).exists())

    def test_zip_symlink_is_rejected_despite_matching_archive_and_member_hashes(self):
        archive = self.make_zip(link_member=self.members[-1][0])
        self.spec["archive_sha256"] = digest(archive)
        save_json(self.manifest, self.spec)
        with patch.object(assets.urllib.request, "urlopen", return_value=io.BytesIO(archive)):
            with self.assertRaises(ArtifactError):
                assets.prepare(self.root, download=True)
        self.assert_no_assets()

    def test_manifest_changed_during_download_publishes_no_assets(self):
        def change_manifest(*args, **kwargs):
            with self.manifest.open("ab") as manifest:
                manifest.write(b"\n")
            return io.BytesIO(self.archive)

        with patch.object(assets.urllib.request, "urlopen", side_effect=change_manifest):
            with self.assertRaises(ArtifactError):
                assets.prepare(self.root, download=True)
        self.assert_no_assets()


@unittest.skipUnless(platform.machine().lower() in ("amd64", "x86_64"), "tool policy requires x64")
class ToolDownloadTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="release bindgen ")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.policy = self.root / "scripts/validation/release_tools_v1.json"
        self.spec = json.loads((ROOT / self.policy.relative_to(self.root)).read_bytes())
        self.entry = self.spec["platforms"]["windows" if os.name == "nt" else "linux"]
        self.output = self.root / "pinned tools"
        self.dest = self.output / Path(self.entry["member"]).name
        self.body = b"pinned tool fixture"
        self.version = "wasm-bindgen " + self.spec["wasm_bindgen"]
        self.archive = self.make_tar()
        self.entry.update(archive_sha256=digest(self.archive), binary_sha256=digest(self.body))
        save_json(self.policy, self.spec)

    def make_tar(self, link=False):
        stream = io.BytesIO()
        with tarfile.open(fileobj=stream, mode="w:gz") as archive:
            member = tarfile.TarInfo(self.entry["member"])
            if link:
                member.type = tarfile.SYMTYPE
                member.linkname = "alternate"
                archive.addfile(member)
            else:
                member.size = len(self.body)
                archive.addfile(member, io.BytesIO(self.body))
        return stream.getvalue()

    def test_pinned_archive_and_cached_binary_are_version_checked(self):
        with patch.object(tools.urllib.request, "urlopen", return_value=io.BytesIO(self.archive)) as get:
            with patch.object(tools.subprocess, "check_output", return_value=self.version + "\n") as execute:
                first = tools.prepare(self.root, self.output)
                cached = tools.prepare(self.root, self.output)
        get.assert_called_once()
        self.assertEqual(get.call_args.args[0], self.entry["url"])
        self.assertEqual(execute.call_count, 2)
        for invocation in execute.call_args_list:
            self.assertEqual(invocation.args[0], [str(self.dest), "--version"])
        self.assertEqual(self.dest.read_bytes(), self.body)
        self.assertEqual(first["policy_sha256"], digest(self.policy.read_bytes()))
        self.assertEqual(first["binary_sha256"], digest(self.body))
        self.assertEqual(first["version"], self.version)
        self.assertEqual(cached, first)

    def test_expired_release_redirect_refreshes_only_the_original_public_url(self):
        expired = HTTPError("https://release-assets.githubusercontent.com/asset?jwt=expired-test-value",
                            618, "jwt:expired", {}, io.BytesIO())
        with patch.object(tools.urllib.request, "urlopen", side_effect=[expired, io.BytesIO(self.archive)]) as get:
            with patch.object(tools.subprocess, "check_output", return_value=self.version) as execute:
                result = tools.prepare(self.root, self.output)
        self.assertEqual(get.call_count, 2)
        first, second = get.call_args_list
        self.assertEqual(first.args[0], self.entry["url"])
        request = second.args[0]
        refreshed = urlsplit(request.full_url)
        self.assertEqual(refreshed._replace(query="").geturl(), self.entry["url"])
        query = parse_qs(refreshed.query, strict_parsing=True)
        self.assertEqual(set(query), {"download_retry"})
        self.assertRegex(query["download_retry"][0], r"^[0-9a-f]{32}$")
        self.assertEqual(request.get_header("Cache-control"), "no-cache")
        self.assertNotIn("expired-test-value", request.full_url)
        self.assertEqual([call.kwargs["timeout"] for call in (first, second)], [45, 45])
        self.assertEqual(result["binary_sha256"], digest(self.body))
        self.assertEqual(self.dest.read_bytes(), self.body)
        execute.assert_called_once()

    def test_only_one_expired_redirect_retry_and_no_publication_on_http_errors(self):
        for status, reason, attempts in ((618, "jwt:expired", 2), (618, "other error", 1),
                                         (403, "jwt:expired", 1), (404, "Not Found", 1)):
            with self.subTest(status=status, reason=reason):
                errors = [HTTPError(self.entry["url"], status, reason, {}, io.BytesIO()) for _ in range(attempts)]
                with patch.object(tools.urllib.request, "urlopen", side_effect=errors) as get:
                    with patch.object(tools.subprocess, "check_output") as execute:
                        with self.assertRaises(HTTPError) as failed:
                            tools.prepare(self.root, self.output)
                self.assertEqual(failed.exception.code, status)
                self.assertEqual(get.call_count, attempts)
                execute.assert_not_called()
                self.assertEqual(list(self.output.iterdir()), [])

    def test_invalid_archive_after_refresh_never_installs_or_retries_again(self):
        expired = HTTPError(self.entry["url"], 618, "jwt:expired", {}, io.BytesIO())
        with patch.object(tools.urllib.request, "urlopen", side_effect=[expired, io.BytesIO(b"untrusted mirror bytes")]) as get:
            with patch.object(tools.subprocess, "check_output") as execute:
                with self.assertRaisesRegex(ArtifactError, "SHA-256 mismatch for bindgen archive"):
                    tools.prepare(self.root, self.output)
        self.assertEqual(get.call_count, 2)
        execute.assert_not_called()
        self.assertEqual(list(self.output.iterdir()), [])

    def test_bad_archive_member_or_redirected_tool_is_never_installed_or_executed(self):
        for fault in ("archive", "member", "redirect"):
            with self.subTest(fault=fault):
                archive = self.make_tar(link=True) if fault == "redirect" else self.archive
                self.entry["archive_sha256"] = "0" * 64 if fault == "archive" else digest(archive)
                self.entry["binary_sha256"] = "0" * 64 if fault == "member" else digest(self.body)
                save_json(self.policy, self.spec)
                with patch.object(tools.urllib.request, "urlopen", return_value=io.BytesIO(archive)):
                    with patch.object(tools.subprocess, "check_output") as execute:
                        with self.assertRaises(ArtifactError):
                            tools.prepare(self.root, self.output)
                execute.assert_not_called()
                self.assertFalse(os.path.lexists(self.dest))

    def test_existing_foreign_tool_is_never_downloaded_or_executed(self):
        self.output.mkdir()
        self.dest.write_bytes(b"existing executable")
        with patch.object(tools.urllib.request, "urlopen") as get:
            with patch.object(tools.subprocess, "check_output") as execute:
                with self.assertRaises(ArtifactError):
                    tools.prepare(self.root, self.output)
        execute.assert_not_called()
        get.assert_not_called()
        self.assertEqual(self.dest.read_bytes(), b"existing executable")

    def test_changed_policy_is_rejected_before_publication_or_execution(self):
        def change_policy(*args, **kwargs):
            with self.policy.open("ab") as policy:
                policy.write(b"\n")
            return io.BytesIO(self.archive)

        with patch.object(tools.urllib.request, "urlopen", side_effect=change_policy):
            with patch.object(tools.subprocess, "check_output") as execute:
                with self.assertRaises(ArtifactError):
                    tools.prepare(self.root, self.output)
        execute.assert_not_called()
        self.assertFalse(os.path.lexists(self.dest))


if __name__ == "__main__":
    unittest.main()
