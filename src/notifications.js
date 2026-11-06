// One in-app stack: persistent update card above bounded, transient notices.
const entries = new Map();
let host;
function region() {
  if (!host?.isConnected) {
    host = document.createElement('section');
    host.className = 'client-notifications';
    host.setAttribute('aria-label', '应用通知');
    document.body.append(host);
  }
  return host;
}
function layout(change) {
  const positions = new Map([...entries.values()].map(e => [e.node, e.node.getBoundingClientRect().top]));
  change();
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  for (const [node, top] of positions) {
    if (node.isConnected) node.animate([{ transform: `translateY(${top - node.getBoundingClientRect().top}px)` }, { transform: 'translateY(0)' }], { duration: 180, easing: 'ease-out' });
  }
}
export function removeNotice(id) {
  const entry = entries.get(id);
  if (!entry) return;
  clearTimeout(entry.timer);
  layout(() => { entry.node.remove(); entries.delete(id); });
}
export function showNotice({ id = crypto.randomUUID(), title = '提示', message = '', persistent = false, progress = null, actions = [], type = 'info', duration = 4000 }) {
  let entry = entries.get(id);
  if (!entry) {
    const node = document.createElement('article');
    node.className = 'client-notice';
    node.innerHTML = '<div class="client-notice-heading"></div><p class="client-notice-message"></p><div class="client-notice-meter" role="progressbar"><i></i></div><div class="client-notice-actions"></div>';
    node.setAttribute('role', 'status');
    entry = { node, persistent, timer: null };
    layout(() => {
      entries.set(id, entry);
      if (persistent) region().prepend(node); else region().append(node);
    });
    node.addEventListener('mouseenter', () => clearTimeout(entry.timer));
    node.addEventListener('mouseleave', () => { if (!entry.persistent) entry.timer = setTimeout(() => removeNotice(id), duration); });
    node.addEventListener('focusin', () => clearTimeout(entry.timer));
    node.addEventListener('focusout', event => {
      if (!node.contains(event.relatedTarget) && !entry.persistent) entry.timer = setTimeout(() => removeNotice(id), duration);
    });
  }
  clearTimeout(entry.timer);
  const { node } = entry;
  node.dataset.type = type;
  node.setAttribute('aria-live', progress === null ? 'polite' : 'off');
  node.querySelector('.client-notice-heading').textContent = title;
  node.querySelector('.client-notice-message').textContent = message;
  const meter = node.querySelector('.client-notice-meter');
  meter.hidden = progress === null;
  if (progress !== null) {
    const known = Number.isFinite(progress);
    meter.classList.toggle('is-indeterminate', !known);
    meter.setAttribute('aria-label', '更新下载进度');
    if (known) meter.setAttribute('aria-valuenow', Math.round(progress)); else meter.removeAttribute('aria-valuenow');
    meter.setAttribute('aria-valuemin', '0'); meter.setAttribute('aria-valuemax', '100');
    meter.firstElementChild.style.width = known ? `${Math.max(0, Math.min(100, progress))}%` : '35%';
  }
  const buttons = node.querySelector('.client-notice-actions');
  // Do not rebuild an active action during progress events (keyboard focus stays put).
  const signature = actions.map(a => a.label).join('|');
  if (buttons.dataset.signature !== signature) {
    buttons.dataset.signature = signature;
    buttons.replaceChildren(...actions.map((action, index) => {
      const button = document.createElement('button');
      button.type = 'button'; button.textContent = action.label;
      button.className = index === actions.length - 1 ? 'is-primary' : '';
      button.addEventListener('click', action.run);
      return button;
    }));
  }
  if (!persistent) {
    entry.timer = setTimeout(() => removeNotice(id), duration);
    const transient = [...entries].filter(([, e]) => !e.persistent);
    while (transient.length > 2) removeNotice(transient.shift()[0]);
  }
  return id;
}
