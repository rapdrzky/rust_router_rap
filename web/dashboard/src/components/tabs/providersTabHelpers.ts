import type { Provider, ProxyRow } from '../../lib/types';
import { number as numFmt, date as formatDate } from '../../lib/format';
import { providersState, proxiesState } from '../../lib/dash.svelte.ts';

// Pure, stateless helpers for the provider tab. They read only function
// parameters, the shared module-scope `$state` singletons in
// `dash.svelte.ts`, or other helpers in this module - never the owning
// component's local state. Svelte 5 tracks signal reads through the render
// call stack, so these stay reactive when called from `ProvidersTab.svelte`.

export interface ProviderKey {
  id: string | number;
  is_primary?: boolean;
  api_key_masked?: string;
  label?: string;
  last_used_at?: number;
  is_active?: boolean;
}

export type ProviderRow = Provider & {
  is_valid?: boolean | null;
  priority_weight?: number;
  proxy_id?: number | null;
  api_keys?: ProviderKey[];
};

export interface OAuthConnection {
  id: string | number;
  email?: string;
  active?: boolean;
}

export interface OAuthProvider {
  id: string;
  name: string;
  flow?: string;
  account_count?: number;
  connected?: boolean;
  connections?: OAuthConnection[];
  [k: string]: unknown;
}

export function sameId(a: unknown, b: unknown): boolean {
  if (a == null || b == null) return false;
  return String(a) === String(b);
}

export function idText(v: unknown): string {
  return v === null || v === undefined ? '' : String(v);
}

export function trimFixed(x: number): string {
  return x.toFixed(1).replace(/\.0$/, '');
}

export function fmtNum(n: unknown): string {
  if (n == null || Number.isNaN(Number(n))) return '-';
  return numFmt(Number(n));
}

export function fmtTokens(n: unknown): string {
  if (n == null) return '-';
  const v = Number(n);
  if (v >= 1_000_000_000) return trimFixed(v / 1_000_000_000) + 'B';
  if (v >= 1_000_000) return trimFixed(v / 1_000_000) + 'M';
  if (v >= 1_000) return trimFixed(v / 1_000) + 'K';
  return fmtNum(v);
}

export function fmtCtx(n: unknown): string {
  if (n == null || Number.isNaN(Number(n))) return '-';
  const v = Number(n);
  if (v >= 1_000_000_000) return (v / 1_000_000_000).toFixed(1).replace(/\.0$/, '') + 'b';
  if (v >= 1_000_000) return (v / 1_000_000).toFixed(1).replace(/\.0$/, '') + 'm';
  if (v >= 1_000) return (v / 1_000).toFixed(1).replace(/\.0$/, '') + 'k';
  return String(Math.round(v));
}

export function fmtLatency(ms: unknown): string {
  if (ms == null || Number.isNaN(Number(ms))) return '-';
  const v = Number(ms);
  return v >= 1000 ? (v / 1000).toFixed(1) + 's' : Math.round(v) + 'ms';
}

export function formatDateTime(ts: number): string {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return String(ts);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function fmtWhen(ts: number): string {
  if (!ts) return '-';
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return formatDate(String(ts));
  const day = 86400000;
  const diff = Date.now() - d.getTime();
  if (diff < 0) return formatDate(String(ts));
  if (diff < day) return 'today';
  if (diff < 2 * day) return 'yesterday';
  if (diff < 7 * day) return Math.floor(diff / day) + 'd ago';
  return formatDate(String(ts));
}

export function providerHealthOf(p: ProviderRow): { requests?: number; tokens?: number; latency?: number; errors?: number } {
  return (providersState.providerHealth[p.id] || {}) as { requests?: number; tokens?: number; latency?: number; errors?: number };
}

export function trafficVal(p: ProviderRow): string {
  const h = providerHealthOf(p);
  return h.requests != null ? fmtNum(h.requests) : '-';
}

export function tokenVal(p: ProviderRow): number | undefined {
  const b = (providersState.providerBreakdown[p.id] || {}) as { tokens?: number };
  if (b.tokens != null) return b.tokens;
  const h = providerHealthOf(p);
  if (h.tokens != null) return h.tokens;
  return undefined;
}

export function trafficClass(p: ProviderRow): string {
  const h = providerHealthOf(p);
  if (!h || h.requests == null) return '';
  return (h.errors || 0) > 0 && (h.errors || 0) >= (h.requests || 0) ? 'models-val-err' : '';
}

export function trafficTitle(name: string | number): string {
  const h = (providersState.providerHealth[name] || {}) as { requests?: number; tokens?: number; latency?: number; errors?: number };
  if (!h || h.requests == null) return 'Last 24 hours (no data yet)';
  const parts = [h.requests + ' requests'];
  if (h.tokens != null) parts.push(fmtTokens(h.tokens) + ' tokens');
  if (h.latency != null) parts.push('avg ' + fmtLatency(h.latency));
  if (h.errors) parts.push(h.errors + ' errors');
  return 'Last 24 hours: ' + parts.join(' · ');
}

export function breakerBadge(p: ProviderRow): { label: string; title: string } | null {
  const b = (providersState.breakers[p.id] || null) as { state?: string; remaining_secs?: number | null } | null;
  if (!b) return null;
  if (b.state === 'open') {
    return {
      label: 'Circuit open',
      title: 'Failover tripped; recheck in ' + (b.remaining_secs != null ? b.remaining_secs + 's' : 'a moment'),
    };
  }
  if (b.state === 'half_open') {
    return { label: 'Checking', title: 'Automatic recovery probe in progress' };
  }
  return null;
}

export function customProviderList(): ProviderRow[] {
  return [...(providersState.providers as ProviderRow[])].sort((a, b) => {
    const activeDelta = (b.is_active === false ? 0 : 1) - (a.is_active === false ? 0 : 1);
    return activeDelta || (b.priority_weight || 0) - (a.priority_weight || 0) || Number(a.id) - Number(b.id);
  });
}

export function customProviderActiveCount(): number {
  return customProviderList().filter((p) => p.is_active !== false).length;
}

export function provStateClass(p: ProviderRow): string {
  if (p.is_active !== false && p.is_valid === true) return 'is-live';
  if (p.is_active === false) return 'is-paused';
  if (p.is_valid === false) return 'is-invalid';
  return 'is-untested';
}

export function oauthEnabled(p: OAuthProvider): boolean {
  return (p.connections || []).some((c) => c.active !== false);
}

export function providerProxyId(pr: ProviderRow): string | null {
  const v = pr.proxy_id;
  return v === null || v === undefined ? null : String(v);
}

export function proxyById(id: string | number): ProxyRow | null {
  return proxiesState.proxies.find((x) => x.id === String(id)) || null;
}

export function providerConnection(p: ProviderRow): { direct: boolean; label: string; title: string; relay?: boolean } {
  const pid = providerProxyId(p);
  if (pid === null) {
    return { direct: true, label: 'Direct', title: 'Requests exit from the gateway address' };
  }
  const px = proxyById(pid);
  if (!px) {
    return { direct: false, label: 'Relay #' + pid, title: 'Assigned route is missing from the egress ledger; traffic falls back to the direct route' };
  }
  const kind = kindName(px.kind).toLowerCase();
  const relay = isRelayKind(px.kind);
  return {
    direct: false,
    label: px.name || '',
    relay,
    title: (relay ? 'Relay · ' : 'Proxy · ') + kind + ' · ' + (px.url || ''),
  };
}

export function connChoice(p: ProviderRow): string {
  const pid = providerProxyId(p);
  if (pid === null || !proxyById(pid)) return 'direct';
  return pid;
}

export function connAvailableProxies(pr: ProviderRow): ProxyRow[] {
  const live = proxiesState.proxies.filter((x) => x.is_active !== false && (x as unknown as { is_valid?: boolean }).is_valid === true);
  const cur = providerProxyId(pr);
  if (cur !== null && !live.some((x) => x.id === cur)) {
    const c = proxyById(cur);
    if (c) live.push(c);
  }
  return live;
}

export function isRelayKind(kind?: string): boolean {
  return kind === 'vercel' || kind === 'cloudflare' || kind === 'deno';
}

export function kindName(kind?: string): string {
  switch (kind) {
    case 'cloudflare':
      return 'Cloudflare Workers';
    case 'vercel':
      return 'Vercel';
    case 'deno':
      return 'Deno Deploy';
    default:
      return 'Forward proxy';
  }
}
