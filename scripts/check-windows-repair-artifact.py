#!/usr/bin/env python3
"""Pass a pinned producer CI fixture to the existing Rust package reader."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

PAYLOAD = "hedgerow-repair-windows-x64-v1.hrp"
MAX_BYTES = 128 * 1024 * 1024 + 8192
MAX_ARCHIVE_BYTES = MAX_BYTES + 1024 * 1024
PRODUCERS = {
    "nimble-newt": "Ferdinand99/Nimble-Newt",
    "patient-partridge": "Ferdinand99/Patient-Partridge",
}


def copy_and_hash(source, target, limit):
    digest = hashlib.sha256()
    written = 0
    for chunk in iter(lambda: source.read(65536), b""):
        written += len(chunk)
        if written > limit:
            raise ValueError("fixture exceeds its declared limit")
        digest.update(chunk)
        target.write(chunk)
    return written, digest.hexdigest()


def check_fixture(archive, args, directory):
    if len(archive.namelist()) != 2 or set(archive.namelist()) != {"provenance.json", PAYLOAD}:
        raise ValueError("expected exactly the producer sidecar and unsigned payload")
    sidecar_info = archive.getinfo("provenance.json")
    payload_info = archive.getinfo(PAYLOAD)
    if not 0 < sidecar_info.file_size <= 4096 or not 0 < payload_info.file_size <= MAX_BYTES:
        raise ValueError("fixture entry exceeds its size limit")

    sidecar = json.loads(archive.read(sidecar_info))
    expected = {
        "app": args.app,
        "repository": PRODUCERS[args.app],
        "commit": args.commit,
        "version": args.version,
        "run_id": args.run_id,
        "run_attempt": args.run_attempt,
        "payload_bytes": payload_info.file_size,
    }
    if not isinstance(sidecar, dict) or any(sidecar.get(key) != value for key, value in expected.items()):
        raise ValueError("fixture provenance differs from the expected producer run")
    for key in ("installer_sha256", "payload_sha256"):
        if not re.fullmatch(r"[a-f0-9]{64}", str(sidecar.get(key))):
            raise ValueError(f"invalid {key} in fixture provenance")

    payload = directory / PAYLOAD
    with archive.open(payload_info) as source, payload.open("xb") as target:
        written, digest = copy_and_hash(source, target, payload_info.file_size)
    if written != payload_info.file_size or digest != sidecar["payload_sha256"]:
        raise ValueError("payload length or digest differs from the producer run")
    return payload


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="unmodified artifact ZIP from the producer CI run")
    parser.add_argument("--app", required=True, choices=PRODUCERS)
    parser.add_argument("--commit", required=True, help="full producer checkout commit")
    parser.add_argument("--version", required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--run-attempt", required=True)
    parser.add_argument("--artifact-digest", required=True, help="SHA-256 from the CI artifact record")
    args = parser.parse_args()
    digest = args.artifact_digest.removeprefix("sha256:")
    entries = (
        (args.commit, r"[a-f0-9]{40}"),
        (args.version, r"[0-9]+\.[0-9]+\.[0-9]+"),
        (args.run_id, r"[1-9][0-9]*"),
        (args.run_attempt, r"[1-9][0-9]*"),
        (digest, r"[a-f0-9]{64}"),
    )
    if not all(re.fullmatch(pattern, value) for value, pattern in entries):
        parser.error("expected exact producer commit, version, run and artifact digest")

    with tempfile.TemporaryDirectory(prefix="hedgerow-repair-reader-") as temporary:
        # Keep a private copy of the bytes whose CI digest was checked.
        with args.archive.open("rb") as source, tempfile.TemporaryFile(dir=temporary) as snapshot:
            written, checked_digest = copy_and_hash(source, snapshot, MAX_ARCHIVE_BYTES)
            if written == 0 or checked_digest != digest:
                parser.error("ZIP digest differs from the CI artifact record")
            snapshot.seek(0)
            with zipfile.ZipFile(snapshot) as archive:
                payload = check_fixture(archive, args, Path(temporary))
        env = dict(os.environ, HEDGEROW_REPAIR_PACKAGE=str(payload),
                   HEDGEROW_REPAIR_APP=args.app, HEDGEROW_REPAIR_VERSION=args.version)
        result = subprocess.run(
            ["cargo", "test", "--locked", "-p", "hedgerow-platform", "--lib",
             "winrepair::tests::reads_external_unsigned_repair_package", "--", "--ignored", "--exact"],
            cwd=Path(__file__).resolve().parents[1],
            check=True,
            env=env,
            stdout=subprocess.PIPE,
            text=True,
        )
        print(result.stdout, end="")
        if "1 passed;" not in result.stdout:
            raise RuntimeError("the exact Rust reader test did not pass")


if __name__ == "__main__":
    main()
