<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { request } from '../../lib/api';
  import { showToast, copyText, modalFocus } from '../../lib/ui.svelte.ts';
  import { captureFocus, restoreFocus } from '../../lib/focus';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import { dash, proxiesState, loadProxies, loadProviders } from '../../lib/dash.svelte.ts';

  interface ProxyItem {
    id: string | number;
    name?: string;
    url?: string;
    kind?: string;
    is_active?: boolean;
    is_valid?: boolean | null;
    error_message?: string | null;
    exit_ip?: string | null;
    exit_country?: string | null;
    latency_ms?: number | null;
  }

  interface ProxyLoading {
    addProxy: boolean;
    deployRelay: boolean;
    registerRelay: boolean;
    relayCode: boolean;
    bulkAddProxy: boolean;
    testProxy: string | number | null;
    deleteProxy: string | number | null;
  }

  const loading = dash.loading as unknown as ProxyLoading;

  // ---- local UI state ------------------------------------------------------
  let proxiesLoading = $state(proxiesState.proxies.length === 0);
  let proxiesError = $state('');
  let fwRunning = $state(false);
  let edgeRunning = $state(false);
  let fwDone = $state(0);
  let edgeDone = $state(0);
  let fwPage = $state(1);
  let edgePage = $state(1);
  const perPage = 5;
  let openMenu = $state<'' | 'forward' | 'edge'>('');
  let addProxyTrigger: HTMLElement | null = null;
  let revealed = $state<Record<string, boolean>>({});
  let addProxyMode = $state<'single' | 'bulk'>('single');
  let relayMode = $state<'deploy' | 'existing'>('deploy');
  let bulkProxyText = $state('');
  let newProxy = $state({ name: '', url: '', kind: 'forward' });
  let relayForm = $state({ kind: 'vercel', project_name: '', token: '', relay_token: '', account_id: '', org_domain: '', name: '', url: '' });
  let deleteAllLoading = $state<'' | 'forward' | 'edge'>('');
  let deleteFailedLoading = $state<'' | 'forward' | 'edge'>('');

  const proxies = proxiesState.proxies as unknown as ProxyItem[];
  const relayCode = () => proxiesState.relayCode as { kind?: string; filename?: string; code?: string; hint?: string } | null;

  // ---- helpers ---------------------------------------------------------------
  const isRelayKind = (kind: string) => kind === 'vercel' || kind === 'cloudflare' || kind === 'deno';

  function kindName(kind?: string): string {
    switch (kind) {
      case 'cloudflare': return 'Cloudflare Workers';
      case 'vercel': return 'Vercel';
      case 'deno': return 'Deno Deploy';
      default: return 'Forward proxy';
    }
  }

  function proxyScheme(url?: string): string {
    const m = String(url || '').match(/^([a-z0-9+.-]+):\/\//i);
    return m ? m[1].toUpperCase() : 'HTTP';
  }

  function kindMark(p: ProxyItem): string {
    if (p.kind === 'cloudflare') return 'CF';
    if (p.kind === 'vercel') return 'V';
    if (p.kind === 'deno') return 'D';
    const scheme = proxyScheme(p.url);
    if (scheme === 'SOCKS5H') return 'S5H';
    if (scheme === 'SOCKS5') return 'S5';
    if (scheme === 'SOCKS4') return 'S4';
    return 'HTTP';
  }

  function relayPlaceholder(kind: string): string {
    switch (kind) {
      case 'cloudflare': return 'https://my-relay.<account>.workers.dev';
      case 'vercel': return 'https://my-relay.vercel.app';
      case 'deno': return 'https://my-relay.<org>.deno.net';
      default: return 'https://relay.example.com';
    }
  }

  function relayTokenHint(kind: string): string {
    switch (kind) {
      case 'cloudflare': return 'Requires the Workers Scripts: Edit permission on the account. The account id is the 32-character hex id from the dashboard URL.';
      case 'vercel': return 'Requires permission to create deployments. Personal or team tokens both work.';
      case 'deno': return 'Requires permission to deploy apps in the organization. The organization domain is the one shown in Deno Deploy.';
      default: return '';
    }
  }

  function proxyStatus(p: ProxyItem) {
    if (!p.is_active) {
      return { state: 'off', label: 'Inactive', hint: 'Providers on this route use direct egress' };
    }
    if (p.is_valid === true) {
      return { state: 'ok', label: 'Active', hint: 'Last health check responded' };
    }
    if (p.is_valid === false) {
      return { state: 'fail', label: 'Failed', hint: p.error_message || 'Last health check failed' };
    }
    return { state: 'never', label: 'Not tested', hint: 'No health check yet' };
  }

  function sortLiveFirst(list: ProxyItem[]): ProxyItem[] {
    return list
      .map((p, idx) => ({ p, idx }))
      .sort((a, b) => {
        const ka = proxyStatus(a.p).state === 'ok' ? 0 : 1;
        const kb = proxyStatus(b.p).state === 'ok' ? 0 : 1;
        return ka - kb || a.idx - b.idx;
      })
      .map((x) => x.p);
  }

  const forwardProxies = () => sortLiveFirst(proxies.filter((p) => !isRelayKind(p.kind || '')));
  const relayProxies = () => sortLiveFirst(proxies.filter((p) => isRelayKind(p.kind || '')));

  function paged(list: ProxyItem[], page: number) {
    const total = Math.max(1, Math.ceil(list.length / perPage));
    const cur = Math.min(page, total);
    const start = (cur - 1) * perPage;
    return { rows: list.slice(start, start + perPage), cur, total };
  }

  const forwardPaged = () => paged(forwardProxies(), fwPage);
  const relayPaged = () => paged(relayProxies(), edgePage);

  function nextForwardPage() { fwPage = Math.min(fwPage + 1, forwardPaged().total); }
  function prevForwardPage() { fwPage = Math.max(1, fwPage - 1); }
  function nextRelayPage() { edgePage = Math.min(edgePage + 1, relayPaged().total); }
  function prevRelayPage() { edgePage = Math.max(1, edgePage - 1); }

  const hasProxyAuth = (url?: string) => String(url || '').includes('@');

  function maskProxyUrl(url?: string): string {
    if (!url) return '';
    let u = String(url);
    if (!/^(https?|socks4|socks5h?):/i.test(u)) u = 'http://' + u;
    const scheme = u.match(/^([a-z0-9+.-]+:\/\/)/i);
    const rest = scheme ? u.slice(scheme[0].length) : u;
    const at = rest.lastIndexOf('@');
    if (at < 0) return u;
    const head = scheme ? scheme[0] : '';
    const user = rest.slice(0, at);
    const host = rest.slice(at + 1);
    const label = user.split(':')[0] || 'auth';
    return head + label + ':•••@' + host;
  }

  const hasHiddenProxyUrl = (p: ProxyItem) => maskProxyUrl(p.url) !== String(p.url || '');

  function toggleReveal(id: string | number) {
    revealed = { ...revealed, [id]: !revealed[id] };
  }

  function statusTone(p: ProxyItem): string {
    const st = proxyStatus(p).state;
    if (st === 'ok') return 'ui-status-ok';
    if (st === 'fail') return 'ui-status-danger';
    if (st === 'never') return 'ui-status-warn';
    return 'ui-status-idle';
  }

  function toggleMenu(kind: 'forward' | 'edge') {
    openMenu = openMenu === kind ? '' : kind;
  }

  function closeMenus() {
    openMenu = '';
  }

  function tabKeynav(evt: KeyboardEvent) {
    const tabs = Array.from((evt.currentTarget as HTMLElement).querySelectorAll('[role="tab"]')) as HTMLElement[];
    if (!tabs.length) return;
    const cur = tabs.indexOf(document.activeElement as HTMLElement);
    let next = cur;
    switch (evt.key) {
      case 'ArrowRight': next = (cur + 1) % tabs.length; break;
      case 'ArrowLeft': next = (cur - 1 + tabs.length) % tabs.length; break;
      case 'Home': next = 0; break;
      case 'End': next = tabs.length - 1; break;
      default: return;
    }
    evt.preventDefault();
    const target = tabs[next];
    target.focus();
    target.click();
  }

  function openAddProxy(kind = 'forward') {
    addProxyTrigger = captureFocus();
    const selected = kind === 'forward' || isRelayKind(kind) ? kind : 'forward';
    newProxy = { name: '', url: '', kind: selected };
    relayForm = {
      kind: isRelayKind(selected) ? selected : 'vercel',
      project_name: '', token: '', relay_token: '', account_id: '',
      org_domain: '', name: '', url: '',
    };
    relayMode = 'deploy';
    addProxyMode = 'single';
    bulkProxyText = '';
    proxiesState.relayShowToken = false;
    proxiesState.relayCode = null;
    proxiesState.showAddProxy = true;
  }

  function closeAddProxy() {
    if (!proxiesState.showAddProxy) return;
    proxiesState.showAddProxy = false;
    relayForm.token = '';
    relayForm.relay_token = '';
    proxiesState.relayShowToken = false;
    proxiesState.relayCode = null;
    restoreFocus(addProxyTrigger);
    addProxyTrigger = null;
  }

  function selectAddKind(kind: string) {
    newProxy.kind = kind;
    if (isRelayKind(kind)) relayForm.kind = kind;
    proxiesState.relayCode = null;
  }

  function parseForward(raw: string): { ok: boolean; error?: string; protocol?: string; host?: string; port?: string; auth?: boolean; authLabel?: string; assumed?: boolean } {
    const s = String(raw || '').trim();
    const fail = (error: string) => ({ ok: false, error });
    if (!s) return fail('');
    let m = s.match(/^(https?|socks4|socks5h?):\/\/(?:([^:@/\s]+):([^@/\s]+)@)?([^:/\s]+):(\d{1,5})\/?$/i);
    if (m) return forwardModel(m[1], m[4], m[5], m[2], m[3], false);
    m = s.match(/^(https?|socks4|socks5h?):([^:\s]+):(\d{1,5})(?::([^:\s]+):([^:\s]+))?$/i);
    if (m) return forwardModel(m[1], m[2], m[3], m[4], m[5], false);
    m = s.match(/^([^:\s]+):(\d{1,5})$/);
    if (m) return forwardModel('http', m[1], m[2], null, null, true);
    return fail('Use protocol:ip:port or protocol:ip:port:user:pass. Allowed protocols: http, https, socks4, socks5, socks5h.');
  }

  function forwardModel(proto: string, host: string, port: string, user: string | null | undefined, pass: string | null | undefined, assumed: boolean) {
    const portNum = Number(port);
    if (!(portNum >= 1 && portNum <= 65535)) {
      return { ok: false, error: 'Port must be between 1 and 65535.' };
    }
    const scheme = proto.toUpperCase();
    return {
      ok: true,
      protocol: scheme,
      host,
      port: String(portNum),
      auth: !!(user && pass),
      authLabel: user ? user + ':•••' : 'none',
      assumed,
    };
  }

  const forwardPreview = () => parseForward(newProxy.url);

  function bulkEntries(): { name?: string; url: string; kind?: string }[] {
    return String(bulkProxyText || '')
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line && !line.startsWith('#'))
      .map((line) => {
        const parts = line.split('|').map((s) => s.trim());
        if (parts.length >= 2) {
          return { name: parts[0], url: parts[1], kind: parts[2] || 'forward' };
        }
        return { url: line };
      });
  }

  const bulkCount = () => bulkEntries().length;

  function bulkAddLabel(): string {
    const n = bulkCount();
    return n === 1 ? 'Add 1 proxy' : 'Add ' + n + ' proxies';
  }

  function addProxyReady(): boolean {
    if (isRelayKind(newProxy.kind)) {
      return relayMode === 'existing' ? !!relayForm.url.trim() : relayReady();
    }
    if (addProxyMode === 'bulk') return bulkCount() > 0;
    return forwardPreview().ok;
  }

  // ---- loaders --------------------------------------------------------------
  async function localLoadProxies() {
    proxiesLoading = true;
    proxiesError = '';
    try {
      const d = (await request('/api/proxies')) as { data?: unknown };
      proxies.splice(0, proxies.length, ...(Array.isArray(d.data) ? (d.data as ProxyItem[]) : []));
      revealed = {};
    } catch (e) {
      console.error('Failed to load proxies:', e);
      proxiesError = 'Failed to load proxies: ' + (e as Error).message;
    } finally {
      proxiesLoading = false;
    }
  }

  async function reloadProxies() {
    await loadProxies();
    await loadProviders();
  }

  // ---- mutations --------------------------------------------------------------
  async function addProxy() {
    if (addProxyMode === 'bulk' && !isRelayKind(newProxy.kind)) {
      return saveBulkAddProxy();
    }
    const raw = newProxy.url.trim();
    const parsed = parseForward(raw);
    if (!parsed.ok) {
      showToast(parsed.error || 'Enter a proxy address', 'error');
      return;
    }
    loading.addProxy = true;
    try {
      await request('/api/proxies', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: newProxy.name.trim(), url: raw, kind: 'forward' }),
      });
      closeAddProxy();
      showToast('Proxy added', 'success');
      await reloadProxies();
    } catch (e) {
      showToast('Failed to add proxy: ' + (e as Error).message, 'error');
    } finally {
      loading.addProxy = false;
    }
  }

  async function saveBulkAddProxy() {
    const entries = bulkEntries();
    if (!entries.length) { showToast('Paste at least one address', 'error'); return; }
    loading.bulkAddProxy = true;
    try {
      const d = await request('/api/proxies/bulk', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ proxies: entries }),
      }) as { created_count?: number; failed_count?: number; failed?: { error?: string; name?: string }[] };
      const created = d.created_count || 0;
      const firstErr = (d.failed && d.failed[0] && (d.failed[0].error || d.failed[0].name)) || '';
      showToast(
        created + (created === 1 ? ' proxy added' : ' proxies added') + (d.failed_count ? ', ' + d.failed_count + ' failed' + (firstErr ? ': ' + firstErr : '') : ''),
        d.failed_count ? 'error' : 'success',
      );
      if (!d.failed_count) {
        bulkProxyText = '';
        closeAddProxy();
      }
      await reloadProxies();
    } catch (e) {
      showToast('Failed bulk add: ' + (e as Error).message, 'error');
    } finally {
      loading.bulkAddProxy = false;
    }
  }

  function relayFieldError(): string | null {
    const f = relayForm;
    if (f.kind === 'cloudflare') {
      if (!f.account_id.trim()) return 'Cloudflare account id is required';
      if (!/^[0-9a-f]{32}$/i.test(f.account_id.trim())) {
        return 'Cloudflare account id must be 32 hex characters';
      }
    }
    if (f.kind === 'deno') {
      if (!f.org_domain.trim()) return 'Deno organization domain is required';
      if (!/^[a-z0-9.-]+$/i.test(f.org_domain.trim()) || !f.org_domain.includes('.')) {
        return 'Use a plain organization domain, for example myorg.deno.net';
      }
    }
    if (!f.token.trim()) return 'API token is required';
    if (!f.relay_token.trim()) return 'Relay shared token is required';
    return null;
  }

  const relayReady = () => !relayFieldError();

  async function deployRelay() {
    const err = relayFieldError();
    if (err) { showToast(err, 'error'); return; }
    const f = relayForm;
    loading.deployRelay = true;
    try {
      const d = await request('/api/proxies/deploy', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          kind: f.kind,
          project_name: f.project_name.trim() || null,
          token: f.token.trim(),
          account_id: f.kind === 'cloudflare' ? f.account_id.trim() : null,
          relay_token: f.relay_token.trim(),
          org_domain: f.kind === 'deno' ? f.org_domain.trim() : null,
        }),
      }) as { url?: string; name?: string };
      relayForm = { kind: f.kind, project_name: '', token: '', relay_token: '', account_id: '', org_domain: '', name: '', url: '' };
      closeAddProxy();
      showToast('Relay deployed: ' + (d.url || d.name || 'ok'), 'success', 6000);
      await reloadProxies();
    } catch (e) {
      showToast('Deploy failed: ' + (e as Error).message, 'error', 8000);
    } finally {
      loading.deployRelay = false;
    }
  }

  async function registerRelay() {
    const f = relayForm;
    let url = f.url.trim();
    if (!url) { showToast('Relay URL is required', 'error'); return; }
    if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(url)) url = 'https://' + url;
    if (!/^https:\/\//i.test(url)) {
      showToast('Relay URL must start with https://', 'error');
      return;
    }
    if (!f.relay_token.trim()) {
      showToast('Relay shared token is required', 'error');
      return;
    }
    let name = f.name.trim();
    if (!name) {
      try { name = new URL(url).hostname; } catch { name = kindName(f.kind) + ' relay'; }
    }
    loading.registerRelay = true;
    try {
      await request('/api/proxies', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name, url, kind: f.kind, relay_token: f.relay_token.trim() }),
      });
      relayForm = { kind: f.kind, project_name: '', token: '', relay_token: '', account_id: '', org_domain: '', name: '', url: '' };
      closeAddProxy();
      showToast('Relay added', 'success');
      await reloadProxies();
    } catch (e) {
      showToast('Failed to add relay: ' + (e as Error).message, 'error');
    } finally {
      loading.registerRelay = false;
    }
  }

  async function copyRelayCode(kind?: string) {
    const target = kind || newProxy.kind;
    loading.relayCode = true;
    try {
      const d = await request('/api/proxies/relay-code?kind=' + encodeURIComponent(target)) as { kind?: string; filename?: string; hint?: string; code?: string };
      proxiesState.relayCode = { kind: d.kind, filename: d.filename, hint: d.hint, code: d.code };
      await copyRelayText();
    } catch (e) {
      showToast('Could not fetch relay source: ' + (e as Error).message, 'error');
    } finally {
      loading.relayCode = false;
    }
  }

  async function copyRelayText() {
    const rc = relayCode();
    if (!rc || !rc.code) return;
    copyText(rc.code, 'Relay source (' + (rc.filename || 'index.js') + ')');
  }

  async function testProxy(id: string | number) {
    loading.testProxy = id;
    try {
      const d = await request(`/api/proxies/${id}/test`, { method: 'POST' }) as { valid?: boolean; exit_ip?: string | null; exit_country?: string | null; latency_ms?: number; message?: string };
      if (d.valid) {
        showToast('Proxy OK, exit ' + (d.exit_ip || '?') + ' (' + (d.exit_country || '??') + ', ' + d.latency_ms + 'ms)', 'success');
      } else {
        showToast('Proxy failed: ' + (d.message || ''), 'error', 6000);
      }
      await reloadProxies();
    } catch (e) {
      showToast('Test failed: ' + (e as Error).message, 'error');
    } finally {
      loading.testProxy = null;
    }
  }

  async function deleteProxy(id: string | number) {
    const row = proxies.find((p) => p.id === id);
    const label = (row && row.name) || 'this proxy';
    const ok = await showConfirm('Delete proxy', 'Delete "' + label + '"? Providers assigned to this route fall back to direct egress.');
    if (!ok) return;
    loading.deleteProxy = id;
    try {
      await request(`/api/proxies/${id}`, { method: 'DELETE' });
      showToast('Proxy deleted', 'success');
      await reloadProxies();
    } catch (e) {
      showToast('Failed to delete: ' + (e as Error).message, 'error');
    } finally {
      loading.deleteProxy = null;
    }
  }

  async function deleteAllProxies(kind: string) {
    const isFw = kind === 'forward';
    const list = isFw ? forwardProxies() : relayProxies();
    if (!list.length) return;
    const label = isFw ? 'forward' : 'edge';
    const ok = await showConfirm('Delete all ' + label + ' proxies',
      'Delete all ' + list.length + ' ' + label + ' proxies? Providers assigned to this route fall back to direct egress. This action cannot be undone.',
      'Delete all');
    if (!ok) return;
    deleteAllLoading = kind as 'forward' | 'edge';
    try {
      const d = await request('/api/proxies/bulk_delete', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids: list.map((p) => p.id) }),
      }) as { deleted?: number };
      showToast((d.deleted || 0) + ' ' + label + ((d.deleted || 0) === 1 ? ' proxy' : ' proxies') + ' deleted', 'success');
      await reloadProxies();
    } catch (e) {
      showToast('Failed to delete: ' + (e as Error).message, 'error');
    } finally {
      deleteAllLoading = '';
    }
  }

  function failedProxies(kind: string): ProxyItem[] {
    const base = kind === 'forward' ? forwardProxies() : relayProxies();
    return base.filter((p) => p.is_valid === false);
  }

  const forwardFailedCount = () => failedProxies('forward').length;
  const relayFailedCount = () => failedProxies('edge').length;

  async function deleteFailedProxies(kind: string) {
    const isFw = kind === 'forward';
    const list = failedProxies(kind);
    if (!list.length) return;
    const label = isFw ? 'forward' : 'edge';
    const ok = await showConfirm('Delete failed ' + label + ' proxies',
      'Delete ' + list.length + ' failed ' + label + (list.length === 1 ? ' proxy' : ' proxies') + '? Providers assigned to this route fall back to direct egress. This action cannot be undone.',
      'Delete failed');
    if (!ok) return;
    deleteFailedLoading = kind as 'forward' | 'edge';
    try {
      const d = await request('/api/proxies/bulk_delete', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids: list.map((p) => p.id) }),
      }) as { deleted?: number };
      showToast((d.deleted || 0) + ' failed ' + label + ((d.deleted || 0) === 1 ? ' proxy' : ' proxies') + ' deleted', 'success');
      await reloadProxies();
    } catch (e) {
      showToast('Failed to delete: ' + (e as Error).message, 'error');
    } finally {
      deleteFailedLoading = '';
    }
  }

  function fwProgress(): string {
    const total = forwardProxies().length || 1;
    return fwDone + '/' + total;
  }

  function edgeProgress(): string {
    const total = relayProxies().length || 1;
    return edgeDone + '/' + total;
  }

  const launchForwardTest = () => testFamily('forward');
  const launchEdgeTest = () => testFamily('edge');

  async function testFamily(kind: string) {
    const isFw = kind === 'forward';
    const list = isFw ? forwardProxies() : relayProxies();
    const ids = list.map((p) => p.id);
    if (ids.length === 0) return;
    if (isFw ? fwRunning : edgeRunning) return;
    if (isFw) fwRunning = true; else edgeRunning = true;
    if (isFw) fwDone = 0; else edgeDone = 0;
    let ok = 0;
    try {
      await Promise.all(ids.map((id) => (async () => {
        type ProxyTest = { valid?: boolean; message?: string; exit_ip?: string | null; exit_country?: string | null; latency_ms?: number | null };
        let d: ProxyTest | null = null;
        try {
          d = await request(`/api/proxies/${id}/test`, { method: 'POST' }) as ProxyTest;
        } catch { /* ignore */ }
        const p = proxies.find((x) => x.id === id);
        if (p && d) {
          p.is_valid = !!d.valid;
          p.error_message = d.message || null;
          p.exit_ip = d.exit_ip || null;
          p.exit_country = d.exit_country || null;
          p.latency_ms = d.latency_ms != null ? d.latency_ms : null;
          if (d.valid) ok++;
        }
        if (isFw) fwDone++; else edgeDone++;
      })()));
      showToast(ok + '/' + ids.length + ' proxies working', ok > 0 ? 'success' : 'error');
    } finally {
      if (isFw) fwRunning = false; else edgeRunning = false;
      if (isFw) fwDone = 0; else edgeDone = 0;
    }
  }

  function proxiesOkCount(): number {
    return proxies.filter((p) => proxyStatus(p).state === 'ok').length;
  }

  function runMenuAction(kind: 'deleteAll' | 'deleteFailed', which: 'forward' | 'edge') {
    openMenu = '';
    if (kind === 'deleteAll') deleteAllProxies(which);
    else deleteFailedProxies(which);
  }

  // ---- global handlers ----------------------------------------------------------
  function onDocPointerDown(e: PointerEvent) {
    const t = e.target as Node | null;
    if (!t || !(t instanceof Node)) { openMenu = ''; return; }
    if (openMenu) {
      const wrap = document.querySelector('.prox-menu');
      if (!wrap || !wrap.contains(t)) openMenu = '';
    }
  }

  function onDocKeydown(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    if (proxiesState.showAddProxy) closeAddProxy();
    else closeMenus();
  }

  onMount(() => {
    localLoadProxies();
    document.addEventListener('pointerdown', onDocPointerDown);
    document.addEventListener('keydown', onDocKeydown);
  });

  onDestroy(() => {
    document.removeEventListener('pointerdown', onDocPointerDown);
    document.removeEventListener('keydown', onDocKeydown);
  });
</script>

<div class="ui-page">
  <header class="ui-page-head prox-page-head">
    <div>
      <span class="page-head-kicker">Gateway / Proxy</span>
      <h1 class="ui-page-title">Proxy routes</h1>
      <p class="ui-page-sub">Outbound routes and their health.</p>
    </div>
    <div class="ui-page-actions prox-page-actions">
      <div class="ui-summary" aria-label="Proxy summary">
        <span><b>{proxies.length}</b> configured</span>
        <span><b>{proxiesOkCount()}</b> healthy</span>
      </div>
      <button type="button" class="ui-btn ui-btn-primary" onclick={() => openAddProxy()}>
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>
        Add proxy
      </button>
    </div>
  </header>

  {#if proxiesError}
    <div class="inline-error" role="alert">
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v4m0 4h.01"/></svg>
      <span class="inline-error-text">{proxiesError}</span>
      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => localLoadProxies()}>Try again</button>
    </div>
  {/if}

  {#if proxiesLoading}
    <div class="ui-panel prox-skel-panel" aria-busy="true">
      <div class="ui-panel-body prox-skeleton">
        {#each Array(5) as _row, i (i)}
          <div class="prox-skel-row">
            <span class="skeleton skeleton-circle"></span>
            <div class="prox-skel-main">
              <span class="skeleton skeleton-line"></span>
              <span class="skeleton skeleton-line-sm"></span>
            </div>
            <span class="skeleton skeleton-line-sm prox-skel-meta"></span>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  {#if !proxiesLoading && proxies.length === 0}
    <div class="ui-panel">
      <div class="state-empty">
        <span class="state-empty-icon" aria-hidden="true">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="19" r="3"/><path d="M9 19h8.5a3.5 3.5 0 0 0 0-7h-11a3.5 3.5 0 0 1 0-7H15"/><circle cx="18" cy="5" r="3"/></svg>
        </span>
        <p class="state-empty-title">No proxies yet</p>
        <p class="state-empty-text">Forward proxies and relays send upstream traffic out through fixed addresses.</p>
        <button type="button" class="ui-btn ui-btn-primary ui-btn-sm" onclick={() => openAddProxy()}>Add proxy</button>
      </div>
    </div>
  {/if}

  {#if !proxiesLoading && proxies.length > 0}
    <div class="prox-stack">
      <section class="ui-panel prox-section" aria-labelledby="prox-forward-title">
        <div class="ui-panel-head prox-panel-head">
          <div>
            <h2 id="prox-forward-title" class="ui-panel-title">Forward proxies</h2>
            <p class="ui-panel-sub">Forwards requests through upstream proxies.</p>
          </div>
          <span class="ui-badge ui-badge-neutral ui-num">{forwardProxies().length}</span>
        </div>
        <div class="ui-toolbar prox-bulkbar">
          <span class="ui-toolbar-title">Bulk</span>
          <span class="ui-toolbar-spacer"></span>
          <div class="ui-toolbar-group">
            <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => launchForwardTest()}
                    disabled={fwRunning || forwardProxies().length === 0} title="Run a health check on every forward proxy">
              {#if fwRunning}<span class="ui-spinner"></span>{/if}
              {#if !fwRunning}<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8.5 12.5 2.5 2.5 4.5-6"/></svg>{/if}
              <span>{fwRunning ? 'Testing ' + fwProgress() : 'Test all'}</span>
            </button>
          </div>
          <span class="ui-toolbar-rule" aria-hidden="true"></span>
          <div class="ui-toolbar-group">
            <div class="ui-menu-wrap prox-menu">
              <button type="button" class="ui-icon-btn" onclick={() => toggleMenu('forward')}
                      aria-expanded={openMenu === 'forward'} aria-haspopup="true"
                      aria-label="More forward proxy actions" title="More actions">
                <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="12" cy="19" r="1.6"/></svg>
              </button>
              {#if openMenu === 'forward'}
                <div class="ui-menu" role="menu">
                  <button type="button" role="menuitem" class="is-danger"
                          onclick={() => runMenuAction('deleteAll', 'forward')}
                          disabled={deleteAllLoading === 'forward' || forwardProxies().length === 0}>Delete all</button>
                  <hr>
                  <button type="button" role="menuitem" class="is-danger"
                          onclick={() => runMenuAction('deleteFailed', 'forward')}
                          disabled={deleteFailedLoading === 'forward' || forwardFailedCount() === 0}>Delete failed</button>
                </div>
              {/if}
            </div>
          </div>
        </div>
        {#if forwardProxies().length > 0}
          <div class="ui-table-wrap prox-table-wrap">
            <table class="ui-table ui-table-compact prox-table">
              <thead>
                <tr>
                  <th>Proxy</th>
                  <th>Status</th>
                  <th class="is-num">Latency</th>
                  <th class="is-num prox-col-acts">Actions</th>
                </tr>
              </thead>
              <tbody>
                {#each forwardPaged().rows as p (p.id)}
                  <tr class:prox-row-fail={proxyStatus(p).state === 'fail'}>
                    <td>
                      <div class="prox-id">
                        <span class="ui-badge ui-badge-neutral prox-kind" title={kindName(p.kind)}>{kindMark(p)}</span>
                        <div class="prox-id-main">
                          <span class="prox-name" title={p.name}>{p.name}</span>
                          <span class="prox-id-row">
                            <span class="prox-url" title={revealed[p.id] ? p.url : maskProxyUrl(p.url)}>{revealed[p.id] ? p.url : maskProxyUrl(p.url)}</span>
                            {#if hasProxyAuth(p.url)}<span class="ui-badge ui-badge-neutral">Auth</span>{/if}
                            {#if hasHiddenProxyUrl(p)}
                              <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleReveal(p.id)}
                                      aria-pressed={revealed[p.id]} aria-label={revealed[p.id] ? 'Hide URL' : 'Show URL'}
                                      title={revealed[p.id] ? 'Hide URL' : 'Show URL'}>
                                {#if !revealed[p.id]}
                                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/></svg>
                                {:else}
                                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9.88 9.88a3 3 0 1 0 4.24 4.24"/><path d="M10.73 5.08A10.43 10.43 0 0 1 12 5c6.5 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68"/><path d="M6.61 6.61A13.526 13.526 0 0 0 2 12s3.5 7 10 7a9.74 9.74 0 0 0 5.39-1.61"/><line x1="2" y1="2" x2="22" y2="22"/></svg>
                                {/if}
                              </button>
                            {/if}
                          </span>
                        </div>
                      </div>
                    </td>
                    <td data-label="Status">
                      <span class="ui-status {statusTone(p)}" title={proxyStatus(p).hint}>{proxyStatus(p).label}</span>
                    </td>
                    <td class="is-num" data-label="Latency">
                      <span class="prox-latency">{p.latency_ms != null ? Math.round(p.latency_ms) + ' ms' : '-'}</span>
                    </td>
                    <td class="prox-col-acts" data-label="Actions">
                      <div class="prox-actions">
                        <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => testProxy(p.id)} disabled={loading.testProxy === p.id} title="Run a health check">
                          {#if loading.testProxy === p.id}<span class="ui-spinner"></span>{/if}
                          {#if loading.testProxy !== p.id}<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8.5 12.5 2.5 2.5 4.5-6"/></svg>{/if}
                          <span>Test</span>
                        </button>
                        <button type="button" class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-danger" onclick={() => deleteProxy(p.id)} disabled={loading.deleteProxy === p.id} aria-label="Delete this proxy" title="Delete this proxy">
                          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><path d="M19 6 17.2 19a2 2 0 0 1-2 1.8H8.8a2 2 0 0 1-2-1.8L5 6"/><path d="M10 11v6M14 11v6"/></svg>
                        </button>
                      </div>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
        {#if forwardProxies().length === 0}
          <div class="state-empty prox-empty">
            <p class="state-empty-title">No forward proxies yet</p>
            <p class="state-empty-text">Add one with the button above.</p>
          </div>
        {/if}
        {#if forwardPaged().total > 1}
          <div class="ui-toolbar prox-pager">
            <span class="ui-toolbar-title">Page {forwardPaged().cur} / {forwardPaged().total}</span>
            <span class="ui-toolbar-spacer"></span>
            <div class="ui-toolbar-group">
              <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => prevForwardPage()} disabled={forwardPaged().cur <= 1}>Previous</button>
              <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => nextForwardPage()} disabled={forwardPaged().cur >= forwardPaged().total}>Next</button>
            </div>
          </div>
        {/if}
      </section>

      <section class="ui-panel prox-section" aria-labelledby="prox-edge-title">
        <div class="ui-panel-head prox-panel-head">
          <div>
            <h2 id="prox-edge-title" class="ui-panel-title">Edge proxies</h2>
            <p class="ui-panel-sub">Registered Rap Router edge relays.</p>
          </div>
          <span class="ui-badge ui-badge-neutral ui-num">{relayProxies().length}</span>
        </div>
        <div class="ui-toolbar prox-bulkbar">
          <span class="ui-toolbar-title">Bulk</span>
          <span class="ui-toolbar-spacer"></span>
          <div class="ui-toolbar-group">
            <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => launchEdgeTest()}
                    disabled={edgeRunning || relayProxies().length === 0} title="Run a health check on every edge proxy">
              {#if edgeRunning}<span class="ui-spinner"></span>{/if}
              {#if !edgeRunning}<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8.5 12.5 2.5 2.5 4.5-6"/></svg>{/if}
              <span>{edgeRunning ? 'Testing ' + edgeProgress() : 'Test all'}</span>
            </button>
          </div>
          <span class="ui-toolbar-rule" aria-hidden="true"></span>
          <div class="ui-toolbar-group">
            <div class="ui-menu-wrap prox-menu">
              <button type="button" class="ui-icon-btn" onclick={() => toggleMenu('edge')}
                      aria-expanded={openMenu === 'edge'} aria-haspopup="true"
                      aria-label="More edge proxy actions" title="More actions">
                <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="12" cy="19" r="1.6"/></svg>
              </button>
              {#if openMenu === 'edge'}
                <div class="ui-menu" role="menu">
                  <button type="button" role="menuitem" class="is-danger"
                          onclick={() => runMenuAction('deleteAll', 'edge')}
                          disabled={deleteAllLoading === 'edge' || relayProxies().length === 0}>Delete all</button>
                  <hr>
                  <button type="button" role="menuitem" class="is-danger"
                          onclick={() => runMenuAction('deleteFailed', 'edge')}
                          disabled={deleteFailedLoading === 'edge' || relayFailedCount() === 0}>Delete failed</button>
                </div>
              {/if}
            </div>
          </div>
        </div>
        {#if relayProxies().length > 0}
          <div class="ui-table-wrap prox-table-wrap">
            <table class="ui-table ui-table-compact prox-table">
              <thead>
                <tr>
                  <th>Proxy</th>
                  <th>Status</th>
                  <th class="is-num">Latency</th>
                  <th class="is-num prox-col-acts">Actions</th>
                </tr>
              </thead>
              <tbody>
                {#each relayPaged().rows as p (p.id)}
                  <tr class:prox-row-fail={proxyStatus(p).state === 'fail'}>
                    <td>
                      <div class="prox-id">
                        <span class="ui-badge ui-badge-neutral prox-kind" title={kindName(p.kind)}>{kindMark(p)}</span>
                        <div class="prox-id-main">
                          <span class="prox-name" title={p.name}>{p.name}</span>
                          <span class="prox-id-row">
                            <span class="prox-url" title={revealed[p.id] ? p.url : maskProxyUrl(p.url)}>{revealed[p.id] ? p.url : maskProxyUrl(p.url)}</span>
                            {#if hasProxyAuth(p.url)}<span class="ui-badge ui-badge-neutral">Auth</span>{/if}
                            {#if hasHiddenProxyUrl(p)}
                              <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => toggleReveal(p.id)}
                                      aria-pressed={revealed[p.id]} aria-label={revealed[p.id] ? 'Hide URL' : 'Show URL'}
                                      title={revealed[p.id] ? 'Hide URL' : 'Show URL'}>
                                {#if !revealed[p.id]}
                                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/></svg>
                                {:else}
                                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9.88 9.88a3 3 0 1 0 4.24 4.24"/><path d="M10.73 5.08A10.43 10.43 0 0 1 12 5c6.5 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68"/><path d="M6.61 6.61A13.526 13.526 0 0 0 2 12s3.5 7 10 7a9.74 9.74 0 0 0 5.39-1.61"/><line x1="2" y1="2" x2="22" y2="22"/></svg>
                                {/if}
                              </button>
                            {/if}
                          </span>
                        </div>
                      </div>
                    </td>
                    <td data-label="Status">
                      <span class="ui-status {statusTone(p)}" title={proxyStatus(p).hint}>{proxyStatus(p).label}</span>
                    </td>
                    <td class="is-num" data-label="Latency">
                      <span class="prox-latency">{p.latency_ms != null ? Math.round(p.latency_ms) + ' ms' : '-'}</span>
                    </td>
                    <td class="prox-col-acts" data-label="Actions">
                      <div class="prox-actions">
                        <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => testProxy(p.id)} disabled={loading.testProxy === p.id} title="Run a health check">
                          {#if loading.testProxy === p.id}<span class="ui-spinner"></span>{/if}
                          {#if loading.testProxy !== p.id}<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8.5 12.5 2.5 2.5 4.5-6"/></svg>{/if}
                          <span>Test</span>
                        </button>
                        <button type="button" class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-danger" onclick={() => deleteProxy(p.id)} disabled={loading.deleteProxy === p.id} aria-label="Delete this proxy" title="Delete this proxy">
                          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><path d="M19 6 17.2 19a2 2 0 0 1-2 1.8H8.8a2 2 0 0 1-2-1.8L5 6"/><path d="M10 11v6M14 11v6"/></svg>
                        </button>
                      </div>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
        {#if relayProxies().length === 0}
          <div class="state-empty prox-empty">
            <p class="state-empty-title">No edge proxies yet</p>
            <p class="state-empty-text">Deploy one, or paste a relay URL.</p>
          </div>
        {/if}
        {#if relayPaged().total > 1}
          <div class="ui-toolbar prox-pager">
            <span class="ui-toolbar-title">Page {relayPaged().cur} / {relayPaged().total}</span>
            <span class="ui-toolbar-spacer"></span>
            <div class="ui-toolbar-group">
              <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => prevRelayPage()} disabled={relayPaged().cur <= 1}>Previous</button>
              <button type="button" class="ui-btn ui-btn-secondary ui-btn-sm" onclick={() => nextRelayPage()} disabled={relayPaged().cur >= relayPaged().total}>Next</button>
            </div>
          </div>
        {/if}
      </section>
    </div>
  {/if}
</div>

{#if proxiesState.showAddProxy}
  <div class="ui-scrim" role="presentation" tabindex="-1" use:modalFocus={() => proxiesState.showAddProxy}
       onclick={(e) => { if (e.target === e.currentTarget) closeAddProxy(); }}
       onkeydown={(e) => { if (e.key === 'Escape') closeAddProxy(); }}>
    <div class="ui-modal ui-modal-lg" role="dialog" aria-modal="true" aria-labelledby="addEgressTitle">
      <header class="ui-modal-head">
        <div class="prox-modal-title-wrap">
          <span class="page-head-kicker">New egress route</span>
          <h2 class="ui-modal-title" id="addEgressTitle">Add proxy or relay</h2>
          <p class="ui-page-sub">Choose where traffic exits. Routes can be tested after saving.</p>
        </div>
        <button type="button" class="ui-icon-btn" onclick={() => closeAddProxy()} aria-label="Close dialog" title="Close">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg>
        </button>
      </header>
      <div class="ui-modal-body">
        <div class="prox-tile-grid" role="radiogroup" aria-label="Egress type">
          <button type="button" class="ui-card prox-tile" role="radio"
                  aria-checked={newProxy.kind === 'forward'}
                  onclick={() => selectAddKind('forward')}>
            <span class="ui-badge">HTTP</span>
            <span class="prox-tile-copy">
              <span class="prox-tile-name">Forward proxy</span>
              <span class="prox-tile-desc">HTTP or SOCKS5 socket, with optional username and password.</span>
            </span>
          </button>
          <button type="button" class="ui-card prox-tile" role="radio"
                  aria-checked={newProxy.kind === 'cloudflare'}
                  onclick={() => selectAddKind('cloudflare')}>
            <span class="ui-badge prox-tile-mark">CF</span>
            <span class="prox-tile-copy">
              <span class="prox-tile-name">Cloudflare Workers</span>
              <span class="prox-tile-desc">Deploy a worker, or register a workers.dev URL you already run.</span>
            </span>
          </button>
          <button type="button" class="ui-card prox-tile" role="radio"
                  aria-checked={newProxy.kind === 'vercel'}
                  onclick={() => selectAddKind('vercel')}>
            <span class="ui-badge prox-tile-mark">V</span>
            <span class="prox-tile-copy">
              <span class="prox-tile-name">Vercel</span>
              <span class="prox-tile-desc">Deploy an edge function, or register a Vercel project URL.</span>
            </span>
          </button>
          <button type="button" class="ui-card prox-tile" role="radio"
                  aria-checked={newProxy.kind === 'deno'}
                  onclick={() => selectAddKind('deno')}>
            <span class="ui-badge prox-tile-mark">D</span>
            <span class="prox-tile-copy">
              <span class="prox-tile-name">Deno Deploy</span>
              <span class="prox-tile-desc">Deploy a Deno app on your organization domain, or register one.</span>
            </span>
          </button>
        </div>

        {#if newProxy.kind === 'forward'}
          <form class="prox-form" onsubmit={(e) => { e.preventDefault(); addProxy(); }}>
            <div class="ui-tabs" role="tablist" tabindex="0" aria-label="Forward proxy entry mode" onkeydown={tabKeynav}>
              <button id="fwdTabSingle" type="button" role="tab" aria-controls="fwdPanelSingle"
                      aria-selected={addProxyMode === 'single'} tabindex={addProxyMode === 'single' ? 0 : -1}
                      onclick={() => (addProxyMode = 'single')}>Single address</button>
              <button id="fwdTabBulk" type="button" role="tab" aria-controls="fwdPanelBulk"
                      aria-selected={addProxyMode === 'bulk'} tabindex={addProxyMode === 'bulk' ? 0 : -1}
                      onclick={() => (addProxyMode = 'bulk')}>Paste list</button>
            </div>
            {#if addProxyMode === 'single'}
              <div id="fwdPanelSingle" role="tabpanel" aria-labelledby="fwdTabSingle">
                <div class="prox-cols prox-cols-1">
                  <div class="ui-field">
                    <label for="addProxyUrl">Proxy address</label>
                    <input id="addProxyUrl" bind:value={newProxy.url} type="text" class="ui-input ui-mono"
                           autocomplete="off" spellcheck="false" placeholder="socks5:203.0.113.7:1080:user:pass"
                           aria-describedby="addProxyUrlHint addProxyParse">
                    <p class="ui-help" id="addProxyUrlHint">
                      <code>protocol:ip:port</code> or <code>protocol:ip:port:user:pass</code>. Protocols: http, https, socks4, socks5, socks5h.
                    </p>
                    {#if newProxy.url.trim() && forwardPreview().ok}
                      <div class="prox-parse" id="addProxyParse">
                        <span class="ui-badge"><span>Protocol</span><span>{forwardPreview().protocol}</span></span>
                        <span class="ui-badge"><span>Host</span><span>{forwardPreview().host}</span></span>
                        <span class="ui-badge"><span>Port</span><span>{forwardPreview().port}</span></span>
                        {#if forwardPreview().auth}<span class="ui-badge"><span>Auth</span><span>{forwardPreview().authLabel}</span></span>{/if}
                        {#if forwardPreview().assumed}<span class="ui-badge ui-badge-warn">HTTP assumed</span>{/if}
                      </div>
                    {/if}
                    {#if newProxy.url.trim() && !forwardPreview().ok}
                      <p class="ui-error">{forwardPreview().error}</p>
                    {/if}
                  </div>
                  <div class="ui-field">
                    <label for="addProxyName">Label <span class="prox-field-note">optional</span></label>
                    <input id="addProxyName" bind:value={newProxy.name} type="text" class="ui-input"
                           placeholder="Derived from address" autocomplete="off">
                    <p class="ui-help">Shown on this board and in routing logs.</p>
                  </div>
                </div>
              </div>
            {/if}
            {#if addProxyMode === 'bulk'}
              <div id="fwdPanelBulk" role="tabpanel" aria-labelledby="fwdTabBulk">
                <div class="prox-colstack prox-colstack-sm">
                  <div class="ui-field">
                    <label for="addProxyBulk">Proxy list</label>
                    <textarea id="addProxyBulk" bind:value={bulkProxyText} rows="7" class="ui-textarea ui-mono"
                              placeholder="http:203.0.113.7:8080&#10;socks5:198.51.100.4:1080:alice:s3cret&#10;sg-edge|socks5:198.51.100.9:1080&#10;# lines starting with # are ignored"></textarea>
                    <p class="ui-help">One per line. Add a label with <code>name|address</code>. Duplicate labels are rejected line by line; the rest is still imported.</p>
                  </div>
                  {#if bulkCount() > 0}
                    <p class="ui-help"><span class="ui-num">{bulkCount()}</span> <span>addresses ready</span></p>
                  {/if}
                </div>
              </div>
            {/if}
            <div class="prox-form-foot prox-form-foot-end">
              <button type="button" class="ui-btn ui-btn-ghost" onclick={() => closeAddProxy()}>Cancel</button>
              <button type="submit" class="ui-btn ui-btn-primary" disabled={loading.addProxy || loading.bulkAddProxy || !addProxyReady()}>
                {#if loading.addProxy || loading.bulkAddProxy}<span class="ui-spinner"></span>{/if}
                <span>{addProxyMode === 'bulk' ? bulkAddLabel() : 'Add proxy'}</span>
              </button>
            </div>
          </form>
        {/if}

        {#if isRelayKind(newProxy.kind)}
          <div class="prox-colstack">
            <div class="ui-tabs" role="tablist" tabindex="0" aria-label="Relay entry mode" onkeydown={tabKeynav}>
              <button id="relayTabDeploy" type="button" role="tab" aria-controls="relayPanelDeploy"
                      aria-selected={relayMode === 'deploy'} tabindex={relayMode === 'deploy' ? 0 : -1}
                      onclick={() => (relayMode = 'deploy')}>Deploy for me</button>
              <button id="relayTabExisting" type="button" role="tab" aria-controls="relayPanelExisting"
                      aria-selected={relayMode === 'existing'} tabindex={relayMode === 'existing' ? 0 : -1}
                      onclick={() => (relayMode = 'existing')}>I have a URL</button>
            </div>
            {#if relayMode === 'deploy'}
              <form id="relayPanelDeploy" class="prox-form"
                    onsubmit={(e) => { e.preventDefault(); deployRelay(); }}>
                <div class="prox-cols prox-cols-2">
                  <div class={newProxy.kind === 'vercel' ? 'ui-field prox-cols-span' : 'ui-field'}>
                    <label for="relayProject">Project name <span class="prox-field-note">optional</span></label>
                    <input id="relayProject" bind:value={relayForm.project_name} type="text" class="ui-input"
                           placeholder="rap-relay" autocomplete="off" spellcheck="false">
                  </div>
                  {#if newProxy.kind === 'cloudflare'}
                    <div class="ui-field">
                      <label for="relayAccount">Account ID</label>
                      <input id="relayAccount" bind:value={relayForm.account_id} type="text" class="ui-input ui-mono"
                             placeholder="023e105f4ecef8ad9ca31a8372d0c353" maxlength="32" autocomplete="off" spellcheck="false">
                    </div>
                  {/if}
                  {#if newProxy.kind === 'deno'}
                    <div class="ui-field">
                      <label for="relayOrg">Organization domain</label>
                      <input id="relayOrg" bind:value={relayForm.org_domain} type="text" class="ui-input ui-mono"
                             placeholder="myorg.deno.net" autocomplete="off" spellcheck="false">
                    </div>
                  {/if}
                </div>
                <div class="ui-field">
                  <label for="relayToken">API token</label>
                  <div class="prox-token-row">
                    <input id="relayToken" bind:value={relayForm.token} type={proxiesState.relayShowToken ? 'text' : 'password'}
                           class="ui-input ui-mono" autocomplete="off" spellcheck="false" aria-describedby="relayTokenHint">
                    <button type="button" class="ui-btn ui-btn-sm ui-btn-ghost prox-token-toggle" onclick={() => (proxiesState.relayShowToken = !proxiesState.relayShowToken)}
                            aria-pressed={proxiesState.relayShowToken}>{proxiesState.relayShowToken ? 'Hide' : 'Show'}</button>
                  </div>
                  <p class="ui-help" id="relayTokenHint">{relayTokenHint(newProxy.kind)}</p>
                </div>
                <div class="ui-field">
                  <label for="relaySharedToken">Relay shared token</label>
                  <input id="relaySharedToken" bind:value={relayForm.relay_token} type="password"
                         class="ui-input ui-mono" autocomplete="new-password" spellcheck="false">
                  <p class="ui-help">Store the same value as the RAPROUTER_RELAY_TOKEN environment variable on the relay platform. The deploy API token is different and not used here.</p>
                </div>
                <div class="ui-alert ui-alert-info">
                  <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="10" width="16" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/></svg>
                  <span>The shared token is stored encrypted for relay authentication and is never shown again, logged, or sent upstream.</span>
                </div>
                {#if loading.deployRelay}
                  <div class="ui-alert ui-alert-info">
                    <span class="ui-spinner"></span>
                    <span>Building on the platform. This can take up to two minutes; keep this dialog open.</span>
                  </div>
                {/if}
                <div class="prox-form-foot prox-form-foot-split">
                  <button type="button" class="ui-btn ui-btn-ghost" onclick={() => copyRelayCode()} disabled={loading.relayCode}>
                    <span>{loading.relayCode ? 'Fetching source' : 'No token? Copy the source'}</span>
                  </button>
                  <div class="prox-btn-pair">
                    <button type="button" class="ui-btn ui-btn-ghost" onclick={() => closeAddProxy()} disabled={loading.deployRelay}>Cancel</button>
                    <button type="submit" class="ui-btn ui-btn-primary" disabled={loading.deployRelay || !relayReady()}>
                      {#if loading.deployRelay}<span class="ui-spinner"></span>{/if}
                      <span>{loading.deployRelay ? 'Deploying' : 'Deploy relay'}</span>
                    </button>
                  </div>
                </div>
              </form>
            {/if}
            {#if relayMode === 'existing'}
              <form id="relayPanelExisting" class="prox-form"
                    onsubmit={(e) => { e.preventDefault(); registerRelay(); }}>
                <div class="prox-cols prox-cols-2">
                  <div class="ui-field">
                    <label for="relayName">Label <span class="prox-field-note">optional</span></label>
                    <input id="relayName" bind:value={relayForm.name} type="text" class="ui-input"
                           placeholder="Derived from host" autocomplete="off">
                  </div>
                  <div class="ui-field">
                    <label for="relayUrl">Relay URL</label>
                    <input id="relayUrl" bind:value={relayForm.url} type="text" class="ui-input ui-mono"
                           placeholder={relayPlaceholder(newProxy.kind)} autocomplete="off" spellcheck="false">
                  </div>
                </div>
                <p class="ui-help">HTTPS only. Vercel and Cloudflare require a relay rewrite; the relay source below already includes it.</p>
                <div class="ui-field">
                  <label for="relaySharedTokenExisting">Relay shared token</label>
                  <input id="relaySharedTokenExisting" bind:value={relayForm.relay_token} type="password"
                         class="ui-input ui-mono" autocomplete="new-password" spellcheck="false">
                  <p class="ui-help">Use the same value as the RAPROUTER_RELAY_TOKEN environment variable already set on the relay platform.</p>
                </div>
                <div class="ui-alert ui-alert-info">
                  <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 5h16"/><path d="M4 12h10"/><path d="M4 19h7"/><path d="m17 15 3 3-3 3"/></svg>
                  <span>A relay is one small function: it reads the target from two headers and forwards the request. Copy the source if you prefer to deploy it yourself.</span>
                </div>
                <div class="prox-form-foot prox-form-foot-split">
                  <button type="button" class="ui-btn ui-btn-ghost" onclick={() => copyRelayCode()} disabled={loading.relayCode}>
                    <span>{loading.relayCode ? 'Fetching source' : 'Copy relay source'}</span>
                  </button>
                  <div class="prox-btn-pair">
                    <button type="button" class="ui-btn ui-btn-ghost" onclick={() => closeAddProxy()}>Cancel</button>
                    <button type="submit" class="ui-btn ui-btn-primary" disabled={loading.registerRelay || !relayForm.url.trim() || !relayForm.relay_token.trim()}>
                      {#if loading.registerRelay}<span class="ui-spinner"></span>{/if}
                      <span>{loading.registerRelay ? 'Adding' : 'Add relay'}</span>
                    </button>
                  </div>
                </div>
              </form>
            {/if}
            {#if relayCode() && relayCode()!.kind === newProxy.kind}
              <div class="prox-relay-code">
                <div class="prox-relay-code-head">
                  <span class="prox-relay-filename">{relayCode()!.filename}</span>
                  <button type="button" class="ui-btn ui-btn-sm ui-btn-ghost prox-relay-copy" onclick={() => copyRelayText()}>Copy</button>
                </div>
                <pre class="ui-code prox-relay-code-block">{relayCode()!.code}</pre>
                <p class="prox-relay-code-foot">{relayCode()!.hint}</p>
              </div>
            {/if}
          </div>
        {/if}
      </div>
    </div>
  </div>
{/if}
