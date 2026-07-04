from __future__ import annotations

from collections.abc import Mapping, Sequence
from typing import Any

from algo_trading.signals import Signal

from ._types import JsonObject

def _signal_tree(signal: Signal) -> JsonObject:
    return {
        "id": signal.id,
        "label": signal.readable_str(),
        "children": [
            _signal_tree_child(role, dependency)
            for role, dependency in _signal_dependency_roles(signal)
        ],
    }


def _signal_tree_child(role: str, signal: Signal) -> JsonObject:
    node = _signal_tree(signal)
    node["role"] = role
    return node


def _signal_dependency_roles(signal: Signal) -> list[tuple[str, Signal]]:
    roles: list[tuple[str, Signal]] = []
    for key, value in signal.params.items():
        roles.extend(_signal_roles_in_value(str(key), value))
    return roles


def _signal_roles_in_value(role: str, value: Any) -> list[tuple[str, Signal]]:
    if isinstance(value, Signal):
        return [(role, value)]
    if isinstance(value, Mapping):
        roles: list[tuple[str, Signal]] = []
        for key, item in value.items():
            roles.extend(_signal_roles_in_value(f"{role}.{key}", item))
        return roles
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        roles = []
        for index, item in enumerate(value):
            item_role = f"s{index}" if role == "signals" else f"{role}[{index}]"
            roles.extend(_signal_roles_in_value(item_role, item))
        return roles
    return []
