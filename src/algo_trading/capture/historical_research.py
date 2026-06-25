from __future__ import annotations

import argparse
from dataclasses import dataclass
from datetime import datetime, timezone
import hashlib
import json
import posixpath
from pathlib import Path
import shlex
import subprocess
import tempfile
import time
from typing import Any, Callable, Sequence

from algo_trading.capture import Capturer, DataCaptureSpec
from algo_trading.capture.historical_dispatch import parse_timestamp_ns, split_by_utc_day, split_instrument
from algo_trading.market_data.sync import (
    FetchPlan,
    ObjectStore,
    build_fetch_partition_plan,
    execute_fetch_plan,
)

JsonObject = dict[str, Any]
DEFAULT_CHANNEL = "default"
Runner = Callable[[list[str]], subprocess.CompletedProcess[str]]


@dataclass(frozen=True)
class HistoricalResearchConfig:
    market_data_root: str | Path
    catalog_root: str | Path
    remote: str | None = None
    data_prefix: str = "market-data/v1"
    catalog_prefix: str = "catalog/v1"
    market_data_config_path: str | Path | None = None
    signal_dump_binary_path: str | Path | Sequence[str | Path] | None = None
    rclone_bin: str = "rclone"

    @classmethod
    def from_file(cls, path: str | Path) -> "HistoricalResearchConfig":
        with Path(path).open(encoding="utf-8") as handle:
            return cls.from_dict(json.load(handle), base_dir=Path(path).resolve().parent)

    @classmethod
    def from_dict(
        cls,
        data: JsonObject,
        *,
        base_dir: Path | None = None,
    ) -> "HistoricalResearchConfig":
        if not isinstance(data, dict):
            raise ValueError("historical research config must be a JSON object")
        base_dir = base_dir or Path.cwd()
        return cls(
            market_data_root=_required_path(data, "market_data_root", base_dir=base_dir),
            catalog_root=_required_path(data, "catalog_root", base_dir=base_dir),
            remote=_optional_str(data.get("remote")),
            data_prefix=str(data.get("data_prefix", "market-data/v1")),
            catalog_prefix=str(data.get("catalog_prefix", "catalog/v1")),
            market_data_config_path=_optional_path(
                data.get("market_data_config_path"),
                base_dir=base_dir,
            ),
            signal_dump_binary_path=_optional_command(data.get("signal_dump_binary_path")),
            rclone_bin=str(data.get("rclone_bin", "rclone")),
        )

    @property
    def object_store(self) -> ObjectStore:
        if self.remote is None:
            raise ValueError("remote is required for object-store fetches")
        return ObjectStore(
            remote=self.remote,
            data_prefix=self.data_prefix,
            catalog_prefix=self.catalog_prefix,
        )


class HistoricalResearchClient:
    """Notebook-friendly helper for fetching market data and running SignalDump."""

    def __init__(self, config: HistoricalResearchConfig) -> None:
        self.config = config

    def partitions_for_range(
        self,
        instruments: Sequence[str],
        *,
        start: str | int,
        end: str | int,
        channel: str = DEFAULT_CHANNEL,
    ) -> list[str]:
        return partitions_for_range(instruments, start=start, end=end, channel=channel)

    def prefetch(
        self,
        instruments: Sequence[str],
        *,
        start: str | int,
        end: str | int,
        channel: str = DEFAULT_CHANNEL,
        execute: bool = True,
        refresh_manifest: bool = False,
        runner: Runner | None = None,
    ) -> list[FetchPlan]:
        plans: list[FetchPlan] = []
        for partition in self.partitions_for_range(
            instruments,
            start=start,
            end=end,
            channel=channel,
        ):
            plan = build_fetch_partition_plan(
                market_data_root=self.config.market_data_root,
                catalog_root=self.config.catalog_root,
                store=self.config.object_store,
                partition=partition,
                refresh_manifest=refresh_manifest,
            )
            plans.append(plan)
            if execute:
                if plan.needs_remote_manifest or refresh_manifest:
                    manifest_plan = FetchPlan(
                        actions=tuple(
                            action
                            for action in plan.actions
                            if action.kind == "download_manifest"
                        ),
                        needs_remote_manifest=plan.needs_remote_manifest,
                    )
                    if manifest_plan.actions:
                        execute_fetch_plan(
                            manifest_plan,
                            rclone_bin=self.config.rclone_bin,
                            runner=runner,
                        )
                    followup = build_fetch_partition_plan(
                        market_data_root=self.config.market_data_root,
                        catalog_root=self.config.catalog_root,
                        store=self.config.object_store,
                        partition=partition,
                    )
                    execute_fetch_plan(
                        followup,
                        rclone_bin=self.config.rclone_bin,
                        runner=runner,
                    )
                    plans.append(followup)
                else:
                    execute_fetch_plan(
                        plan,
                        rclone_bin=self.config.rclone_bin,
                        runner=runner,
                    )
        return plans

    def signal_dump(
        self,
        spec: DataCaptureSpec | JsonObject,
        *,
        output_path: str | Path | None = None,
        fetch: bool = True,
        channel: str = DEFAULT_CHANNEL,
        refresh_manifest: bool = False,
        fetch_runner: Runner | None = None,
    ) -> subprocess.CompletedProcess[str]:
        payload = data_capture_spec_dict(spec)
        if output_path is not None:
            payload["output_path"] = str(output_path)
        if "output_path" not in payload:
            raise ValueError("signal_dump requires output_path or a spec with output_path")
        instruments = instruments_from_spec(payload)
        start = payload.get("start_ts")
        end = payload.get("end_ts")
        if start is None or end is None:
            raise ValueError("signal dump spec requires start_ts and end_ts")

        if fetch:
            self.prefetch(
                instruments,
                start=start,
                end=end,
                channel=channel,
                execute=True,
                refresh_manifest=refresh_manifest,
                runner=fetch_runner,
            )

        env: dict[str, str | Path] = {
            "MARKET_DATA_ROOT": self.config.market_data_root,
        }
        if self.config.market_data_config_path is not None:
            env["MARKET_DATA_CONFIG"] = self.config.market_data_config_path

        return Capturer.capture_json(
            json.dumps(payload, separators=(",", ":")),
            binary_path=self.config.signal_dump_binary_path,
            env=env,
        )


@dataclass(frozen=True)
class RemoteHistoricalResearchConfig:
    host: str
    user: str | None = "root"
    ssh_port: int = 22
    ssh_args: tuple[str, ...] = ("-o", "BatchMode=yes")
    repo_path: str | Path = "/srv/algo-mm"
    market_data_root: str | Path = "/data/market_data"
    catalog_root: str | Path = "/data/algo-mm-catalog"
    remote: str = "hetzner:algo-trading"
    data_prefix: str = "market-data/v1"
    catalog_prefix: str = "catalog/v1"
    remote_rclone_config_path: str | Path = "/etc/algo-mm/rclone.conf"
    remote_output_root: str | Path = "/data/historical_outputs"
    signal_dump_command: str = "target/release/signal_dump"
    python_bin: str = "python3"

    @classmethod
    def from_deployment_files(
        cls,
        host_config_path: str | Path,
        services_config_path: str | Path,
    ) -> "RemoteHistoricalResearchConfig":
        host_config = _read_json(Path(host_config_path))
        services_config = _read_json(Path(services_config_path))
        return cls(
            host=str(host_config["host"]),
            user=_optional_str(host_config.get("ssh_user", "root")),
            ssh_port=int(host_config.get("ssh_port", 22)),
            ssh_args=tuple(
                str(arg)
                for arg in host_config.get("ssh_args", ["-o", "BatchMode=yes"])
            ),
            repo_path=str(
                host_config.get("repo_path")
                or services_config.get("repo_path", "/srv/algo-mm")
            ),
            market_data_root=str(
                services_config.get("market_data_root", "/data/market_data")
            ),
            catalog_root=str(services_config.get("catalog_root", "/data/algo-mm-catalog")),
            remote=str(services_config.get("rclone_remote", "hetzner:algo-trading")),
            data_prefix=str(services_config.get("data_prefix", "market-data/v1")),
            catalog_prefix=str(services_config.get("catalog_prefix", "catalog/v1")),
            remote_rclone_config_path=str(
                host_config.get("remote_rclone_config_path", "/etc/algo-mm/rclone.conf")
            ),
        )

    @property
    def ssh_target(self) -> str:
        if self.user:
            return f"{self.user}@{self.host}"
        return self.host


class RemoteHistoricalResearchClient:
    """Run captures on a remote historical host and copy the CSV back locally."""

    def __init__(self, config: RemoteHistoricalResearchConfig) -> None:
        self.config = config

    def capture_data(
        self,
        spec: DataCaptureSpec | JsonObject,
        *,
        output_path: str | Path | None = None,
        channel: str = DEFAULT_CHANNEL,
        prefetch: bool = True,
        refresh_manifest: bool = True,
        runner: Runner | None = None,
    ) -> subprocess.CompletedProcess[str]:
        runner = runner or _run_checked
        payload = data_capture_spec_dict(spec)
        local_output_path = _local_output_path(spec, payload, output_path)
        local_output_path.parent.mkdir(parents=True, exist_ok=True)

        instruments = instruments_from_spec(payload)
        start = payload.get("start_ts")
        end = payload.get("end_ts")
        if start is None or end is None:
            raise ValueError("remote capture spec requires start_ts and end_ts")

        job_id = _remote_capture_job_id(payload)
        remote_dir = _posix_join(str(self.config.remote_output_root), job_id)
        remote_spec_path = _posix_join(remote_dir, "spec.json")
        remote_output_path = _posix_join(remote_dir, "capture.csv")
        payload["output_path"] = remote_output_path

        with tempfile.TemporaryDirectory(prefix="algo-mm-remote-capture-") as tmpdir:
            spec_path = Path(tmpdir) / "spec.json"
            spec_path.write_text(
                f"{json.dumps(payload, indent=2, sort_keys=True)}\n",
                encoding="utf-8",
            )
            runner(self._ssh_argv(f"mkdir -p {shlex.quote(remote_dir)}"))
            runner(self._scp_to_argv(spec_path, remote_spec_path))

        if prefetch:
            runner(
                self._ssh_argv(
                    _join_remote_commands_in_dir(
                        str(self.config.repo_path),
                        [
                            self._remote_prefetch_command(
                                instruments=instruments,
                                start=str(start),
                                end=str(end),
                                channel=channel,
                                refresh_manifest=refresh_manifest,
                            )
                        ],
                    )
                )
            )

        remote_start = time.perf_counter()
        runner(
            self._ssh_argv(
                _join_remote_commands_in_dir(
                    str(self.config.repo_path),
                    [self._remote_signal_dump_command(remote_spec_path)],
                )
            )
        )
        remote_elapsed = time.perf_counter() - remote_start
        remote_completed_at = datetime.now(timezone.utc).isoformat(
            timespec="seconds"
        )
        print(
            "remote capture completed at "
            f"{remote_completed_at} in {remote_elapsed:.3f}s",
            flush=True,
        )

        copy_start = time.perf_counter()
        runner(self._scp_from_argv(remote_output_path, local_output_path))
        copy_elapsed = time.perf_counter() - copy_start
        print(
            f"remote capture copied back to {local_output_path} "
            f"in {copy_elapsed:.3f}s",
            flush=True,
        )
        return subprocess.CompletedProcess(
            args=self._ssh_argv(self._remote_signal_dump_command(remote_spec_path)),
            returncode=0,
            stdout=f"remote capture copied to {local_output_path}\n",
            stderr="",
        )

    def _remote_prefetch_command(
        self,
        *,
        instruments: Sequence[str],
        start: str,
        end: str,
        channel: str,
        refresh_manifest: bool,
    ) -> str:
        args = [
            self.config.python_bin,
            "scripts/historical_research.py",
            "prefetch",
            "--market-data-root",
            str(self.config.market_data_root),
            "--catalog-root",
            str(self.config.catalog_root),
            "--remote",
            self.config.remote,
            "--data-prefix",
            self.config.data_prefix,
            "--catalog-prefix",
            self.config.catalog_prefix,
            "--start",
            start,
            "--end",
            end,
            "--channel",
            channel,
            "--execute",
        ]
        if refresh_manifest:
            args.append("--refresh-manifest")
        for instrument in instruments:
            args.extend(["--instrument", instrument])

        prefix = (
            f"RCLONE_CONFIG={shlex.quote(str(self.config.remote_rclone_config_path))} "
            "PYTHONPATH=src "
        )
        return prefix + " ".join(shlex.quote(str(arg)) for arg in args)

    def _remote_signal_dump_command(self, remote_spec_path: str) -> str:
        return (
            f"MARKET_DATA_ROOT={shlex.quote(str(self.config.market_data_root))} "
            f"{self.config.signal_dump_command} --spec {shlex.quote(remote_spec_path)}"
        )

    def _ssh_argv(self, command: str) -> list[str]:
        argv = ["ssh", *self.config.ssh_args]
        if self.config.ssh_port != 22:
            argv.extend(["-p", str(self.config.ssh_port)])
        argv.extend([self.config.ssh_target, command])
        return argv

    def _scp_to_argv(self, local_path: str | Path, remote_path: str) -> list[str]:
        argv = ["scp", "-C", *self.config.ssh_args]
        if self.config.ssh_port != 22:
            argv.extend(["-P", str(self.config.ssh_port)])
        argv.extend([str(local_path), f"{self.config.ssh_target}:{remote_path}"])
        return argv

    def _scp_from_argv(self, remote_path: str, local_path: str | Path) -> list[str]:
        argv = ["scp", "-C", *self.config.ssh_args]
        if self.config.ssh_port != 22:
            argv.extend(["-P", str(self.config.ssh_port)])
        argv.extend([f"{self.config.ssh_target}:{remote_path}", str(local_path)])
        return argv


def main(argv: list[str] | None = None) -> int:
    parser = _arg_parser()
    args = parser.parse_args(argv)
    if args.command == "partitions":
        partitions = partitions_for_range(
            args.instrument,
            start=args.start,
            end=args.end,
            channel=args.channel,
        )
        print(json.dumps({"partitions": partitions}, indent=2))
        return 0

    if args.command == "prefetch":
        client = HistoricalResearchClient(
            HistoricalResearchConfig(
                market_data_root=args.market_data_root,
                catalog_root=args.catalog_root,
                remote=args.remote,
                data_prefix=args.data_prefix,
                catalog_prefix=args.catalog_prefix,
                rclone_bin=args.rclone_bin,
            )
        )
        plans = client.prefetch(
            args.instrument,
            start=args.start,
            end=args.end,
            channel=args.channel,
            execute=args.execute,
            refresh_manifest=args.refresh_manifest,
        )
        print(json.dumps({"plans": [plan.to_dict() for plan in plans]}, indent=2))
        return 0

    parser.error("a command is required")
    return 2


def partitions_for_range(
    instruments: Sequence[str],
    *,
    start: str | int,
    end: str | int,
    channel: str = DEFAULT_CHANNEL,
) -> list[str]:
    start_ns = parse_timestamp_ns(start)
    end_ns = parse_timestamp_ns(end)
    partitions: list[str] = []
    seen: set[str] = set()
    for instrument in instruments:
        exchange, market_instrument = split_instrument(instrument)
        for shard_start, _ in split_by_utc_day(start_ns, end_ns):
            date = _date_from_ns(shard_start)
            partition = f"{exchange}/{market_instrument}/{channel}/{date}"
            if partition not in seen:
                seen.add(partition)
                partitions.append(partition)
    return partitions


def data_capture_spec_dict(spec: DataCaptureSpec | JsonObject) -> JsonObject:
    if isinstance(spec, DataCaptureSpec):
        return spec.to_dict()
    return json.loads(json.dumps(spec))


def instruments_from_spec(spec: JsonObject) -> list[str]:
    feeds = spec.get("feeds")
    instruments: list[str] = []
    if not isinstance(feeds, list):
        raise ValueError("spec must include feeds")
    for feed in feeds:
        if not isinstance(feed, dict) or not isinstance(feed.get("instrument"), str):
            raise ValueError("each feed must include an instrument")
        instruments.append(feed["instrument"])
    return instruments


def _local_output_path(
    spec: DataCaptureSpec | JsonObject,
    payload: JsonObject,
    output_path: str | Path | None,
) -> Path:
    if output_path is not None:
        return Path(output_path)
    payload_output_path = payload.get("output_path")
    if isinstance(payload_output_path, str):
        return Path(payload_output_path)
    if isinstance(spec, DataCaptureSpec) and spec.output_path is not None:
        return Path(spec.output_path)
    raise ValueError("remote capture requires output_path or a spec with output_path")


def _remote_capture_job_id(spec: JsonObject) -> str:
    name = spec.get("name")
    if isinstance(name, str) and name:
        return _safe_remote_name(name)
    digest = hashlib.sha256(
        json.dumps(spec, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()[:15]
    return digest


def _safe_remote_name(value: str) -> str:
    safe = "".join(ch if ch.isalnum() or ch in "._-" else "_" for ch in value)
    return safe.strip("._-") or _remote_capture_job_id({"name": None, "value": value})


def _posix_join(*parts: str) -> str:
    cleaned = [str(part) for part in parts if str(part)]
    if not cleaned:
        return ""
    return posixpath.join(
        cleaned[0].rstrip("/"),
        *(part.strip("/") for part in cleaned[1:] if part.strip("/")),
    )


def _join_remote_commands(commands: Sequence[str]) -> str:
    return " && ".join(f"({command})" for command in commands)


def _join_remote_commands_in_dir(directory: str, commands: Sequence[str]) -> str:
    return f"cd {shlex.quote(directory)} && {_join_remote_commands(commands)}"


def _read_json(path: Path) -> JsonObject:
    with path.open(encoding="utf-8") as handle:
        return json.load(handle)


def _run_checked(argv: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, text=True, capture_output=True, check=True)


def _date_from_ns(timestamp_ns: int) -> str:
    from datetime import UTC, datetime

    return datetime.fromtimestamp(timestamp_ns // 1_000_000_000, UTC).date().isoformat()


def _arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="historical-research",
        description="Notebook-oriented helpers for fetching market data and running signal dumps.",
    )
    subparsers = parser.add_subparsers(dest="command")

    partitions = subparsers.add_parser(
        "partitions",
        help="print object-store/catalog partitions needed for a time range",
    )
    _add_range_args(partitions)

    prefetch = subparsers.add_parser(
        "prefetch",
        help="fetch market-data partitions into a local research cache",
    )
    _add_range_args(prefetch)
    prefetch.add_argument("--market-data-root", required=True)
    prefetch.add_argument("--catalog-root", required=True)
    prefetch.add_argument("--remote", required=True, help="rclone remote, e.g. hetzner:bucket")
    prefetch.add_argument("--data-prefix", default="market-data/v1")
    prefetch.add_argument("--catalog-prefix", default="catalog/v1")
    prefetch.add_argument("--rclone-bin", default="rclone")
    prefetch.add_argument("--refresh-manifest", action="store_true")
    prefetch.add_argument("--execute", action="store_true")
    return parser


def _add_range_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--instrument",
        action="append",
        required=True,
        help="instrument to fetch, e.g. KURU.MONUSDC; repeat for multiple feeds",
    )
    parser.add_argument("--start", required=True)
    parser.add_argument("--end", required=True)
    parser.add_argument("--channel", default=DEFAULT_CHANNEL)


def _optional_str(value: Any) -> str | None:
    if value is None:
        return None
    return str(value)


def _required_path(data: JsonObject, key: str, *, base_dir: Path) -> Path:
    if key not in data:
        raise ValueError(f"{key} is required")
    return _resolve_path(data[key], base_dir=base_dir)


def _optional_path(value: Any, *, base_dir: Path) -> Path | None:
    if value is None:
        return None
    return _resolve_path(value, base_dir=base_dir)


def _resolve_path(value: Any, *, base_dir: Path) -> Path:
    path = Path(str(value))
    if not path.is_absolute():
        path = base_dir / path
    return path


def _optional_command(value: Any) -> str | Path | Sequence[str | Path] | None:
    if value is None:
        return None
    if isinstance(value, list):
        return [str(part) for part in value]
    return str(value)


if __name__ == "__main__":
    raise SystemExit(main())
