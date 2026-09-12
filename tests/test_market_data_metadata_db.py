from __future__ import annotations

import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from algo_trading.market_data.metadata_db import (
    build_schema_sql,
    build_upsert_script,
    upsert_manifest_segments,
    write_manifest_segments_csv,
)


class MarketDataMetadataDbTests(unittest.TestCase):
    def test_build_upsert_script_loads_csv_with_null_blanks(self) -> None:
        script = build_upsert_script(
            csv_path="/tmp/segments.csv",
            table_name="analytics.market_data_segments",
        )

        self.assertIn('CREATE TABLE IF NOT EXISTS "analytics"."market_data_segments"', script)
        self.assertIn("PRIMARY KEY (object_key)", script)
        self.assertIn("NULL ''", script)
        self.assertIn("ON CONFLICT (object_key) DO UPDATE SET", script)

    def test_schema_quotes_table_and_indexes(self) -> None:
        schema = build_schema_sql(table_name="analytics.market_data_segments")

        self.assertIn('CREATE TABLE IF NOT EXISTS "analytics"."market_data_segments"', schema)
        self.assertIn('CREATE INDEX IF NOT EXISTS "market_data_segments_time_idx"', schema)

    def test_write_manifest_segments_csv_writes_closed_segments(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            market_data_root = root / "market-data"
            catalog_root = root / "catalog"
            closed = self._write_file(
                market_data_root / "coinbase" / "events" / "MON-USD" / "2026" / "06" / "20" / "100_200.avro",
                b"closed",
            )
            manifest = catalog_root / "COINBASE" / "MONUSD" / "default" / "2026-06-20" / "manifest.json"
            self._write_manifest(
                manifest,
                market_data_root=market_data_root,
                segments=[
                    self._segment(market_data_root, closed, 100, 200, True),
                    {
                        "path": "coinbase/events/MON-USD/2026/06/20/300.avro",
                        "source_stream": "events",
                        "start_ns": 300,
                        "end_ns": None,
                        "closed": False,
                        "byte_size": 0,
                        "sha256": "",
                    },
                ],
            )
            csv_path = root / "segments.csv"

            count = write_manifest_segments_csv(
                catalog_root=catalog_root,
                market_data_root=market_data_root,
                output_path=csv_path,
                data_prefix="market-data/v1",
                status="closed_local",
            )

            rows = csv_path.read_text(encoding="utf-8").splitlines()
            self.assertEqual(count, 1)
            self.assertEqual(len(rows), 2)
            self.assertIn("COINBASE,COINBASE.MONUSD,MONUSD,events", rows[1])
            self.assertIn("market-data/v1/coinbase/events/MON-USD/2026/06/20/100_200.avro", rows[1])

    def test_upsert_manifest_segments_uses_libpq_env(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            market_data_root = root / "market-data"
            catalog_root = root / "catalog"
            segment = self._write_file(
                market_data_root / "kuru" / "incremental" / "addr" / "2026" / "06" / "20" / "100_200.avro",
                b"closed",
            )
            self._write_manifest(
                catalog_root / "KURU" / "MONUSDC" / "default" / "2026-06-20" / "manifest.json",
                market_data_root=market_data_root,
                segments=[self._segment(market_data_root, segment, 100, 200, True)],
            )
            calls: list[tuple[list[str], dict[str, str]]] = []

            def fake_runner(
                argv: list[str],
                *,
                env: dict[str, str],
            ) -> subprocess.CompletedProcess[str]:
                calls.append((argv, env))
                return subprocess.CompletedProcess(argv, 0, "", "")

            result = upsert_manifest_segments(
                catalog_root=catalog_root,
                market_data_root=market_data_root,
                database_url="postgresql://user:pass@example.com:5432/db?sslmode=require",
                runner=fake_runner,
            )

            self.assertEqual(getattr(result, "segment_rows"), 1)
            self.assertEqual(calls[0][0][:4], ["psql", "-v", "ON_ERROR_STOP=1", "-f"])
            self.assertEqual(calls[0][1]["PGHOST"], "example.com")
            self.assertEqual(calls[0][1]["PGDATABASE"], "db")
            self.assertNotIn("postgresql://user:pass", " ".join(calls[0][0]))

    @staticmethod
    def _write_file(path: Path, body: bytes) -> Path:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body)
        return path

    @staticmethod
    def _segment(
        market_data_root: Path,
        path: Path,
        start_ns: int,
        end_ns: int,
        closed: bool,
    ) -> dict[str, object]:
        body = path.read_bytes()
        return {
            "path": path.relative_to(market_data_root).as_posix(),
            "source_stream": "events",
            "start_ns": start_ns,
            "end_ns": end_ns,
            "closed": closed,
            "byte_size": len(body),
            "sha256": hashlib.sha256(body).hexdigest(),
        }

    @staticmethod
    def _write_manifest(
        path: Path,
        *,
        market_data_root: Path,
        segments: list[dict[str, object]],
    ) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "exchange": path.parts[-5],
                    "instrument": path.parts[-4],
                    "instrument_id": f"{path.parts[-5]}.{path.parts[-4]}",
                    "date": path.parts[-2],
                    "market_data_root": str(market_data_root),
                    "segments": segments,
                }
            ),
            encoding="utf-8",
        )
