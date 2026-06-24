from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from datetime import datetime, timezone
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any

from signals import Constant, Signal

JsonObject = dict[str, Any]
SIGNAL_CAPTURE_ROOT_ENV = "SIGNAL_CAPTURE_ROOT"
CAPTURE_OUTPUT_FILENAME = "capture.csv"
CAPTURE_METADATA_FILENAME = "capture_metadata.json"
CAPTURE_METADATA_VERSION = 1
CAPTURE_SPEC_FILENAME = "spec.json"
CAPTURE_ID_LENGTH = 15
CAPTURE_PARAMETER_ENV_KEYS = {
    SIGNAL_CAPTURE_ROOT_ENV,
    "MARKET_DATA_ROOT",
}
CAPTURE_ID_ENV_KEYS = CAPTURE_PARAMETER_ENV_KEYS - {SIGNAL_CAPTURE_ROOT_ENV}


def _json_value(value: Any, *, signal_refs: bool = False) -> Any:
    if isinstance(value, Signal):
        return value.id if signal_refs else value.to_json()
    if hasattr(value, "to_json"):
        return value.to_json()
    if isinstance(value, Mapping):
        return {
            str(key): _json_value(item, signal_refs=signal_refs)
            for key, item in value.items()
        }
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return [_json_value(item, signal_refs=signal_refs) for item in value]
    return value


def _find_instruments(value: Any) -> set[str]:
    instruments: set[str] = set()
    required_instruments = getattr(value, "required_instruments", None)
    if required_instruments is not None:
        return set(required_instruments)
    if isinstance(value, Mapping):
        instrument = value.get("instrument")
        if isinstance(instrument, str):
            instruments.add(instrument)
        for item in value.values():
            instruments.update(_find_instruments(item))
    elif isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        for item in value:
            instruments.update(_find_instruments(item))
    return instruments


def _required_instruments(value: Any, value_type: str) -> set[str]:
    try:
        return set(value.required_instruments)
    except AttributeError as error:
        raise TypeError(
            f"DataCaptureSpec {value_type}s must expose required_instruments"
        ) from error


def _sampler_id(sampler_type: str, params: Mapping[str, Any]) -> str:
    identity = {"type": sampler_type, **_json_value(params, signal_refs=True)}
    digest = hashlib.sha256(
        json.dumps(identity, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()[:16]
    return f"{sampler_type}:{digest}"


def _lookahead_id(lookahead_type: str, params: Mapping[str, Any]) -> str:
    identity = {"type": lookahead_type, **_json_value(params, signal_refs=True)}
    digest = hashlib.sha256(
        json.dumps(identity, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()[:16]
    return f"{lookahead_type}:{digest}"


def _sampler_json(sampler: Any) -> Any:
    if isinstance(sampler, Sampler):
        return sampler.to_json()

    value = _json_value(sampler, signal_refs=True)
    if not isinstance(value, Mapping):
        return value

    sampler_type = value.get("type")
    if not isinstance(sampler_type, str):
        return value

    params = {
        str(key): item
        for key, item in value.items()
        if key not in {"id", "type"}
    }
    return {"id": _sampler_id(sampler_type, params), "type": sampler_type, **params}


def _lookahead_json(lookahead: Any) -> Any:
    if isinstance(lookahead, Lookahead):
        return lookahead.to_json()

    value = _json_value(lookahead, signal_refs=True)
    if not isinstance(value, Mapping):
        return value

    lookahead_type = value.get("type")
    if not isinstance(lookahead_type, str):
        return value

    params = {
        str(key): item
        for key, item in value.items()
        if key not in {"id", "type"}
    }
    return {"id": _lookahead_id(lookahead_type, params), "type": lookahead_type, **params}


def _signal_ref(signal: Any) -> str:
    if isinstance(signal, Signal):
        return signal.id
    if isinstance(signal, str):
        return signal

    value = _json_value(signal)
    if isinstance(value, Mapping):
        signal_id = value.get("id")
        if isinstance(signal_id, str):
            return signal_id

    raise ValueError(
        "capture_signals entries must be Signal objects, signal ids, or mappings with id"
    )


@dataclass(frozen=True)
class Sampler:
    """Generic Sampler definition used to generate DataCapture JSON specs."""

    type: str
    params: Mapping[str, Any] = field(default_factory=dict)

    @property
    def id(self) -> str:
        return _sampler_id(self.type, self.params)

    def to_json(self) -> JsonObject:
        return {
            "id": self.id,
            "type": self.type,
            **_json_value(self.params, signal_refs=True),
        }

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params)

    def instruments(self) -> set[str]:
        return self.required_instruments


@dataclass(frozen=True)
class Lookahead:
    """Generic Lookahead definition used to generate DataCapture JSON specs."""

    type: str
    params: Mapping[str, Any] = field(default_factory=dict)

    @property
    def id(self) -> str:
        return _lookahead_id(self.type, self.params)

    def to_json(self) -> JsonObject:
        return {
            "id": self.id,
            "type": self.type,
            **_json_value(self.params, signal_refs=True),
        }

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params)

    def instruments(self) -> set[str]:
        return self.required_instruments


@dataclass(frozen=True)
class TimeLookahead(Lookahead):
    def __init__(self, signal: Signal | Mapping[str, Any], seconds: int | float) -> None:
        if isinstance(seconds, bool) or seconds <= 0:
            raise ValueError("seconds must be positive")
        super().__init__(
            type="TimeLookahead",
            params={"signal": signal, "seconds": seconds},
        )

    @property
    def signal(self) -> Signal | Mapping[str, Any]:
        return self.params["signal"]


@dataclass(frozen=True)
class MarketUpdateLookahead(Lookahead):
    def __init__(
        self,
        signal: Signal | Mapping[str, Any],
        length: int,
        *,
        trades: bool,
        bbo_updates: bool,
        book_updates: bool,
    ) -> None:
        if not isinstance(length, int) or isinstance(length, bool) or length <= 0:
            raise ValueError("length must be a positive integer")
        for field_name, value in {
            "trades": trades,
            "bbo_updates": bbo_updates,
            "book_updates": book_updates,
        }.items():
            if not isinstance(value, bool):
                raise ValueError(f"{field_name} must be a bool")
        if not any([trades, bbo_updates, book_updates]):
            raise ValueError(
                "at least one of trades, bbo_updates, or book_updates must be true"
            )
        super().__init__(
            type="MarketUpdateLookahead",
            params={
                "signal": signal,
                "length": length,
                "trades": trades,
                "bbo_updates": bbo_updates,
                "book_updates": book_updates,
            },
        )

    @property
    def signal(self) -> Signal | Mapping[str, Any]:
        return self.params["signal"]


@dataclass(frozen=True)
class VolumeLookahead(Lookahead):
    def __init__(
        self,
        signal: Signal | Mapping[str, Any],
        instrument: str,
        volume: int | float,
    ) -> None:
        if isinstance(volume, bool) or volume <= 0:
            raise ValueError("volume must be positive")
        super().__init__(
            type="VolumeLookahead",
            params={"signal": signal, "instrument": instrument, "volume": volume},
        )

    @property
    def signal(self) -> Signal | Mapping[str, Any]:
        return self.params["signal"]

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params) | {str(self.params["instrument"])}


@dataclass(frozen=True)
class SignalLookahead(Lookahead):
    def __init__(
        self,
        observation_signal: Signal | Mapping[str, Any],
        clock_signal: Signal | Mapping[str, Any],
        threshold_signal: Signal | Mapping[str, Any],
    ) -> None:
        super().__init__(
            type="SignalLookahead",
            params={
                "observation_signal": observation_signal,
                "clock_signal": clock_signal,
                "threshold_signal": threshold_signal,
            },
        )

    @property
    def observation_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["observation_signal"]


@dataclass(frozen=True)
class BookSampler(Sampler):
    def __init__(
        self,
        instrument: str,
        bbo_price_only: bool = False,
        bbo_quantity_only: bool = False,
    ) -> None:
        super().__init__(
            type="BookSampler",
            params={
                "instrument": instrument,
                "bbo_price_only": bbo_price_only,
                "bbo_quantity_only": bbo_quantity_only,
            },
        )

    @property
    def required_instruments(self) -> set[str]:
        return {str(self.params["instrument"])}


@dataclass(frozen=True)
class TradeSampler(Sampler):
    def __init__(
        self,
        instrument: str,
        min_quantity: int | float = 0,
        end_of_packet: bool = False,
    ) -> None:
        if not isinstance(end_of_packet, bool):
            raise ValueError("end_of_packet must be a bool")
        params: dict[str, Any] = {"instrument": instrument, "min_quantity": min_quantity}
        if end_of_packet:
            params["end_of_packet"] = True
        super().__init__(
            type="TradeSampler",
            params=params,
        )

    @property
    def required_instruments(self) -> set[str]:
        return {str(self.params["instrument"])}

    @property
    def end_of_packet(self) -> bool:
        return bool(self.params.get("end_of_packet", False))


@dataclass(frozen=True)
class ClockSampler(Sampler):
    def __init__(self, interval_ms: int) -> None:
        if interval_ms <= 0:
            raise ValueError("interval_ms must be positive")
        super().__init__(type="ClockSampler", params={"interval_ms": interval_ms})

    @property
    def required_instruments(self) -> set[str]:
        return set()


@dataclass(frozen=True)
class EOPSignalSampler(Sampler):
    def __init__(
        self,
        input_signal: Signal | Mapping[str, Any],
        threshold: Signal | Mapping[str, Any] | int | float,
        mode: str,
    ) -> None:
        if mode not in {"absolute", "relative"}:
            raise ValueError("mode must be 'absolute' or 'relative'")
        threshold_signal = (
            Constant(threshold)
            if isinstance(threshold, int | float) and not isinstance(threshold, bool)
            else threshold
        )
        super().__init__(
            type="EOPSignalSampler",
            params={
                "input_signal": input_signal,
                "threshold": threshold_signal,
                "mode": mode,
            },
        )

    @property
    def input_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["input_signal"]

    @property
    def threshold(self) -> Signal | Mapping[str, Any]:
        return self.params["threshold"]

    @property
    def mode(self) -> str:
        return str(self.params["mode"])

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments([self.input_signal, self.threshold])


@dataclass(frozen=True)
class ImpulseSampler(Sampler):
    def __init__(self, input_signal: Signal | Mapping[str, Any]) -> None:
        super().__init__(
            type="ImpulseSampler",
            params={"input_signal": input_signal},
        )

    @property
    def input_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["input_signal"]

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.input_signal)


@dataclass(frozen=True, init=False)
class DataCaptureSpec:
    signals: Sequence[Any]
    samplers: Sequence[Any]
    capture_signals: Sequence[Any]
    lookaheads: Sequence[Any] = field(default_factory=tuple)
    init_ts: int | str | None = None
    start_ts: int | str | None = None
    end_ts: int | str | None = None
    _output_path: str | None = field(default=None, repr=False)
    output_format: str | None = None
    name: str | None = None

    def __init__(
        self,
        signals: Sequence[Any],
        samplers: Sequence[Any],
        capture_signals: Sequence[Any],
        lookaheads: Sequence[Any] = (),
        init_ts: int | str | None = None,
        start_ts: int | str | None = None,
        end_ts: int | str | None = None,
        output_path: str | Path | None = None,
        output_format: str | None = None,
        name: str | None = None,
    ) -> None:
        object.__setattr__(self, "signals", signals)
        object.__setattr__(self, "samplers", samplers)
        object.__setattr__(self, "capture_signals", capture_signals)
        object.__setattr__(self, "lookaheads", lookaheads)
        object.__setattr__(self, "init_ts", init_ts)
        object.__setattr__(self, "start_ts", start_ts)
        object.__setattr__(self, "end_ts", end_ts)
        object.__setattr__(
            self,
            "_output_path",
            str(output_path) if output_path is not None else None,
        )
        object.__setattr__(self, "output_format", output_format)
        object.__setattr__(self, "name", name)
        self.__post_init__()

    def __post_init__(self) -> None:
        if self.name is not None:
            _validate_capture_name(self.name, "DataCaptureSpec.name")

    @property
    def output_path(self) -> str | None:
        return _capture_output_path_value(self, _capture_env(None))

    def to_dict(self) -> JsonObject:
        signal_objects = self._signal_closure(
            [*self.signals, *self.capture_signals, *self.samplers, *self.lookaheads]
        )
        literal_signals = [
            _json_value(signal)
            for signal in self.signals
            if not isinstance(signal, Signal)
        ]
        signals = [signal.to_json() for signal in signal_objects] + literal_signals
        samplers = [_sampler_json(sampler) for sampler in self.samplers]
        lookaheads = [_lookahead_json(lookahead) for lookahead in self.lookaheads]

        spec: JsonObject = {
            "samplers": samplers,
            "signals": signals,
            "capture_signals": [_signal_ref(signal) for signal in self.capture_signals],
            "feeds": self._infer_feeds(
                [*self.signals, *self.capture_signals],
                self.samplers,
                self.lookaheads,
            ),
        }
        if lookaheads:
            spec["lookaheads"] = lookaheads
        if self.init_ts is not None:
            spec["init_ts"] = self.init_ts
        if self.start_ts is not None:
            spec["start_ts"] = self.start_ts
        if self.end_ts is not None:
            spec["end_ts"] = self.end_ts
        if self.name is not None:
            spec["name"] = self.name
        if self._output_path is not None:
            spec["output_path"] = self._output_path
        if self.output_format is not None:
            spec["output_format"] = self.output_format
        return spec

    def to_json(self, *, indent: int | None = 2) -> str:
        return json.dumps(self.to_dict(), indent=indent)

    @staticmethod
    def _infer_feeds(
        signals: Sequence[Any],
        samplers: Sequence[Any],
        lookaheads: Sequence[Any] = (),
    ) -> list[JsonObject]:
        instruments: set[str] = set()
        for signal in signals:
            instruments.update(_required_instruments(signal, "signal"))
        for sampler in samplers:
            instruments.update(_required_instruments(sampler, "sampler"))
        for lookahead in lookaheads:
            instruments.update(_required_instruments(lookahead, "lookahead"))
        return [{"instrument": instrument} for instrument in sorted(instruments)]

    @staticmethod
    def _signal_closure(values: Sequence[Any]) -> list[Signal]:
        signals: dict[str, Signal] = {}
        for value in values:
            _collect_signal_closure_from_value(value, signals)
        return list(signals.values())


def _collect_signal_closure_from_value(value: Any, signals: dict[str, Signal]) -> None:
    if isinstance(value, Signal):
        for signal in value.closure():
            signals.setdefault(signal.id, signal)
        return
    if isinstance(value, Sampler):
        _collect_signal_closure_from_value(value.params, signals)
        return
    if isinstance(value, Lookahead):
        _collect_signal_closure_from_value(value.params, signals)
        return
    if isinstance(value, Mapping):
        for item in value.values():
            _collect_signal_closure_from_value(item, signals)
        return
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        for item in value:
            _collect_signal_closure_from_value(item, signals)


class Capturer:
    """Thin wrapper around the Rust SignalDump/DataCapture binary."""

    @staticmethod
    def capture_data(
        spec: DataCaptureSpec,
        *,
        binary_path: str | Path | Sequence[str | Path] | None = None,
        env: Mapping[str, str | Path] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        capture_env = _capture_env(env)
        command, binary = _capture_command_and_binary(binary_path, capture_env)
        spec_json = spec.to_json(indent=2)
        capture_id = _capture_run_id(
            spec_json=spec_json,
            command=command,
            env=capture_env,
            binary=binary,
        )
        output_path = _capture_output_path(spec, capture_env, capture_id=capture_id)
        if output_path is None:
            raise ValueError(
                "DataCaptureSpec.output_path or SIGNAL_CAPTURE_ROOT is required"
            )

        if spec._output_path is not None:
            with TemporaryDirectory(prefix="algo-mm-capture-spec-") as tmpdir:
                spec_path = Path(tmpdir) / CAPTURE_SPEC_FILENAME
                spec_path.write_text(f"{spec_json}\n", encoding="utf-8")
                return subprocess.run(
                    [*command, "--spec", str(spec_path)],
                    text=True,
                    capture_output=True,
                    check=True,
                    cwd=_repo_root(),
                    env=capture_env,
                )

        capture_dir = _capture_directory(spec, capture_env, capture_id=capture_id)
        metadata_path = _capture_metadata_path(spec, capture_env, capture_id=capture_id)
        log_cache_miss = _directory_has_files(capture_dir)
        spec_path = _write_capture_spec(
            spec,
            spec_json,
            capture_env,
            capture_id=capture_id,
        )
        metadata = _capture_metadata(
            spec_json=spec_json,
            command=command,
            env=capture_env,
            output_path=output_path,
            binary=binary,
            capture_id=capture_id,
        )
        args = [*command, "--spec", str(spec_path)]
        if spec.name is None and spec._output_path is None:
            args.extend(["--output-path", str(output_path)])
        if _can_reuse_capture(
            output_path,
            metadata_path,
            metadata,
            spec_path=spec_path,
            log_cache_miss=log_cache_miss,
        ):
            return subprocess.CompletedProcess(
                args=args,
                returncode=0,
                stdout=f"reused capture {output_path}\n",
                stderr="",
            )

        result = subprocess.run(
            args,
            text=True,
            capture_output=True,
            check=True,
            cwd=_repo_root(),
            env=capture_env,
        )
        _write_capture_metadata(metadata_path, metadata)
        return result

    @staticmethod
    def capture_json(
        spec_json: str,
        *,
        binary_path: str | Path | Sequence[str | Path] | None = None,
        env: Mapping[str, str | Path] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            _capture_command(binary_path),
            input=spec_json,
            text=True,
            capture_output=True,
            check=True,
            cwd=_repo_root(),
            env=_capture_env(env),
        )


def capture_book_fields_from_market_data_to_csv(
    *,
    spec: DataCaptureSpec,
    output_path: str | Path,
    market_data_root: str | Path | None = None,
    market_data_config_path: str | Path | None = None,
    binary_path: str | Path | Sequence[str | Path] | None = None,
) -> subprocess.CompletedProcess[str]:
    payload = spec.to_dict()
    payload["output_path"] = str(output_path)
    payload["output_format"] = payload.get("output_format") or "csv"

    env: dict[str, str | Path] = {}
    if market_data_root is not None:
        env["MARKET_DATA_ROOT"] = market_data_root
    if market_data_config_path is not None:
        env["MARKET_DATA_CONFIG"] = market_data_config_path

    return Capturer.capture_json(
        json.dumps(payload, separators=(",", ":")),
        binary_path=binary_path,
        env=env,
    )


def _capture_command(
    binary_path: str | Path | Sequence[str | Path] | None,
) -> list[str]:
    if binary_path is None:
        return _default_capture_command()
    if isinstance(binary_path, Sequence) and not isinstance(binary_path, str | bytes | bytearray):
        return [str(part) for part in binary_path]
    return [str(binary_path)]


def _capture_command_and_binary(
    binary_path: str | Path | Sequence[str | Path] | None,
    env: Mapping[str, str],
) -> tuple[list[str], JsonObject]:
    if binary_path is None:
        binary = _build_default_capture_binary(env)
        command = [str(binary["path"])]
        fingerprint = {
            "kind": "compiled_binary",
            "path": str(binary["path"]),
            "build_command": binary["build_command"],
            "sha256": _file_sha256(binary["path"]),
        }
        return command, {**fingerprint, "hash": _json_hash(fingerprint)}

    command = _capture_command(binary_path)
    return command, _binary_fingerprint(command)


def _build_default_capture_binary(env: Mapping[str, str]) -> JsonObject:
    build_command = [
        "cargo",
        "build",
        "--message-format=json",
        "-p",
        "algo-mm-historical-data",
        "--bin",
        "signal_dump",
    ]
    result = subprocess.run(
        build_command,
        text=True,
        capture_output=True,
        check=True,
        cwd=_repo_root(),
        env=dict(env),
    )

    executable = _compiled_binary_from_cargo_output(result.stdout)
    if executable is None:
        executable = _default_capture_binary_path(env)
    if not executable.is_file():
        raise FileNotFoundError(f"compiled signal_dump binary not found: {executable}")

    return {
        "path": executable,
        "build_command": build_command,
    }


def _compiled_binary_from_cargo_output(output: str) -> Path | None:
    for line in output.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue

        executable = message.get("executable")
        target = message.get("target", {})
        if (
            message.get("reason") == "compiler-artifact"
            and executable
            and "bin" in target.get("kind", [])
            and target.get("name") == "signal_dump"
        ):
            return Path(executable)
    return None


def _default_capture_binary_path(env: Mapping[str, str]) -> Path:
    target_dir = Path(env.get("CARGO_TARGET_DIR", _repo_root() / "target"))
    if not target_dir.is_absolute():
        target_dir = _repo_root() / target_dir
    executable = "signal_dump.exe" if os.name == "nt" else "signal_dump"
    return target_dir / "debug" / executable


def _default_capture_command() -> list[str]:
    return [
        "cargo",
        "run",
        "-q",
        "-p",
        "algo-mm-historical-data",
        "--bin",
        "signal_dump",
        "--",
    ]


def _capture_env(env: Mapping[str, str | Path] | None) -> dict[str, str]:
    merged = _dotenv_values(_repo_root() / ".env")
    merged.update(os.environ)
    if env is not None:
        merged.update({key: str(value) for key, value in env.items()})
    return merged


def _repo_root() -> Path:
    return Path(__file__).resolve().parents[1]


def _write_capture_spec(
    spec: DataCaptureSpec,
    spec_json: str,
    env: Mapping[str, str],
    *,
    capture_id: str | None = None,
) -> Path:
    spec_path = _capture_spec_path(spec, env, capture_id=capture_id)
    spec_path.parent.mkdir(parents=True, exist_ok=True)
    spec_path.write_text(f"{spec_json}\n", encoding="utf-8")
    return spec_path


def _capture_spec_path(
    spec: DataCaptureSpec,
    env: Mapping[str, str],
    *,
    capture_id: str | None = None,
) -> Path:
    return _capture_directory(spec, env, capture_id=capture_id) / CAPTURE_SPEC_FILENAME


def _capture_metadata_path(
    spec: DataCaptureSpec,
    env: Mapping[str, str],
    *,
    capture_id: str | None = None,
) -> Path:
    return _capture_directory(spec, env, capture_id=capture_id) / CAPTURE_METADATA_FILENAME


def _capture_directory(
    spec: DataCaptureSpec,
    env: Mapping[str, str],
    *,
    capture_id: str | None = None,
) -> Path:
    output_path = _capture_output_path(spec, env, capture_id=capture_id)
    if output_path is not None:
        return output_path.parent

    raise ValueError("DataCaptureSpec.output_path or SIGNAL_CAPTURE_ROOT is required")


def _capture_output_path(
    spec: DataCaptureSpec,
    env: Mapping[str, str],
    *,
    capture_id: str | None = None,
) -> Path | None:
    output_path = _capture_output_path_value(spec, env, capture_id=capture_id)
    if output_path is None:
        return None
    return _repo_relative_path(output_path)


def _capture_output_path_value(
    spec: DataCaptureSpec,
    env: Mapping[str, str],
    *,
    capture_id: str | None = None,
) -> str | None:
    if spec._output_path is not None:
        return spec._output_path

    folder_name = spec.name or capture_id
    if folder_name is None:
        return None

    capture_root = env.get(SIGNAL_CAPTURE_ROOT_ENV)
    if capture_root is None:
        raise ValueError(
            f"{SIGNAL_CAPTURE_ROOT_ENV} is required when "
            "DataCaptureSpec.output_path is not specified"
        )
    return str(Path(capture_root) / folder_name / CAPTURE_OUTPUT_FILENAME)


def _capture_metadata(
    *,
    spec_json: str,
    command: Sequence[str],
    env: Mapping[str, str],
    output_path: Path,
    binary: JsonObject,
    capture_id: str,
) -> JsonObject:
    capture_params = _capture_parameters(command, env, output_path)
    return {
        "version": CAPTURE_METADATA_VERSION,
        "capture_id": capture_id,
        "created_at": datetime.now(timezone.utc).isoformat(),
        "output_path": str(output_path),
        "hashes": {
            "spec": _json_hash(json.loads(spec_json)),
            "capture_params": _json_hash(capture_params),
            "binary": binary["hash"],
        },
        "capture_params": capture_params,
        "binary": binary,
    }


def _capture_run_id(
    *,
    spec_json: str,
    command: Sequence[str],
    env: Mapping[str, str],
    binary: JsonObject,
) -> str:
    run_identity = {
        "spec": json.loads(spec_json),
        "capture_params": _capture_identity_parameters(command, env),
        "binary": binary["hash"],
    }
    return _json_hash(run_identity)[:CAPTURE_ID_LENGTH]


def _capture_identity_parameters(
    command: Sequence[str],
    env: Mapping[str, str],
) -> JsonObject:
    selected_env = {
        key: env[key]
        for key in sorted(CAPTURE_ID_ENV_KEYS)
        if key in env
    }
    return {
        "command": list(command),
        "env": selected_env,
    }


def _capture_parameters(
    command: Sequence[str],
    env: Mapping[str, str],
    output_path: Path,
) -> JsonObject:
    selected_env = {
        key: env[key]
        for key in sorted(CAPTURE_PARAMETER_ENV_KEYS)
        if key in env
    }
    return {
        "command": list(command),
        "env": selected_env,
        "output_path": str(output_path),
    }


def _can_reuse_capture(
    output_path: Path,
    metadata_path: Path,
    expected_metadata: JsonObject,
    *,
    spec_path: Path,
    log_cache_miss: bool,
) -> bool:
    reusable, reasons = _capture_reuse_check(
        output_path,
        metadata_path,
        expected_metadata,
        spec_path,
    )
    if reusable:
        return True
    if log_cache_miss:
        _log_capture_cache_miss(output_path, reasons)
    return False


def _capture_reuse_check(
    output_path: Path,
    metadata_path: Path,
    expected_metadata: JsonObject,
    spec_path: Path,
) -> tuple[bool, list[str]]:
    if not output_path.exists() or output_path.stat().st_size == 0:
        return False, [f"capture output missing or empty: {output_path}"]
    if not metadata_path.exists():
        return False, [f"capture metadata missing: {metadata_path}"]

    try:
        metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
    except OSError as error:
        return False, [f"capture metadata unreadable: {metadata_path}: {error}"]
    except json.JSONDecodeError as error:
        return False, [f"capture metadata invalid JSON: {metadata_path}: {error}"]

    if metadata.get("version") != CAPTURE_METADATA_VERSION:
        return False, [
            "capture metadata version changed: "
            f"{metadata.get('version')} -> {CAPTURE_METADATA_VERSION}"
        ]

    stored_hashes = metadata.get("hashes")
    expected_hashes = expected_metadata["hashes"]
    if not isinstance(stored_hashes, Mapping):
        return False, [f"capture metadata missing hashes: {metadata_path}"]

    reasons: list[str] = []
    for key in sorted(set(stored_hashes) | set(expected_hashes)):
        if stored_hashes.get(key) == expected_hashes.get(key):
            continue
        reasons.extend(
            _capture_hash_mismatch_reasons(
                key,
                metadata,
                expected_metadata,
                spec_path,
            )
        )

    return not reasons, reasons


def _capture_hash_mismatch_reasons(
    key: str,
    metadata: Mapping[str, Any],
    expected_metadata: Mapping[str, Any],
    spec_path: Path,
) -> list[str]:
    if key == "spec":
        return [f"spec file changed: {spec_path}"]
    if key == "capture_params":
        return _capture_param_mismatch_reasons(
            metadata.get("capture_params"),
            expected_metadata.get("capture_params"),
        )
    if key == "binary":
        return _binary_mismatch_reasons(
            metadata.get("binary"),
            expected_metadata.get("binary"),
        )
    return [f"capture metadata hash changed: {key}"]


def _capture_param_mismatch_reasons(
    previous: Any,
    current: Any,
) -> list[str]:
    if not isinstance(previous, Mapping) or not isinstance(current, Mapping):
        return ["capture parameters changed"]

    reasons: list[str] = []
    for key in sorted(set(previous) | set(current)):
        previous_value = previous.get(key)
        current_value = current.get(key)
        if previous_value == current_value:
            continue
        if (
            key == "env"
            and isinstance(previous_value, Mapping)
            and isinstance(current_value, Mapping)
        ):
            reasons.extend(_env_mismatch_reasons(previous_value, current_value))
        else:
            reasons.append(
                f"capture parameter changed: {key}: "
                f"{previous_value!r} -> {current_value!r}"
            )
    return reasons or ["capture parameters changed"]


def _env_mismatch_reasons(
    previous: Mapping[str, Any],
    current: Mapping[str, Any],
) -> list[str]:
    reasons = []
    for key in sorted(set(previous) | set(current)):
        if previous.get(key) != current.get(key):
            reasons.append(
                f"capture env changed: {key}: "
                f"{previous.get(key)!r} -> {current.get(key)!r}"
            )
    return reasons


def _binary_mismatch_reasons(previous: Any, current: Any) -> list[str]:
    if not isinstance(previous, Mapping) or not isinstance(current, Mapping):
        return ["binary changed"]

    previous_path = previous.get("path")
    current_path = current.get("path")
    if previous.get("kind") == "compiled_binary" or current.get("kind") == "compiled_binary":
        if previous_path == current_path and current_path is not None:
            return [f"compiled binary file changed: {current_path}"]
        return [
            f"compiled binary file changed: {previous_path!r} -> {current_path!r}"
        ]

    reasons = _binary_file_mismatch_reasons(previous, current)
    if reasons:
        return reasons

    return ["binary fingerprint changed"]


def _binary_file_mismatch_reasons(
    previous: Mapping[str, Any],
    current: Mapping[str, Any],
) -> list[str]:
    previous_files = _binary_files_by_path(previous)
    current_files = _binary_files_by_path(current)
    reasons: list[str] = []
    for path in sorted(set(previous_files) | set(current_files)):
        if path not in previous_files:
            reasons.append(f"binary input file added: {path}")
        elif path not in current_files:
            reasons.append(f"binary input file removed: {path}")
        elif previous_files[path] != current_files[path]:
            reasons.append(f"binary input file changed: {path}")
    return reasons


def _binary_files_by_path(binary: Mapping[str, Any]) -> dict[str, str | None]:
    files = binary.get("files")
    if not isinstance(files, Sequence) or isinstance(files, str | bytes | bytearray):
        return {}

    by_path: dict[str, str | None] = {}
    for item in files:
        if isinstance(item, Mapping) and isinstance(item.get("path"), str):
            by_path[item["path"]] = item.get("sha256")
    return by_path


def _log_capture_cache_miss(output_path: Path, reasons: Sequence[str]) -> None:
    print(
        f"Capture directory exists but cannot reuse {output_path}; rerunning capture.",
        file=sys.stderr,
    )
    for reason in reasons:
        print(f"  - {reason}", file=sys.stderr)


def _directory_has_files(path: Path) -> bool:
    if not path.is_dir():
        return False
    return any(path.iterdir())


def _write_capture_metadata(metadata_path: Path, metadata: JsonObject) -> None:
    metadata_path.parent.mkdir(parents=True, exist_ok=True)
    metadata_path.write_text(
        f"{json.dumps(metadata, indent=2, sort_keys=True)}\n",
        encoding="utf-8",
    )


def _binary_fingerprint(command: Sequence[str]) -> JsonObject:
    command_list = [str(part) for part in command]
    files = []
    for part in command_list:
        path = _command_file_path(part)
        if path is not None:
            files.append({"path": str(path), "sha256": _file_sha256(path)})

    command_fingerprint = {
        "kind": "command",
        "command": command_list,
        "files": files,
    }
    return {
        **command_fingerprint,
        "hash": _json_hash(command_fingerprint),
    }


def _command_file_path(value: str) -> Path | None:
    path = Path(value)
    candidates = [path] if path.is_absolute() else [_repo_root() / path]
    for candidate in candidates:
        if candidate.is_file():
            return candidate.resolve()
    return None


def _file_sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _json_hash(value: Any) -> str:
    return hashlib.sha256(
        json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()


def _repo_relative_path(path: str | Path) -> Path:
    resolved = Path(path)
    if resolved.is_absolute():
        return resolved
    return _repo_root() / resolved


def _dotenv_values(path: Path) -> dict[str, str]:
    if not path.exists():
        return {}

    values: dict[str, str] = {}
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue

        key, value = line.split("=", 1)
        key = key.strip()
        value = value.strip()
        if not key:
            continue
        if len(value) >= 2 and value[0] == value[-1] and value[0] in {"'", '"'}:
            value = value[1:-1]
        values[key] = value
    return values


def _validate_capture_name(name: str, field_name: str) -> None:
    if (
        not name
        or "/" in name
        or "\\" in name
        or Path(name).is_absolute()
        or Path(name).name != name
        or name in {".", ".."}
    ):
        raise ValueError(f"{field_name} must be a single directory name")
