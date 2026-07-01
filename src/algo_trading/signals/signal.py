from __future__ import annotations

from dataclasses import dataclass, field
import hashlib
import json
from typing import Any, Mapping, Sequence

JsonObject = dict[str, Any]


def _json_value(value: Any, *, signal_refs: bool = True) -> Any:
    if isinstance(value, Signal):
        return value.id if signal_refs else value.to_json()
    if isinstance(value, Mapping):
        return {
            str(key): _json_value(item, signal_refs=signal_refs)
            for key, item in value.items()
        }
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return [_json_value(item, signal_refs=signal_refs) for item in value]
    return value


@dataclass(frozen=True)
class Signal:
    """Generic Signal definition used to generate JSON specs."""

    name: str
    params: Mapping[str, Any] = field(default_factory=dict)

    @property
    def id(self) -> str:
        digest = hashlib.sha256(
            json.dumps(
                _json_value(self.params, signal_refs=True),
                sort_keys=True,
                separators=(",", ":"),
            ).encode("utf-8")
        ).hexdigest()[:16]
        return f"{self.name}:{digest}"

    def to_json(self) -> JsonObject:
        return {
            "id": self.id,
            "type": self.name,
            **_json_value(self.params, signal_refs=True),
        }

    def dependencies(self) -> list["Signal"]:
        deps: dict[str, Signal] = {}
        _collect_signal_dependencies(self.params, deps)
        return list(deps.values())

    def closure(self) -> list["Signal"]:
        signals: dict[str, Signal] = {}
        _collect_signal_closure(self, signals)
        return list(signals.values())

    def readable_str(self) -> str:
        if not self.params:
            return self.name
        params = ", ".join(
            f"{key}={_readable_value(value)}" for key, value in self.params.items()
        )
        return f"{self.name}({params})"

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params)

    def instruments(self) -> set[str]:
        return self.required_instruments


def _find_instruments(value: Any) -> set[str]:
    instruments: set[str] = set()
    if isinstance(value, Signal):
        return value.required_instruments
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


def _readable_value(value: Any) -> str:
    if isinstance(value, Signal):
        return value.readable_str()
    if isinstance(value, Mapping):
        items = ", ".join(
            f"{key}: {_readable_value(item)}" for key, item in value.items()
        )
        return f"{{{items}}}"
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return "[" + ", ".join(_readable_value(item) for item in value) + "]"
    if isinstance(value, str):
        return value
    return str(value)


def _collect_signal_dependencies(value: Any, deps: dict[str, Signal]) -> None:
    if isinstance(value, Signal):
        deps.setdefault(value.id, value)
        return
    if isinstance(value, Mapping):
        for item in value.values():
            _collect_signal_dependencies(item, deps)
        return
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        for item in value:
            _collect_signal_dependencies(item, deps)


def _collect_signal_closure(signal: Signal, signals: dict[str, Signal]) -> None:
    for dep in signal.dependencies():
        _collect_signal_closure(dep, signals)
    signals.setdefault(signal.id, signal)


__all__ = [
    "JsonObject",
    "Signal",
]
