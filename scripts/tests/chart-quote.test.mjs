import test from 'node:test';
import assert from 'node:assert/strict';
import { withLiveQuote } from '../../src/chart-quote.js';

const now = new Date(2026, 10, 5, 12, 30).getTime();
const rows = Object.freeze([Object.freeze(['2026-11-05 12:00', 880, 885, 879, 883, 10])]);
const quote = { range: 0, type: 'line', price: 886, receivedAt: now, now };

test('live endpoint is display-only and repeated updates do not accumulate rows', () => {
  const first = withLiveQuote(rows, quote);
  const next = withLiveQuote(rows, { ...quote, price: 887 });
  assert.equal(first.liveIndex, 1);
  assert.equal(first.rows.length, 2);
  assert.equal(next.rows.length, 2);
  assert.equal(next.rows.at(-1)[4], 887);
  assert.equal(next.rows[0], rows[0]);
  assert.equal(rows.length, 1);
  assert.equal(rows[0][4], 883);
});

test('candle keeps original OHLC and exposes a separate live reference price', () => {
  const result = withLiveQuote(rows, { ...quote, type: 'candle' });
  assert.equal(result.rows, rows);
  assert.equal(result.liveIndex, -1);
  assert.equal(result.livePrice, 886);
});

test('historical ranges, invalid or stale quotes never modify the chart data', () => {
  for (const change of [{ range: 7 }, { price: NaN }, { price: 0 },
    { receivedAt: now - 120001 }, { receivedAt: now + 1 }]) {
    const result = withLiveQuote(rows, { ...quote, ...change });
    assert.equal(result.rows, rows);
    assert.equal(result.livePrice, null);
  }
});

test('quotes do not connect across trading days; pre-06:00 uses the previous session', () => {
  const previous = [['2026-11-04 23:50', 880, 885, 879, 883, 10]];
  assert.equal(withLiveQuote(previous, quote).livePrice, null);
  const early = new Date(2026, 10, 5, 2, 30).getTime();
  assert.equal(withLiveQuote(previous, { ...quote, now: early, receivedAt: early }).livePrice, 886);
  const boundary = new Date(2026, 10, 5, 6).getTime();
  assert.equal(withLiveQuote(previous, { ...quote, now: boundary, receivedAt: boundary }).livePrice, null);
});
