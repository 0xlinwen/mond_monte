const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const context = vm.createContext({ Intl });
vm.runInContext(fs.readFileSync(require.resolve('../stats-charts.js'), 'utf8'), context);
const axis = context.roundChartAxis;

test('spread axis fits visible series and handles empty and zero selections', () => {
  const rows = [{ spread_bps_100: 3.2, spread_bps_1000: 72, spread_bps_10000: 150 }];
  const thresholds = [100, 1000, 10000];
  const scale = enabled => context.spreadChartAxis(rows, thresholds, enabled);
  assert.equal(scale([true, true, true]).max, 100);
  assert.equal(scale([true, false, false]).max, 4);
  assert.equal(scale([false, false, false]).max, 100);
  assert.equal(context.spreadChartAxis([{ spread_bps_100: 0 }], [100], [true]).max, 1);
  assert.equal(context.spreadChartAxis([{ spread_bps_100: null }], [100], [true]).max, 100);
});

test('notional axis starts at zero and contains every bar', () => {
  const result = axis([285279, 1100000, 0], true);
  assert.equal(result.min, 0);
  assert.equal(result.max, 1500000);
  assert.deepEqual(Array.from(result.ticks), [0, 500000, 1000000, 1500000]);
});

test('small prices have distinct round ticks that enclose the data', () => {
  const result = axis([0.020486, 0.020597]);
  assert.ok(result.min <= 0.020486);
  assert.ok(result.max >= 0.020597);
  assert.deepEqual(Array.from(result.ticks, result.format), ['0.02045', '0.0205', '0.02055', '0.0206']);
});

test('empty, zero and constant series have finite nonzero axis ranges', () => {
  for (const values of [[], [null, NaN], [0, 0], [0.02, 0.02]]) {
    for (const zeroBased of [false, true]) {
      const result = axis(values, zeroBased);
      assert.ok(Number.isFinite(result.min) && Number.isFinite(result.max));
      assert.ok(result.max > result.min);
      assert.ok(result.ticks.length >= 2 && result.ticks.length <= 8);
      assert.equal(new Set(result.ticks.map(result.format)).size, result.ticks.length);
    }
  }
});
