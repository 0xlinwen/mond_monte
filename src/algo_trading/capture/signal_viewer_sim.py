from __future__ import annotations

import argparse
import os
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import shutil
import time
from typing import Any, Sequence

from algo_trading.capture import build_signal_viewer
from algo_trading.capture.signal_viewer import SignalViewerServer, serve_signal_viewer_trace
from algo_trading.fitting import load_signal
from algo_trading.signals import Signal

JsonObject = dict[str, Any]
DEFAULT_HOST = "127.0.0.1"
DEFAULT_PORT = 8765
DEFAULT_CACHE_ROOT = "target/signal-viewer-traces"
DEFAULT_REFERENCE_BOOK_DEPTH = 8
DEFAULT_TRADED_BOOK_DEPTH = 20


@dataclass(frozen=True)
class SimulationViewerRequest:
    run_dir: Path
    simulation_path: Path
    strategy_path: Path
    signal: Signal
    viewer_instruments: tuple[str, ...]
    traded_instrument: str | None
    start: int | str
    end: int | str
    init: int | str | None
    market_data_root: Path | str | None
    market_data_config_path: Path | str | None
    actions_csv: Path | None
    fills_csv: Path | None
    book_depth: int | None
    reference_book_depth: int
    traded_book_depth: int
    binary_path: Path | str | Sequence[Path | str] | None

    @property
    def traded_instruments(self) -> tuple[str, ...]:
        if self.traded_instrument is None:
            return ()
        if self.traded_instrument not in self.viewer_instruments:
            return ()
        return (self.traded_instrument,)


def build_simulation_viewer_request(
    simulation: str | Path,
    *,
    repo_root: str | Path | None = None,
    viewer_instruments: Sequence[str] | None = None,
    traded_instrument: str | None = None,
    start: int | str | None = None,
    end: int | str | None = None,
    init: int | str | None = None,
    market_data_root: str | Path | None = None,
    market_data_config_path: str | Path | None = None,
    actions_csv: str | Path | None = None,
    fills_csv: str | Path | None = None,
    book_depth: int | None = None,
    reference_book_depth: int = DEFAULT_REFERENCE_BOOK_DEPTH,
    traded_book_depth: int = DEFAULT_TRADED_BOOK_DEPTH,
    actor_index: int = 0,
    binary_path: str | Path | Sequence[str | Path] | None = None,
    prefer_prebuilt_binary: bool = True,
) -> SimulationViewerRequest:
    repo = _repo_root(repo_root)
    run_dir = resolve_simulation_run(simulation, repo_root=repo)
    simulation_path = run_dir / "simulation.json"
    payload = _read_json_object(simulation_path)
    output = payload.get("output")
    if output is not None and not isinstance(output, dict):
        raise ValueError(f"{simulation_path} output must be a JSON object")
    output = output or {}

    strategy_path = _resolve_path(
        payload.get("strategy_path", "strategy.json"),
        base_dir=run_dir,
        repo_root=repo,
        prefer_base=True,
    )
    signal = load_signal(strategy_path, actor_index=actor_index)

    simulator = payload.get("simulator")
    if simulator is not None and not isinstance(simulator, dict):
        raise ValueError(f"{simulation_path} simulator must be a JSON object")
    simulator = simulator or {}
    inferred_traded = traded_instrument or _optional_str(simulator.get("instrument"))
    inferred_viewer_instruments = _viewer_instruments(
        payload.get("instruments"),
        traded_instrument=inferred_traded,
        override=viewer_instruments,
    )

    request_start = _override_or_required(start, payload, "start_ns", simulation_path)
    request_end = _override_or_required(end, payload, "end_ns", simulation_path)
    request_init = init if init is not None else payload.get("init_ns")

    resolved_market_data_root = (
        Path(market_data_root)
        if market_data_root is not None
        else _optional_resolved_path(
            payload.get("market_data_root"),
            base_dir=run_dir,
            repo_root=repo,
            prefer_base=False,
        )
    )
    resolved_market_data_config = (
        Path(market_data_config_path)
        if market_data_config_path is not None
        else _optional_resolved_path(
            payload.get("market_data_config"),
            base_dir=run_dir,
            repo_root=repo,
            prefer_base=False,
        )
    )
    resolved_actions_csv = (
        Path(actions_csv)
        if actions_csv is not None
        else _optional_resolved_path(
            output.get("actions_csv"),
            base_dir=run_dir,
            repo_root=repo,
            prefer_base=False,
        )
    )
    resolved_fills_csv = Path(fills_csv) if fills_csv is not None else None

    resolved_binary_path = _viewer_binary_path(
        binary_path,
        repo_root=repo,
        prefer_prebuilt_binary=prefer_prebuilt_binary,
    )

    return SimulationViewerRequest(
        run_dir=run_dir,
        simulation_path=simulation_path,
        strategy_path=strategy_path,
        signal=signal,
        viewer_instruments=tuple(inferred_viewer_instruments),
        traded_instrument=inferred_traded,
        start=request_start,
        end=request_end,
        init=request_init,
        market_data_root=resolved_market_data_root,
        market_data_config_path=resolved_market_data_config,
        actions_csv=resolved_actions_csv,
        fills_csv=resolved_fills_csv,
        book_depth=book_depth,
        reference_book_depth=reference_book_depth,
        traded_book_depth=traded_book_depth,
        binary_path=resolved_binary_path,
    )


def resolve_simulation_run(
    simulation: str | Path,
    *,
    repo_root: str | Path | None = None,
) -> Path:
    repo = _repo_root(repo_root)
    raw = Path(simulation)
    candidates: list[Path] = []
    if raw.is_absolute():
        candidates.append(raw)
    else:
        candidates.extend(
            [
                Path.cwd() / raw,
                repo / raw,
                repo / "tests" / "fixtures" / "simulations" / raw,
            ]
        )

    seen: set[Path] = set()
    for candidate in candidates:
        normalized = candidate.resolve() if candidate.exists() else candidate.absolute()
        if normalized in seen:
            continue
        seen.add(normalized)
        run_dir = normalized.parent if normalized.name == "simulation.json" else normalized
        if (run_dir / "simulation.json").is_file():
            return run_dir

    searched = ", ".join(str(item) for item in candidates)
    raise FileNotFoundError(f"simulation run not found: {simulation} (searched {searched})")


def serve_simulation_viewer(
    request: SimulationViewerRequest,
    *,
    host: str = DEFAULT_HOST,
    port: int = DEFAULT_PORT,
    open_browser: bool = False,
    use_cache: bool = True,
    refresh_cache: bool = False,
    cache_root: str | Path = DEFAULT_CACHE_ROOT,
    source_from_cloud: bool = False,
    remote: str | None = None,
    catalog_root: str | Path | None = None,
    refresh_manifest: bool = False,
    block: bool = True,
) -> SignalViewerServer:
    cache_path = (
        simulation_trace_cache_path(request, cache_root=cache_root)
        if use_cache
        else None
    )
    if cache_path is not None and cache_path.is_file() and not refresh_cache:
        print(f"using cached signal viewer trace: {cache_path}", flush=True)
        server = serve_signal_viewer_trace(
            cache_path,
            title=_viewer_title(request),
            host=host,
            port=port,
            open_browser=open_browser,
            block=False,
        )
    else:
        server = build_signal_viewer(
            request.viewer_instruments,
            [request.signal],
            request.start,
            request.end,
            init_time=request.init,
            market_data_root=request.market_data_root,
            market_data_config_path=request.market_data_config_path,
            binary_path=request.binary_path,
            book_depth=request.book_depth,
            reference_book_depth=request.reference_book_depth,
            traded_book_depth=request.traded_book_depth,
            traded_instruments=request.traded_instruments,
            actions_csv=request.actions_csv,
            fills_csv=request.fills_csv,
            source_from_cloud=source_from_cloud,
            remote=remote,
            catalog_root=catalog_root,
            refresh_manifest=refresh_manifest,
            host=host,
            port=port,
            open_browser=open_browser,
            block=False,
        )
        if cache_path is not None:
            cache_path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(server.trace_path, cache_path)
            print(f"cached signal viewer trace: {cache_path}", flush=True)

    if block:
        _block_until_interrupted(server)
    return server


def simulation_trace_cache_path(
    request: SimulationViewerRequest,
    *,
    cache_root: str | Path = DEFAULT_CACHE_ROOT,
) -> Path:
    root = Path(cache_root)
    if not root.is_absolute():
        root = _repo_root(None) / root
    payload = {
        "schema_version": 1,
        "run_dir": str(request.run_dir),
        "simulation": _file_hash(request.simulation_path),
        "strategy": _file_hash(request.strategy_path),
        "actions": _file_hash(request.actions_csv),
        "fills": _file_hash(request.fills_csv),
        "signal_id": request.signal.id,
        "viewer_instruments": list(request.viewer_instruments),
        "traded_instrument": request.traded_instrument,
        "start": request.start,
        "end": request.end,
        "init": request.init,
        "market_data_root": str(request.market_data_root)
        if request.market_data_root is not None
        else None,
        "market_data_config_path": str(request.market_data_config_path)
        if request.market_data_config_path is not None
        else None,
        "book_depth": request.book_depth,
        "reference_book_depth": request.reference_book_depth,
        "traded_book_depth": request.traded_book_depth,
    }
    digest = hashlib.sha256(
        json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()[:16]
    return root / f"{request.run_dir.name}-{digest}.trace.json"


def request_summary(request: SimulationViewerRequest) -> JsonObject:
    return {
        "run_dir": str(request.run_dir),
        "simulation_path": str(request.simulation_path),
        "strategy_path": str(request.strategy_path),
        "signal_id": request.signal.id,
        "viewer_instruments": list(request.viewer_instruments),
        "traded_instrument": request.traded_instrument,
        "start": request.start,
        "end": request.end,
        "init": request.init,
        "market_data_root": str(request.market_data_root)
        if request.market_data_root is not None
        else None,
        "market_data_config_path": str(request.market_data_config_path)
        if request.market_data_config_path is not None
        else None,
        "actions_csv": str(request.actions_csv) if request.actions_csv is not None else None,
        "fills_csv": str(request.fills_csv) if request.fills_csv is not None else None,
        "book_depth": request.book_depth,
        "reference_book_depth": request.reference_book_depth,
        "traded_book_depth": request.traded_book_depth,
        "binary_path": _binary_path_summary(request.binary_path),
    }


def main(argv: Sequence[str] | None = None) -> int:
    args = _arg_parser().parse_args(argv)
    request = build_simulation_viewer_request(
        args.simulation,
        viewer_instruments=_csv_values(args.instrument),
        traded_instrument=args.traded_instrument,
        start=_timestamp_arg(args.start),
        end=_timestamp_arg(args.end),
        init=_timestamp_arg(args.init),
        market_data_root=args.market_data_root,
        market_data_config_path=args.market_data_config,
        actions_csv=args.actions_csv,
        fills_csv=args.fills_csv,
        book_depth=args.book_depth,
        reference_book_depth=args.reference_book_depth,
        traded_book_depth=args.traded_book_depth,
        actor_index=args.actor_index,
        binary_path=args.binary_path,
        prefer_prebuilt_binary=not args.no_prebuilt_binary,
    )
    if args.print_config:
        print(json.dumps(request_summary(request), indent=2, sort_keys=True))
        return 0

    serve_simulation_viewer(
        request,
        host=args.host,
        port=args.port,
        open_browser=args.open_browser,
        use_cache=not args.no_cache,
        refresh_cache=args.refresh_cache,
        cache_root=args.cache_root,
        source_from_cloud=args.source_from_cloud,
        remote=args.remote,
        catalog_root=args.catalog_root,
        refresh_manifest=args.refresh_manifest,
        block=True,
    )
    return 0


def _arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Serve signal_viewer for a strategy simulation run. "
            "Pass either a simulation directory or a fixture name under "
            "tests/fixtures/simulations."
        )
    )
    parser.add_argument("simulation", help="simulation run directory or fixture name")
    parser.add_argument(
        "--instrument",
        action="append",
        help=(
            "viewer instrument; may be repeated or comma-separated. Defaults to the "
            "simulator instrument first, followed by simulation instruments."
        ),
    )
    parser.add_argument("--traded-instrument", help="override simulator.instrument")
    parser.add_argument("--start", help="override simulation start timestamp or ns")
    parser.add_argument("--end", help="override simulation end timestamp or ns")
    parser.add_argument("--init", help="override warmup timestamp or ns")
    parser.add_argument("--market-data-root", help="override simulation market_data_root")
    parser.add_argument("--market-data-config", help="override simulation market_data_config")
    parser.add_argument("--actions-csv", help="override simulation actions CSV")
    parser.add_argument("--fills-csv", help="explicit fills/responses CSV")
    parser.add_argument("--book-depth", type=int, help="single depth for every book")
    parser.add_argument(
        "--reference-book-depth",
        type=int,
        default=DEFAULT_REFERENCE_BOOK_DEPTH,
        help=f"depth for reference books when --book-depth is unset (default: {DEFAULT_REFERENCE_BOOK_DEPTH})",
    )
    parser.add_argument(
        "--traded-book-depth",
        type=int,
        default=DEFAULT_TRADED_BOOK_DEPTH,
        help=f"depth for traded books when --book-depth is unset (default: {DEFAULT_TRADED_BOOK_DEPTH})",
    )
    parser.add_argument("--actor-index", type=int, default=0)
    parser.add_argument("--binary-path", help="signal_dump binary path")
    parser.add_argument(
        "--no-prebuilt-binary",
        action="store_true",
        help="do not auto-use target/debug/signal_dump or target/release/signal_dump",
    )
    parser.add_argument("--host", default=DEFAULT_HOST)
    parser.add_argument("--port", type=int, default=DEFAULT_PORT)
    parser.add_argument("--open-browser", action="store_true")
    parser.add_argument("--cache-root", default=DEFAULT_CACHE_ROOT)
    parser.add_argument("--no-cache", action="store_true")
    parser.add_argument("--refresh-cache", action="store_true")
    parser.add_argument("--source-from-cloud", action="store_true")
    parser.add_argument("--remote")
    parser.add_argument("--catalog-root")
    parser.add_argument("--refresh-manifest", action="store_true")
    parser.add_argument(
        "--print-config",
        action="store_true",
        help="print inferred viewer config and exit without starting a server",
    )
    return parser


def _viewer_instruments(
    raw: Any,
    *,
    traded_instrument: str | None,
    override: Sequence[str] | None,
) -> list[str]:
    if override:
        instruments = [str(item) for item in override]
    else:
        if raw is None:
            instruments = []
        elif isinstance(raw, Sequence) and not isinstance(raw, str | bytes | bytearray):
            instruments = [str(item) for item in raw]
        else:
            raise ValueError("simulation instruments must be a list")
        if traded_instrument:
            instruments = [traded_instrument, *instruments]
    instruments = [item for item in dict.fromkeys(instruments) if item]
    if not instruments:
        raise ValueError("no viewer instruments inferred; pass --instrument")
    return instruments


def _viewer_binary_path(
    binary_path: str | Path | Sequence[str | Path] | None,
    *,
    repo_root: Path,
    prefer_prebuilt_binary: bool,
) -> str | Path | Sequence[str | Path] | None:
    if binary_path is not None:
        return binary_path
    if not prefer_prebuilt_binary:
        return None
    executable = "signal_dump.exe" if _is_windows() else "signal_dump"
    for candidate in (
        repo_root / "target" / "debug" / executable,
        repo_root / "target" / "release" / executable,
    ):
        if candidate.is_file():
            return candidate
    return None


def _resolve_path(
    value: Any,
    *,
    base_dir: Path,
    repo_root: Path,
    prefer_base: bool,
) -> Path:
    if not isinstance(value, str) or not value:
        raise ValueError(f"path value must be a non-empty string: {value!r}")
    path = Path(value)
    if path.is_absolute():
        return path
    candidates = [base_dir / path, repo_root / path] if prefer_base else [repo_root / path, base_dir / path]
    for candidate in candidates:
        if candidate.exists():
            return candidate
    return candidates[0]


def _optional_resolved_path(
    value: Any,
    *,
    base_dir: Path,
    repo_root: Path,
    prefer_base: bool,
) -> Path | None:
    if value is None:
        return None
    return _resolve_path(value, base_dir=base_dir, repo_root=repo_root, prefer_base=prefer_base)


def _repo_root(value: str | Path | None) -> Path:
    if value is not None:
        return Path(value)
    return Path(__file__).resolve().parents[3]


def _read_json_object(path: Path) -> JsonObject:
    with path.open(encoding="utf-8") as handle:
        payload = json.load(handle)
    if not isinstance(payload, dict):
        raise ValueError(f"{path} must contain a JSON object")
    return payload


def _override_or_required(
    override: int | str | None,
    payload: JsonObject,
    key: str,
    path: Path,
) -> int | str:
    if override is not None:
        return override
    value = payload.get(key)
    if isinstance(value, int | str):
        return value
    raise ValueError(f"{path} must contain {key}")


def _timestamp_arg(value: str | None) -> int | str | None:
    if value is None:
        return None
    raw = value.strip()
    return int(raw) if raw.isdigit() else raw


def _csv_values(values: Sequence[str] | None) -> list[str] | None:
    if not values:
        return None
    result: list[str] = []
    for value in values:
        result.extend(item.strip() for item in value.split(",") if item.strip())
    return result


def _optional_str(value: Any) -> str | None:
    return value if isinstance(value, str) and value else None


def _file_hash(path: Path | None) -> str | None:
    if path is None or not path.is_file():
        return None
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _binary_path_summary(value: Path | str | Sequence[Path | str] | None) -> str | list[str] | None:
    if value is None:
        return None
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return [str(item) for item in value]
    return str(value)


def _viewer_title(request: SimulationViewerRequest) -> str:
    instruments = ", ".join(request.viewer_instruments)
    return f"Signal viewer: {request.run_dir.name} {instruments}"


def _block_until_interrupted(server: SignalViewerServer) -> None:
    try:
        while True:
            time.sleep(3600)
    except KeyboardInterrupt:
        pass
    finally:
        server.shutdown()


def _is_windows() -> bool:
    return os.name == "nt"


__all__ = [
    "DEFAULT_CACHE_ROOT",
    "DEFAULT_HOST",
    "DEFAULT_PORT",
    "SimulationViewerRequest",
    "build_simulation_viewer_request",
    "main",
    "request_summary",
    "resolve_simulation_run",
    "serve_simulation_viewer",
    "simulation_trace_cache_path",
]
