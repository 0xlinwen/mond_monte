const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const context = vm.createContext({ Intl });
vm.runInContext(fs.readFileSync(require.resolve('../stats-charts.js'), 'utf8'), context);
const axis = context.roundChartAxis;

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
