from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from typing import Any, Callable

JsonObject = dict[str, Any]
DEFAULT_DATA_PREFIX = "market-data/v1"
DEFAULT_CATALOG_PREFIX = "catalog/v1"


@dataclass(frozen=True)
class ObjectStore:
    remote: str
    data_prefix: str = DEFAULT_DATA_PREFIX
    catalog_prefix: str = DEFAULT_CATALOG_PREFIX

    def data_path(self, relative_path: str) -> str:
        return self.remote_path(self.data_prefix, relative_path)

    def catalog_path(self, partition: str) -> str:
        return self.remote_path(self.catalog_prefix, partition, "manifest.json")

    def remote_path(self, *parts: str) -> str:
        suffix = "/".join(_clean_part(part) for part in parts if _clean_part(part))
        remote = self.remote.rstrip("/")
        return f"{remote}/{suffix}" if suffix else remote


@dataclass(frozen=True)
class SyncAction:
    kind: str
    local_path: str
    remote_path: str
    byte_size: int | None = None
    sha256: str | None = None
    partition: str | None = None
    source_path: str | None = None

    def to_dict(self) -> JsonObject:
        payload: JsonObject = {
            "kind": self.kind,
            "local_path": self.local_path,
            "remote_path": self.remote_path,
        }
        if self.byte_size is not None:
            payload["byte_size"] = self.byte_size
        if self.sha256 is not None:
            payload["sha256"] = self.sha256
        if self.partition is not None:
            payload["partition"] = self.partition
        if self.source_path is not None:
            payload["source_path"] = self.source_path
        return payload


@dataclass(frozen=True)
class UploadPlan:
    actions: tuple[SyncAction, ...]
    manifest_payloads: dict[str, JsonObject]
    skipped_active_segments: int

    def to_dict(self) -> JsonObject:
        return {
            "actions": [action.to_dict() for action in self.actions],
            "skipped_active_segments": self.skipped_active_segments,
        }


@dataclass(frozen=True)
class FetchPlan:
    actions: tuple[SyncAction, ...]
    needs_remote_manifest: bool = False

    def to_dict(self) -> JsonObject:
        return {
            "actions": [action.to_dict() for action in self.actions],
            "needs_remote_manifest": self.needs_remote_manifest,
        }


Runner = Callable[[list[str]], subprocess.CompletedProcess[str]]


def build_upload_plan(
    *,
    market_data_root: str | Path,
    catalog_root: str | Path,
    store: ObjectStore,
    include_active: bool = False,
) -> UploadPlan:
    market_data_root = Path(market_data_root)
    catalog_root = Path(catalog_root)
    actions: list[SyncAction] = []
    manifest_payloads: dict[str, JsonObject] = {}
    skipped_active_segments = 0

    for manifest_path in sorted(catalog_root.rglob("manifest.json")):
        partition = manifest_path.parent.relative_to(catalog_root).as_posix()
        manifest = _read_json(manifest_path)
        closed_segments = []
        for segment in manifest.get("segments", []):
            if not isinstance(segment, dict):
                continue
            closed = bool(segment.get("closed"))
            if not closed and not include_active:
                skipped_active_segments += 1
                continue
            relative_path = str(segment["path"])
            local_path = market_data_root / relative_path
            if not local_path.exists():
                raise FileNotFoundError(f"missing segment file {local_path}")
            actions.append(
                SyncAction(
                    kind="upload_segment",
                    local_path=str(local_path),
                    remote_path=store.data_path(relative_path),
                    byte_size=local_path.stat().st_size,
                    sha256=str(segment.get("sha256") or file_sha256(local_path)),
                    partition=partition,
                    source_path=relative_path,
                )
            )
            closed_segments.append(segment)

        payload = {
            **manifest,
            "segments": closed_segments,
            "segment_count": len(closed_segments),
            "closed_segment_count": sum(1 for segment in closed_segments if segment.get("closed")),
            "active_segment_count": sum(1 for segment in closed_segments if not segment.get("closed")),
        }
        manifest_payloads[partition] = payload
        actions.append(
            SyncAction(
                kind="upload_manifest",
                local_path=str(manifest_path),
                remote_path=store.catalog_path(partition),
                byte_size=len(_manifest_bytes(payload)),
                partition=partition,
            )
        )

    return UploadPlan(
        actions=tuple(actions),
        manifest_payloads=manifest_payloads,
        skipped_active_segments=skipped_active_segments,
    )


def execute_upload_plan(
    plan: UploadPlan,
    *,
    rclone_bin: str = "rclone",
    runner: Runner | None = None,
) -> list[subprocess.CompletedProcess[str]]:
    runner = runner or _run_checked
    results: list[subprocess.CompletedProcess[str]] = []
    with tempfile.TemporaryDirectory(prefix="algo-mm-upload-manifests-") as tmpdir:
        tmp_root = Path(tmpdir)
        for action in plan.actions:
            if action.kind == "upload_segment":
                results.append(
                    runner([rclone_bin, "copyto", action.local_path, action.remote_path])
                )
            elif action.kind == "upload_manifest":
                if action.partition is None:
                    raise ValueError("manifest action missing partition")
                tmp_path = tmp_root / action.partition / "manifest.json"
                tmp_path.parent.mkdir(parents=True, exist_ok=True)
                tmp_path.write_bytes(_manifest_bytes(plan.manifest_payloads[action.partition]))
                results.append(
                    runner([rclone_bin, "copyto", str(tmp_path), action.remote_path])
                )
            else:
                raise ValueError(f"unsupported upload action {action.kind}")
    return results


def build_fetch_partition_plan(
    *,
    market_data_root: str | Path,
    catalog_root: str | Path,
    store: ObjectStore,
    partition: str,
    refresh_manifest: bool = False,
) -> FetchPlan:
    market_data_root = Path(market_data_root)
    catalog_root = Path(catalog_root)
    partition = _clean_partition(partition)
    manifest_path = catalog_root / partition / "manifest.json"
    actions: list[SyncAction] = []

    if refresh_manifest or not manifest_path.exists():
        actions.append(
            SyncAction(
                kind="download_manifest",
                local_path=str(manifest_path),
                remote_path=store.catalog_path(partition),
                partition=partition,
            )
        )
        if not manifest_path.exists():
            return FetchPlan(actions=tuple(actions), needs_remote_manifest=True)

    manifest = _read_json(manifest_path)
    for segment in manifest.get("segments", []):
        if not isinstance(segment, dict):
            continue
        relative_path = str(segment["path"])
        local_path = market_data_root / relative_path
        expected_hash = str(segment.get("sha256") or "")
        if local_path.exists() and (not expected_hash or file_sha256(local_path) == expected_hash):
            continue
        actions.append(
            SyncAction(
                kind="download_segment",
                local_path=str(local_path),
                remote_path=store.data_path(relative_path),
                byte_size=segment.get("byte_size"),
                sha256=expected_hash or None,
                partition=partition,
                source_path=relative_path,
            )
        )

    return FetchPlan(actions=tuple(actions), needs_remote_manifest=False)


def execute_fetch_plan(
    plan: FetchPlan,
    *,
    rclone_bin: str = "rclone",
    runner: Runner | None = None,
) -> list[subprocess.CompletedProcess[str]]:
    runner = runner or _run_checked
    results: list[subprocess.CompletedProcess[str]] = []
    for action in plan.actions:
        local_path = Path(action.local_path)
        local_path.parent.mkdir(parents=True, exist_ok=True)
        results.append(runner([rclone_bin, "copyto", action.remote_path, action.local_path]))
        if action.kind == "download_segment" and action.sha256:
            actual = file_sha256(local_path)
            if actual != action.sha256:
                raise ValueError(
                    f"downloaded checksum mismatch for {local_path}: "
                    f"expected {action.sha256}, got {actual}"
                )
    return results


def file_sha256(path: str | Path) -> str:
    digest = hashlib.sha256()
    with Path(path).open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main(argv: list[str] | None = None) -> int:
    parser = _arg_parser()
    args = parser.parse_args(argv)
    store = ObjectStore(
        remote=args.remote,
        data_prefix=args.data_prefix,
        catalog_prefix=args.catalog_prefix,
    )
    if args.command == "upload":
        plan = build_upload_plan(
            market_data_root=args.market_data_root,
            catalog_root=args.catalog_root,
            store=store,
            include_active=args.include_active,
        )
        if args.execute:
            execute_upload_plan(plan, rclone_bin=args.rclone_bin)
            print(json.dumps({"completed_actions": len(plan.actions)}, indent=2))
        else:
            print(json.dumps(plan.to_dict(), indent=2))
        return 0

    if args.command == "fetch-partition":
        plan = build_fetch_partition_plan(
            market_data_root=args.market_data_root,
            catalog_root=args.catalog_root,
            store=store,
            partition=args.partition,
            refresh_manifest=args.refresh_manifest,
        )
        if args.execute:
            execute_fetch_plan(plan, rclone_bin=args.rclone_bin)
            print(json.dumps({"completed_actions": len(plan.actions)}, indent=2))
        else:
            print(json.dumps(plan.to_dict(), indent=2))
        return 0

    parser.error("a command is required")
    return 2


def _arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="market-data-sync",
        description="Sync market-data segments and manifests to S3-compatible object storage.",
    )
    subparsers = parser.add_subparsers(dest="command")

    upload = subparsers.add_parser("upload", help="upload local closed segments and manifests")
    _add_common_storage_args(upload)
    upload.add_argument("--market-data-root", required=True)
    upload.add_argument("--catalog-root", required=True)
    upload.add_argument("--include-active", action="store_true")
    upload.add_argument("--execute", action="store_true")

    fetch = subparsers.add_parser(
        "fetch-partition",
        help="fetch a catalog partition and its segment files",
    )
    _add_common_storage_args(fetch)
    fetch.add_argument("--market-data-root", required=True)
    fetch.add_argument("--catalog-root", required=True)
    fetch.add_argument("--partition", required=True, help="EXCHANGE/INSTRUMENT/CHANNEL/DATE")
    fetch.add_argument("--refresh-manifest", action="store_true")
    fetch.add_argument("--execute", action="store_true")
    return parser


def _add_common_storage_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--remote", required=True, help="rclone remote, e.g. hetzner:bucket")
    parser.add_argument("--data-prefix", default=DEFAULT_DATA_PREFIX)
    parser.add_argument("--catalog-prefix", default=DEFAULT_CATALOG_PREFIX)
    parser.add_argument("--rclone-bin", default="rclone")


def _read_json(path: Path) -> JsonObject:
    with path.open(encoding="utf-8") as handle:
        return json.load(handle)


def _manifest_bytes(payload: JsonObject) -> bytes:
    return f"{json.dumps(payload, indent=2, sort_keys=True)}\n".encode("utf-8")


def _clean_part(part: str) -> str:
    return str(part).strip("/")


def _clean_partition(partition: str) -> str:
    parts = [_clean_part(part) for part in partition.split("/") if _clean_part(part)]
    if len(parts) != 4:
        raise ValueError("partition must have shape EXCHANGE/INSTRUMENT/CHANNEL/DATE")
    return "/".join(parts)


def _run_checked(argv: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, text=True, capture_output=True, check=True)


if __name__ == "__main__":
    raise SystemExit(main())
