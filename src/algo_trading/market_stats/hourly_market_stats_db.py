from __future__ import annotations

import argparse
import csv
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from typing import Callable
from urllib.parse import parse_qsl
from urllib.parse import unquote
from urllib.parse import urlsplit

EXPECTED_COLUMNS = [
    "instrument",
    "date",
    "hour",
    "trade_count",
    "base_volume",
    "notional",
    "buy_notional",
    "sell_notional",
    "avg_bbo_spread_bps",
    "spread_bps_100",
    "spread_bps_1000",
    "spread_bps_10000",
    "spread_bps_25000",
    "spread_bps_50000",
    "spread_bps_100000",
    "start_price",
    "min_trade_price",
    "max_trade_price",
    "packet_count",
    "update_count",
]
DEFAULT_DATABASE_URL_ENV = "MARKET_STATS_DATABASE_URL"
DEFAULT_TABLE_NAME = "hourly_market_stats"
IDENT_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
Runner = Callable[..., subprocess.CompletedProcess[str]]
LIBPQ_QUERY_ENV = {
    "application_name": "PGAPPNAME",
    "channel_binding": "PGCHANNELBINDING",
    "connect_timeout": "PGCONNECT_TIMEOUT",
    "gssencmode": "PGGSSENCMODE",
    "krbsrvname": "PGKRBSRVNAME",
    "requirepeer": "PGREQUIREPEER",
    "sslcert": "PGSSLCERT",
    "sslcompression": "PGSSLCOMPRESSION",
    "sslcrl": "PGSSLCRL",
    "sslkey": "PGSSLKEY",
    "sslmode": "PGSSLMODE",
    "sslrootcert": "PGSSLROOTCERT",
    "target_session_attrs": "PGTARGETSESSIONATTRS",
}


def upsert_hourly_market_stats_csv(
    *,
    csv_path: str | Path,
    database_url: str,
    table_name: str = DEFAULT_TABLE_NAME,
    psql_bin: str = "psql",
    replace_table: bool = False,
    runner: Runner | None = None,
) -> subprocess.CompletedProcess[str]:
    csv_path = Path(csv_path)
    validate_csv_header(csv_path)
    script = build_upsert_script(
        csv_path=csv_path,
        table_name=table_name,
        replace_table=replace_table,
    )
    runner = runner or _run_checked
    env = os.environ.copy()
    env.update(libpq_env_from_database_url(database_url))
    with tempfile.NamedTemporaryFile(
        "w",
        encoding="utf-8",
        suffix=".sql",
        prefix="algo-mm-hourly-market-stats-",
        delete=False,
    ) as handle:
        handle.write(script)
        script_path = Path(handle.name)
    try:
        return runner(
            [psql_bin, "-v", "ON_ERROR_STOP=1", "-f", str(script_path)],
            env=env,
        )
    finally:
        script_path.unlink(missing_ok=True)


def libpq_env_from_database_url(database_url: str) -> dict[str, str]:
    """Translate a Postgres URL into libpq env vars without exposing it in argv."""
    parsed = urlsplit(database_url)
    if parsed.scheme not in {"postgres", "postgresql"}:
        return {"PGDATABASE": database_url}

    env: dict[str, str] = {}
    if parsed.hostname:
        env["PGHOST"] = parsed.hostname
    if parsed.port is not None:
        env["PGPORT"] = str(parsed.port)
    if parsed.username is not None:
        env["PGUSER"] = unquote(parsed.username)
    if parsed.password is not None:
        env["PGPASSWORD"] = unquote(parsed.password)

    database = parsed.path[1:] if parsed.path.startswith("/") else parsed.path
    if database:
        env["PGDATABASE"] = unquote(database)

    for key, value in parse_qsl(parsed.query, keep_blank_values=True):
        env_name = LIBPQ_QUERY_ENV.get(key)
        if env_name:
            env[env_name] = value
    return env


def build_upsert_script(
    *,
    csv_path: str | Path,
    table_name: str,
    replace_table: bool = False,
) -> str:
    table = quote_table_name(table_name)
    copy_path = psql_copy_path(csv_path)
    columns = (
        "instrument, date, hour, trade_count, base_volume, notional, "
        "buy_notional, sell_notional, avg_bbo_spread_bps, spread_bps_100, "
        "spread_bps_1000, spread_bps_10000, spread_bps_25000, spread_bps_50000, "
        "spread_bps_100000, start_price, "
        "min_trade_price, max_trade_price, "
        "packet_count, update_count"
    )
    update_assignments = ",\n        ".join(
        f"{column} = EXCLUDED.{column}"
        for column in [
            "trade_count",
            "base_volume",
            "notional",
            "buy_notional",
            "sell_notional",
            "avg_bbo_spread_bps",
            "spread_bps_100",
            "spread_bps_1000",
            "spread_bps_10000",
            "spread_bps_25000",
            "spread_bps_50000",
            "spread_bps_100000",
            "start_price",
            "min_trade_price",
            "max_trade_price",
            "packet_count",
            "update_count",
        ]
    )
    drop = f"DROP TABLE IF EXISTS {table};\n\n" if replace_table else ""
    return f"""BEGIN;

{drop}\
CREATE TABLE IF NOT EXISTS {table} (
    instrument TEXT NOT NULL,
    date DATE NOT NULL,
    hour SMALLINT NOT NULL CHECK (hour >= 0 AND hour <= 23),
    trade_count BIGINT NOT NULL,
    base_volume DOUBLE PRECISION NOT NULL,
    notional DOUBLE PRECISION NOT NULL,
    buy_notional DOUBLE PRECISION NOT NULL,
    sell_notional DOUBLE PRECISION NOT NULL,
    avg_bbo_spread_bps DOUBLE PRECISION,
    spread_bps_100 DOUBLE PRECISION,
    spread_bps_1000 DOUBLE PRECISION,
    spread_bps_10000 DOUBLE PRECISION,
    spread_bps_25000 DOUBLE PRECISION,
    spread_bps_50000 DOUBLE PRECISION,
    spread_bps_100000 DOUBLE PRECISION,
    start_price DOUBLE PRECISION,
    min_trade_price DOUBLE PRECISION,
    max_trade_price DOUBLE PRECISION,
    packet_count BIGINT NOT NULL,
    update_count BIGINT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (instrument, date, hour)
);

ALTER TABLE {table} ADD COLUMN IF NOT EXISTS spread_bps_25000 DOUBLE PRECISION;
ALTER TABLE {table} ADD COLUMN IF NOT EXISTS spread_bps_50000 DOUBLE PRECISION;

CREATE TEMP TABLE hourly_market_stats_stage (
    instrument TEXT NOT NULL,
    date DATE NOT NULL,
    hour SMALLINT NOT NULL CHECK (hour >= 0 AND hour <= 23),
    trade_count BIGINT NOT NULL,
    base_volume DOUBLE PRECISION NOT NULL,
    notional DOUBLE PRECISION NOT NULL,
    buy_notional DOUBLE PRECISION NOT NULL,
    sell_notional DOUBLE PRECISION NOT NULL,
    avg_bbo_spread_bps DOUBLE PRECISION,
    spread_bps_100 DOUBLE PRECISION,
    spread_bps_1000 DOUBLE PRECISION,
    spread_bps_10000 DOUBLE PRECISION,
    spread_bps_25000 DOUBLE PRECISION,
    spread_bps_50000 DOUBLE PRECISION,
    spread_bps_100000 DOUBLE PRECISION,
    start_price DOUBLE PRECISION,
    min_trade_price DOUBLE PRECISION,
    max_trade_price DOUBLE PRECISION,
    packet_count BIGINT NOT NULL,
    update_count BIGINT NOT NULL
) ON COMMIT DROP;

\\copy hourly_market_stats_stage ({columns}) FROM '{copy_path}' WITH (FORMAT csv, HEADER true)

INSERT INTO {table} ({columns})
SELECT {columns}
FROM hourly_market_stats_stage
ON CONFLICT (instrument, date, hour) DO UPDATE SET
        {update_assignments},
        updated_at = now();

COMMIT;
"""


def validate_csv_header(path: str | Path) -> None:
    with Path(path).open(newline="", encoding="utf-8") as handle:
        reader = csv.reader(handle)
        header = next(reader, None)
    if header != EXPECTED_COLUMNS:
        raise ValueError(
            "hourly market stats CSV header mismatch: "
            f"expected {EXPECTED_COLUMNS}, got {header}"
        )


def quote_table_name(table_name: str) -> str:
    parts = table_name.split(".")
    if len(parts) not in {1, 2}:
        raise ValueError("table name must be TABLE or SCHEMA.TABLE")
    return ".".join(quote_ident(part) for part in parts)


def quote_ident(value: str) -> str:
    if not IDENT_RE.fullmatch(value):
        raise ValueError(f"invalid SQL identifier: {value!r}")
    return f'"{value}"'


def psql_copy_path(path: str | Path) -> str:
    return str(path).replace("'", "''")


def main(argv: list[str] | None = None) -> int:
    parser = arg_parser()
    args = parser.parse_args(argv)
    if args.command == "upsert":
        database_url = os.environ.get(args.database_url_env)
        if not database_url:
            parser.error(f"{args.database_url_env} is not set")
        upsert_hourly_market_stats_csv(
            csv_path=args.csv,
            database_url=database_url,
            table_name=args.table_name,
            psql_bin=args.psql_bin,
            replace_table=args.replace_table,
        )
        print(
            json.dumps(
                {
                    "completed": True,
                    "csv": str(args.csv),
                    "table": args.table_name,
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
        prog="hourly-market-stats-db",
        description="Load hourly market stats CSVs into Postgres/Neon.",
    )
    subparsers = parser.add_subparsers(dest="command")
    upsert = subparsers.add_parser("upsert", help="upsert one hourly stats CSV")
    upsert.add_argument("--csv", required=True, help="hourly_market_stats.py CSV output")
    upsert.add_argument(
        "--database-url-env",
        default=DEFAULT_DATABASE_URL_ENV,
        help=f"environment variable containing the Postgres URL; defaults to {DEFAULT_DATABASE_URL_ENV}",
    )
    upsert.add_argument("--table-name", default=DEFAULT_TABLE_NAME)
    upsert.add_argument("--psql-bin", default="psql")
    upsert.add_argument(
        "--replace-table",
        action="store_true",
        help="drop and recreate the target table before loading this CSV",
    )
    return parser


def _run_checked(
    argv: list[str],
    *,
    env: dict[str, str],
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, text=True, capture_output=True, check=True, env=env)


if __name__ == "__main__":
    raise SystemExit(main())
