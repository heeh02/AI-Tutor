"""Real frozen runs retained and reopened; no model or hardware claims."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import release_ci_batch as batch
import release_evidence_archive as archive
from test_release_ci_batch import CANARY, fixture


class FileRecordTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="private file identity ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root/"original"
        self.source.write_bytes(b"original bytes")

    @staticmethod
    def changed(info, **values):
        return SimpleNamespace(**{**{key: getattr(info, key) for key in dir(info) if key.startswith("st_")}, **values})

    def test_different_path_and_handle_ctime_preserves_exact_copy(self):
        native_fstat = os.fstat
        def descriptor_info(fd):
            info = native_fstat(fd)
            return self.changed(info, st_ctime_ns=info.st_ctime_ns + 1000000000)
        target = self.root/"retained"
        with patch.object(archive.sys, "platform", "win32"), patch.object(archive.os, "fstat", side_effect=descriptor_info):
            record = archive.file_record(self.source, target)
        self.assertEqual(record, {"bytes": 14, "sha256": hashlib.sha256(b"original bytes").hexdigest()})
        self.assertEqual(target.read_bytes(), self.source.read_bytes())

    def test_native_modified_file_checks_path_and_handle_separately(self):
        # Real Windows path/handle APIs, without requiring every filesystem to
        # expose different ctimes. The portable test above forces that case.
        time.sleep(0.05)
        self.source.write_bytes(b"modified bytes")
        before = self.source.lstat()
        with self.source.open("rb") as source:
            opened = os.fstat(source.fileno())
        if os.name == "nt":
            print(json.dumps({"kind": "archive_native_stat_observation", "python": sys.version.split()[0],
                              "same_file": os.path.samestat(before, opened),
                              "different_fields": [key for key in ("st_size", "st_mtime_ns", "st_ctime_ns", "st_birthtime_ns")
                                                   if getattr(before, key, None) != getattr(opened, key, None)]}, sort_keys=True),
                  file=sys.stderr, flush=True)
        self.assertEqual(archive.file_record(self.source),
                         {"bytes": 14, "sha256": hashlib.sha256(b"modified bytes").hexdigest()})

    def test_changed_opened_identity_size_time_or_link_count_is_refused(self):
        native_fstat = os.fstat
        for field in ("st_ino", "st_dev", "st_size", "st_mtime_ns", "st_nlink", "st_mode", "st_file_attributes"):
            with self.subTest(field=field):
                def changed_info(fd):
                    info = native_fstat(fd)
                    value = (stat.S_IFDIR if field == "st_mode" else stat.FILE_ATTRIBUTE_REPARSE_POINT
                             if field == "st_file_attributes" else getattr(info, field) + 1)
                    return self.changed(info, **{field: value})
                with patch.object(archive.os, "fstat", side_effect=changed_info), self.assertRaisesRegex(ValueError, "before opening"):
                    archive.file_record(self.source)

    def test_posix_changed_ctime_is_refused_before_creating_the_copy(self):
        native_fstat = os.fstat
        def descriptor_info(fd):
            info = native_fstat(fd)
            return self.changed(info, st_ctime_ns=info.st_ctime_ns + 1000000000)
        target = self.root/"refused"
        with patch.object(archive.sys, "platform", "linux"), patch.object(archive.os, "fstat", side_effect=descriptor_info):
            with self.assertRaisesRegex(ValueError, "before opening"):
                archive.file_record(self.source, target)
        self.assertFalse(target.exists())

    def test_each_api_still_refuses_its_own_changed_ctime(self):
        native_fstat, native_lstat = os.fstat, Path.lstat
        for channel in ("descriptor", "path"):
            with self.subTest(channel=channel):
                calls = 0
                def descriptor_info(fd):
                    nonlocal calls
                    info = native_fstat(fd)
                    calls += 1
                    return self.changed(info, st_ctime_ns=info.st_ctime_ns + (calls - 1) * 1000000000)
                def path_info(path, *args, **kwargs):
                    nonlocal calls
                    info = native_lstat(path, *args, **kwargs)
                    if path == self.source:
                        calls += 1
                        return self.changed(info, st_ctime_ns=info.st_ctime_ns + (calls - 1) * 1000000000)
                    return info
                target, key, effect = ((archive.os, "fstat", descriptor_info) if channel == "descriptor"
                                       else (Path, "lstat", path_info))
                with patch.object(target, key, side_effect=effect, autospec=channel == "path"), self.assertRaisesRegex(ValueError, "while reading"):
                    archive.file_record(self.source)


class ArchiveTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.space = tempfile.TemporaryDirectory(prefix="private evidence originals ")
        cls.addClassCleanup(cls.space.cleanup)
        cls.root = Path(cls.space.name)
        cls.records = {}
        for mode in ("pass", "fail"):
            candidate = fixture(cls.root/mode, mode)
            result = cls.root/(mode+" batch")
            status = batch.run(candidate.root, candidate.directory, candidate.manifest_sha256,
                               candidate.build_sha256, result)
            if status["exit_code"] != (2 if mode == "pass" else 1):
                raise AssertionError((result/"private/error.json").read_text() if (result/"private/error.json").exists() else status)
            target = cls.root/(mode+" retained")
            receipt = archive.create(result, status["freeze_sha256"], status["run_sha256"], target)
            cls.records[mode] = (candidate, result, status, target, receipt)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=self.root, prefix="copy ")
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)

    def copied(self, mode="pass"):
        target = self.work/"archive"
        shutil.copytree(self.records[mode][3], target)
        return target, self.records[mode][4]["archive_sha256"]

    def test_relocate_original_batch_and_source_preserves_incomplete_conclusion(self):
        candidate, _, status, _, _ = self.records["pass"]
        target, pin = self.copied()
        new_source = self.work/"relocated source"
        shutil.copytree(candidate.root, new_source)
        locations = {"root": new_source, "catalog": new_source/"scripts/validation/release_cases_v1.json"}
        before = archive.inventory(target)
        result = archive.replay(target, pin, locations)
        self.assertEqual((result["verification"], result["exit_code"], result["counts"]),
                         ("MATCHED", 2, status["counts"]))
        self.assertEqual(archive.inventory(target), before)
        public = json.dumps(result)
        self.assertNotIn(CANARY, public)
        self.assertNotIn(str(self.root), public)
        self.assertEqual(result["kind"], "retained_evidence_replay")
        # Same length, no change to any original report: source identity must fail.
        source = new_source/"sample.txt"
        source.write_bytes(b"x" * source.stat().st_size)
        with self.assertRaises(ValueError):
            archive.replay(target, pin, locations)

    def test_real_failed_probe_remains_failed_in_cli_after_relocation(self):
        target, pin = self.copied("fail")
        output = self.work/"public-replay.json"
        process = subprocess.run([sys.executable, "-B", str(Path(archive.__file__)), "replay", "--archive", str(target),
                                  "--archive-sha256", pin, "--output", str(output)], capture_output=True, check=False)
        self.assertEqual(process.returncode, 1, process.stderr.decode())
        result = json.loads(output.read_bytes())
        self.assertEqual((result["verification"], result["outcome"], result["counts"]["FAIL"]),
                         ("MATCHED", "PRODUCT_FAILED", 1))
        self.assertEqual(set(result['decisions'].values()), {'BLOCKED_ASSERTION_FAILURE'})

    def test_changed_or_missing_policy_conclusions_cannot_be_sealed(self):
        for mutation in ('status', 'missing', 'private', 'public'):
            with self.subTest(mutation=mutation):
                source = self.work/mutation
                shutil.copytree(self.records['fail'][1], source)
                if mutation == 'missing':
                    (source/'public/full-release.json').unlink()
                else:
                    path = source/('public/status.json' if mutation == 'status' else mutation+'/full-release.json')
                    value = json.loads(path.read_bytes())
                    if mutation == 'status':
                        value['decisions']['full-release'] = 'READY_FOR_RELEASE'
                    else:
                        value['decision'] = 'READY_FOR_RELEASE'
                    path.write_text(json.dumps(value), encoding='utf-8')
                status = self.records['fail'][2]
                with self.assertRaises(ValueError):
                    archive.create(source, status['freeze_sha256'], status['run_sha256'], self.work/(mutation+' sealed'))

    def test_copied_payload_is_audited_before_manifest_publication(self):
        source, status = self.records['pass'][1:3]
        output = self.work/'retained'
        original = archive.audited_batch
        injected = False
        def changed_copy(path, *args, **kwargs):
            nonlocal injected
            result = original(path, *args, **kwargs)
            # create() canonicalizes its source. Windows TEMP may use an 8.3
            # alias, so lexical equality can silently skip the fault injection.
            if Path(path).samefile(source) and (output/'payload').exists():
                # Change the copy after inventory comparison; real policy replay
                # must reject it before publishing the independent archive seal.
                (output/'payload/public/full-release.json').unlink()
                injected = True
            return result
        with patch.object(archive, 'audited_batch', side_effect=changed_copy), self.assertRaises(ValueError):
            archive.create(source, status['freeze_sha256'], status['run_sha256'], output)
        self.assertTrue(injected, 'The copied policy must actually be removed before the final audit')
        self.assertFalse((output/'archive.json').exists())

    def test_same_length_changed_bytes_extra_missing_and_wrong_manifest_pin_refused(self):
        for mutation in ("changed", "extra", "missing", "pin"):
            with self.subTest(mutation=mutation):
                target = self.work/mutation
                shutil.copytree(self.records["pass"][3], target)
                pin = self.records["pass"][4]["archive_sha256"]
                path = target/"payload/private/run/cases/f.toolchain.fixtures/probe.log"
                if mutation == "changed":
                    old = path.stat()
                    path.write_bytes(b"x" * old.st_size)
                    os.utime(path, ns=(old.st_atime_ns, old.st_mtime_ns))
                elif mutation == "missing":
                    path.unlink()
                elif mutation == "extra":
                    (target/"payload/private/foreign.txt").write_bytes(b"")
                else:
                    pin = "0" * 64
                with self.assertRaises(ValueError):
                    archive.verify(target, pin)

    def test_resealing_altered_case_does_not_replace_the_original_run_pin(self):
        target, _ = self.copied()
        path = target/"payload/private/run/cases/f.toolchain.fixtures/result.json"
        row = json.loads(path.read_bytes())
        row["status"] = "FAIL"
        path.write_text(json.dumps(row), encoding="utf-8")
        manifest_path = target/"archive.json"
        manifest = json.loads(manifest_path.read_bytes())
        manifest.update(archive.inventory(target/"payload"))
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        pin = hashlib.sha256(manifest_path.read_bytes()).hexdigest()
        archive.verify(target, pin)  # Exact bytes are not sufficient for acceptance.
        with self.assertRaisesRegex(ValueError, "independent audit"):
            archive.replay(target, pin)

    def test_mutation_during_copy_never_publishes_an_archive_manifest(self):
        source = self.work/"source batch"
        shutil.copytree(self.records["pass"][1], source)
        original = archive.file_record
        changed = False
        def mutate(path, destination=None, **kwargs):
            nonlocal changed
            result = original(path, destination, **kwargs)
            if destination is not None and not changed:
                changed = True
                (source/"new-private-original.txt").write_bytes(b"late original")
            return result
        status = self.records["pass"][2]
        with patch.object(archive, "file_record", side_effect=mutate), self.assertRaises(ValueError):
            archive.create(source, status["freeze_sha256"], status["run_sha256"], self.work/"partial")
        self.assertFalse((self.work/"partial/archive.json").exists())
        self.assertTrue((source/"new-private-original.txt").is_file())

    def test_replaced_copy_directory_keeps_foreign_files_untouched(self):
        source = self.work/'private original'
        source.write_bytes(b'private original bytes')
        parent = self.work/'copy directory'
        parent.mkdir()
        identity = parent.stat()
        parent.rename(self.work/'owned directory moved')
        parent.mkdir()
        marker = parent/'foreign.txt'
        marker.write_bytes(b'foreign owner')
        with self.assertRaisesRegex(ValueError, 'Destination directory ownership'):
            archive.file_record(source, parent/'private.txt', expected_parent=identity)
        self.assertEqual(list(parent.iterdir()), [marker])
        self.assertEqual(marker.read_bytes(), b'foreign owner')

    def test_links_and_entry_limits_refused_without_following_other_files(self):
        target, pin = self.copied()
        foreign = self.work/"foreign"
        foreign.write_bytes(b"leave this private original alone")
        link = target/"payload/private/link"
        try:
            link.symlink_to(foreign)
        except OSError:
            pass  # Windows hosts may not grant symlink creation; hardlink still checked below.
        else:
            with self.assertRaises(ValueError):
                archive.verify(target, pin)
            link.unlink()
        os.link(foreign, link)
        with self.assertRaises(ValueError):
            archive.verify(target, pin)
        link.unlink()
        with patch.object(archive, "MAX_FILES", 1), self.assertRaises(ValueError):
            archive.verify(target, pin)
        self.assertEqual(foreign.read_bytes(), b"leave this private original alone")

    def test_existing_output_overlap_and_bool_schema_do_not_mutate_inputs(self):
        _, source, status, _, _ = self.records["pass"]
        existing = self.work/"existing"
        existing.mkdir()
        marker = existing/"owner.txt"
        marker.write_bytes(b"owned elsewhere")
        with self.assertRaises(FileExistsError):
            archive.create(source, status["freeze_sha256"], status["run_sha256"], existing)
        self.assertEqual(marker.read_bytes(), b"owned elsewhere")
        with self.assertRaises(ValueError):
            archive.create(source, status["freeze_sha256"], status["run_sha256"], source/"nested")
        target, _ = self.copied()
        path = target/"archive.json"
        data = json.loads(path.read_bytes())
        data["schema_version"] = True
        path.write_text(json.dumps(data), encoding="utf-8")
        with self.assertRaises(ValueError):
            archive.verify(target, hashlib.sha256(path.read_bytes()).hexdigest())

    def test_public_index_cannot_stand_in_for_missing_private_originals(self):
        source = self.work/"public only"
        shutil.copytree(self.records["pass"][1]/"public", source/"public")
        status = self.records["pass"][2]
        with self.assertRaises(ValueError):
            archive.create(source, status["freeze_sha256"], status["run_sha256"], self.work/"refused")
        self.assertFalse((self.work/"refused").exists())


if __name__ == "__main__":
    unittest.main()
