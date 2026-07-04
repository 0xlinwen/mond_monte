from __future__ import annotations

from collections.abc import Sequence
from datetime import datetime
import json
from pathlib import Path
import subprocess
import tempfile
import webbrowser

from algo_trading.capture.cloud_prefetch import Runner
from algo_trading.capture.data_capture import (
    DataCaptureSpec,
    _capture_command,
    _capture_env,
    _repo_root,
)
from algo_trading.signals import Signal

from ._prefetch import _prefetch_viewer_market_data
from ._server import SignalViewerServer, _viewer_timestamp
from ._simulation import _annotate_viewer_trace

def build_signal_viewer(
    instrument: str | Sequence[str],
    signals: Sequence[Signal],
    starttime: int | str | datetime,
    endtime: int | str | datetime,
    *,
    init_time: int | str | datetime | None = None,
    market_data_root: str | Path | None = None,
    market_data_config_path: str | Path | None = None,
    binary_path: str | Path | Sequence[str | Path] | None = None,
    book_depth: int = 50,
    actions_csv: str | Path | None = None,
    fills_csv: str | Path | None = None,
    source_from_cloud: bool = False,
    remote: str | None = None,
    catalog_root: str | Path | None = None,
    data_prefix: str | None = None,
    catalog_prefix: str | None = None,
    channel: str = "default",
    refresh_manifest: bool = False,
    rclone_bin: str = "rclone",
    rclone_config_path: str | Path | None = None,
    fetch_runner: Runner | None = None,
    host: str = "127.0.0.1",
    port: int = 0,
    open_browser: bool = True,
    block: bool = True,
) -> "SignalViewerServer":
    """Build a packet-level signal trace and serve it in a local browser UI."""

    if book_depth <= 0:
        raise ValueError("book_depth must be positive")
    if not signals:
        raise ValueError("signals must include at least one signal")
    viewer_instruments = _viewer_instruments(instrument)
    capture_signals = _viewer_capture_signals(signals)

    spec = DataCaptureSpec(
        signals=list(signals),
        samplers=[],
        capture_signals=capture_signals,
        init_ts=_viewer_timestamp(init_time) if init_time is not None else None,
        start_ts=_viewer_timestamp(starttime),
        end_ts=_viewer_timestamp(endtime),
    )
    env: dict[str, str | Path] = {}
    if market_data_root is not None:
        env["MARKET_DATA_ROOT"] = market_data_root
    if market_data_config_path is not None:
        env["MARKET_DATA_CONFIG"] = market_data_config_path
    trace_env = _capture_env(env)
    spec_payload = spec.to_dict()

    temp_dir = tempfile.TemporaryDirectory(prefix="algo-mm-signal-viewer-")
    root = Path(temp_dir.name)
    spec_path = root / "spec.json"
    trace_path = root / "trace.json"
    try:
        if source_from_cloud or remote is not None:
            _prefetch_viewer_market_data(
                spec_payload,
                start=spec_payload.get("init_ts") or spec_payload["start_ts"],
                end=spec_payload["end_ts"],
                env=trace_env,
                temp_root=root,
                remote=remote,
                catalog_root=catalog_root,
                data_prefix=data_prefix,
                catalog_prefix=catalog_prefix,
                channel=channel,
                refresh_manifest=refresh_manifest,
                rclone_bin=rclone_bin,
                rclone_config_path=rclone_config_path,
                runner=fetch_runner,
            )
        spec_path.write_text(
            f"{json.dumps(spec_payload, indent=2)}\n",
            encoding="utf-8",
        )
    except Exception:
        temp_dir.cleanup()
        raise

    command = [
        *_capture_command(binary_path),
        "--trace-json",
        "--book-depth",
        str(book_depth),
        "--spec",
        str(spec_path),
        "--output-path",
        str(trace_path),
    ]
    for viewer_instrument in viewer_instruments:
        command.extend(["--viewer-instrument", viewer_instrument])
    result = subprocess.run(
        command,
        text=True,
        capture_output=True,
        check=False,
        cwd=_repo_root(),
        env=trace_env,
    )
    if result.returncode != 0:
        temp_dir.cleanup()
        raise RuntimeError(
            "signal viewer trace failed\n"
            f"command: {' '.join(command)}\n"
            f"stdout:\n{result.stdout}\n"
            f"stderr:\n{result.stderr}"
        )
    if not trace_path.is_file():
        temp_dir.cleanup()
        raise FileNotFoundError(f"signal viewer trace was not written: {trace_path}")
    try:
        _annotate_viewer_trace(
            trace_path,
            signals,
            actions_csv=actions_csv,
            fills_csv=fills_csv,
        )
    except Exception:
        temp_dir.cleanup()
        raise

    server = SignalViewerServer(
        temp_dir=temp_dir,
        trace_path=trace_path,
        host=host,
        port=port,
        title=_viewer_title(viewer_instruments, signals),
    )
    server.start(background=not block)
    if open_browser:
        webbrowser.open(server.url)
    print(f"signal viewer: {server.url}")
    if block:
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
        finally:
            server.shutdown()
    return server


def _viewer_instruments(instrument: str | Sequence[str]) -> list[str]:
    if isinstance(instrument, str):
        instruments = [instrument]
    else:
        instruments = [str(item) for item in instrument]
    if not instruments:
        raise ValueError("instrument must include at least one instrument")
    if any(not item for item in instruments):
        raise ValueError("instrument entries must be non-empty")
    return instruments


def _viewer_capture_signals(signals: Sequence[Signal]) -> list[Signal]:
    capture_signals: dict[str, Signal] = {}
    for signal in signals:
        for closure_signal in signal.closure():
            capture_signals.setdefault(closure_signal.id, closure_signal)
    return list(capture_signals.values())


def _viewer_title(viewer_instruments: Sequence[str], signals: Sequence[Signal]) -> str:
    instruments = ", ".join(viewer_instruments)
    signal_labels = ", ".join(signal.readable_str() for signal in signals)
    return f"Signal viewer: {instruments} {signal_labels}"
