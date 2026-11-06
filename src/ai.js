import { getTauriApis, createLogger, openExternalUrl } from './runtime.js';
import { loadWarehouses } from './warehouse.js';
import klineCache from './kline_cache.js';

const log = createLogger('ai', () => getTauriApis().invoke);
const byId = id => document.getElementById(id);
let context = null;
let settings = null;
let dirty = false;
let busy = false;
let requestId = null;
let snapshotAt = null;
let sources = [];
let newsBatch = null;
let progressTimer = null;
let progressStarted = 0;
let phaseStarted = 0;
let progressPhase = '';
let currentResult = null;
let currentText = '';
let unlistenProgress = null;
let unlistenTransport = null;
let cancelPreparation = null;
let reportText = '';
const fieldIds = ['ai-base-url', 'ai-model', 'ai-key', 'ai-protocol'];
let models = [];
let modelSequence = 0;
let modelsLoading = false;
let modelTimer;
let modelsFor = null;
let modelAttempt = null;
let visibleModels = [];
let modelActive = -1;

function modelHint(message, error = false) {
  byId('ai-model-hint').textContent = message;
  byId('ai-model-hint').classList.toggle('is-error', error);
}

function modelInput() {
  return { base: byId('ai-base-url').value.trim().replace(/\/+$/, ''), key: byId('ai-key').value.trim() };
}

function sameModelInput(a, b) { return !!a && !!b && a.base === b.base && a.key === b.key; }

function closeModels() {
  byId('ai-model-options').hidden = true;
  byId('ai-model').setAttribute('aria-expanded', 'false');
  byId('ai-model').removeAttribute('aria-activedescendant');
  byId('ai-model-toggle').setAttribute('aria-expanded', 'false');
  modelActive = -1;
}

function renderModelOptions(filter = '') {
  const list = byId('ai-model-options');
  const term = filter.trim().toLowerCase();
  visibleModels = models.filter(id => !term || id.toLowerCase().includes(term));
  list.replaceChildren();
  visibleModels.forEach((id, index) => {
    const row = el('li', '', id);
    row.id = `ai-model-option-${index}`;
    row.dataset.modelIndex = String(index);
    row.setAttribute('role', 'option');
    row.setAttribute('aria-selected', String(id === byId('ai-model').value));
    list.append(row);
  });
  if (!visibleModels.length) {
    list.append(el('li', 'ai-model-empty', modelsLoading ? '正在获取模型…' : models.length ? '没有匹配项，可直接输入模型名称' : '暂无模型列表，可手动输入或点击获取模型'));
  }
  list.hidden = false;
  const rect = byId('ai-model-picker').getBoundingClientRect();
  const below = window.innerHeight - rect.bottom - 16;
  const above = rect.top - 16;
  const opensUp = below < 130 && above > below;
  list.classList.toggle('opens-up', opensUp);
  list.style.maxHeight = `${Math.max(68, Math.min(220, opensUp ? above : below))}px`;
  byId('ai-model').setAttribute('aria-expanded', 'true');
  byId('ai-model-toggle').setAttribute('aria-expanded', 'true');
  byId('ai-model').removeAttribute('aria-activedescendant');
  modelActive = -1;
}

function selectModel(index) {
  const model = visibleModels[index];
  if (!model) return;
  byId('ai-model').value = model;
  byId('ai-model').dispatchEvent(new Event('input', { bubbles: true }));
  closeModels();
  byId('ai-model').focus();
}

function updateModelsButton() {
  const button = byId('ai-model-refresh');
  button.disabled = busy || modelsLoading;
  button.textContent = modelsLoading ? '获取中…' : models.length ? '刷新列表' : '获取模型';
}

async function fetchModels(force = false) {
  clearTimeout(modelTimer);
  if (busy) return;
  const input = modelInput();
  if (!input.base) { if (force) modelHint('请先输入请求地址'); return; }
  let url;
  try { url = new URL(input.base); } catch (_) { if (force) modelHint('请输入完整的请求地址', true); return; }
  const local = ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
  const savedScope = settings?.baseUrl?.replace(/\/+$/, '').replace(/\/(chat\/completions|responses)$/, '');
  const inputScope = input.base.replace(/\/(chat\/completions|responses)$/, '');
  if (!input.key && !(settings?.hasKey && savedScope === inputScope) && !local) {
    modelHint('请填写该服务的 API 密钥，或手动输入模型名称。'); return;
  }
  if (!force && (sameModelInput(modelsFor, input) || sameModelInput(modelAttempt, input))) return;
  const sequence = ++modelSequence;
  modelAttempt = input;
  modelsLoading = true; updateModelsButton();
  modelHint('正在读取服务提供的模型列表…');
  try {
    const result = await invoke('ai_list_models', { baseUrl: input.base, apiKey: input.key || null });
    if (sequence !== modelSequence || !sameModelInput(input, modelInput())) return;
    models = result;
    modelsFor = input;
    modelHint(`已获取 ${models.length} 个模型，可搜索选择，也可手动输入。列表不代表所有模型都支持文本解读。`);
    if (!byId('ai-model-options').hidden) {
      const value = byId('ai-model').value;
      renderModelOptions(models.includes(value) ? '' : value);
    }
  } catch (error) {
    if (sequence !== modelSequence) return;
    modelHint(`${String(error?.message || error)}。可保留或手动输入模型名称。`, true);
    log('warn', 'model_catalog_failed', '模型列表获取失败');
  } finally {
    if (sequence === modelSequence) { modelsLoading = false; updateModelsButton(); }
  }
}

function invalidateModels() {
  ++modelSequence;
  models = []; modelsFor = null; modelAttempt = null; modelsLoading = false;
  closeModels(); updateModelsButton();
  modelHint('填写地址和密钥后自动获取，也可手动输入。');
}

function scheduleModels() {
  clearTimeout(modelTimer);
  modelTimer = setTimeout(() => { if (byId('ai-settings').open) void fetchModels(); }, 350);
}

function status(message, error = false) {
  const element = byId('ai-status');
  if (!element) return;
  element.textContent = message;
  element.classList.toggle('is-error', error);
}

function invoke(command, payload = {}) {
  const call = getTauriApis().invoke;
  if (!call) throw new Error('请在桌面客户端中使用 AI 解读');
  return call(command, payload);
}

function el(tag, className, text) {
  const element = document.createElement(tag);
  if (className) element.className = className;
  if (text !== undefined) element.textContent = text;
  return element;
}

function records() {
  return loadWarehouses().flatMap(warehouse => (warehouse.history || []))
    .filter(entry => ['open', 'buy', 'sell'].includes(entry.type));
}

function displayNumber(value) {
  return Number.isFinite(Number(value)) ? Number(value).toLocaleString('zh-CN', { maximumFractionDigits: 5 }) : '—';
}

export function refreshAiOverview() {
  if (!context || !byId('view-ai')) return;
  const prices = context.getPrices();
  byId('ai-quote-usd').textContent = displayNumber(prices.find(price => price.code === 'hf_XAU')?.value);
  byId('ai-quote-cny').textContent = displayNumber(prices.find(price => price.code === 'gds_AUTD')?.value);
  const count = loadWarehouses().filter(w => Number(w.totalGrams) > 0).length;
  byId('ai-trade-count').textContent = String(count);
  const include = byId('ai-include-trades');
  include.disabled = busy || !count;
  if (!count) include.checked = false;
  byId('ai-confirm-cost').disabled = busy || !include.checked;
  byId('ai-watch').disabled = busy || !byId('ai-segmented').checked;
  byId('ai-trade-hint').textContent = count
    ? '开启后发送匿名持仓克数；成本口径需单独确认。录入时间不作为购买时间，不发送历史与备注。'
    : '暂无已录入持仓，将跳过持仓说明。';
  byId('ai-data-hint').textContent = !prices.length ? '暂无行情，请先等待行情连接。'
    : !context.isOnline() ? '当前行情离线，已有快照可能不是最新数据。'
      : snapshotAt ? `最近接收 ${new Date(snapshotAt).toLocaleTimeString('zh-CN')} · 生成时补充可用 K 线。`
        : '使用客户端最近快照，生成时补充可用 K 线。';
}

export function markAiQuotesUpdated() {
  snapshotAt = Date.now();
  if (byId('view-ai')?.classList.contains('active')) refreshAiOverview();
}

function renderSettings() {
  if (!settings) return;
  byId('ai-base-url').value = settings.baseUrl;
  byId('ai-model').value = settings.model;
  byId('ai-protocol').value = settings.protocol || 'chat_completions';
  byId('ai-key').value = '';
  byId('ai-key').placeholder = settings.hasKey ? '密钥已保存，留空保留' : '填写 API 密钥';
  byId('ai-connection-label').textContent = settings.hasKey ? `已配置 · ${settings.model}` : '尚未配置';
  byId('ai-key-hint').textContent = settings.persistentKey
    ? '密钥保存在 Windows 凭据管理器，不随普通配置导出。'
    : '当前系统仅在本次运行中保存密钥，重启后需要重新填写。';
  dirty = false;
  renderEndpointHint();
  if (!sameModelInput(modelsFor, modelInput())) invalidateModels();
}

function renderEndpointHint() {
  const base = byId('ai-base-url').value.trim().replace(/\/+$/, '');
  const changed = settings && base !== settings.baseUrl.replace(/\/+$/, '');
  byId('ai-key').placeholder = changed ? '更换服务地址后请填写该服务的密钥' : settings?.hasKey ? '密钥已保存，留空保留' : '填写 API 密钥';
}

function setBusy(value, action = '') {
  busy = value;
  const root = byId('view-ai');
  root.dataset.running = String(value);
  root.querySelectorAll('input, textarea, select, button').forEach(element => { element.disabled = value; });
  // Converted TDesign buttons keep data attributes; the cancel action stays available.
  const cancel = root.querySelector('[data-ai-action="cancel"]');
  cancel.hidden = !value || !['generate', 'data-only', 'test', 'refresh-news'].includes(action);
  cancel.disabled = false;
  const partialCopy = byId('ai-copy-current');
  if (partialCopy) partialCopy.disabled = false;
  root.querySelector('[data-ai-action="generate"]').textContent = value && action === 'generate' ? '正在解读…' : '生成金市解读';
  refreshAiOverview();
  updateModelsButton();
  if (value) closeModels();
}

async function saveSettings() {
  const previousModelInput = modelInput();
  const keepModels = sameModelInput(modelsFor, previousModelInput);
  const apiKey = byId('ai-key').value;
  settings = await invoke('ai_save_settings', {
    baseUrl: byId('ai-base-url').value.trim(), model: byId('ai-model').value.trim(),
    protocol: byId('ai-protocol').value,
    apiKey: apiKey.trim() || null,
  });
  if (keepModels) modelsFor = { base: settings.baseUrl.replace(/\/+$/, ''), key: '' };
  newsBatch = null;
  sources = [];
  renderNews();
  renderSettings();
  return settings;
}

function renderNews() {
  const list = byId('ai-news-list');
  list.replaceChildren();
  sources.forEach(source => {
    const row = el('details', 'ai-news-item');
    row.append(el('summary', '', `${source.id} · ${source.title}`));
    row.append(el('p', 'ai-news-meta', sourceDescription(source)));
    if (source.nativeExcerpt) row.append(el('p', '', `接口片段：${source.nativeExcerpt}`));
    if (source.content) row.append(el('p', '', `AI 摘要：${source.content}`));
    row.append(sourceLink(source.url));
    list.append(row);
  });
  byId('ai-news-count').textContent = `${sources.length} 条`;
  const warnings = newsBatch?.warnings || [];
  const fetched = newsBatch ? new Date(newsBatch.fetchedAt).toLocaleTimeString('zh-CN') : '';
  byId('ai-news-status').textContent = !newsBatch ? '生成解读时由所选模型联网检索，也可单独检索。'
    : !sources.length ? `尚未取得检索资料。${warnings.join('；')}`
      : `${newsBatch.stale ? '更新失败，使用上次资料' : newsBatch.fromCache ? '使用近期缓存' : 'AI 已检索'} · ${fetched}。${warnings.join('；')}`;
}

function sourceLink(url, label = '查看来源原文 ↗') {
  const link = el('a', 'ai-news-link', label);
  try { const parsed = new URL(url); if (!['http:', 'https:'].includes(parsed.protocol) || parsed.username || parsed.password) return el('span', '', '来源链接不可用'); } catch { return el('span', '', '来源链接不可用'); }
  link.href = url;
  link.addEventListener('click', event => {
    event.preventDefault();
    openExternalUrl(url).catch(() => status('无法打开来源链接，请稍后重试。'));
  });
  return link;
}

export async function refreshAiNews() {
  // Passive navigation only updates the local view. No paid calls or polling.
  if (context && byId('view-ai') && !busy) renderNews();
  return newsBatch;
}

function progressClock() {
  const element = byId('ai-progress-clock');
  if (!element || !progressStarted) return;
  const elapsed = Math.floor((Date.now() - progressStarted) / 1000);
  const phaseElapsed = Math.floor((Date.now() - phaseStarted) / 1000);
  const message = elapsed >= 30
    ? '本次等待较久，可以切换页面，任务继续；也可以取消。不会自动重复请求。'
    : '已完成的事实和来源会保留；只有核对通过的解释才会展示。';
  element.textContent = `已等待 ${elapsed} 秒 · 当前阶段 ${phaseElapsed} 秒。${message}`;
}

function startProgress() {
  clearInterval(progressTimer);
  progressStarted = Date.now(); phaseStarted = progressStarted; progressPhase = 'preparing';
  byId('ai-progress').hidden = false;
  byId('ai-progress-note').textContent = '资料返回后逐段展示。可切换页面，任务继续。';
  setPhase('准备行情', '正在整理本次报价与可用区间；这一步不调用模型。');
  progressClock();
  progressTimer = setInterval(progressClock, 1000);
}

function setPhase(phase, message) {
  if (progressPhase !== phase) { phaseStarted = Date.now(); progressPhase = phase; }
  byId('ai-progress-stage').textContent = phase;
  byId('ai-progress-message').textContent = message;
}

function stopProgress(message) {
  clearInterval(progressTimer); progressTimer = null;
  byId('ai-progress-clock').textContent = progressStarted ? `本次耗时 ${Math.floor((Date.now() - progressStarted) / 1000)} 秒。` : '';
  if (message) setPhase('本次任务已结束', message);
  byId('ai-progress-note').textContent = '已取得的事实、来源和通过核对的段落保留在下方。';
  progressStarted = 0;
}

function marketQuotes() {
  const codes = new Set(['hf_XAU', 'hf_GC', 'gds_AUTD', 'fx_susdcny']);
  return context.getPrices().filter(p => codes.has(p.code) && Number.isFinite(Number(p.value)) && Number(p.value) > 0)
    .map(p => ({ code: p.code, value: Number(p.value) }));
}

async function marketInput() {
  const quotes = marketQuotes();
  const capturedAt = snapshotAt ? new Date(snapshotAt).toISOString() : null;
  const online = context.isOnline();
  klineCache.setHttpFetch(getTauriApis().httpFetch);
  // Local chart refreshes are bounded; analysis can proceed with verified cached
  // bars or quotes without waiting indefinitely for an unrelated CDN request.
  let timeout;
  try {
    await Promise.race([
      Promise.allSettled(['usd', 'cny'].flatMap(market => [0, 7].map(range => klineCache.refreshOnView(market, { range })))),
      new Promise(resolve => { timeout = setTimeout(resolve, 8000); }),
    ]);
  } finally { clearTimeout(timeout); }
  const stats = klineCache.getStats();
  const custom = byId('ai-focus').value === 'custom';
  const start = byId('ai-range-start').value;
  const end = byId('ai-range-end').value;
  if (custom && (!start || !end || start > end)) throw new Error('请选择有效的阶段开始和结束日期。');
  const rangeStart = custom ? new Date(`${start}T00:00:00+08:00`).toISOString() : null;
  const rangeEnd = custom ? new Date(Math.min(Date.now(), new Date(`${end}T23:59:59+08:00`).getTime())).toISOString() : null;
  return { capturedAt, online, quotes, rangeStart, rangeEnd,
    series: ['usd', 'cny'].map(market => ({ market,
      today: klineCache.getBucketData(market, 'today').slice(-500),
      recent: klineCache.getBucketData(market, 'recent').slice(-240),
      fetchedAt: stats[market].todayFetchedAt ? new Date(stats[market].todayFetchedAt).toISOString() : null,
    })) };
}

function sourceDescription(source) {
  const date = source.publishedAt ? `${new Date(source.publishedAt).toLocaleString('zh-CN')}（模型提取，未核验）` : '发布时间未确认';
  const scope = source.dateStatus === 'older_background' ? ' · 较早资料，仅作背景' : source.dateStatus === 'unknown' ? ' · 时间未知，仅作背景' : '';
  return `${source.source} · ${source.sourceOnly ? '原生检索来源，尚未整理' : 'AI 摘要'} · ${date}${scope}`;
}

function resultText(result) {
  const lines = ['金市解读', result.message, ...(result.complete ? [] : ['本次已核对部分，非完整报告']),
    `截至 ${new Date(result.snapshot.asOf).toLocaleString('zh-CN')} · ${result.snapshot.scopeNote}`];
  result.snapshot.facts.forEach(f => lines.push(`${f.id} · ${f.text}\n${f.scope}`));
  for (const [label, claims] of [['行情解释', result.claims], ['后续关注事项', result.watch]]) {
    if (!claims?.length) continue;
    lines.push(label);
    claims.forEach(c => lines.push(`${c.title}\n${c.text}\n依据：${c.evidence.join('、')}\n${c.limitation || ''}${c.eventAt ? '\n日程：' + new Date(c.eventAt).toLocaleString('zh-CN') + '（北京时间）' : c.kind === 'watch_item' ? '\n时间未确认，请核对官方最新安排。' : ''}`));
  }
  lines.push('本次限制', ...result.snapshot.limitations, ...result.warnings, ...(result.research?.warnings || []));
  if (result.research?.fetchedAt) lines.push(`资料获取：${new Date(result.research.fetchedAt).toLocaleString('zh-CN')}，${result.research.fromCache ? '复用原批次' : '本次检索'}`);
  result.research?.items.forEach(n => lines.push(`${n.id} · ${n.title}\n${sourceDescription(n)}\n${n.url}\n${n.nativeExcerpt ? '接口片段：' + n.nativeExcerpt : ''}\n${n.content ? 'AI摘要：' + n.content : ''}`));
  return lines.join('\n');
}

function renderRun(result, target) {
  target.replaceChildren();
  const labels = { running: '本次生成 · 已核对部分', reviewed: '已完成核对', limited: '受限结果', data_summary: '数据摘要', sources_ready: '检索来源', cancelled: '已取消 · 非完整报告', timed_out: '已超时 · 非完整报告' };
  target.append(el('p', 'ai-report-summary', labels[result.status] || '本次结果'));
  target.append(el('p', 'ai-report-meta', `${result.snapshot.scopeNote} · 截至 ${new Date(result.snapshot.asOf).toLocaleString('zh-CN')} · ${result.requests} 次模型请求`));
  const facts = el('section', 'ai-report-section'); facts.append(el('h3', '', '行情与持仓事实'));
  result.snapshot.facts.forEach(f => {
    const block = el('div', 'ai-finding');
    block.append(el('p', '', f.text), el('small', 'ai-report-meta', `${f.id} · ${f.scope}`)); facts.append(block);
  });
  target.append(facts);
  for (const [title, claims] of [['行情解释', result.claims], ['后续关注事项', result.watch]]) {
    if (!claims?.length) continue;
    const section = el('section', 'ai-report-section'); section.append(el('h3', '', title));
    claims.forEach(c => {
      const block = el('div', 'ai-finding');
      const kind = { background: '背景', reported_event: '报道内容', source_opinion: '作者观点', watch_item: '后续核对' }[c.kind] || '可能解释';
      block.append(el('h4', '', `${kind} · ${c.title}`), el('p', '', c.text));
      if (c.eventAt) block.append(el('p', 'ai-news-meta', `日程：${new Date(c.eventAt).toLocaleString('zh-CN')}（北京时间）`));
      if (c.kind === 'watch_item' && !c.eventAt) block.append(el('p', 'ai-news-meta', '时间未确认，请核对官方最新安排。'));
      c.evidence.forEach(id => {
        const source = result.research.items.find(n => n.id === id);
        if (source) block.append(sourceLink(source.url, `${id} · 查看本次来源 ↗`));
      });
      if (c.limitation) block.append(el('p', 'ai-input-note', c.limitation));
      section.append(block);
    }); target.append(section);
  }
  const limits = el('div', 'ai-report-limits');
  [...new Set([...result.snapshot.limitations, ...result.warnings, ...(result.research?.warnings || [])])].forEach(t => limits.append(el('p', '', t)));
  if (!result.complete) limits.append(el('p', '', result.status === 'running' ? '其余阶段处理中；此处只有已经核对的部分。' : '任务未完整提交，以上仅为本次已核对部分。'));
  target.append(limits);
  if (result.research?.items?.length) {
    const panel = el('details', 'ai-sources'); panel.append(el('summary', '', `本次资料 · ${result.research.items.length} 个来源`));
    result.research.items.forEach(n => {
      const row = el('div', 'ai-source'); row.append(el('strong', '', `${n.id} · ${n.title}`), el('p', '', sourceDescription(n)));
      if (n.nativeExcerpt) row.append(el('p', '', `接口片段：${n.nativeExcerpt}`));
      if (n.content) row.append(el('p', '', `AI 摘要：${n.content}`));
      row.append(sourceLink(n.url)); panel.append(row);
    }); target.append(panel);
  }
}

function acceptProgress(result) {
  if (!requestId || result.runId !== requestId) return;
  currentResult = result;
  currentText = resultText(result);
  byId('ai-current').hidden = false;
  renderRun(result, byId('ai-current-result'));
  const names = { facts: '行情事实已完成', research: '检索公开资料', sources: '来源已返回', draft: '整理行情解释', review: '核对解释依据', market_checked: '行情解释阶段结束', watch_draft: '整理后续关注', watch_review: '核对日程与来源', watch_checked: '后续关注已核对', repair: '修订一次', format_recovery: '整理本段格式', finished: '本次任务已结束' };
  setPhase(names[result.phase] || result.phase, result.message);
  if (result.research?.fetchedAt) { newsBatch = result.research; sources = newsBatch.items; renderNews(); }
}

async function run(action) {
  if (action === 'settings') { byId('ai-settings').open = !byId('ai-settings').open; return; }
  if (action === 'cancel') {
    if (cancelPreparation) cancelPreparation(new Error('已取消生成'));
    if (requestId) await invoke('ai_cancel', { requestId });
    status('正在取消；已核对内容会保留。');
    return;
  }
  if (action === 'copy-current') { if (!currentResult) { status('本次尚无已核对内容。'); return; } await navigator.clipboard.writeText(currentText); status('本次结果已复制，包含完成状态与限制。'); return; }
  if (action === 'copy') { await navigator.clipboard.writeText(reportText); status('上一份报告已复制。'); return; }
  if (busy) return;
  if (action === 'models') { await fetchModels(true); return; }
  if (action === 'clear-key') {
    await invoke('ai_clear_key'); settings = await invoke('ai_get_settings');
    byId('ai-key').value = ''; newsBatch = null; sources = []; renderNews(); renderEndpointHint();
    status('已清除当前服务密钥及资讯缓存。'); return;
  }
  if (['generate', 'refresh-news'].includes(action) && (!settings?.hasKey || dirty)) {
    byId('ai-settings').open = true;
    throw new Error(dirty ? 'API 设置已修改，请先保存设置' : '请先配置 API 地址、模型名称与密钥');
  }
  requestId = crypto.randomUUID(); const activeId = requestId;
  setBusy(true, action);
  try {
    if (action === 'save' || action === 'test') {
      await saveSettings();
      if (action === 'test') { status('正在测试连接…'); await invoke('ai_test_connection', { requestId: activeId }); }
      status(action === 'test' ? '连接成功；这不代表联网检索一定可用。' : 'API 设置已保存。');
      byId('ai-settings').open = !settings.hasKey;
    } else if (['generate', 'refresh-news', 'data-only'].includes(action)) {
      if (!marketQuotes().length) throw new Error('暂无有效行情，请等待行情连接。');
      currentResult = null; currentText = '';
      startProgress();
      byId('ai-report').hidden = !reportText;
      byId('ai-current').hidden = false;
      byId('ai-current-result').replaceChildren(el('p', 'ai-report-meta', '正在验证当前报价与可用区间。资讯检索尚未开始。'));
      const market = await Promise.race([marketInput(), new Promise((_, reject) => { cancelPreparation = reject; })]);
      cancelPreparation = null;
      if (requestId !== activeId) return;
      const input = { market, focus: byId('ai-focus').value,
        includeHoldings: byId('ai-include-trades').checked && action !== 'refresh-news',
        confirmedCost: byId('ai-confirm-cost').checked,
        researchOnly: action === 'refresh-news', dataOnly: action === 'data-only',
        forceResearch: action === 'refresh-news', repair: byId('ai-repair').checked,
        segmented: byId('ai-segmented').checked, includeWatch: byId('ai-watch').checked,
      };
      const result = await invoke('ai_run', { requestId: activeId, input });
      if (requestId !== activeId) return;
      acceptProgress(result);
      if (result.complete && action !== 'refresh-news' && (action === 'data-only' || result.claims?.length || !reportText)) {
        byId('ai-report').hidden = false;
        renderRun(result, byId('ai-report')); reportText = resultText(result);
        byId('ai-copy').hidden = false; byId('ai-current').hidden = true;
      }
      status(result.message, false);
      stopProgress(result.message);
      await log('info', 'run_displayed', 'AI 本次结果已展示', { status: result.status, requestCount: result.requests, elapsedMs: result.elapsedMs });
    }
  } finally {
    if (progressTimer) stopProgress(currentResult?.runId === activeId ? '本次任务结束，已取得的内容保留。' : '任务未完成；可查看已有报告或仅整理行情。');
    cancelPreparation = null; requestId = null; setBusy(false);
  }
}

export async function initializeAiPanel(options) {
  context = options;
  const root = byId('view-ai');
  if (!root || root.dataset.boundAi) return;
  root.dataset.boundAi = '1';
  root.addEventListener('change', event => {
    if (event.target.id === 'ai-focus') byId('ai-custom-range').hidden = event.target.value !== 'custom';
    if (['ai-include-trades', 'ai-segmented'].includes(event.target.id)) refreshAiOverview();
  });
  root.addEventListener('input', event => {
    if (fieldIds.includes(event.target.id)) {
      dirty = true;
      byId('ai-connection-label').textContent = '设置待保存';
      renderEndpointHint();
      if (['ai-base-url', 'ai-key'].includes(event.target.id)) {
        invalidateModels();
        if (event.target.id === 'ai-base-url') {
          const base = event.target.value.trim().replace(/\/+$/, '');
          if (base.endsWith('/responses')) byId('ai-protocol').value = 'responses';
          else if (base.endsWith('/chat/completions')) byId('ai-protocol').value = 'chat_completions';
        }
      }
      if (event.target.id === 'ai-model') renderModelOptions(event.target.value);
    }
  });
  root.addEventListener('focusout', event => {
    if (['ai-base-url', 'ai-key'].includes(event.target.id)) scheduleModels();
    if (event.target.closest('#ai-model-picker') && !byId('ai-model-picker').contains(event.relatedTarget)) closeModels();
  });
  byId('ai-settings').addEventListener('toggle', () => {
    if (byId('ai-settings').open) scheduleModels(); else closeModels();
  });
  byId('ai-model-toggle').addEventListener('click', () => {
    if (byId('ai-model-options').hidden) { renderModelOptions(); void fetchModels(); }
    else closeModels();
  });
  byId('ai-model-options').addEventListener('mousedown', event => event.preventDefault());
  byId('ai-model-options').addEventListener('click', event => {
    const row = event.target.closest('[data-model-index]');
    if (row) selectModel(Number(row.dataset.modelIndex));
  });
  byId('ai-model').addEventListener('keydown', event => {
    const list = byId('ai-model-options');
    if (event.key === 'Escape' && !list.hidden) { event.preventDefault(); event.stopPropagation(); closeModels(); return; }
    if (event.key === 'Enter' && !list.hidden && modelActive >= 0) { event.preventDefault(); selectModel(modelActive); return; }
    if (!['ArrowDown', 'ArrowUp'].includes(event.key)) return;
    event.preventDefault();
    if (list.hidden) { renderModelOptions(); void fetchModels(); }
    if (!visibleModels.length) return;
    modelActive = modelActive === -1 ? (event.key === 'ArrowDown' ? 0 : visibleModels.length - 1)
      : (modelActive + (event.key === 'ArrowDown' ? 1 : -1) + visibleModels.length) % visibleModels.length;
    list.querySelectorAll('[role="option"]').forEach((row, index) => row.setAttribute('aria-selected', String(index === modelActive)));
    const row = byId(`ai-model-option-${modelActive}`);
    byId('ai-model').setAttribute('aria-activedescendant', row.id);
    row.scrollIntoView({ block: 'nearest' });
  });
  const closeOnScroll = event => {
    if (event.target instanceof Element && event.target.contains(byId('ai-model-picker'))) closeModels();
  };
  document.addEventListener('scroll', closeOnScroll, true);
  window.addEventListener('resize', closeModels);
  window.addEventListener('beforeunload', () => {
    clearTimeout(modelTimer); clearInterval(progressTimer); ++modelSequence;
    unlistenProgress?.(); unlistenTransport?.();
    document.removeEventListener('scroll', closeOnScroll, true);
    window.removeEventListener('resize', closeModels);
  }, { once: true });
  root.addEventListener('click', event => {
    const button = event.target.closest('[data-ai-action]');
    if (!button || button.disabled) return;
    const action = button.dataset.aiAction;
    run(action).catch(error => {
      const message = String(error?.message || error);
      const cancelled = message.includes('已取消生成');
      status(message, !cancelled);
      if (!cancelled) log('warn', 'action_failed', 'AI 操作未完成', { action });
    });
  });
  const listen = getTauriApis().listen;
  if (listen) {
    unlistenProgress = await listen('ai-run-progress', event => acceptProgress(event.payload));
    unlistenTransport = await listen('ai-transport-progress', event => {
      if (event.payload.runId !== requestId) return;
      setPhase(event.payload.research ? '服务商已开始返回检索响应' : '服务商已开始返回分析响应', '正在接收响应；收到数据不等于已经完成核对。');
    });
  }
  refreshAiOverview();
  renderNews();
  if (root.classList.contains('active')) refreshAiNews();
  try {
    settings = await invoke('ai_get_settings');
    if (!dirty) renderSettings();
    byId('ai-settings').open = !settings.hasKey;
  } catch (error) {
    status(String(error?.message || error), true);
    byId('ai-settings').open = true;
  }
}
