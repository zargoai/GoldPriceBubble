<script>
import { ref, computed, nextTick, onMounted, onBeforeUnmount } from 'vue';
import { getTauriApis, priceAlertCommand, appendClientLog } from './runtime.js';
import { CHART_MARKETS } from './chart-markets.js';
import './price-alert-popup.css';

export default {
  setup() {
    const notice = ref(null), remaining = ref(0), error = ref(''), busy = ref(false);
    const secondsLeft = ref(15), paused = ref(false);
    let timer, unlisten, sequence = '', hovering = false, focused = false;
    let timeLeft = 15000, deadline = 0;
    const spec = computed(() => CHART_MARKETS[notice.value?.market] || CHART_MARKETS.cny);
    function tick() {
      timeLeft = Math.max(0, deadline - Date.now());
      secondsLeft.value = Math.ceil(timeLeft / 1000);
      if (timeLeft === 0) { clearInterval(timer); void dismiss(); }
    }
    function syncTimer() {
      if (deadline) timeLeft = Math.max(0, deadline - Date.now());
      clearInterval(timer); deadline = 0;
      paused.value = hovering || focused;
      secondsLeft.value = Math.ceil(timeLeft / 1000);
      if (notice.value && !paused.value) {
        deadline = Date.now() + timeLeft;
        timer = setInterval(tick, 200);
      }
    }
    async function refresh() {
      try {
        const data = await priceAlertCommand('current');
        notice.value = data.notice; remaining.value = data.remaining;
        document.body.dataset.theme = data.notice?.dark ? 'dark' : 'light';
        const next = data.notice ? `${data.notice.market}-${data.notice.at}-${data.notice.test}` : '';
        if (sequence !== next) {
          sequence = next; error.value = '';
          clearInterval(timer); deadline = 0; timeLeft = 15000;
          await nextTick();
          const card = document.querySelector('.price-alert-popup');
          hovering = !!card?.matches(':hover');
          focused = !!card?.contains(document.activeElement);
          syncTimer();
        }
      } catch (e) { error.value = '无法读取提醒'; appendClientLog(getTauriApis().invoke, 'error', 'price_alert', 'popup_read_failed', String(e)); }
    }
    async function dismiss() {
      if (busy.value) return;
      busy.value = true;
      clearInterval(timer); deadline = 0;
      try { await priceAlertCommand('dismiss'); await refresh(); }
      catch (_) { error.value = '关闭失败，请重试'; }
      finally { busy.value = false; }
    }
    async function openChart() {
      if (busy.value || !notice.value) return;
      busy.value = true;
      try { await priceAlertCommand('open_chart', { market: notice.value.market }); }
      catch (_) { error.value = '打开行情失败，请重试'; busy.value = false; return; }
      busy.value = false;
      await dismiss();
    }
    function enter() { hovering = true; syncTimer(); }
    function leave() { hovering = false; syncTimer(); }
    function focusIn() { focused = true; syncTimer(); }
    function focusOut(event) {
      if (event.currentTarget.contains(event.relatedTarget)) return;
      focused = false; syncTimer();
    }
    const at = computed(() => new Date(notice.value?.at || 0).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false }));
    onMounted(async () => {
      unlisten = await getTauriApis().listen('price-alert-changed', refresh);
      await refresh();
    });
    onBeforeUnmount(() => { clearInterval(timer); unlisten?.(); });
    return { notice, remaining, spec, at, busy, error, secondsLeft, paused, dismiss, openChart, enter, leave, focusIn, focusOut };
  },
};
</script>
<template>
<article v-if="notice" class="price-alert-popup" role="status" @click="openChart" @mouseenter="enter" @mouseleave="leave" @focusin="focusIn" @focusout="focusOut">
    <header><span class="pa-brand"><svg viewBox="0 0 20 20" width="16" height="16" fill="none"><path d="M4 14h12l-1.5-2V8a4.5 4.5 0 00-9 0v4L4 14Z" stroke="currentColor" stroke-width="1.5"/><path d="M8 17h4" stroke="currentColor" stroke-width="1.5"/></svg>GoldPrice · {{ notice.test ? '测试提醒' : '价格提醒' }}</span><button class="pa-close" aria-label="关闭提醒" :disabled="busy" @click.stop="dismiss">×</button></header>
    <button class="pa-quote" :disabled="busy" @click.stop="openChart" :aria-label="'打开' + spec.label + '走势图'">
      <span class="pa-market">{{ spec.name }} <span>{{ spec.label }}</span></span>
      <strong v-if="!notice.test">{{ notice.value.toFixed(2) }} <small>{{ spec.unit }}</small></strong>
      <strong v-else class="pa-test">桌面价格提醒已就绪</strong>
      <span class="pa-condition">{{ notice.test ? '实际到价时将在这里显示最新价格' : (notice.direction === 'above' ? '已达到上涨目标 ≥ ' : '已达到下跌目标 ≤ ') + notice.target.toFixed(2) + ' ' + spec.unit }} · {{ at }}</span>
    </button>
    <footer><span aria-live="off" :title="paused ? '移开鼠标并离开按钮焦点后继续倒计时' : '鼠标悬停或键盘操作时暂停倒计时'">{{ error || (paused ? '已暂停 · 剩余 ' + secondsLeft + ' 秒' : secondsLeft + ' 秒后关闭') }}<template v-if="remaining"> · 待查看 {{ remaining }}</template></span><button class="pa-open" :disabled="busy" @click.stop="openChart">查看走势 <span aria-hidden="true">↗</span></button></footer>
  </article>
</template>
