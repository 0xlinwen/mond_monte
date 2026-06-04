from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import hashlib
import json
import os
import subprocess
from pathlib import Path
from typing import Any

from signals import Signal

JsonObject = dict[str, Any]
SIGNAL_CAPTURE_ROOT_ENV = "SIGNAL_CAPTURE_ROOT"
CAPTURE_OUTPUT_FILENAME = "capture.csv"
CAPTURE_SPEC_FILENAME = "spec.json"


def _json_value(value: Any) -> Any:
    if isinstance(value, Signal):
        return value.to_json()
    if hasattr(value, "to_json"):
        return value.to_json()
    if isinstance(value, Mapping):
        return {str(key): _json_value(item) for key, item in value.items()}
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return [_json_value(item) for item in value]
    return value


def _find_instruments(value: Any) -> set[str]:
    instruments: set[str] = set()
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


def _sampler_id(sampler_type: str, params: Mapping[str, Any]) -> str:
    identity = {"type": sampler_type, **_json_value(params)}
    digest = hashlib.sha256(
        json.dumps(identity, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()[:16]
    return f"{sampler_type}:{digest}"


def _sampler_json(sampler: Any) -> Any:
    if isinstance(sampler, Sampler):
        return sampler.to_json()

    value = _json_value(sampler)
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
        return {"id": self.id, "type": self.type, **_json_value(self.params)}

    def instruments(self) -> set[str]:
        return _find_instruments(self.to_json())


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


@dataclass(frozen=True)
class TradeSampler(Sampler):
    def __init__(self, instrument: str, min_quantity: int | float = 0) -> None:
        super().__init__(
            type="TradeSampler",
            params={"instrument": instrument, "min_quantity": min_quantity},
        )


@dataclass(frozen=True)
class ClockSampler(Sampler):
    def __init__(self, interval_ms: int) -> None:
        if interval_ms <= 0:
            raise ValueError("interval_ms must be positive")
        super().__init__(type="ClockSampler", params={"interval_ms": interval_ms})


@dataclass(frozen=True, init=False)
class DataCaptureSpec:
    signals: Sequence[Any]
    samplers: Sequence[Any]
    capture_signals: Sequence[Any]
    feeds: Sequence[Mapping[str, Any]] | None = None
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
        feeds: Sequence[Mapping[str, Any]] | None = None,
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
        object.__setattr__(self, "feeds", feeds)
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
        signal_objects = self._signal_closure(self.signals)
        literal_signals = [
            _json_value(signal)
            for signal in self.signals
            if not isinstance(signal, Signal)
        ]
        signals = [signal.to_json() for signal in signal_objects] + literal_signals
        samplers = [_sampler_json(sampler) for sampler in self.samplers]

        spec: JsonObject = {
            "samplers": samplers,
            "signals": signals,
            "capture_signals": [_signal_ref(signal) for signal in self.capture_signals],
            "feeds": (
                list(self.feeds)
                if self.feeds is not None
                else self._infer_feeds(signals, samplers)
            ),
        }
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
    def _infer_feeds(signals: Sequence[Any], samplers: Sequence[Any]) -> list[JsonObject]:
        instruments = sorted(_find_instruments({"signals": signals, "samplers": samplers}))
        return [{"instrument": instrument} for instrument in instruments]

    @staticmethod
    def _signal_closure(values: Sequence[Any]) -> list[Signal]:
        signals: dict[str, Signal] = {}
        for value in values:
            if isinstance(value, Signal):
                for signal in value.closure():
                    signals.setdefault(signal.id, signal)
        return list(signals.values())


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
        spec_json = spec.to_json(indent=2)
        spec_path = _write_capture_spec(spec, spec_json, capture_env)

        return subprocess.run(
            [*_capture_command(binary_path), "--spec", str(spec_path)],
            text=True,
            capture_output=True,
            check=True,
            cwd=_repo_root(),
            env=capture_env,
        )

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
) -> Path:
    spec_path = _capture_spec_path(spec, env)
    spec_path.parent.mkdir(parents=True, exist_ok=True)
    spec_path.write_text(f"{spec_json}\n", encoding="utf-8")
    return spec_path


def _capture_spec_path(spec: DataCaptureSpec, env: Mapping[str, str]) -> Path:
    return _capture_directory(spec, env) / CAPTURE_SPEC_FILENAME


def _capture_directory(spec: DataCaptureSpec, env: Mapping[str, str]) -> Path:
    output_path = _capture_output_path(spec, env)
    if output_path is not None:
        return output_path.parent

    raise ValueError("DataCaptureSpec.name or output_path is required")


def _capture_output_path(spec: DataCaptureSpec, env: Mapping[str, str]) -> Path | None:
    output_path = _capture_output_path_value(spec, env)
    if output_path is None:
        return None
    return _repo_relative_path(output_path)


def _capture_output_path_value(
    spec: DataCaptureSpec,
    env: Mapping[str, str],
) -> str | None:
    if spec._output_path is not None:
        return spec._output_path

    if spec.name is None:
        return None

    capture_root = env.get(SIGNAL_CAPTURE_ROOT_ENV)
    if capture_root is None:
        raise ValueError(
            f"{SIGNAL_CAPTURE_ROOT_ENV} is required when "
            "DataCaptureSpec.name is set and output_path is not specified"
        )
    return str(Path(capture_root) / spec.name / CAPTURE_OUTPUT_FILENAME)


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
