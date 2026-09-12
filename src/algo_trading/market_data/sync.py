from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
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
        if remote.endswith(":"):
            return f"{remote}{suffix}" if suffix else remote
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
class UploadedSegment:
    remote_path: str
    source_path: str | None
    byte_size: int
    sha256: str
    uploaded_at_ns: int

    @classmethod
    def from_dict(cls, remote_path: str, payload: JsonObject) -> "UploadedSegment":
        byte_size = payload.get("byte_size")
        uploaded_at_ns = payload.get("uploaded_at_ns")
        sha256 = payload.get("sha256")
        if not isinstance(byte_size, int):
            raise ValueError(f"upload state record for {remote_path} is missing byte_size")
        if not isinstance(uploaded_at_ns, int):
            raise ValueError(f"upload state record for {remote_path} is missing uploaded_at_ns")
        if not isinstance(sha256, str) or not sha256:
            raise ValueError(f"upload state record for {remote_path} is missing sha256")
        source_path = payload.get("source_path")
        if source_path is not None and not isinstance(source_path, str):
            raise ValueError(f"upload state record for {remote_path} has invalid source_path")
        return cls(
            remote_path=remote_path,
            source_path=source_path,
            byte_size=byte_size,
            sha256=sha256,
            uploaded_at_ns=uploaded_at_ns,
        )

    def to_dict(self) -> JsonObject:
        payload: JsonObject = {
            "byte_size": self.byte_size,
            "sha256": self.sha256,
            "uploaded_at_ns": self.uploaded_at_ns,
        }
        if self.source_path is not None:
            payload["source_path"] = self.source_path
        return payload


class UploadState:
    schema_version = 1

    def __init__(self, segments: dict[str, UploadedSegment] | None = None) -> None:
        self.segments = segments or {}

    @classmethod
    def load(cls, path: str | Path) -> "UploadState":
        path = Path(path)
        if not path.exists():
            return cls()
        payload = _read_json(path)
        if payload.get("schema_version") != cls.schema_version:
            raise ValueError(f"unsupported upload state schema_version in {path}")
        raw_segments = payload.get("segments", {})
        if not isinstance(raw_segments, dict):
            raise ValueError(f"upload state segments must be an object in {path}")
        segments: dict[str, UploadedSegment] = {}
        for remote_path, record in raw_segments.items():
            if not isinstance(remote_path, str) or not isinstance(record, dict):
                raise ValueError(f"invalid upload state record in {path}")
            segments[remote_path] = UploadedSegment.from_dict(remote_path, record)
        return cls(segments)

    def has_uploaded(self, action: SyncAction) -> bool:
        if action.kind != "upload_segment":
            return False
        if action.byte_size is None or action.sha256 is None:
            return False
        segment = self.segments.get(action.remote_path)
        return (
            segment is not None
            and segment.byte_size == action.byte_size
            and segment.sha256 == action.sha256
        )

    def mark_uploaded(self, action: SyncAction, *, uploaded_at_ns: int | None = None) -> None:
        if action.kind != "upload_segment":
            return
        if action.byte_size is None or action.sha256 is None:
            return
        self.segments[action.remote_path] = UploadedSegment(
            remote_path=action.remote_path,
            source_path=action.source_path,
            byte_size=action.byte_size,
            sha256=action.sha256,
            uploaded_at_ns=uploaded_at_ns or time.time_ns(),
        )

    def write(self, path: str | Path) -> None:
        path = Path(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        payload = {
            "schema_version": self.schema_version,
            "segments": {
                remote_path: segment.to_dict()
                for remote_path, segment in sorted(self.segments.items())
            },
        }
        with tempfile.NamedTemporaryFile(
            "w",
            encoding="utf-8",
            dir=path.parent,
            prefix=f".{path.name}.",
            suffix=".tmp",
            delete=False,
        ) as handle:
            json.dump(payload, handle, indent=2, sort_keys=True)
            handle.write("\n")
            tmp_path = Path(handle.name)
        tmp_path.replace(path)


@dataclass(frozen=True)
class UploadPlan:
    actions: tuple[SyncAction, ...]
    manifest_payloads: dict[str, JsonObject]
    skipped_active_segments: int
    skipped_uploaded_segments: int = 0

    def to_dict(self) -> JsonObject:
        return {
            "actions": [action.to_dict() for action in self.actions],
            "skipped_active_segments": self.skipped_active_segments,
            "skipped_uploaded_segments": self.skipped_uploaded_segments,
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
    upload_state: UploadState | None = None,
    manifest_first: bool = False,
    max_segment_uploads: int | None = None,
) -> UploadPlan:
    market_data_root = Path(market_data_root)
    catalog_root = Path(catalog_root)
    actions: list[SyncAction] = []
    manifest_payloads: dict[str, JsonObject] = {}
    skipped_active_segments = 0
    skipped_uploaded_segments = 0
    segment_uploads = 0

    for manifest_path in sorted(catalog_root.rglob("manifest.json")):
        partition = manifest_path.parent.relative_to(catalog_root).as_posix()
        manifest = _read_json(manifest_path)
        closed_segments = []
        partition_actions: list[SyncAction] = []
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
            action = SyncAction(
                kind="upload_segment",
                local_path=str(local_path),
                remote_path=store.data_path(relative_path),
                byte_size=local_path.stat().st_size,
                sha256=str(segment.get("sha256") or file_sha256(local_path)),
                partition=partition,
                source_path=relative_path,
            )
            if upload_state is not None and upload_state.has_uploaded(action):
                skipped_uploaded_segments += 1
            elif max_segment_uploads is not None and segment_uploads >= max_segment_uploads:
                pass
            else:
                partition_actions.append(action)
                segment_uploads += 1
            closed_segments.append(segment)

        payload = {
            **manifest,
            "segments": closed_segments,
            "segment_count": len(closed_segments),
            "closed_segment_count": sum(1 for segment in closed_segments if segment.get("closed")),
            "active_segment_count": sum(1 for segment in closed_segments if not segment.get("closed")),
        }
        manifest_payloads[partition] = payload
        manifest_action = SyncAction(
            kind="upload_manifest",
            local_path=str(manifest_path),
            remote_path=store.catalog_path(partition),
            byte_size=len(_manifest_bytes(payload)),
            partition=partition,
        )
        if manifest_first:
            actions.append(manifest_action)
            actions.extend(partition_actions)
        else:
            actions.extend(partition_actions)
            actions.append(manifest_action)

    return UploadPlan(
        actions=tuple(actions),
        manifest_payloads=manifest_payloads,
        skipped_active_segments=skipped_active_segments,
        skipped_uploaded_segments=skipped_uploaded_segments,
    )


def execute_upload_plan(
    plan: UploadPlan,
    *,
    rclone_bin: str = "rclone",
    runner: Runner | None = None,
    upload_state: UploadState | None = None,
    upload_state_path: str | Path | None = None,
) -> list[subprocess.CompletedProcess[str]]:
    runner = runner or _run_checked
    results: list[subprocess.CompletedProcess[str]] = []
    state_dirty = False
    with tempfile.TemporaryDirectory(prefix="algo-mm-upload-manifests-") as tmpdir:
        tmp_root = Path(tmpdir)
        for action in plan.actions:
            if action.kind == "upload_segment":
                results.append(
                    runner([rclone_bin, "copyto", action.local_path, action.remote_path])
                )
                if upload_state is not None:
                    upload_state.mark_uploaded(action)
                    state_dirty = True
                    if upload_state_path is not None:
                        upload_state.write(upload_state_path)
                        state_dirty = False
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
    if state_dirty and upload_state is not None and upload_state_path is not None:
        upload_state.write(upload_state_path)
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
        upload_state_path = None
        upload_state = None
        if not args.no_upload_state:
            upload_state_path = (
                Path(args.state_path)
                if args.state_path
                else Path(args.catalog_root) / "upload-state.json"
            )
            upload_state = UploadState.load(upload_state_path)
        plan = build_upload_plan(
            market_data_root=args.market_data_root,
            catalog_root=args.catalog_root,
            store=store,
            include_active=args.include_active,
            upload_state=upload_state,
            manifest_first=args.manifest_first,
            max_segment_uploads=args.max_segment_uploads,
        )
        if args.execute:
            execute_upload_plan(
                plan,
                rclone_bin=args.rclone_bin,
                upload_state=upload_state,
                upload_state_path=upload_state_path,
            )
            print(
                json.dumps(
                    {
                        "completed_actions": len(plan.actions),
                        "skipped_active_segments": plan.skipped_active_segments,
                        "skipped_uploaded_segments": plan.skipped_uploaded_segments,
                    },
                    indent=2,
                )
            )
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
    upload.add_argument(
        "--manifest-first",
        action="store_true",
        help="upload manifest files before segment files",
    )
    upload.add_argument(
        "--max-segment-uploads",
        type=int,
        help="limit segment uploads in this run; manifests are still uploaded",
    )
    upload.add_argument(
        "--state-path",
        help="upload state JSON path; defaults to CATALOG_ROOT/upload-state.json",
    )
    upload.add_argument(
        "--no-upload-state",
        action="store_true",
        help="disable segment upload-state filtering",
    )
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
