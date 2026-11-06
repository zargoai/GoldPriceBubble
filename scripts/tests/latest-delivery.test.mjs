import test from 'node:test';
import assert from 'node:assert/strict';
import { createLatestDelivery } from '../../src/latest-delivery.js';
const settle = () => new Promise(resolve => setImmediate(resolve));

test('slow IPC retains only the latest pending snapshot during a large burst', async () => {
  const calls = [], resolve = [];
  const delivery = createLatestDelivery(value => new Promise(done => {
    calls.push(value); resolve.push(done);
  }));
  for (let i = 0; i < 10000; i++) delivery.push(i);
  assert.deepEqual(calls, [0]);
  resolve.shift()(); await settle();
  assert.deepEqual(calls, [0, 9999]);
  resolve.shift()(); await settle();
  delivery.dispose();
});

test('a failed request does not stall subsequent quotes or reject unhandled', async () => {
  const calls = [], errors = [];
  const delivery = createLatestDelivery(async value => {
    calls.push(value);
    if (value === 1) throw new Error('closed window');
  }, error => errors.push(error.message));
  delivery.push(1); delivery.push(2); await settle();
  assert.deepEqual(calls, [1, 2]);
  assert.deepEqual(errors, ['closed window']);
  delivery.dispose();
});

test('unloading drops the pending snapshot and prevents future sends', async () => {
  let finish;
  const calls = [];
  const delivery = createLatestDelivery(value => new Promise(resolve => { calls.push(value); finish = resolve; }));
  delivery.push(1); delivery.push(2); delivery.dispose(); finish();
  delivery.push(3); await settle();
  assert.deepEqual(calls, [1]);
});
