"use strict";

const DEFAULT_TABLE_NAME = "hourly_market_stats";
const TABLE_RE = /^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)?$/;

function hourlyStatsHandler(req, res) {
  return handleHourlyStatsRequest(req, res).catch((error) => {
    const status = error.statusCode || 500;
    sendJson(res, status, {
      error: error.publicMessage || error.message || "hourly stats request failed",
    });
  });
}

async function handleHourlyStatsRequest(req, res) {
  if (req.method === "OPTIONS") {
    res.setHeader("Access-Control-Allow-Origin", "*");
    res.setHeader("Access-Control-Allow-Methods", "GET, OPTIONS");
    res.setHeader("Access-Control-Allow-Headers", "Content-Type");
    res.statusCode = 204;
    res.end();
    return;
  }
  if (req.method !== "GET") {
    const error = new Error("method not allowed");
    error.statusCode = 405;
    error.publicMessage = "method not allowed";
    throw error;
  }

  const requestUrl = new URL(req.url || "/", `https://${req.headers.host || "localhost"}`);
  const config = buildHourlyStatsConfigFromEnv(process.env);
  const query = await createNeonQuery(config.databaseUrl);
  const payload = await loadHourlyStats({
    query,
    tableName: config.tableName,
    requestedInstrument: requestUrl.searchParams.get("instrument") || "",
    requestedDate: requestUrl.searchParams.get("date") || "",
  });
  sendJson(res, 200, payload, {
    "Cache-Control": "s-maxage=60, stale-while-revalidate=300",
  });
}

function buildHourlyStatsConfigFromEnv(env) {
  const databaseUrl = pickEnv(env, ["MARKET_STATS_DATABASE_URL", "DATABASE_URL", "POSTGRES_URL"]);
  if (!databaseUrl) {
    const error = new Error("missing Vercel environment variable: MARKET_STATS_DATABASE_URL");
    error.statusCode = 500;
    error.publicMessage = error.message;
    throw error;
  }
  const tableName = pickEnv(env, ["MARKET_STATS_TABLE", "MARKET_STATS_TABLE_NAME"]) || DEFAULT_TABLE_NAME;
  return {
    databaseUrl,
    tableName: quoteTableName(tableName),
    sourceLabel: tableName,
  };
}

async function createNeonQuery(databaseUrl) {
  const { neon } = await import("@neondatabase/serverless");
  const sql = neon(databaseUrl, { fullResults: true });
  return async (queryText, params = []) => {
    const result = await sql.query(queryText, params);
    return result.rows || result;
  };
}

async function loadHourlyStats({
  query,
  tableName = quoteTableName(DEFAULT_TABLE_NAME),
  requestedInstrument = "",
  requestedDate = "",
}) {
  let instruments;
  try {
    instruments = (
      await query(`SELECT DISTINCT instrument FROM ${tableName} ORDER BY instrument`)
    ).map((row) => String(row.instrument));
  } catch (error) {
    if (!isMissingTableError(error)) {
      throw error;
    }
    return emptyHourlyStatsPayload({
      tableName,
      warning: `${tableName.replace(/"/g, "")} does not exist yet`,
    });
  }
  const selectedInstrument = instruments.includes(requestedInstrument)
    ? requestedInstrument
    : instruments[0] || "";

  const dates = selectedInstrument
    ? (
        await query(
          `SELECT DISTINCT to_char(date, 'YYYY-MM-DD') AS date
           FROM ${tableName}
           WHERE instrument = $1
           ORDER BY date DESC`,
          [selectedInstrument],
        )
      ).map((row) => String(row.date))
    : [];
  const selectedDate = dates.includes(requestedDate) ? requestedDate : dates[0] || "";

  const rows =
    selectedInstrument && selectedDate
      ? (
          await query(
            `SELECT
                instrument,
                to_char(date, 'YYYY-MM-DD') AS date,
                hour,
                trade_count,
                base_volume,
                notional,
                buy_notional,
                sell_notional,
                avg_bbo_spread_bps,
                spread_bps_100,
                spread_bps_1000,
                spread_bps_10000,
                spread_bps_100000,
                start_price,
                min_trade_price,
                max_trade_price,
                packet_count,
                update_count
             FROM ${tableName}
             WHERE instrument = $1 AND date = $2::date
             ORDER BY hour`,
            [selectedInstrument, selectedDate],
          )
        ).map(normalizeStatsRow)
      : [];

  return {
    generated_at: new Date().toISOString().replace(".000Z", "Z"),
    table: tableName.replace(/"/g, ""),
    instruments,
    dates,
    selected_instrument: selectedInstrument,
    selected_date: selectedDate,
    row_count: rows.length,
    rows,
  };
}

function emptyHourlyStatsPayload({ tableName, warning }) {
  return {
    generated_at: new Date().toISOString().replace(".000Z", "Z"),
    table: tableName.replace(/"/g, ""),
    instruments: [],
    dates: [],
    selected_instrument: "",
    selected_date: "",
    row_count: 0,
    rows: [],
    warnings: warning ? [warning] : [],
  };
}

function isMissingTableError(error) {
  return error && (error.code === "42P01" || /relation .* does not exist/i.test(error.message || ""));
}

function normalizeStatsRow(row) {
  return {
    instrument: String(row.instrument),
    date: dateText(row.date),
    hour: toInteger(row.hour),
    trade_count: toInteger(row.trade_count),
    base_volume: toNumber(row.base_volume),
    notional: toNumber(row.notional),
    buy_notional: toNumber(row.buy_notional),
    sell_notional: toNumber(row.sell_notional),
    avg_bbo_spread_bps: toNullableNumber(row.avg_bbo_spread_bps),
    spread_bps_100: toNullableNumber(row.spread_bps_100),
    spread_bps_1000: toNullableNumber(row.spread_bps_1000),
    spread_bps_10000: toNullableNumber(row.spread_bps_10000),
    spread_bps_100000: toNullableNumber(row.spread_bps_100000),
    start_price: toNullableNumber(row.start_price),
    min_trade_price: toNullableNumber(row.min_trade_price),
    max_trade_price: toNullableNumber(row.max_trade_price),
    packet_count: toInteger(row.packet_count),
    update_count: toInteger(row.update_count),
  };
}

function dateText(value) {
  if (value instanceof Date) return value.toISOString().slice(0, 10);
  return String(value || "").slice(0, 10);
}

function toInteger(value) {
  const parsed = Number.parseInt(String(value ?? "0"), 10);
  return Number.isFinite(parsed) ? parsed : 0;
}

function toNumber(value) {
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : 0;
}

function toNullableNumber(value) {
  if (value === null || value === undefined || value === "") return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function quoteTableName(tableName) {
  if (!TABLE_RE.test(tableName)) {
    throw new Error("MARKET_STATS_TABLE must be TABLE or SCHEMA.TABLE");
  }
  return tableName
    .split(".")
    .map((part) => `"${part}"`)
    .join(".");
}

function pickEnv(env, names) {
  for (const name of names) {
    if (typeof env[name] === "string" && env[name].trim() !== "") {
      return env[name].trim();
    }
  }
  return "";
}

function sendJson(res, status, payload, headers = {}) {
  res.statusCode = status;
  res.setHeader("Content-Type", "application/json; charset=utf-8");
  res.setHeader("Access-Control-Allow-Origin", "*");
  for (const [name, value] of Object.entries(headers)) {
    res.setHeader(name, value);
  }
  res.end(JSON.stringify(payload));
}

module.exports = {
  buildHourlyStatsConfigFromEnv,
  handleHourlyStatsRequest,
  hourlyStatsHandler,
  loadHourlyStats,
  normalizeStatsRow,
  quoteTableName,
};
