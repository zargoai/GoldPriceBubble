import { open as shellOpen } from '@tauri-apps/plugin-shell';
import { SERVER_URL, TICKET_SERVER_URL } from './config.js';
import { invoke as coreInvoke } from '@tauri-apps/api/core';
import * as eventApi from '@tauri-apps/api/event';
import * as windowApi from '@tauri-apps/api/window';
import { LogicalSize, PhysicalSize } from '@tauri-apps/api/dpi';
import { fetch as nativeFetch } from '@tauri-apps/plugin-http';
let updaterListening = null;
const updaterListeners = new Set();
async function tauriCheckUpdate() {
  return coreInvoke('check_update');
}
async function tauriInstallUpdate() {
  return coreInvoke('stage_update_download');
}
async function onUpdaterEvent(callback) {
  updaterListeners.add(callback);
  updaterListening ||= eventApi.listen('update-progress', ({ payload }) => {
    updaterListeners.forEach(listener => listener(payload));
  }).catch(error => { updaterListening = null; throw error; });
  await updaterListening;
  return () => updaterListeners.delete(callback);
}
async function httpFetch(url, options = {}) {
  const { responseType = 1, timeout = 30, signal, ...init } = options;
  const controller = new AbortController();
  const abort = () => controller.abort();
  if (signal?.aborted) controller.abort();
  signal?.addEventListener('abort', abort, { once: true });
  const timer = setTimeout(abort, Math.max(1, timeout) * 1000);
  try {
    const response = await nativeFetch(url, { ...init, signal: controller.signal, connectTimeout: Math.min(timeout, 15) * 1000 });
    return { ok: response.ok, status: response.status, url: response.url,
      headers: Object.fromEntries(response.headers),
      data: responseType === 2 ? await response.text()
        : responseType === 3 ? Array.from(new Uint8Array(await response.arrayBuffer())) : await response.json() };
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', abort);
  }
}

const desktopApis = {
  tauri: { invoke: coreInvoke }, event: eventApi,
  window: { ...windowApi, appWindow: null, getCurrent: windowApi.getCurrentWindow, LogicalSize, PhysicalSize },
  http: { fetch: httpFetch },
};

const _runtimeLogFlags = Object.create(null);
let _legacyWindowsBuild = false;
let _runtimeModePromise = null;

function once(key) {
  if (_runtimeLogFlags[key]) return false;
  _runtimeLogFlags[key] = true;
  return true;
}

function normalizeServerUrl(url, fallback = SERVER_URL) {
  const base = String(fallback || '').replace(/\/+$/, '');
  const raw = String(url || '').trim();
  if (!raw) return base;
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== 'https:') return base;
    return raw.replace(/\/+$/, '');
  } catch (_) {
    return base;
  }
}

function getTauri() {
  if (!window.__TAURI_INTERNALS__) return null;
  desktopApis.window.appWindow ||= windowApi.getCurrentWindow();
  return desktopApis;
}

function waitForTauri(callback) {
  if (getTauri()) {
    setTimeout(callback, 0);
  } else {
    setTimeout(() => waitForTauri(callback), 50);
  }
}

function getTauriApis() {
  const tauri = getTauri();
  return {
    tauri,
    invoke: tauri?.tauri?.invoke || null,
    emit: tauri?.event?.emit || null,
    listen: tauri?.event?.listen || null,
    httpFetch: tauri?.http?.fetch || null,
    appWindow: tauri?.window?.appWindow || null,
    currentWindow: tauri?.window?.getCurrent?.() || null,
    LogicalSize: tauri?.window?.LogicalSize || null,
    PhysicalSize: tauri?.window?.PhysicalSize || null,
    updater: tauri?.updater || null,
    checkUpdater: tauriCheckUpdate,
    installUpdater: tauriInstallUpdate,
    applyUpdater: () => coreInvoke('install_update'),
    cancelUpdater: () => coreInvoke('cancel_update'),
    onUpdaterEvent,
  };
}

function getClientRuntimeSummary() {
  return {
    platform: navigator.platform || 'unknown',
    language: navigator.language || '',
    webviewDetected: !!window.chrome?.webview,
    devicePixelRatio: window.devicePixelRatio || 1,
    legacyWindowsBuild: _legacyWindowsBuild,
  };
}

async function applyRuntimeMode() {
  if (_runtimeModePromise) return _runtimeModePromise;
  _runtimeModePromise = (async () => {
    const invoke = getTauriApis().invoke;
    if (invoke) {
      try {
        _legacyWindowsBuild = await invoke('is_legacy_windows_build') === true;
      } catch (_) {}
    }
    if (_legacyWindowsBuild) {
      document.documentElement.dataset.runtimeProfile = 'win7';
    }
    return _legacyWindowsBuild;
  })();
  return _runtimeModePromise;
}

function isLegacyWindowsBuild() {
  return _legacyWindowsBuild;
}

async function isManagerWindowVisible() {
  const window = getTauriApis().appWindow;
  if (!window) return !document.hidden;
  try { return await window.isVisible() && !(await window.isMinimized()); }
  catch (_) { return false; }
}

async function appendClientLog(invoke, level, moduleName, event, message, context = null) {
  if (!invoke) return;
  try {
    await invoke('append_client_log', {
      level,
      module: moduleName,
      event,
      message,
      context,
    });
  } catch (_) {}
}

function createLogger(moduleName, getInvoke, contextFactory) {
  return async function log(level, event, message, context = null) {
    const invoke = typeof getInvoke === 'function' ? getInvoke() : getInvoke;
    const baseContext = typeof contextFactory === 'function' ? contextFactory() : null;
    const finalContext = baseContext || context ? { ...(baseContext || {}), ...(context || {}) } : null;
    await appendClientLog(invoke, level, moduleName, event, message, finalContext);
  };
}

function getTicketApiBase() {
  return String(TICKET_SERVER_URL || '').trim().replace(/\/+$/, '');
}

async function syncManagerSurface(theme) {
  const color = theme === 'dark' ? '#1c1c1c' : '#f5f7fa';
  document.documentElement.style.backgroundColor = color;
  const invoke = getTauriApis().invoke;
  if (invoke) await invoke('sync_manager_surface', { theme });
}

async function setPriceDisplayMode(mode) {
  const invoke = getTauriApis().invoke;
  if (!invoke) throw new Error('Tauri invoke is unavailable');
  return invoke('set_price_display_mode', { mode });
}

async function updateTaskbarDisplay(payload) {
  const invoke = getTauriApis().invoke;
  if (!invoke) return;
  return invoke('update_taskbar_display', { payload });
}

async function getTaskbarDisplayStatus() {
  const invoke = getTauriApis().invoke;
  if (!invoke) {
    return {
      supported: false,
      requestedMode: 'bubble',
      actualDisplay: 'bubble',
      attached: false,
      fallbackReason: 'unsupported_os',
      userVisible: false,
    };
  }
  return invoke('get_taskbar_display_status');
}

// Desktop price-alert IPC stays here so popup and manager share the same boundary.
export async function priceAlertCommand(action, args = {}) {
  const invoke = getTauriApis().invoke;
  if (!invoke) throw new Error('桌面运行环境尚未就绪');
  return invoke(`price_alert_${action}`, args);
}

export {
  SERVER_URL,
  TICKET_SERVER_URL,
  applyRuntimeMode,
  appendClientLog,
  createLogger,
  getClientRuntimeSummary,
  getTauri,
  getTauriApis,
  getTaskbarDisplayStatus,
  getTicketApiBase,
  isLegacyWindowsBuild,
  isManagerWindowVisible,
  normalizeServerUrl,
  once,
  setPriceDisplayMode,
  syncManagerSurface,
  updateTaskbarDisplay,
  waitForTauri,
};

export async function openExternalUrl(raw) {
  const url = new URL(raw);
  if (!['https:', 'http:'].includes(url.protocol) || url.username || url.password) throw new Error('来源链接无效');
  return shellOpen(url.href);
}
