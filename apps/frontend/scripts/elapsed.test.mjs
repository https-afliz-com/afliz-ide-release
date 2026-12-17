// node --test scripts/elapsed.test.mjs (Node 22.6+ strips the types of the .ts it imports)
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatElapsed } from '../src/components/elapsed.ts';

test('seconds, then minutes and seconds, then hours and minutes', () => {
  assert.equal(formatElapsed(0), '0s');
  assert.equal(formatElapsed(12_400), '12s');
  assert.equal(formatElapsed(59_999), '59s');
  assert.equal(formatElapsed(60_000), '1m 00s');
  assert.equal(formatElapsed(65_000), '1m 05s');
  assert.equal(formatElapsed(3_599_000), '59m 59s');
  assert.equal(formatElapsed(3_720_000), '1h 02m');
  assert.equal(formatElapsed(-5), '0s');
});
