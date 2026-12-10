import { requestRaw } from './api.ts';
import { dash } from './dash.svelte.ts';
import { slugToTab } from './format.ts';
import { showToast } from './ui.svelte.ts';

export interface NotificationRow {
  id: string;
  ts: string;
  kind: string;
  severity: 'info' | 'success' | 'warn' | 'alert';
  title: string;
  body: string;
  link: string | null;
  meta_json: string;
  read_at: string | null;
}

type NotificationFilter = 'all' | 'unread';

export const notifyState = $state({
  open: false,
  items: [] as NotificationRow[],
  unread: 0,
  total: 0,
  loading: false,
  error: '',
  filter: 'all' as NotificationFilter,
  desktop: storedDesktop() && desktopSupported() && Notification.permission === 'granted',
});

const PAGE = 50;
const KEPT = 100;
let source: EventSource | null = null;
let watchdog: number | null = null;
let reconnectTimer: number | null = null;

function storedDesktop(): boolean {
  try {
    return localStorage.getItem('raprouter_notify_desktop') === '1';
  } catch {
    return false;
  }
}

function rememberDesktop(on: boolean) {
  try {
    localStorage.setItem('raprouter_notify_desktop', on ? '1' : '0');
  } catch {
    /* ignore */
  }
}

async function call<T>(path: string, method = 'GET', body?: unknown): Promise<T> {
  const response = await requestRaw(path, {
    method,
    credentials: 'same-origin',
    ...(body === undefined
      ? {}
      : { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }),
  });
  const text = await response.text();
  return (text ? JSON.parse(text) : null) as T;
}

interface NotificationPage {
  data?: NotificationRow[];
  total?: number;
  unread?: number;
  has_more?: boolean;
}

export async function loadNotifications(): Promise<void> {
  if (notifyState.loading) return;
  notifyState.loading = true;
  notifyState.error = '';
  try {
    const page = await call<NotificationPage>(`/api/notifications?limit=${PAGE}`);
    notifyState.items = Array.isArray(page.data) ? page.data : [];
    notifyState.total = page.total ?? notifyState.items.length;
    notifyState.unread = page.unread ?? 0;
  } catch (e) {
    notifyState.error = (e as Error).message || 'Failed to load notifications';
  } finally {
    notifyState.loading = false;
  }
}

export async function loadMoreNotifications(): Promise<void> {
  if (notifyState.loading || notifyState.items.length >= notifyState.total) return;
  notifyState.loading = true;
  try {
    const page = await call<NotificationPage>(
      `/api/notifications?limit=${PAGE}&offset=${notifyState.items.length}`,
    );
    const known = new Set(notifyState.items.map((row) => row.id));
    for (const row of page.data ?? []) {
      if (!known.has(row.id)) notifyState.items.push(row);
    }
    notifyState.total = page.total ?? notifyState.total;
    notifyState.unread = page.unread ?? notifyState.unread;
  } catch (e) {
    notifyState.error = (e as Error).message || 'Failed to load notifications';
  } finally {
    notifyState.loading = false;
  }
}

export function connectNotifications(): void {
  disconnectNotifications();
  if (!('EventSource' in window)) return;
  const es = new EventSource('/api/notifications/stream');
  source = es;
  es.onopen = () => {
    void loadNotifications();
  };
  es.onerror = () => {
    if (es.readyState === EventSource.CLOSED && !reconnectTimer) {
      reconnectTimer = window.setTimeout(() => {
        reconnectTimer = null;
        connectNotifications();
      }, 3000);
    }
  };
  es.addEventListener('notification', (event) => {
    try {
      incoming(JSON.parse((event as MessageEvent).data));
    } catch {
      /* ignore malformed frame */
    }
  });
  es.addEventListener('unread', (event) => {
    try {
      const data = JSON.parse((event as MessageEvent).data) as { count?: number };
      if (typeof data.count === 'number') notifyState.unread = Math.max(0, data.count);
    } catch {
      /* ignore malformed frame */
    }
  });
  watchdog = window.setInterval(() => {
    if (source && source.readyState === EventSource.CLOSED) connectNotifications();
  }, 10000);
}

export function disconnectNotifications(): void {
  if (watchdog) {
    window.clearInterval(watchdog);
    watchdog = null;
  }
  if (reconnectTimer) {
    window.clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  if (source) {
    source.close();
    source = null;
  }
}

function incoming(row: NotificationRow) {
  if (!row?.id) return;
  if (!notifyState.items.some((item) => item.id === row.id)) {
    notifyState.items.unshift(row);
    if (notifyState.items.length > KEPT) notifyState.items.length = KEPT;
  }
  notifyState.total += 1;
  if (row.kind !== 'request') {
    showToast(
      row.title,
      row.severity === 'alert' ? 'error' : row.severity === 'success' ? 'success' : 'info',
      6000,
    );
  }
  desktopNotify(row);
}

export function desktopSupported(): boolean {
  return typeof window !== 'undefined' && 'Notification' in window && window.isSecureContext;
}

export function desktopPermission(): NotificationPermission | 'unsupported' {
  return desktopSupported() ? Notification.permission : 'unsupported';
}

export async function setDesktopNotifications(on: boolean): Promise<void> {
  if (!on) {
    notifyState.desktop = false;
    rememberDesktop(false);
    return;
  }
  if (!desktopSupported()) {
    showToast('Desktop notifications need HTTPS or localhost', 'error');
    return;
  }
  const permission =
    Notification.permission === 'granted'
      ? 'granted'
      : await Notification.requestPermission();
  if (permission !== 'granted') {
    notifyState.desktop = false;
    rememberDesktop(false);
    showToast('Izin notifikasi desktop ditolak browser', 'error');
    return;
  }
  notifyState.desktop = true;
  rememberDesktop(true);
}

function desktopNotify(row: NotificationRow) {
  if (!notifyState.desktop || !desktopSupported()) return;
  if (Notification.permission !== 'granted') return;
  if (!document.hidden) return;
  try {
    const note = new Notification(row.title, {
      body: row.body,
      icon: '/favicon-32.png',
      tag: 'raprouter-' + row.kind,
    });
    note.onclick = () => {
      window.focus();
      openNotification(row);
      note.close();
    };
  } catch {
    /* ignore browsers that refuse construction */
  }
}

export async function markNotificationRead(id: string): Promise<void> {
  const row = notifyState.items.find((item) => item.id === id);
  if (!row || row.read_at) return;
  row.read_at = 'local';
  notifyState.unread = Math.max(0, notifyState.unread - 1);
  try {
    const result = await call<{ unread?: number }>('/api/notifications/read', 'POST', { id });
    if (typeof result?.unread === 'number') notifyState.unread = result.unread;
  } catch {
    row.read_at = null;
    notifyState.unread += 1;
    showToast('Failed to mark notification', 'error');
  }
}

export async function markAllNotificationsRead(): Promise<void> {
  if (!notifyState.unread) return;
  const already = notifyState.items.filter((row) => row.read_at).map((row) => row.id);
  for (const row of notifyState.items) row.read_at ||= 'local';
  notifyState.unread = 0;
  try {
    await call('/api/notifications/read-all', 'POST');
  } catch {
    for (const row of notifyState.items) {
      if (already.includes(row.id)) continue;
      row.read_at = null;
    }
    showToast('Failed to mark all notifications', 'error');
    await loadNotifications();
  }
}

export async function clearReadNotifications(): Promise<void> {
  const removed = notifyState.items.filter((row) => row.read_at).length;
  if (!removed) return;
  notifyState.items = notifyState.items.filter((row) => !row.read_at);
  notifyState.total = Math.max(0, notifyState.total - removed);
  try {
    await call('/api/notifications/clear-read', 'POST');
    await loadNotifications();
  } catch {
    showToast('Failed to clear notifications', 'error');
    await loadNotifications();
  }
}

export function openNotification(row: NotificationRow): void {
  void markNotificationRead(row.id);
  const tab = slugToTab(row.link ?? '');
  if (!tab) return;
  notifyState.open = false;
  dash.switchTab(tab);
}

export function toggleNotifications(): void {
  notifyState.open = !notifyState.open;
  if (notifyState.open) void loadNotifications();
}
