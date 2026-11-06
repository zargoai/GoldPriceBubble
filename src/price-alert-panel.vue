<script setup>
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue';
import { CHART_MARKETS } from './chart-markets.js';
import { priceAlerts, acceptAlertDocument, documentIsDark } from './price-alerts.js';
import { priceAlertCommand } from './runtime.js';

const dialog = ref(null);
const market = ref('cny');
const direction = ref('above');
const target = ref('');
const busy = ref(false);
const error = ref('');
const feedback = ref('');
const spec = computed(() => CHART_MARKETS[market.value]);
const rule = computed(() => priceAlerts.rules.find(r => r.market === market.value));
const quote = computed(() => priceAlerts.quotes[market.value]);
const alreadyReached = computed(() => {
  if (!quote.value || Date.now() - quote.value.ts > 15000 || !Number(target.value)) return false;
  return direction.value === 'above' ? quote.value.value >= Number(target.value) : quote.value.value <= Number(target.value);
});
const status = computed(() => rule.value?.triggeredAt ? '已触发' : rule.value?.enabled ? '监控中' : rule.value ? '已暂停' : '未设置');
function selectMarket(key) {
  market.value = key;
  direction.value = rule.value?.direction || 'above';
  target.value = rule.value ? String(rule.value.target) : '';
  error.value = ''; feedback.value = '';
}
async function open(event) {
  selectMarket(CHART_MARKETS[event.detail] ? event.detail : 'cny');
  if (!dialog.value.open) dialog.value.showModal();
  await nextTick();
  dialog.value.querySelector('input')?.focus();
}
function close() { if (!busy.value) dialog.value.close(); }
async function run(action) {
  if (busy.value) return;
  busy.value = true; error.value = ''; feedback.value = '';
  try { await action(); } catch (e) { error.value = String(e); }
  finally { busy.value = false; }
}
function save() {
  const value = Number(target.value);
  if (!Number.isFinite(value) || value <= 0 || value > 1e9) { error.value = '请输入大于 0 的有效目标价格'; return; }
  return run(async () => {
    acceptAlertDocument(await priceAlertCommand('save', { rule: { market: market.value, direction: direction.value, target: value, enabled: true } }));
    feedback.value = '提醒已开启，达到条件后提醒一次。';
  });
}
function pause() {
  return run(async () => {
    acceptAlertDocument(await priceAlertCommand('save', { rule: { ...rule.value, enabled: false } }));
    feedback.value = '提醒已暂停。';
  });
}
function remove() {
  return run(async () => {
    acceptAlertDocument(await priceAlertCommand('delete', { market: market.value }));
    target.value = ''; feedback.value = '提醒已删除，历史记录保留。';
  });
}
function test() {
  return run(async () => {
    await priceAlertCommand('test', { market: market.value, dark: documentIsDark() });
    feedback.value = '测试提示已发送到桌面右下角，不影响实际规则。';
  });
}
function time(at) { return new Date(at).toLocaleString('zh-CN', { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' }); }
function closeForChart() { dialog.value?.close(); }
onMounted(() => {
  window.addEventListener('open-price-alerts', open);
  window.addEventListener('close-price-alerts', closeForChart);
});
onBeforeUnmount(() => {
  window.removeEventListener('open-price-alerts', open);
  window.removeEventListener('close-price-alerts', closeForChart);
});
</script>

<template>
  <dialog ref="dialog" class="price-alert-dialog" aria-labelledby="price-alert-title" @cancel="busy && $event.preventDefault()" @click="e => { if (e.target === dialog) close(); }">
    <header class="pa-heading">
      <div><h2 id="price-alert-title">价格提醒</h2><p>达到目标价时，在桌面右下角提醒</p></div>
      <button type="button" class="pa-close" aria-label="关闭" :disabled="busy" @click="close">×</button>
    </header>
    <div class="pa-body">
      <div class="pa-tabs" role="tablist" aria-label="提醒币种">
        <button v-for="(item, key) in CHART_MARKETS" :key="key" role="tab" :aria-selected="market === key" :class="{ active: market === key }" :disabled="busy" @click="selectMarket(key)">
          {{ item.label }} <span>{{ item.name }}</span><i v-if="priceAlerts.rules.some(r => r.market === key && r.enabled)" aria-label="监控中"></i>
        </button>
      </div>
      <div class="pa-market-summary"><span>{{ spec.name }} <small>{{ spec.unit }}</small></span><span class="pa-status" :data-active="!!rule?.enabled">{{ status }}</span></div>
      <form class="pa-form" @submit.prevent="save">
        <div class="pa-input-row">
          <label>提醒条件<select v-model="direction" :disabled="busy || !priceAlerts.ready"><option value="above">涨至或高于</option><option value="below">跌至或低于</option></select></label>
          <label class="pa-target">目标价格<div class="pa-price-input"><input v-model="target" type="number" min="0.00001" max="1000000000" step="any" placeholder="输入目标价" :disabled="busy || !priceAlerts.ready" required><span>{{ spec.unit }}</span></div></label>
        </div>
        <p class="pa-hint" v-if="alreadyReached">当前报价已满足此条件，保存后将在下一次有效报价时提醒。</p>
        <p class="pa-hint" v-else>每个币种支持一个目标价，触发后自动结束，可再次开启。</p>
        <p class="pa-error" role="alert" v-if="error || priceAlerts.error">{{ error || priceAlerts.error }}</p>
        <p class="pa-feedback" role="status" v-if="feedback">{{ feedback }}</p>
        <div class="pa-actions">
          <button type="button" class="pa-text-button" :disabled="busy" @click="test">测试提示</button>
          <div class="pa-action-group">
            <button v-if="rule" type="button" class="pa-text-button pa-delete" :disabled="busy" @click="remove">删除</button>
            <button v-if="rule?.enabled" type="button" class="pa-button" :disabled="busy" @click="pause">暂停</button>
            <button type="submit" class="pa-button pa-primary" :disabled="busy || !priceAlerts.ready">{{ busy ? '处理中…' : rule ? '保存并开启' : '开启提醒' }}</button>
          </div>
        </div>
      </form>
      <details class="pa-history">
        <summary>最近触发记录 <span>{{ priceAlerts.history.length }}</span></summary>
        <p class="pa-hint" v-if="!priceAlerts.history.length">暂无记录。测试提示不会计入实际记录。</p>
        <ul v-else>
          <li v-for="(item, index) in priceAlerts.history.slice(0, 10)" :key="`${item.at}-${index}`"><div><strong>{{ CHART_MARKETS[item.market]?.label }} · {{ item.value.toFixed(2) }} {{ CHART_MARKETS[item.market]?.unit }}</strong><span>{{ item.direction === 'above' ? '≥' : '≤' }} {{ item.target.toFixed(2) }} · {{ time(item.at) }}</span></div><span>已提醒</span></li>
        </ul>
      </details>
      <p class="pa-footnote">软件需保持运行，可关闭主界面留在托盘。断网期间暂停判断，恢复连接后按最新报价检查；完全退出后不提醒。提醒单独保存在本机，暂不随仓库备份导出。</p>
    </div>
  </dialog>
</template>
