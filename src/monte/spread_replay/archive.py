"""Daily 50 ms price archives and window queries for spread replay."""

from __future__ import annotations

from collections import OrderedDict
from collections.abc import Mapping
from dataclasses import dataclass
from datetime import date, datetime, timedelta, timezone
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import tempfile
from typing import Any
import zipfile

import numpy as np

from monte.spread_replay import config

ARCHIVE_VERSION = config.ARCHIVE_VERSION
PRICE_FIELDS = ("pfn_bid", "pfn_ask", "top_bid", "top_ask")
SERIES_FIELDS = (*PRICE_FIELDS, "valid")
DAY_NS = 86_400_000_000_000
_EPOCH = date(1970, 1, 1)
#: Byte budget of the lazy window series cache. A report walks one (venue, coin)
#: at a time, so this bounds peak memory instead of holding every series at once.
WINDOW_CACHE_BYTES = 512 * 1024 * 1024


class ArchiveError(RuntimeError):
    """The requested archive day is missing or incomplete."""


def parse_date(value: str | date | datetime) -> date:
    if isinstance(value, datetime):
        if value.tzinfo is None:
            raise ValueError("date-time must carry a UTC offset")
        return value.astimezone(timezone.utc).date()
    if isinstance(value, date):
        return value
    try:
        return date.fromisoformat(value)
    except ValueError as error:
        raise ValueError(f"invalid UTC date {value!r}; expected YYYY-MM-DD") from error


def day_start_ns(day: date) -> int:
    return (day - _EPOCH).days * DAY_NS


def date_from_ns(ts_ns: int) -> date:
    return _EPOCH + timedelta(days=int(ts_ns) // DAY_NS)


@dataclass(frozen=True)
class DayLayout:
    chunks: int = config.CHUNKS_PER_DAY
    samples_per_chunk: int = config.SAMPLES_PER_CHUNK
    grid_ms: int = config.GRID_MS

    def __post_init__(self) -> None:
        if self.chunks <= 0 or self.samples_per_chunk <= 0 or self.grid_ms <= 0:
            raise ValueError("DayLayout values must be positive")

    @property
    def grid_ns(self) -> int:
        return self.grid_ms * 1_000_000

    @property
    def chunk_ns(self) -> int:
        return (self.samples_per_chunk + 1) * self.grid_ns

    @property
    def rows(self) -> int:
        return self.chunks * self.samples_per_chunk

    def chunk_start_ns(self, day_start: int, chunk: int) -> int:
        return day_start + chunk * self.chunk_ns

    def row_ts_ns(self, day_start: int, row: int) -> int:
        chunk, offset = divmod(row, self.samples_per_chunk)
        return self.chunk_start_ns(day_start, chunk) + (offset + 1) * self.grid_ns

    def rows_for_offsets(self, offsets: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        chunk = offsets // self.chunk_ns
        remainder = offsets % self.chunk_ns
        point = remainder // self.grid_ns
        ok = (
            (chunk < self.chunks)
            & (remainder % self.grid_ns == 0)
            & (point >= 1)
            & (point <= self.samples_per_chunk)
        )
        rows = chunk * self.samples_per_chunk + point - 1
        return rows, ok

    def to_mapping(self) -> dict[str, int]:
        return {
            "chunks": self.chunks,
            "samples_per_chunk": self.samples_per_chunk,
            "grid_ms": self.grid_ms,
        }

    @classmethod
    def from_mapping(cls, data: Mapping[str, Any]) -> "DayLayout":
        return cls(
            chunks=int(data["chunks"]),
            samples_per_chunk=int(data["samples_per_chunk"]),
            grid_ms=int(data["grid_ms"]),
        )


@dataclass(frozen=True)
class DaySeries:
    pfn_bid: np.ndarray
    pfn_ask: np.ndarray
    top_bid: np.ndarray
    top_ask: np.ndarray
    valid: np.ndarray

    def __len__(self) -> int:
        return int(np.asarray(self.pfn_bid).size)

    def as_dict(self) -> dict[str, np.ndarray]:
        return {name: getattr(self, name) for name in SERIES_FIELDS}


@dataclass(frozen=True)
class Window:
    grid_ms: int
    ts_ns: np.ndarray
    series: Mapping[tuple[str, str], dict[str, np.ndarray]]

    def __len__(self) -> int:
        return int(self.ts_ns.size)


def archive_day_dir(root: str | Path, day: date) -> Path:
    return Path(root) / "v1" / day.isoformat()


def success_marker(root: str | Path, day: date) -> Path:
    return archive_day_dir(root, day) / "_SUCCESS.json"


def write_day_archive(
    root: str | Path,
    day: str | date | datetime,
    series: Mapping[tuple[str, str], DaySeries],
    layout: DayLayout | None = None,
    *,
    force: bool = False,
) -> Path:
    layout = layout or DayLayout()
    day = parse_date(day)
    day_path = archive_day_dir(root, day)
    marker = success_marker(root, day)
    if marker.is_file() and not force:
        return marker

    day_path.mkdir(parents=True, exist_ok=True)
    build = Path(tempfile.mkdtemp(prefix=".build-", dir=day_path))
    try:
        files: dict[str, dict[str, Any]] = {}
        venues: dict[str, list[str]] = {}
        for key in sorted(series):
            venue, coin = key
            item = series[key]
            if len(item) != layout.rows:
                raise ValueError(
                    f"{venue}/{coin} has {len(item)} rows, expected {layout.rows}"
                )
            relative = f"{venue}/{coin}.npz"
            path = build / relative
            _write_npz(path, item)
            files[relative] = {"rows": len(item), "sha256": _sha256(path)}
            venues.setdefault(coin, []).append(venue)

        for relative in files:
            target = day_path / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            os.replace(build / relative, target)

        payload = {
            "version": ARCHIVE_VERSION,
            "date": day.isoformat(),
            "generated_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "layout": layout.to_mapping(),
            "rows": layout.rows,
            "notional_usd": config.NOTIONAL_USD,
            "coins": sorted(venues),
            "venues": {coin: sorted(found) for coin, found in venues.items()},
            "files": files,
        }
        _atomic_write_text(marker, json.dumps(payload, indent=1) + "\n")
        return marker
    finally:
        shutil.rmtree(build, ignore_errors=True)


def _day_manifest(
    root: str | Path, day: date, layout: DayLayout | None
) -> tuple[Path, Mapping[str, Any], DayLayout]:
    day_path = archive_day_dir(root, day)
    marker = success_marker(root, day)
    if not marker.is_file():
        raise ArchiveError(f"archive day {day} is incomplete: missing {marker}")
    payload = json.loads(marker.read_text(encoding="utf-8"))
    if payload.get("version") != ARCHIVE_VERSION:
        raise ArchiveError(f"archive day {day} has unsupported version {payload.get('version')}")
    archived_layout = DayLayout.from_mapping(payload["layout"])
    if layout is not None and archived_layout != layout:
        raise ArchiveError(f"archive day {day} uses layout {archived_layout}, expected {layout}")

    files = payload.get("files")
    if not isinstance(files, Mapping):
        raise ArchiveError(f"archive day {day} has no file manifest")
    return day_path, files, archived_layout


def load_day(
    root: str | Path, day: str | date | datetime, layout: DayLayout | None = None
) -> dict[tuple[str, str], DaySeries]:
    day = parse_date(day)
    day_path, files, archived_layout = _day_manifest(root, day, layout)
    result: dict[tuple[str, str], DaySeries] = {}
    for relative in files:
        venue, name = str(relative).split("/", 1)
        if not name.endswith(".npz"):
            raise ArchiveError(f"archive day {day} has invalid file {relative}")
        coin = name[:-4]
        path = day_path / relative
        if not path.is_file():
            raise ArchiveError(f"archive day {day} is missing {venue}/{coin}")
        arrays = _read_npz(path)
        item = DaySeries(**arrays)
        if len(item) != archived_layout.rows:
            raise ArchiveError(
                f"archive day {day} {venue}/{coin} has {len(item)} rows, expected {archived_layout.rows}"
            )
        result[(venue, coin)] = item
    return result


class _LazyWindowSeries(Mapping[tuple[str, str], dict[str, np.ndarray]]):
    """Window series stitched from the archive on first access, behind a byte-capped LRU."""

    def __init__(
        self,
        days: list[tuple[date, Path, Mapping[str, Any]]],
        keys: set[tuple[str, str]],
        ts_ns: np.ndarray,
        layout: DayLayout,
        cache_bytes: int,
    ) -> None:
        self._days = days
        self._keys = tuple(sorted(keys))
        self._key_set = frozenset(keys)
        self._ts_ns = ts_ns
        self._layout = layout
        self._cache_bytes = max(0, int(cache_bytes))
        self._cache: OrderedDict[tuple[str, str], dict[str, np.ndarray]] = OrderedDict()
        self._cache_used = 0

    def __iter__(self):  # type: ignore[override]
        return iter(self._keys)

    def __len__(self) -> int:
        return len(self._keys)

    def __contains__(self, key: object) -> bool:
        return key in self._key_set

    def __getitem__(self, key: tuple[str, str]) -> dict[str, np.ndarray]:
        if key not in self._key_set:
            raise KeyError(key)
        cached = self._cache.get(key)
        if cached is not None:
            self._cache.move_to_end(key)
            return cached
        arrays = self._read(key)
        self._cache[key] = arrays
        self._cache_used += _arrays_bytes(arrays)
        while self._cache and self._cache_used > self._cache_bytes:
            _, evicted = self._cache.popitem(last=False)
            self._cache_used -= _arrays_bytes(evicted)
        return arrays

    def _read(self, key: tuple[str, str]) -> dict[str, np.ndarray]:
        venue, coin = key
        relative = f"{venue}/{coin}.npz"
        arrays: dict[str, np.ndarray] = {
            name: np.full(self._ts_ns.size, np.nan, dtype=np.float32) for name in PRICE_FIELDS
        }
        arrays["valid"] = np.zeros(self._ts_ns.size, dtype=np.uint8)
        for day, day_path, files in self._days:
            if relative not in files:
                continue
            path = day_path / relative
            if not path.is_file():
                raise ArchiveError(f"archive day {day} is missing {venue}/{coin}")
            item = DaySeries(**_read_npz(path))
            if len(item) != self._layout.rows:
                raise ArchiveError(
                    f"archive day {day} {venue}/{coin} has {len(item)} rows, "
                    f"expected {self._layout.rows}"
                )
            day_start = day_start_ns(day)
            lo = int(np.searchsorted(self._ts_ns, day_start, side="left"))
            hi = int(np.searchsorted(self._ts_ns, day_start + DAY_NS, side="left"))
            if lo >= hi:
                continue
            rows, ok = self._layout.rows_for_offsets(self._ts_ns[lo:hi] - day_start)
            if not np.any(ok):
                continue
            positions = np.arange(lo, hi)[ok]
            rows = rows[ok]
            for name in PRICE_FIELDS:
                arrays[name][positions] = getattr(item, name)[rows]
            arrays["valid"][positions] = item.valid[rows]
        return arrays


def _arrays_bytes(arrays: Mapping[str, np.ndarray]) -> int:
    return sum(int(values.nbytes) for values in arrays.values())


def load_window(
    root: str | Path,
    start_ts_ns: int,
    end_ts_ns: int,
    layout: DayLayout | None = None,
    *,
    venues: set[str] | None = None,
    coins: set[str] | None = None,
    cache_bytes: int = WINDOW_CACHE_BYTES,
) -> Window:
    layout = layout or DayLayout()
    start = int(start_ts_ns)
    end = int(end_ts_ns)
    if end < start:
        raise ValueError("window end is before its start")

    days: list[tuple[date, Path, Mapping[str, Any]]] = []
    keys: set[tuple[str, str]] = set()
    day = date_from_ns(start)
    last_day = date_from_ns(end)
    while day <= last_day:
        day_path, files, _ = _day_manifest(root, day, layout)
        for relative in files:
            venue, name = str(relative).split("/", 1)
            if not name.endswith(".npz"):
                raise ArchiveError(f"archive day {day} has invalid file {relative}")
            keys.add((venue, name[:-4]))
        days.append((day, day_path, files))
        day += timedelta(days=1)

    if venues is not None:
        keys = {key for key in keys if key[0] in venues}
    if coins is not None:
        keys = {key for key in keys if key[1] in coins}

    grid = layout.grid_ns
    first = ((start + grid - 1) // grid) * grid
    last = (end // grid) * grid
    if first > last:
        ts_ns = np.empty(0, dtype=np.int64)
    else:
        ts_ns = np.arange(first, last + grid, grid, dtype=np.int64)

    series = _LazyWindowSeries(days, keys, ts_ns, layout, cache_bytes)
    return Window(grid_ms=layout.grid_ms, ts_ns=ts_ns, series=series)


def _write_npz(path: Path, series: DaySeries) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED, allowZip64=True) as archive:
        for name in SERIES_FIELDS:
            dtype = np.uint8 if name == "valid" else np.float32
            values = np.ascontiguousarray(getattr(series, name), dtype=dtype)
            buffer = io.BytesIO()
            np.save(buffer, values, allow_pickle=False)
            info = zipfile.ZipInfo(f"{name}.npy", date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, buffer.getvalue())


def _read_npz(path: Path) -> dict[str, np.ndarray]:
    data = np.load(path)
    try:
        return {name: data[name] for name in SERIES_FIELDS}
    finally:
        data.close()


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _atomic_write_text(path: Path, text: str) -> None:
    temporary = path.with_name(f"{path.name}.tmp-{os.getpid()}")
    try:
        temporary.write_text(text, encoding="utf-8")
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)
