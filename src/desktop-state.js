import { getTauriApis, createLogger } from './runtime.js';

const keys = [
  'warehouses', 'selectedCodes', 'bubbleRows', 'bubbleMinimal', 'bubbleTheme',
  'bubbleThemeColor', 'bubbleFontSize', 'bubbleFontColor', 'bubbleOpacity', 'showPnl',
  'pnl_selected_warehouses', 'priceDisplayMode', 'taskbarHideLabels', 'taskbarPlacement',
  'autoStart', 'eulaAccepted', 'eulaLicenseVersion', 'appTheme', 'ticketContactEmail', 'ticketSeenReplyAtMap',
];
const log = createLogger('desktop_state', () => getTauriApis().invoke);
let settingsQueue = Promise.resolve();
let mutationInFlight = false;
let warehouseError = '';
export const lastWarehouseError = () => warehouseError;

export function storageSnapshot() {
  const storage = {};
  for (const key of keys) {
    const value = localStorage.getItem(key);
    if (value !== null) storage[key] = value;
  }
  storage.warehouses ||= '[]';
  return { format: 'goldprice-local-storage-v1', storage };
}

function applyDocument(document) {
  localStorage.setItem('warehouses', JSON.stringify(document.warehouses));
  for (const [key, value] of Object.entries(document.settings)) {
    if (key === 'selectedCodes' && !document.settings.selectionSaved) {
      localStorage.removeItem('selectedCodes');
      continue;
    }
    const storageKey = key === 'selectedPnlWarehouses' ? 'pnl_selected_warehouses' : key;
    if (!keys.includes(storageKey)) continue;
    localStorage.setItem(storageKey, key === 'eulaAccepted' ? (value ? '1' : '0')
      : typeof value === 'string' ? value : JSON.stringify(value));
  }
  document.settings.appTheme && (window.document.body.dataset.theme = document.settings.appTheme);
}

export async function initializeDesktopState() {
  const invoke = getTauriApis().invoke;
  if (!invoke) return;
  applyDocument(await invoke('load_desktop_state', { legacy: storageSnapshot() }));
}

export function persistDesktopSettings() {
  const invoke = getTauriApis().invoke;
  if (!invoke) return Promise.resolve();
  const task = settingsQueue.catch(() => {}).then(() => invoke('save_desktop_settings', { snapshot: storageSnapshot() }));
  settingsQueue = task;
  return task;
}

export async function replaceDesktopState(snapshot) {
  const invoke = getTauriApis().invoke;
  if (!invoke) throw new Error('请在桌面客户端中导入数据');
  if (mutationInFlight) throw new Error('仓库操作正在保存，请稍后导入');
  await settingsQueue.catch(() => {});
  const document = await invoke('replace_desktop_state', { snapshot });
  try { applyDocument(document); } catch (_) { window.location.reload(); return null; }
  return document;
}

export async function mutateWarehouse(mutation) {
  if (mutationInFlight) { warehouseError = '另一项仓库操作正在保存，请稍候'; return false; }
  warehouseError = '';
  mutationInFlight = true;
  try {
    const invoke = getTauriApis().invoke;
    if (!invoke) throw new Error('请在桌面客户端中操作仓库');
    const warehouses = await invoke('mutate_desktop_warehouse', { mutation });
    try { localStorage.setItem('warehouses', JSON.stringify(warehouses)); } catch (_) {
      await log('warn', 'warehouse_cache_refresh_failed', '仓库已保存，重新加载本地显示缓存');
      window.location.reload();
    }
    return true;
  } catch (error) {
    warehouseError = String(error || '保存失败，请稍后重试');
    await log('error', 'warehouse_commit_failed', '仓库操作未保存', { message: String(error) });
    return false;
  } finally {
    mutationInFlight = false;
  }
}

export async function flushBeforeUpdate() {
  if (mutationInFlight) throw new Error('仓库操作正在保存，请完成后再安装');
  await persistDesktopSettings();
  if (mutationInFlight) throw new Error('仓库操作正在保存，请完成后再安装');
}
