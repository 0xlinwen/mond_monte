from __future__ import annotations

import argparse
import csv
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from typing import Callable, Iterable

from algo_trading.market_stats.hourly_market_stats_db import (
    libpq_env_from_database_url,
    psql_copy_path,
    quote_table_name,
)

DEFAULT_DATABASE_URL_ENV = "MARKET_DATA_SEGMENTS_DATABASE_URL"
DEFAULT_TABLE_NAME = "market_data_segments"
SEGMENT_COLUMNS = [
    "exchange",
    "instrument_id",
    "venue_symbol",
    "stream",
    "local_path",
    "object_key",
    "segment_start_ns",
    "segment_end_ns",
    "date",
    "byte_size",
    "sha256",
    "codec",
    "status",
    "closed_at",
    "uploaded_at",
    "verified_at",
]
Runner = Callable[..., subprocess.CompletedProcess[str]]
TABLE_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)?$")


def build_schema_sql(*, table_name: str = DEFAULT_TABLE_NAME) -> str:
    table = quote_table_name(table_name)
    return f"""CREATE TABLE IF NOT EXISTS {table} (
    exchange TEXT NOT NULL,
    instrument_id TEXT NOT NULL,
    venue_symbol TEXT NOT NULL,
    stream TEXT NOT NULL,
    local_path TEXT NOT NULL,
    object_key TEXT NOT NULL,
    segment_start_ns BIGINT NOT NULL,
    segment_end_ns BIGINT NOT NULL,
    date DATE NOT NULL,
    byte_size BIGINT NOT NULL,
    sha256 TEXT NOT NULL,
    codec TEXT,
    status TEXT NOT NULL,
    closed_at TIMESTAMPTZ,
    uploaded_at TIMESTAMPTZ,
    verified_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (object_key)
);

CREATE INDEX IF NOT EXISTS {index_name(table_name, "time")}
    ON {table} (exchange, instrument_id, stream, segment_start_ns, segment_end_ns);

CREATE INDEX IF NOT EXISTS {index_name(table_name, "date_exchange")}
    ON {table} (date, exchange);

CREATE INDEX IF NOT EXISTS {index_name(table_name, "status_updated")}
    ON {table} (status, updated_at);
"""


def build_upsert_script(
    *,
    csv_path: str | Path,
    table_name: str = DEFAULT_TABLE_NAME,
    replace_table: bool = False,
) -> str:
    table = quote_table_name(table_name)
    columns = ", ".join(SEGMENT_COLUMNS)
    update_assignments = ",\n        ".join(
        f"{column} = EXCLUDED.{column}" for column in SEGMENT_COLUMNS if column != "object_key"
    )
    drop = f"DROP TABLE IF EXISTS {table};\n\n" if replace_table else ""
    return f"""BEGIN;

{drop}{build_schema_sql(table_name=table_name)}

CREATE TEMP TABLE market_data_segments_stage (
    exchange TEXT NOT NULL,
    instrument_id TEXT NOT NULL,
    venue_symbol TEXT NOT NULL,
    stream TEXT NOT NULL,
    local_path TEXT NOT NULL,
    object_key TEXT NOT NULL,
    segment_start_ns BIGINT NOT NULL,
    segment_end_ns BIGINT NOT NULL,
    date DATE NOT NULL,
    byte_size BIGINT NOT NULL,
    sha256 TEXT NOT NULL,
    codec TEXT,
    status TEXT NOT NULL,
    closed_at TIMESTAMPTZ,
    uploaded_at TIMESTAMPTZ,
    verified_at TIMESTAMPTZ
) ON COMMIT DROP;

\\copy market_data_segments_stage ({columns}) FROM '{psql_copy_path(csv_path)}' WITH (FORMAT csv, HEADER true, NULL '')

INSERT INTO {table} ({columns})
SELECT {columns}
FROM market_data_segments_stage
ON CONFLICT (object_key) DO UPDATE SET
        {update_assignments},
        updated_at = now();

COMMIT;
"""


def write_manifest_segments_csv(
    *,
    catalog_root: str | Path,
    market_data_root: str | Path,
    output_path: str | Path,
    data_prefix: str = "market-data/v1",
    status: str = "closed_local",
    codec: str | None = None,
) -> int:
    catalog_root = Path(catalog_root)
    market_data_root = Path(market_data_root)
    output_path = Path(output_path)
    output_path.parent.mkdir(parents=True, exist_ok=True)
    count = 0
    with output_path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=SEGMENT_COLUMNS)
        writer.writeheader()
        for row in iter_manifest_segment_rows(
            catalog_root=catalog_root,
            market_data_root=market_data_root,
            data_prefix=data_prefix,
            status=status,
            codec=codec,
        ):
            writer.writerow(row)
            count += 1
    return count


def iter_manifest_segment_rows(
    *,
    catalog_root: Path,
    market_data_root: Path,
    data_prefix: str,
    status: str,
    codec: str | None,
) -> Iterable[dict[str, object]]:
    for manifest_path in sorted(catalog_root.rglob("manifest.json")):
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        exchange = str(manifest.get("exchange") or "").upper()
        instrument_id = str(manifest.get("instrument_id") or "")
        venue_symbol = str(manifest.get("instrument") or "")
        date = str(manifest.get("date") or "")
        if not exchange or not instrument_id or not date:
            continue
        for segment in manifest.get("segments", []):
            if not isinstance(segment, dict):
                continue
            if not segment.get("closed") or segment.get("end_ns") is None:
                continue
            relative_path = str(segment.get("path") or "")
            if not relative_path:
                continue
            local_path = market_data_root / relative_path
            yield {
                "exchange": exchange,
                "instrument_id": instrument_id,
                "venue_symbol": venue_symbol,
                "stream": str(segment.get("source_stream") or "events"),
                "local_path": str(local_path),
                "object_key": "/".join([data_prefix.strip("/"), relative_path]),
                "segment_start_ns": int(segment["start_ns"]),
                "segment_end_ns": int(segment["end_ns"]),
                "date": date,
                "byte_size": int(segment.get("byte_size") or 0),
                "sha256": str(segment.get("sha256") or ""),
                "codec": codec or "",
                "status": status,
                "closed_at": "",
                "uploaded_at": "",
                "verified_at": "",
            }


def upsert_manifest_segments(
    *,
    catalog_root: str | Path,
    market_data_root: str | Path,
    database_url: str,
    table_name: str = DEFAULT_TABLE_NAME,
    data_prefix: str = "market-data/v1",
    status: str = "closed_local",
    codec: str | None = None,
    psql_bin: str = "psql",
    replace_table: bool = False,
    runner: Runner | None = None,
) -> subprocess.CompletedProcess[str]:
    runner = runner or _run_checked
    env = os.environ.copy()
    env.update(libpq_env_from_database_url(database_url))
    with tempfile.TemporaryDirectory(prefix="algo-mm-segment-metadata-") as tmp:
        tmp_path = Path(tmp)
        csv_path = tmp_path / "segments.csv"
        row_count = write_manifest_segments_csv(
            catalog_root=catalog_root,
            market_data_root=market_data_root,
            output_path=csv_path,
            data_prefix=data_prefix,
            status=status,
            codec=codec,
        )
        script_path = tmp_path / "upsert.sql"
        script_path.write_text(
            build_upsert_script(
                csv_path=csv_path,
                table_name=table_name,
                replace_table=replace_table,
            ),
            encoding="utf-8",
        )
        result = runner([psql_bin, "-v", "ON_ERROR_STOP=1", "-f", str(script_path)], env=env)
        result.segment_rows = row_count  # type: ignore[attr-defined]
        return result


def index_name(table_name: str, suffix: str) -> str:
    if not TABLE_RE.fullmatch(table_name):
        quote_table_name(table_name)
    base = table_name.split(".")[-1]
    return quote_table_name(f"{base}_{suffix}_idx")


def main(argv: list[str] | None = None) -> int:
    parser = arg_parser()
    args = parser.parse_args(argv)
    if args.command == "schema":
        print(build_schema_sql(table_name=args.table_name))
        return 0
    if args.command == "upsert-manifests":
        database_url = os.environ.get(args.database_url_env)
        if not database_url:
            parser.error(f"{args.database_url_env} is not set")
        result = upsert_manifest_segments(
            catalog_root=args.catalog_root,
            market_data_root=args.market_data_root,
            database_url=database_url,
            table_name=args.table_name,
            data_prefix=args.data_prefix,
            status=args.status,
            codec=args.codec,
            psql_bin=args.psql_bin,
            replace_table=args.replace_table,
        )
        print(
            json.dumps(
                {
                    "completed": True,
                    "table": args.table_name,
                    "segment_rows": getattr(result, "segment_rows", None),
                    "database_url_env": args.database_url_env,
                },
                indent=2,
            )
        )
        return 0
    parser.error("a command is required")
    return 2


def arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="market-data-metadata-db",
        description="Load market-data segment metadata into Postgres.",
    )
    subparsers = parser.add_subparsers(dest="command")
    schema = subparsers.add_parser("schema", help="print the segment metadata schema")
    schema.add_argument("--table-name", default=DEFAULT_TABLE_NAME)
    upsert = subparsers.add_parser("upsert-manifests", help="upsert manifest segments")
    upsert.add_argument("--market-data-root", required=True)
    upsert.add_argument("--catalog-root", required=True)
    upsert.add_argument("--database-url-env", default=DEFAULT_DATABASE_URL_ENV)
    upsert.add_argument("--table-name", default=DEFAULT_TABLE_NAME)
    upsert.add_argument("--data-prefix", default="market-data/v1")
    upsert.add_argument("--status", default="closed_local")
    upsert.add_argument("--codec")
    upsert.add_argument("--psql-bin", default="psql")
    upsert.add_argument("--replace-table", action="store_true")
    return parser


def _run_checked(
    argv: list[str],
    *,
    env: dict[str, str],
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, text=True, capture_output=True, check=True, env=env)


if __name__ == "__main__":
    raise SystemExit(main())
