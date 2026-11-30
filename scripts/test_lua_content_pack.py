#!/usr/bin/env python3
"""Filesystem export roundtrip, plus an opt-in legacy database cutover scenario.
Set INFINITY_TEST_LEGACY_CONTENT_PACK=1 only for a disposable populated legacy database.
"""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("lua-content-pack.py")
spec = importlib.util.spec_from_file_location("content_pack", SCRIPT)
pack = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pack)


class FilesystemExport(unittest.TestCase):
    def test_export_roundtrip_reuses_files_and_refuses_corruption(self):
        row = {
            "namespace": "sovereignty", "version": "export-test/1",
            "schema_version": 1, "compiler_identity": "sovereignty-policy-v1",
            "registration": list(b"registration\x00\xff"),
            "source": list(b"return {}\n"), "data": list(b'{"version":"export-test/1"}'),
        }
        row["fingerprint"] = list(pack.fingerprint(row))
        pack.authenticate(row)
        raw = {key: bytes(value).hex() if isinstance(value, list) else value for key, value in row.items()}
        with tempfile.TemporaryDirectory(prefix="lua-pack-export-") as directory:
            root = Path(directory)
            destination = root / (bytes(row["fingerprint"]).hex() + ".json")
            pack.export_rows([raw], root)
            pack.load_file(destination, row)
            self.assertEqual(json.loads(destination.read_text(encoding="utf-8")), row)
            original = destination.read_bytes()
            pack.export_rows([raw], root)
            pack.load_file(destination, row)
            self.assertEqual(destination.read_bytes(), original)

            wrong_fingerprint = bytearray(row["fingerprint"])
            wrong_fingerprint[0] ^= 1
            wrong = dict(raw, fingerprint=wrong_fingerprint.hex())
            with self.assertRaisesRegex(ValueError, "sovereignty/export-test/1"):
                pack.export_rows([wrong], root)
            self.assertEqual(destination.read_bytes(), original)

            corrupt = b"not JSON\n"
            destination.write_bytes(corrupt)
            with self.assertRaisesRegex(ValueError, "sovereignty/export-test/1"):
                pack.load_file(destination, row)
            with self.assertRaisesRegex(ValueError, "sovereignty/export-test/1"):
                pack.export_rows([raw], root)
            self.assertEqual(destination.read_bytes(), corrupt)


@unittest.skipUnless(os.environ.get("INFINITY_TEST_LEGACY_CONTENT_PACK") == "1", "requires an explicitly authorized disposable legacy database")
class LegacyCutover(unittest.TestCase):
    def test_cutover_preserves_all_existing_game_facts(self):
        inventory = json.loads(subprocess.check_output(["psql", "-XqAt", "-v", "ON_ERROR_STOP=1", "-f", str(pack.SQL / "export.sql")], text=True))
        self.assertTrue(inventory, "test database must contain historical packages")

        def facts():
            data = subprocess.check_output(["pg_dump", "--data-only", "--schema=game", "--exclude-table=game.lua_content_versions", "--no-owner", "--no-privileges"])
            return b"\n".join(line for line in data.splitlines() if not line.startswith((b"\\restrict ", b"\\unrestrict ")))

        before = facts()
        with tempfile.TemporaryDirectory(prefix="lua-pack-cutover-") as directory:
            command = [sys.executable, str(SCRIPT), "--pack-dir", directory]
            subprocess.run(command, check=True)
            self.assertEqual(facts(), before)
            subprocess.run(command + ["--cutover"], check=True)
            self.assertEqual(facts(), before)
            for raw in inventory:
                row = pack.decode_row(raw)
                pack.load_file(Path(directory) / (bytes(row["fingerprint"]).hex() + ".json"), row)
            # Files must be retained outside this test in an actual deployment.


if __name__ == "__main__":
    unittest.main()
