import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('../../src/manager.js', import.meta.url), 'utf8');
test('Win7 SSE bursts retain one latest message and schedule at most two parses per second', () => {
  const timers = new Map();
  let now = 1000;
  const context = vm.createContext({
    Date: { now: () => now }, Math, isLegacyWindowsBuild: () => true,
    setManagedTimeout: (key, fn, delay) => timers.set(key, { fn, delay }),
    _processQueuedSsePayload: () => {},
  });
  const body = source.slice(source.indexOf('function _enqueueSsePayload('), source.indexOf('async function _consumeSseResponse('));
  vm.runInContext(`let _sseLatestRawPayload='',_sseQueuedPayload=null,_sseProcessScheduled=false;
    const _streamMetrics={lastProcessedAt:1000};
    const SSE_MAX_MESSAGE_CHARS=8192,SSE_MAX_MESSAGES_PER_SECOND=20,SSE_LEGACY_MAX_MESSAGES_PER_SECOND=2;
    ${body}
    globalThis.api={push:_enqueueSsePayload,state:()=>({pending:_sseQueuedPayload,count:_streamMetrics.pendingQueueLength})};`, context);
  for (let i = 0; i < 10000; i++) context.api.push(String(i));
  assert.equal(timers.size, 1);
  assert.equal(context.api.state().pending, '9999');
  assert.equal(context.api.state().count, 1);
  assert.equal(timers.get('manager-sse-process').delay, 500);
  context.api.push('x'.repeat(8193));
  assert.equal(context.api.state().pending, '9999');
});
