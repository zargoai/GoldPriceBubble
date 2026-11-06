import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const source = readFileSync(new URL('../../src/manager.js', import.meta.url), 'utf8');
const submitSource = source.slice(source.indexOf('async function _submitTicket()'), source.indexOf('\nfunction setupTicketCenter()'));

function fixture({ includeLogs = true, failLogs = false } = {}) {
  const fields = {
    'ticket-title': { value: '窗口问题' },
    'ticket-email': { value: 'test@example.com' },
    'ticket-content': { value: '复现步骤' },
    'ticket-include-logs': { checked: includeLogs },
    'ticket-submit-btn': { disabled: false },
    'ticket-content-count': { textContent: '' },
  };
  const state = { requests: [], logs: [], logReads: 0, messages: [] };
  const context = vm.createContext({
    FormData, Blob, TextEncoder, Date, URL,
    document: { getElementById: id => fields[id] },
    localStorage: { getItem: () => '2.3.0' },
    _ticketImages: [{ file: new Blob(['image'], { type: 'image/png' }) }],
    _syncClientIdentity: async () => ({ install_id: 'qa-only' }),
    _setTicketSubmitMessage: (message, error) => state.messages.push({ message, error }),
    _appendTicketSeedLogs: async () => {},
    _getManagerDataSummary: () => ({}),
    _buildFallbackTicketLog: () => '{"event":"placeholder_log_generated"}\n',
    _ticketApiBase: () => 'https://ticket.invalid',
    _trackTicketRequest: () => ({ controller: new AbortController(), release() {} }),
    _renderTicketImages() {},
    _refreshTicketList: async () => {},
    appLog: async (level, module, event, message, details) => state.logs.push({ event, details }),
    invoke: async () => {
      state.logReads++;
      if (failLogs) throw new Error('read failed');
      return '{"event":"recent_diagnostic"}\n';
    },
    fetch: async (url, request) => {
      state.requests.push(request.body);
      return { ok: true, json: async () => ({ s: 'ok', d: { id: 1 } }) };
    },
  });
  vm.runInContext(submitSource, context);
  return { state, fields, submit: () => context._submitTicket() };
}

test('ticket includes recent logs and reports image count before clearing attachments', async () => {
  const f = fixture();
  await f.submit();
  assert.equal(await f.state.requests[0].get('log').text(), '{"event":"recent_diagnostic"}\n');
  const success = f.state.logs.find(log => log.event === 'submit_success').details;
  assert.equal(success.imageCount, 1);
  assert.equal(success.attachedLogs, true);
  assert.equal(success.attachedLogBytes, new TextEncoder().encode(await f.state.requests[0].get('log').text()).length);
});

test('disabled log option neither reads nor uploads logs', async () => {
  const f = fixture({ includeLogs: false });
  await f.submit();
  assert.equal(f.state.logReads, 0);
  assert.equal(f.state.requests[0].has('log'), false);
});

test('failed log read attaches explicit fallback diagnostics', async () => {
  const f = fixture({ failLogs: true });
  await f.submit();
  assert.match(await f.state.requests[0].get('log').text(), /placeholder_log_generated/);
  assert.ok(f.state.logs.some(log => log.event === 'log_read_failed'));
});

test('rapid double submission creates one request and releases button', async () => {
  const f = fixture();
  await Promise.all([f.submit(), f.submit()]);
  assert.equal(f.state.requests.length, 1);
  assert.equal(f.fields['ticket-submit-btn'].disabled, false);
});
