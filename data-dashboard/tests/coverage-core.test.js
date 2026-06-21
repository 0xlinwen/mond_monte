"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const {
  buildCatalogConfigFromEnv,
  manifestKeyOverlapsRange,
  parseListObjectsXml,
  s3Url,
  scanCatalogManifests,
} = require("../lib/coverage-core");

test("builds a virtual-hosted Hetzner S3 config", () => {
  const config = buildCatalogConfigFromEnv({
    MARKET_DATA_S3_ENDPOINT: "https://fsn1.your-objectstorage.com",
    MARKET_DATA_S3_BUCKET: "algo-trading",
    MARKET_DATA_S3_ACCESS_KEY_ID: "key",
    MARKET_DATA_S3_SECRET_ACCESS_KEY: "secret",
    MARKET_DATA_S3_REGION: "fsn1",
  });

  assert.equal(config.endpointUrl, "https://algo-trading.fsn1.your-objectstorage.com");
  assert.equal(config.catalogPrefix, "catalog/v1");
  assert.equal(config.sourceLabel, "algo-trading.fsn1.your-objectstorage.com/catalog/v1");
  assert.equal(
    s3Url(config, "", { "list-type": "2", prefix: "catalog/v1/" }).toString(),
    "https://algo-trading.fsn1.your-objectstorage.com/?list-type=2&prefix=catalog%2Fv1%2F",
  );
});

test("keeps an endpoint that already includes the bucket host", () => {
  const config = buildCatalogConfigFromEnv({
    MARKET_DATA_S3_ENDPOINT: "algo-trading.fsn1.your-objectstorage.com",
    MARKET_DATA_S3_BUCKET: "algo-trading",
    MARKET_DATA_S3_ACCESS_KEY_ID: "key",
    MARKET_DATA_S3_SECRET_ACCESS_KEY: "secret",
  });

  assert.equal(config.endpointUrl, "https://algo-trading.fsn1.your-objectstorage.com");
});

test("parses S3 list object XML", () => {
  const parsed = parseListObjectsXml(`
    <ListBucketResult>
      <Contents><Key>catalog/v1/COINBASE/MONUSD/default/2026-06-20/manifest.json</Key></Contents>
      <Contents><Key>catalog/v1/A&amp;B/MON/default/2026-06-20/manifest.json</Key></Contents>
      <NextContinuationToken>token-1</NextContinuationToken>
    </ListBucketResult>
  `);

  assert.deepEqual(parsed.keys, [
    "catalog/v1/COINBASE/MONUSD/default/2026-06-20/manifest.json",
    "catalog/v1/A&B/MON/default/2026-06-20/manifest.json",
  ]);
  assert.equal(parsed.nextContinuationToken, "token-1");
});

test("filters manifest keys by UTC day overlap", () => {
  const startNs = Date.parse("2026-06-20T12:00:00Z") * 1_000_000;
  const endNs = Date.parse("2026-06-21T01:00:00Z") * 1_000_000;

  assert.equal(
    manifestKeyOverlapsRange("catalog/v1/COINBASE/MONUSD/default/2026-06-20/manifest.json", startNs, endNs),
    true,
  );
  assert.equal(
    manifestKeyOverlapsRange("catalog/v1/COINBASE/MONUSD/default/2026-06-21/manifest.json", startNs, endNs),
    true,
  );
  assert.equal(
    manifestKeyOverlapsRange("catalog/v1/COINBASE/MONUSD/default/2026-06-19/manifest.json", startNs, endNs),
    false,
  );
});

test("scans closed catalog segments into coverage response", () => {
  const coverage = scanCatalogManifests({
    sourceLabel: "bucket/catalog/v1",
    startNs: 50,
    endNs: 250,
    generatedAtNs: 300,
    manifests: [
      {
        exchange: "COINBASE",
        instrument: "MONUSD",
        instrument_id: "COINBASE.MONUSD",
        segments: [
          {
            path: "coinbase/events/MON-USD/2026/06/20/100_200.avro",
            source_stream: "events",
            start_ns: 100,
            end_ns: 200,
            closed: true,
            byte_size: 123,
          },
          {
            path: "coinbase/events/MON-USD/2026/06/20/210.avro",
            source_stream: "events",
            start_ns: 210,
            end_ns: null,
            closed: false,
            byte_size: 456,
          },
        ],
      },
    ],
  });

  assert.equal(coverage.market_data_root, "bucket/catalog/v1");
  assert.equal(coverage.exchange_count, 1);
  assert.equal(coverage.instrument_count, 1);
  assert.equal(coverage.file_count, 1);
  assert.equal(coverage.data_size_bytes, 123);
  assert.equal(coverage.covered_ns, 100);
  assert.equal(coverage.coverage_pct, 50);
  assert.equal(coverage.exchanges[0].instruments[0].streams[0].segments[0].file, "coinbase/events/MON-USD/2026/06/20/100_200.avro");
});
