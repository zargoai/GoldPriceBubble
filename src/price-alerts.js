import { reactive } from 'vue';
import { appendClientLog, getTauriApis, isLegacyWindowsBuild, priceAlertCommand } from './runtime.js';
import { CHART_MARKETS } from './chart-markets.js';
import { createLatestDelivery } from './latest-delivery.js';

export const priceAlerts = reactive({ rules: [], history: [], ready: false, error: '', quotes: {} });
let initialized = false;
let loggedFailure = false;

export function acceptAlertDocument(document) {
  if (!document) return;
  priceAlerts.rules = document.rules;
  priceAlerts.history = document.history;
  updateAlertIndicator();
}

export function updateAlertIndicator(market = document.querySelector('.chart-currency-btn.active')?.dataset.currency || 'cny') {
  const button = document.getElementById('chart-alerts-btn');
  if (!button) return;
  const rule = priceAlerts.rules.find(item => item.market === market && item.enabled);
  const title = rule
    ? `${market.toUpperCase()} 价格提醒：${rule.direction === 'above' ? '≥' : '≤'} ${rule.target.toFixed(2)} ${CHART_MARKETS[market].unit}`
    : `设置 ${market.toUpperCase()} 价格提醒`;
  button.classList.toggle('has-alert', !!rule);
  button.title = title;
  button.setAttribute('aria-label', title);
}

export function openPriceAlerts(market) {
  window.dispatchEvent(new CustomEvent('open-price-alerts', { detail: market }));
}

const delivery = createLatestDelivery(async quotes => {
  const document = await priceAlertCommand('evaluate', { quotes, dark: documentIsDark() });
  if (document) acceptAlertDocument(document);
}, error => {
  priceAlerts.error = `价格提醒暂不可用：${String(error)}`;
  if (!loggedFailure) {
    loggedFailure = true;
    appendClientLog(getTauriApis().invoke, 'error', 'price_alert', 'evaluation_failed', String(error));
  }
});

export function documentIsDark() { return document.body.dataset.theme === 'dark'; }

export function consumeAlertQuotes(prices) {
  if (isLegacyWindowsBuild()) return;
  const ts = Date.now();
  const quotes = Object.entries(CHART_MARKETS).flatMap(([market, spec]) => {
    const entry = prices.find(p => p.code === spec.code);
    const value = Number(entry?.price ?? entry?.value);
    if (!Number.isFinite(value) || value <= 0) return [];
    priceAlerts.quotes[market] = { value, ts };
    return [{ market, value, ts }];
  });
  if (priceAlerts.ready && priceAlerts.rules.some(rule => rule.enabled) && quotes.length) delivery.push(quotes);
}

export async function initializePriceAlerts(onOpenChart) {
  if (initialized || isLegacyWindowsBuild()) return;
  initialized = true;
  const button = document.getElementById('chart-alerts-btn');
  button?.removeAttribute('hidden');
  const open = () => openPriceAlerts(document.querySelector('.chart-currency-btn.active')?.dataset.currency || 'cny');
  button?.addEventListener('click', open);
  const unlisten = await getTauriApis().listen('price-alert-open-chart', ({ payload }) => onOpenChart(payload));
  window.addEventListener('beforeunload', () => {
    unlisten();
    button?.removeEventListener('click', open);
    delivery.dispose();
  }, { once: true });
  try {
    acceptAlertDocument(await priceAlertCommand('load'));
    priceAlerts.ready = true;
  } catch (error) { priceAlerts.error = String(error); }
}
