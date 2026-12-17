// Afliz AI Router's allowance in the chat (src/components/routerLimit.ts): which refusal is tried again at the reset,
// when the reset is, the 80 % / 90 % warnings and hiding them until the next reset, and "in 5 h 12 min".
// Run with npm run test:unit -w @koy/frontend (Node loads the TypeScript file as it is).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { dismissWarn, isWarnDismissed, limitKind, nextRouterMidnight, parseWarnDismissed, resetAt, retriesAtReset, untilText, warnStep } from '../src/components/routerLimit.ts';

const at = (iso) => Date.parse(iso);
/** The English text with its {placeholders} filled in, as t() does. */
const t = (k, v = {}) => k.replace(/\{(\w+)\}/g, (_, n) => String(v[n]));

test('only the daily refusal is tried again at reset', () => {
  assert.equal(limitKind('member_day_exceeded'), 'day');
  assert.equal(limitKind('member_quota_exceeded'), 'month');
  assert.equal(limitKind('quota_exceeded'), 'org');
  assert.equal(limitKind(undefined), 'day'); // an older router without a code: KOY rests it until its midnight
  assert.equal(retriesAtReset(limitKind('member_day_exceeded')), true);
  assert.equal(retriesAtReset(limitKind('member_quota_exceeded')), false);
  assert.equal(retriesAtReset(limitKind('quota_exceeded')), false);
});

test('the router’s day ends at midnight in Vietnam (GMT+7)', () => {
  // 10:00 in Vietnam → midnight there, 17:00 UTC the same day
  assert.equal(nextRouterMidnight(at('2026-11-18T03:00:00Z')), at('2026-11-18T17:00:00Z'));
  // 00:30 in Vietnam (17:30 UTC the day before) → the next midnight there
  assert.equal(nextRouterMidnight(at('2026-11-18T17:30:00Z')), at('2026-11-19T17:00:00Z'));
});

test('the reset: when the gateway asks again, else the usage’s reset, else the router’s midnight — never in the past', () => {
  const now = at('2026-11-18T10:00:00Z');
  assert.equal(resetAt({ until: at('2026-11-18T17:00:00Z'), resets: '2026-11-19T00:00:00Z', daily: true }, now), at('2026-11-18T17:00:00Z'));
  assert.equal(resetAt({ resets: '2026-11-18T17:00:00Z', daily: true }, now), at('2026-11-18T17:00:00Z'));
  // a monthly plan's reset isn't today's
  assert.equal(resetAt({ resets: '2026-12-01T00:00:00Z', daily: false }, now), at('2026-11-18T17:00:00Z'));
  // both already past: the router's next midnight
  assert.equal(resetAt({ until: at('2026-11-18T09:00:00Z'), resets: '2026-11-08T00:00:00Z', daily: true }, now), at('2026-11-18T17:00:00Z'));
  assert.equal(resetAt({}, now), at('2026-11-18T17:00:00Z'));
});

test('the warning steps: 80 % and 90 %, none below or at the limit', () => {
  assert.equal(warnStep(null), null);
  assert.equal(warnStep(undefined), null);
  assert.equal(warnStep(79), null);
  assert.equal(warnStep(80), 80);
  assert.equal(warnStep(89), 80);
  assert.equal(warnStep(90), 90);
  assert.equal(warnStep(99), 90);
  assert.equal(warnStep(100), null); // used up: the chat says so in its own words
  assert.equal(warnStep(130), null);
});

test('a warning hidden stays hidden until the next reset, each step on its own', () => {
  const today = at('2026-11-18T17:00:00Z'); const tomorrow = at('2026-11-19T17:00:00Z');
  let d = parseWarnDismissed(null);
  assert.equal(isWarnDismissed(d, 80, today), false);
  d = dismissWarn(d, 80, today);
  assert.equal(isWarnDismissed(d, 80, today), true);
  assert.equal(isWarnDismissed(d, 90, today), false); // 90 % still shows after hiding 80 %
  d = dismissWarn(d, 90, today);
  assert.equal(isWarnDismissed(d, 90, today), true);
  assert.equal(isWarnDismissed(d, 80, tomorrow), false); // the next day shows both again
  assert.equal(isWarnDismissed(d, 90, tomorrow), false);
  // what was hidden survives a reload; anything unreadable is nothing hidden
  assert.deepEqual(parseWarnDismissed(JSON.stringify(d)), d);
  assert.deepEqual(parseWarnDismissed('not json'), {});
  assert.deepEqual(parseWarnDismissed('{"80":"x","70":1}'), {});
});

test('the time until the reset: hours and minutes, minutes rounded up', () => {
  assert.equal(untilText(5 * 3_600_000 + 12 * 60_000, t), 'in 5 h 12 min');
  assert.equal(untilText(5 * 3_600_000 + 11 * 60_000 + 1, t), 'in 5 h 12 min');
  assert.equal(untilText(2 * 3_600_000, t), 'in 2 h');
  assert.equal(untilText(12 * 60_000, t), 'in 12 min');
  assert.equal(untilText(59 * 60_000 + 30_000, t), 'in 1 h');
  assert.equal(untilText(59_000, t), 'in less than a minute');
  assert.equal(untilText(-5, t), 'in less than a minute');
});
