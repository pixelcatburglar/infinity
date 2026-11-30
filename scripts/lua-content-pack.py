#!/usr/bin/env python3
"""Authenticated pre-upgrade Lua package export; optional explicit locked cutover.

Uses Python's standard library and psql. Connection settings come from libpq's
PG* environment or service configuration, never command-line credentials.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import uuid

SQL = Path(__file__).resolve().parents[1] / "crates/storage/src/dao/lua_content"


def fingerprint(row):
    digest = hashlib.sha256()
    for key in ("compiler_identity", "namespace", "version", "registration", "source", "data"):
        part = row[key].encode("utf-8") if isinstance(row[key], str) else bytes(row[key])
        digest.update(len(part).to_bytes(8, "big"))
        digest.update(part)
    return digest.digest()


def authenticate(row):
    identity = f"{row['namespace']}/{row['version']}"
    if (row["schema_version"] != 1 or not row["namespace"] or not row["version"]
            or not row["compiler_identity"] or fingerprint(row) != bytes(row["fingerprint"])):
        raise ValueError(f"retained content pack {identity}: incompatible identity or digest mismatch")


def decode_row(raw):
    try:
        row = dict(raw)
        for key in ("fingerprint", "registration", "source", "data"):
            row[key] = list(bytes.fromhex(row[key]))
        authenticate(row)
        return row
    except (ValueError, TypeError, KeyError) as error:
        raise ValueError(f"retained content pack {raw.get('namespace')}/{raw.get('version')}: invalid historical row") from error


def load_file(path, expected):
    try:
        # Windows _commit/FlushFileBuffers requires a writable handle.
        with path.open("r+" if os.name == "nt" else "r", encoding="utf-8") as source:
            actual = json.load(source)
            authenticate(actual)
            if actual != expected:
                raise ValueError("wrong file identity or bytes")
            os.fsync(source.fileno())
    except (OSError, ValueError, TypeError, KeyError) as error:
        raise ValueError(f"retained content pack {expected['namespace']}/{expected['version']}: file authentication failed") from error


def publish_file(source, destination):
    if os.name == "nt":
        import ctypes
        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        move = kernel32.MoveFileExW
        move.argtypes = (ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32)
        move.restype = ctypes.c_int
        # Win32 MoveFileExW: return only after the move reaches disk; never replace.
        MOVEFILE_WRITE_THROUGH = 0x8
        if not move(str(source), str(destination), MOVEFILE_WRITE_THROUGH):
            raise ctypes.WinError(ctypes.get_last_error())
    else:
        os.link(source, destination)


def export_rows(rows, root):
    root.mkdir(parents=True, exist_ok=True)
    for raw in rows:
        row = decode_row(raw)
        destination = root / (bytes(row["fingerprint"]).hex() + ".json")
        if destination.exists():
            load_file(destination, row)
            continue
        temporary = None
        try:
            with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=root, delete=False) as output:
                temporary = Path(output.name)
                json.dump(row, output, ensure_ascii=True, separators=(",", ":"))
                output.flush()
                os.fsync(output.fileno())
            load_file(temporary, row)
            try:
                publish_file(temporary, destination)
            except FileExistsError:
                load_file(destination, row)
        finally:
            if temporary is not None:
                temporary.unlink(missing_ok=True)
        load_file(destination, row)
    # Unix needs directory fsync; Windows publish_file makes the move write-through.
    if os.name != "nt":
        absolute = root.resolve()
        for directory in (absolute, *absolute.parents):
            descriptor = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)


class Session:
    def __init__(self, executable):
        self.process = subprocess.Popen([executable, "-X", "-qAt", "-v", "ON_ERROR_STOP=1"],
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        text=True, encoding="utf-8")

    def command(self, sql):
        marker = "content_pack_" + uuid.uuid4().hex
        self.process.stdin.write(sql + "\n\\echo " + marker + "\n")
        self.process.stdin.flush()
        lines = []
        for line in self.process.stdout:
            if line.rstrip("\n") == marker:
                return "\n".join(lines)
            lines.append(line.rstrip("\n"))
        raise RuntimeError("psql stopped; transaction was not completed (see psql error above)")

    def close(self):
        if self.process.poll() is None:
            self.process.stdin.close()  # EOF rolls back an uncommitted transaction.
        self.process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack-dir", type=Path, required=True)
    parser.add_argument("--psql", default="psql")
    parser.add_argument("--cutover", action="store_true", help="explicitly remove legacy payload columns after locked verification")
    args = parser.parse_args()
    session = Session(args.psql)
    try:
        session.command((SQL / "export_lock.sql").read_text())
        query = (SQL / "export.sql").read_text()
        inventory = json.loads(session.command(query))
        export_rows(inventory, args.pack_dir)
        # The same lock is held throughout export, verification and this recheck.
        if json.loads(session.command(query)) != inventory:
            raise RuntimeError("locked Lua package inventory changed; refusing cutover")
        for raw in inventory:
            row = decode_row(raw)
            load_file(args.pack_dir / (bytes(row["fingerprint"]).hex() + ".json"), row)
        session.command((SQL / ("export_cutover.sql" if args.cutover else "export_abort.sql")).read_text())
        print(f"Authenticated {len(inventory)} retained packages; " + ("cutover committed" if args.cutover else "export only; database unchanged"))
    finally:
        session.close()


if __name__ == "__main__":
    main()
