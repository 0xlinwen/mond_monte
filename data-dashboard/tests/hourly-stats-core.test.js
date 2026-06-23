"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const {
  buildHourlyStatsConfigFromEnv,
  loadHourlyStats,
  normalizeStatsRow,
  quoteTableName,
} = require("../lib/hourly-stats-core");

test("builds hourly stats config from environment", () => {
  const config = buildHourlyStatsConfigFromEnv({
    MARKET_STATS_DATABASE_URL: "postgresql://user:secret@example/db",
    MARKET_STATS_TABLE: "analytics.hourly_market_stats",
  });

  assert.equal(config.databaseUrl, "postgresql://user:secret@example/db");
  assert.equal(config.tableName, '"analytics"."hourly_market_stats"');
});

test("rejects unsafe table names", () => {
  assert.equal(quoteTableName("hourly_market_stats"), '"hourly_market_stats"');
  assert.equal(quoteTableName("analytics.hourly_market_stats"), '"analytics"."hourly_market_stats"');
  assert.throws(() => quoteTableName("hourly-market-stats"), /TABLE or SCHEMA\.TABLE/);
  assert.throws(() => quoteTableName("too.many.parts"), /TABLE or SCHEMA\.TABLE/);
});

test("loads instruments, dates, and selected hourly rows", async () => {
  const calls = [];
  async function query(sql, params = []) {
    calls.push({ sql, params });
    if (sql.includes("SELECT DISTINCT instrument")) {
      return [{ instrument: "COINBASE.MONUSD" }, { instrument: "KURU.MONUSDC" }];
    }
    if (sql.includes("SELECT DISTINCT to_char")) {
      assert.deepEqual(params, ["KURU.MONUSDC"]);
      return [{ date: "2026-06-21" }, { date: "2026-06-20" }];
    }
    if (sql.includes("SELECT") && sql.includes("trade_count")) {
      assert.deepEqual(params, ["KURU.MONUSDC", "2026-06-20"]);
      return [
        {
          instrument: "KURU.MONUSDC",
          date: "2026-06-20",
          hour: "0",
          trade_count: "12",
          base_volume: "100.5",
          notional: "2.25",
          buy_notional: "1.25",
          sell_notional: "1",
          avg_bbo_spread_bps: "10",
          spread_bps_100: "11.1",
          spread_bps_1000: "12.2",
          spread_bps_10000: "13.3",
          spread_bps_100000: "14.4",
          start_price: "0.021",
          min_trade_price: "0.02",
          max_trade_price: "0.03",
          packet_count: "400",
          update_count: "800",
        },
      ];
    }
    throw new Error(`unexpected query: ${sql}`);
  }

  const result = await loadHourlyStats({
    query,
    tableName: '"hourly_market_stats"',
    requestedInstrument: "KURU.MONUSDC",
    requestedDate: "2026-06-20",
  });

  assert.deepEqual(result.instruments, ["COINBASE.MONUSD", "KURU.MONUSDC"]);
  assert.deepEqual(result.dates, ["2026-06-21", "2026-06-20"]);
  assert.equal(result.selected_instrument, "KURU.MONUSDC");
  assert.equal(result.selected_date, "2026-06-20");
  assert.equal(result.rows.length, 1);
  assert.equal(result.rows[0].trade_count, 12);
  assert.equal(result.rows[0].avg_bbo_spread_bps, 10);
  assert.equal(result.rows[0].spread_bps_100, 11.1);
  assert.equal(result.rows[0].spread_bps_1000, 12.2);
  assert.equal(result.rows[0].spread_bps_10000, 13.3);
  assert.equal(result.rows[0].spread_bps_100000, 14.4);
  assert.equal(calls.length, 3);
});

test("defaults to first instrument and latest date", async () => {
  async function query(sql) {
    if (sql.includes("SELECT DISTINCT instrument")) {
      return [{ instrument: "COINBASE.MONUSD" }];
    }
    if (sql.includes("SELECT DISTINCT to_char")) {
      return [{ date: "2026-06-22" }];
    }
    return [];
  }

  const result = await loadHourlyStats({
    query,
    tableName: '"hourly_market_stats"',
    requestedInstrument: "MISSING",
    requestedDate: "2026-01-01",
  });

  assert.equal(result.selected_instrument, "COINBASE.MONUSD");
  assert.equal(result.selected_date, "2026-06-22");
  assert.equal(result.row_count, 0);
});

test("returns an empty payload when the stats table does not exist yet", async () => {
  async function query() {
    const error = new Error('relation "hourly_market_stats" does not exist');
    error.code = "42P01";
    throw error;
  }

  const result = await loadHourlyStats({
    query,
    tableName: '"hourly_market_stats"',
  });

  assert.deepEqual(result.instruments, []);
  assert.deepEqual(result.rows, []);
  assert.equal(result.row_count, 0);
  assert.deepEqual(result.warnings, ["hourly_market_stats does not exist yet"]);
});

test("normalizes nullable numeric fields", () => {
  const row = normalizeStatsRow({
    instrument: "KURU.MONUSDC",
    date: new Date("2026-06-21T00:00:00Z"),
    hour: "3",
    trade_count: "4",
    base_volume: "5.5",
    notional: "6.5",
    buy_notional: "4",
    sell_notional: "2.5",
    avg_bbo_spread_bps: null,
    spread_bps_100: "",
    spread_bps_1000: "",
    spread_bps_10000: "",
    spread_bps_100000: "",
    start_price: "",
    min_trade_price: "0.02",
    max_trade_price: "0.03",
    packet_count: "7",
    update_count: "8",
  });

  assert.equal(row.date, "2026-06-21");
  assert.equal(row.hour, 3);
  assert.equal(row.avg_bbo_spread_bps, null);
  assert.equal(row.spread_bps_100, null);
  assert.equal(row.spread_bps_1000, null);
  assert.equal(row.spread_bps_10000, null);
  assert.equal(row.spread_bps_100000, null);
  assert.equal(row.start_price, null);
  assert.equal(row.packet_count, 7);
});
