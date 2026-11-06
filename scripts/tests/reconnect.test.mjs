import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { readFileSync } from 'node:fs';
const source = readFileSync(new URL('../../src/manager.js', import.meta.url), 'utf8');
function block(name, end) {
  return source.slice(source.indexOf(`function ${name}(`), source.indexOf(`function ${end}(`)).replace(/async $/, '');
}
function harness() {
  const timers = new Map(), requests = [], events = [];
  const context = vm.createContext({ AbortController, TextDecoder, navigator: { onLine: true }, Date, Math,
    setManagedTimeout: (key, run, delay) => { timers.set(key, { run, delay }); return key; },
    clearManagedTimeout: key => timers.delete(key),
    appLog: () => {}, _getManagerDataSummary: () => ({}), _getSseBaseUrl: () => 'https://fixture.invalid/stream',
    _setConnectionOnline: (...event) => events.push(event), _isExpectedAbortError: error => error.name === 'AbortError',
    document: { getElementById: () => null },
    fetch: (url, options) => new Promise((resolve, reject) => requests.push({ resolve, reject, signal: options.signal })),
    _enqueueSsePayload: () => {}, updateSseConnectedLabel: () => {},
  });
  vm.runInContext(`let _sseAbortController=null,_sseReconnectPending=false,_sseReconnectTimer=null,_sseRetryAttempt=0;
    let _sseReader=null,_ssePendingChunk='',_sseSchema=[],_sseQueuedPayload=null,_sseProcessScheduled=false;
    let _sseLatestSnapshot=null,_isPageUnloading=false,_sseLastActivityAt=0;
    const _streamMetrics={},SSE_RECONNECT_DELAY_MS=3000,SSE_FIRST_PAYLOAD_TIMEOUT_MS=15000,SSE_MAX_PENDING_CHARS=10000;
    ${block('_scheduleSseReconnect', '_restartSseConnection')}
    ${block('_disconnectSSE', '_manageSseConnection')}
    async ${block('_consumeSseResponse', '_fetchFieldMap')}
    globalThis.api={connect:_connectSSE,disconnect:_disconnectSSE,schedule:_scheduleSseReconnect,
      state:()=>({attempt:_sseRetryAttempt,pending:_sseReconnectPending,controller:_sseAbortController})};`, context);
  return { context, api: context.api, timers, requests, events };
}
const settle = () => new Promise(resolve => setImmediate(resolve));
test('offline startup creates no connection or retry timer', () => {
  const h = harness(); h.context.navigator.onLine = false; h.api.connect(); h.api.schedule();
  assert.equal(h.requests.length, 0); assert.equal(h.timers.size, 0);
});
test('single flight and jittered backoff bound repeated network failures', async () => {
  const h = harness();
  for (let attempt = 0; attempt < 8; attempt++) {
    h.api.connect(); h.api.connect();
    assert.equal(h.requests.length, attempt + 1);
    h.requests[attempt].reject(new Error('network down')); await settle();
    const retry = h.timers.get('manager-sse-reconnect');
    assert.ok(retry.delay >= 2400 && retry.delay <= 72000);
    if (attempt === 0) assert.ok(retry.delay <= 3600);
    h.timers.delete('manager-sse-reconnect'); retry.run();
  }
  h.api.disconnect(); assert.equal(h.timers.size, 0);
});
test('late response from an aborted stream is cancelled and never becomes current reader', async () => {
  const h = harness(); let cancelled = false;
  h.api.connect(); const old = h.requests[0]; h.api.disconnect(); h.api.connect();
  const current = h.api.state().controller;
  old.resolve({ ok: true, body: { cancel: async () => { cancelled = true; }, getReader: () => { throw Error('stale reader'); } } });
  await settle();
  assert.ok(old.signal.aborted); assert.ok(cancelled);
  assert.equal(h.api.state().controller, current); assert.equal(h.api.state().pending, false);
});
test('first-payload timeout schedules backoff instead of immediate reconnect', () => {
  const h = harness(); h.api.connect(); h.timers.get('manager-sse-first-payload-watchdog').run();
  assert.ok(h.requests[0].signal.aborted);
  assert.ok(h.timers.get('manager-sse-reconnect').delay >= 2400);
});
