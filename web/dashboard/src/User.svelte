<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { request, unwrap, auth } from './lib/api';
  import { copyText, showToast } from './lib/ui.svelte.ts';
  import { theme } from './lib/theme';
  import { number as fmtNumber } from './lib/format';

  type Panel = 'overview' | 'usage' | 'models' | 'raplay';

  let panel: Panel = $state('overview');
  let collapsed = $state(false);
  let drawerOpen = $state(false);
  let epCopied = $state(false);
  let chatInput = $state('');
  let chatSystem = $state('');
  let chatModel = $state('');
  let sendDisabled = $state(false);
  let models: CatalogModel[] = $state([]);
  let lastUsage = $state<UsageData | null>(null);
  let liveActive: LiveActive[] = $state([]);
  let logRows: LogRow[] = $state([]);
  let sessions: SessionRow[] = $state([]);
  let chatMessages: ChatEntry[] = $state([]);
  let noticeText: Record<Panel, string> = $state({ overview: '', usage: '', models: '', raplay: '' });

  let chatLogEl = $state<HTMLDivElement | null>(null);
  let es: EventSource | null = null;
  let pollId: number | null = null;

  interface CatalogModel {
    provider_id: string | number;
    model_id: string;
    provider_name?: string;
    alias?: string;
    system_prompt?: string;
  }
  interface SeriesPoint {
    day?: string;
    requests: number;
    tokens: number;
  }
  interface ByModel {
    model: string;
    provider?: string;
    requests: number;
    tokens: number;
    cached_tokens: number;
    avg_latency_ms?: number | null;
  }
  interface UsageData {
    name?: string;
    class?: string;
    status?: string;
    created_at?: string | null;
    expires_at?: string | null;
    policy?: {
      requests_today: number;
      daily_quota?: number | null;
      tokens_used?: number | null;
      token_limit?: number | null;
      rpm?: number | null;
    };
    usage?: { requests: number; avg_latency_ms?: number | null; cached_tokens?: number | null };
    series?: SeriesPoint[];
    by_model?: ByModel[];
    recent?: LogRow[];
  }
  interface LiveActive {
    model?: string;
    provider_name?: string;
  }
  interface LogRow {
    timestamp?: string;
    model?: string;
    model_requested?: string;
    provider?: string;
    provider_name?: string;
    status_code?: string | number;
    latency_ms?: number | null;
  }
  interface SessionRow {
    id: string | number;
    title?: string;
    model?: string;
    updated_at?: string;
    message_count?: number;
  }
  interface ChatEntry {
    role: string;
    text: string;
  }

  function fmtTime(ts?: string | null): string {
    if (!ts) return '-';
    return ts.slice(0, 19).replace('T', ' ');
  }
  function fmtLatency(ms?: number | null): string {
    if (ms == null) return '-';
    return ms < 1000 ? Math.round(ms) + ' ms' : (ms / 1000).toFixed(1) + ' s';
  }
  function esc(s: unknown): string {
    return String(s == null ? '' : s).replace(/[&<>"']/g, (c) => {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c] ?? c;
    });
  }

  const ICONS = {
    client:
      '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="7" cy="12" r="4"/><path d="M11 12h10"/><path d="M17 12v3"/><path d="M20 12v4"/></svg>',
    gateway:
      '<svg width="16" height="16" viewBox="0 0 64 64" fill="none"><rect width="64" height="64" rx="16" fill="var(--accent)"/><path d="M32 13V44M32 35C25 35 18 30 18 18M32 35C39 35 46 30 46 18" stroke="var(--surface-1)" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/><circle cx="32" cy="54.5" r="3.3" fill="var(--surface-1)"/></svg>',
    provider:
      '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2" width="20" height="8" rx="1" ry="1"/><rect x="2" y="14" width="20" height="8" rx="1" ry="1"/><line x1="6" y1="6" x2="6.01" y2="6"/><line x1="6" y1="18" x2="6.01" y2="18"/></svg>',
    model:
      '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m7.5 4.27 9 5.15"/><path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/><path d="m3.3 7 8.7 5 8.7-5"/><path d="M12 22V12"/></svg>',
    ok: '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="m4 12.5 5 5L20 6.5"/></svg>',
    warn:
      '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z"/><path d="M12 9v4.2"/><path d="M12 17.1v.3"/></svg>',
    error:
      '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7.5v5.4"/><path d="M12 16.3v.3"/></svg>',
  };

  function flowNode(ic: string, label: string, count: string | number, variant: string): string {
    return (
      '<div class="ov-flow-node uv-flow-node--' + variant + '">' +
      '<span class="ov-flow-node-ico" aria-hidden="true">' + ic + '</span>' +
      '<span class="ov-flow-node-label">' + esc(label) + '</span>' +
      '<span class="ov-flow-node-count" aria-hidden="true">' + count + '</span>' +
      '</div>'
    );
  }

  function staticFlowHtml(d: UsageData): string {
    const by = d.by_model || [];
    const providers: string[] = [];
    const seen: Record<string, boolean> = {};
    for (const m of by) {
      if (m.provider && !seen[m.provider]) {
        seen[m.provider] = true;
        providers.push(m.provider);
      }
    }
    const total = by.reduce((a, m) => a + (m.requests || 0), 0);
    if (!by.length) {
      return '<div class="uv-flow-empty">No traffic for this key yet.</div>';
    }
    let html = '<div class="ov-flow-rail">';
    html += flowNode(ICONS.client, d.name || 'You', total, 'client');
    html += flowNode(ICONS.gateway, 'raprouter', total, 'gateway');
    html += providers.map((p) => flowNode(ICONS.provider, p, '', 'provider')).join('');
    html += by.map((m) => flowNode(ICONS.model, m.model, m.requests, 'model')).join('');
    html += '</div>';
    return html;
  }

  function liveFlowHtml(): string {
    const active = liveActive;
    const providers: string[] = [];
    const seenP: Record<string, boolean> = {};
    const models: { provider: string; model: string; requests: number }[] = [];
    const seenM: Record<string, boolean> = {};
    for (const a of active) {
      const p = a.provider_name || 'provider';
      if (!seenP[p]) {
        seenP[p] = true;
        providers.push(p);
      }
      const m = a.model || 'model';
      const k = p + ':' + m;
      if (!seenM[k]) {
        seenM[k] = true;
        models.push({ provider: p, model: m, requests: 0 });
      }
    }
    for (const mm of models) {
      mm.requests = active.filter((a) => a.model === mm.model).length;
    }
    const total = active.length;
    let html = '<div class="ov-flow-rail">';
    html += flowNode(ICONS.client, lastUsage ? lastUsage.name || 'You' : 'You', total, 'client');
    html += flowNode(ICONS.gateway, 'raprouter', total, 'gateway');
    html += providers.map((p) => flowNode(ICONS.provider, p, '', 'provider')).join('');
    html += models.map((mm) => flowNode(ICONS.model, mm.model, mm.requests, 'model')).join('');
    html += '</div>';
    return html;
  }

  const flowHtml = $derived(liveActive.length ? liveFlowHtml() : lastUsage ? staticFlowHtml(lastUsage) : '');

  const flowTotal = $derived(
    liveActive.length
      ? liveActive.length
      : lastUsage
        ? (lastUsage.by_model || []).reduce((a, m) => a + (m.requests || 0), 0)
        : 0,
  );
  const flowLiveText = $derived(
    flowTotal ? (liveActive.length ? flowTotal + ' running requests' : flowTotal + ' recorded requests') : 'Idle',
  );
  const flowDotOn = $derived(flowTotal > 0);

  const tiles = $derived.by(() => {
    if (!lastUsage) return [] as [string, string, string][];
    const d = lastUsage;
    const st = ({ active: 'Active', inactive: 'Inactive', expired: 'Expired' } as Record<string, string>)[d.status || ''] || d.status || '';
    return [
      ['Status', st, stClass],
      ['Requests today', String((d.policy || {}).requests_today), ''],
      ['Daily quota', d.policy && d.policy.daily_quota == null ? 'Unlimited' : String(d.policy ? d.policy.daily_quota : ''), ''],
      ['Tokens used', d.policy && d.policy.tokens_used != null ? fmtNumber(d.policy.tokens_used) : '-', ''],
      ['Total requests', String((d.usage || {}).requests), ''],
      ['Avg latency', fmtLatency(d.usage ? d.usage.avg_latency_ms : null), ''],
    ];
  });

  const dashName = $derived(lastUsage?.name || 'Rap Router');
  const dashClass = $derived(lastUsage?.class || 'normal');
  const ovSub = $derived('Your API key at a glance. Key ' + dashClass + '.');
  const userSub = $derived('Self-serve view of your API key usage. Key ' + dashClass + '.');
  const endpoint = $derived(location.origin + '/v1');

  const series = $derived((lastUsage?.series || []).map((d) => ({ ...d })));
  const seriesMax = $derived(series.reduce((a, d) => Math.max(a, d.requests), 0));
  const seriesReqs = $derived(series.reduce((a, d) => a + d.requests, 0));
  const seriesToks = $derived(series.reduce((a, d) => a + d.tokens, 0));
  const byModel = $derived(lastUsage?.by_model || []);

  // --- Kredit tarif: 5 sel dibaca dari kunci aktif --------------------------

  const quotaPct = $derived.by(() => {
    const p = lastUsage?.policy;
    if (!p || p.daily_quota == null) return null;
    if (p.daily_quota <= 0) return null;
    return Math.min(100, Math.round(((p.requests_today || 0) / p.daily_quota) * 100));
  });

  const tokensPct = $derived.by(() => {
    const p = lastUsage?.policy;
    if (!p || p.token_limit == null || p.token_limit <= 0) return null;
    const used = p.tokens_used ?? 0;
    return Math.min(100, Math.round((used / p.token_limit) * 100));
  });
  const quotaClass = $derived.by(() => {
    const p = lastUsage?.policy;
    if (!p || p.daily_quota == null) return 'is-ok';
    return p.requests_today >= p.daily_quota * 0.8 ? 'is-warn' : 'is-ok';
  });
  const tokensClass = $derived.by(() => {
    const p = lastUsage?.policy;
    if (!p || p.token_limit == null || p.token_limit <= 0) return 'is-ok';
    const used = p.tokens_used ?? 0;
    return used >= p.token_limit * 0.8 ? 'is-warn' : 'is-ok';
  });

  const stClass = $derived.by(() => {
    const s = lastUsage?.status || '';
    if (s === 'active') return 'uv-st-ok';
    if (s === 'expired') return 'uv-st-danger';
    if (s === 'inactive') return 'uv-st-mut';
  });

  const stLabel = $derived.by(() => {
    const s = lastUsage?.status || '';
    if (s === 'active') return 'Active';
    if (s === 'expired') return 'Expired';
    if (s === 'inactive') return 'Inactive';
    return s || 'Unknown';
  });
  const quotaFoot = $derived.by(() => {
    const p = lastUsage?.policy;
    if (!p || p.daily_quota == null) return 'Unlimited';
    return fmtNumber(p.requests_today) + ' / ' + fmtNumber(p.daily_quota) + ' per day';
  });
  const tokensFoot = $derived.by(() => {
    const p = lastUsage?.policy;
    if (!p || p.token_limit == null) return fmtNumber(p?.tokens_used ?? 0) + ' tokens';
    return fmtNumber(p.tokens_used ?? 0) + ' / ' + fmtNumber(p.token_limit) + ' tokens';
  });
  const errored = $derived((lastUsage?.recent || []).filter((r) => Number(r.status_code) >= 400).length);
  const totalLogged = $derived((lastUsage?.recent || []).length);
  const successRate = $derived.by(() => {
    const n = (lastUsage?.recent || []).length;
    if (!n) return null;
    return Math.round(((n - errored) / n) * 100);
  });
  const overallRequests = $derived((lastUsage?.by_model || []).reduce((a, m) => a + (m.requests || 0), 0));
  const overallTokens = $derived((lastUsage?.by_model || []).reduce((a, m) => a + (m.tokens || 0), 0));

  async function me(): Promise<unknown> {
    try {
      const { data } = await auth.me();
      if (!data.signed_in) {
        location.href = '/signin';
        return null;
      }
      if (data.role !== 'user') {
        location.href = '/overview';
        return null;
      }
      return data;
    } catch {
      location.href = '/signin';
      return null;
    }
  }

  async function loadUsage() {
    try {
      const resp = await request('/api/user/usage');
      const d = unwrap(resp) as UsageData;
      if (!d) throw new Error('bad payload');
      lastUsage = d;
      logRows = d.recent || [];
      noticeText.usage = '';
    } catch (e) {
      noticeText.usage = 'Cannot load usage: ' + (e as Error).message;
    }
  }

  async function loadOverview() {
    try {
      const resp = await request('/api/user/usage');
      const d = unwrap(resp) as UsageData;
      if (!d) throw new Error('bad payload');
      lastUsage = d;
      noticeText.overview = '';
    } catch (e) {
      noticeText.overview = 'Cannot load overview: ' + (e as Error).message;
    }
  }

  async function loadModels() {
    try {
      const resp = await request('/api/user/catalog');
      models = (unwrap(resp) as CatalogModel[]) || [];
      noticeText.models = '';
    } catch (e) {
      noticeText.models = 'Cannot load models: ' + (e as Error).message;
    }
  }

  async function saveModel(m: CatalogModel) {
    const alias = (m.alias ?? '').trim();
    const prompt = (m.system_prompt ?? '').trim();
    try {
      await request('/api/user/catalog/provider/' + m.provider_id, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ model_id: m.model_id, alias: alias || null, system_prompt: prompt || null }),
      });
      await loadModels();
    } catch (e) {
      alert('Save failed: ' + (e as Error).message);
    }
  }

  async function loadChatSessions() {
    try {
      const resp = await request('/api/playground/sessions');
      sessions = (unwrap(resp) as SessionRow[]) || [];
      noticeText.raplay = '';
    } catch (e) {
      noticeText.raplay = 'Cannot load chats: ' + (e as Error).message;
    }
  }

  function addChat(role: string, text: string) {
    chatMessages = [...chatMessages, { role, text }];
  }

  function extractReply(body: unknown): string {
    if (!body || typeof body !== 'object') return '';
    const b = body as { choices?: { message?: { content?: string }; text?: string }[]; content?: unknown };
    if (b.choices && b.choices.length) {
      const c = b.choices[0];
      if (c.message && c.message.content != null) return c.message.content;
      if (c.text != null) return c.text;
    }
    if (b.content != null) return String(b.content);
    return JSON.stringify(body);
  }

  async function sendChat() {
    const text = chatInput.trim();
    if (!text) return;
    if (!chatModel) {
      alert('Select a model first');
      return;
    }
    const system = chatSystem.trim();
    const messages: { role: string; content: string }[] = [];
    if (system) messages.push({ role: 'system', content: system });
    messages.push({ role: 'user', content: text });
    addChat('user', text);
    chatInput = '';
    sendDisabled = true;
    try {
      const resp = await request('/api/playground/chat', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ model: chatModel, messages, stream: false }),
      });
      const body = resp as { error?: { message?: string } | string };
      if (body && body.error) {
        const msg = typeof body.error === 'string' ? body.error : (body.error.message || '');
        addChat('assistant', msg || 'Request failed');
      } else {
        addChat('assistant', extractReply(resp));
      }
      await loadChatSessions();
    } catch (e) {
      addChat('assistant', 'Request failed: ' + (e as Error).message);
    } finally {
      sendDisabled = false;
    }
  }

  function connectStream() {
    if (es) return;
    try {
      es = new EventSource('/api/user/usages/stream');
    } catch {
      return;
    }
    es.addEventListener('usage', (ev) => {
      let d: unknown;
      try {
        d = JSON.parse((ev as MessageEvent).data);
      } catch {
        return;
      }
      const dd = d as { initial?: LogRow[] };
      if (dd && dd.initial) logRows = dd.initial;
    });
    es.addEventListener('active', (ev) => {
      let d: unknown;
      try {
        d = JSON.parse((ev as MessageEvent).data);
      } catch {
        return;
      }
      liveActive = ((d as { data?: LiveActive[] }).data) || [];
    });
    es.onerror = () => {};
  }

  async function logout() {
    try {
      const res = await fetch('/api/logout', { method: 'POST', credentials: 'same-origin' });
      // 403 means the session is already gone; anything else is a real failure.
      if (!res.ok && res.status !== 403) throw new Error('logout ' + res.status);
    } catch {
      showToast('Sign out failed. Try again.', 'error');
      return;
    }
    location.href = '/signin';
  }

  function copyEndpoint() {
    copyText(endpoint, 'Endpoint');
    epCopied = true;
    setTimeout(() => {
      epCopied = false;
    }, 1200);
  }

  function setPanel(name: Panel) {
    panel = name;
    drawerOpen = false;
  }

  function toggleCollapse() {
    collapsed = !collapsed;
    try {
      localStorage.setItem('rapuser_band_collapsed', collapsed ? '1' : '0');
    } catch {
      /* ignore */
    }
  }

  $effect(() => {
    void chatMessages.length;
    if (chatLogEl) chatLogEl.scrollTop = chatLogEl.scrollHeight;
  });

  onMount(async () => {
    try {
      if (localStorage.getItem('rapuser_band_collapsed') === '1') collapsed = true;
    } catch {
      /* ignore */
    }
    const info = await me();
    if (!info) return;
    connectStream();
    loadUsage();
    loadOverview();
    loadModels();
    loadChatSessions();
    pollId = window.setInterval(() => {
      if (panel === 'usage') loadUsage();
      else if (panel === 'overview') loadOverview();
    }, 5000);
  });

  onDestroy(() => {
    if (pollId != null) {
      clearInterval(pollId);
      pollId = null;
    }
    if (es) {
      es.close();
      es = null;
    }
  });
</script>

<div class="uv-portal flex-1 flex flex-col min-w-0 min-h-0">
  <a href="#main" class="skip-link">Skip to dashboard content</a>
  <header class="topbar shrink-0 items-center gap-2.5 px-3 bg-surface-2">
    <button
      class="band-toggle cursor-pointer items-center justify-center rounded-md text-fg hover:bg-surface-3 transition"
      aria-label="Toggle navigation"
      title="Menu"
      onclick={() => (drawerOpen = true)}
    >
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M4 6h16M4 12h16M4 18h16"/></svg>
    </button>
    <div class="font-semibold tracking-label text-sm text-fg">RAPROUTER</div>
    <div class="flex-1"></div>
    <span class="user-id-chip">
      <span class="user-id-name">{dashName}</span>
      <span class="user-id-class">{dashClass}</span>
    </span>
  </header>
  <div class="flex min-h-0 flex-1">
    <div class="band-backdrop" class:band-backdrop-on={drawerOpen} aria-hidden="true" onclick={() => (drawerOpen = false)}></div>
    <aside
      id="navRail"
      class="band shrink-0 flex flex-col bg-surface-2"
      class:band-collapsed={collapsed}
      class:band-open={drawerOpen}
      aria-label="Main navigation"
    >
      <div class="band-head px-3.5 py-3 flex items-center gap-2.5 shrink-0">
        <img src="/brand-mark.png" width="22" height="22" class="shrink-0" alt="" aria-hidden="true" decoding="async" />
        <div class="band-wordmark leading-none min-w-0 flex-1">
          <span class="font-semibold tracking-label text-sm text-fg">RAPROUTER</span>
        </div>
        <button id="themeBtn" class="band-foot-ico cursor-pointer" type="button" aria-label="Toggle theme" title="Toggle theme" onclick={() => theme.toggle()}>
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>
        </button>
        <button class="band-collapse cursor-pointer" id="bandCollapse" aria-label="Collapse navigation" title="Collapse navigation" onclick={toggleCollapse}>
          <svg class="band-collapse-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M15 18l-6-6 6-6"/></svg>
        </button>
      </div>
      <nav class="band-nav grow overflow-y-auto no-scrollbar flex flex-col gap-1 py-2 px-2 shrink min-h-0">
        <div class="band-group-label" role="group" aria-label="Gateway">
          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class="text-accent"><rect x="2" y="7" width="20" height="14" rx="2"/><path d="M16 7V5a2 2 0 0 0-2-2h-4a2 2 0 0 0-2 2v2"/></svg>
          Gateway
        </div>
        <button class="tick-sub cursor-pointer rounded-md flex items-center gap-2.5 h-9 px-3 w-full transition-colors" class:tick-on={panel === 'overview'} class:tick-off={panel !== 'overview'} aria-current={panel === 'overview' ? 'page' : undefined} onclick={() => setPanel('overview')}>
          <span class="tick-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10.5 12 3l9 7.5"/><path d="M5 9.5V21h14V9.5"/></svg>
          </span>
          <span class="tick-label text-sm font-medium leading-none flex-1 text-left">Overview</span>
        </button>
        <button class="tick-sub cursor-pointer rounded-md flex items-center gap-2.5 h-9 px-3 w-full transition-colors" class:tick-on={panel === 'usage'} class:tick-off={panel !== 'usage'} aria-current={panel === 'usage' ? 'page' : undefined} onclick={() => setPanel('usage')}>
          <span class="tick-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/></svg>
          </span>
          <span class="tick-label text-sm font-medium leading-none flex-1 text-left">Usage</span>
        </button>
        <div class="band-group-label" role="group" aria-label="Management">
          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class="text-accent"><circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/></svg>
          Management
        </div>
        <button class="tick-sub cursor-pointer rounded-md flex items-center gap-2.5 h-9 px-3 w-full transition-colors" class:tick-on={panel === 'models'} class:tick-off={panel !== 'models'} aria-current={panel === 'models' ? 'page' : undefined} onclick={() => setPanel('models')}>
          <span class="tick-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7V5a2 2 0 0 1 2-2h4"/><path d="M14 3h4a2 2 0 0 1 2 2v2"/><path d="M4 17v2a2 2 0 0 0 2 2h4"/><path d="M14 21h4a2 2 0 0 0 2-2v-2"/><path d="M12 8v8"/><path d="m8 12 4 4 4-4"/></svg>
          </span>
          <span class="tick-label text-sm font-medium leading-none flex-1 text-left">Models</span>
        </button>
        <button class="tick-sub cursor-pointer rounded-md flex items-center gap-2.5 h-9 px-3 w-full transition-colors" class:tick-on={panel === 'raplay'} class:tick-off={panel !== 'raplay'} aria-current={panel === 'raplay' ? 'page' : undefined} onclick={() => setPanel('raplay')}>
          <span class="tick-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M10 2v7.3"/><path d="M14 9.3V2"/><path d="M8.5 2h7"/><path d="M14 9.3a6.5 6.5 0 1 1-4 0"/><path d="M5.52 16h12.96"/></svg>
          </span>
          <span class="tick-label text-sm font-medium leading-none flex-1 text-left">Playground</span>
        </button>
      </nav>
      <div class="band-foot shrink-0 p-2.5">
        <button
          id="endpointBtn"
          class="band-endpoint w-full cursor-pointer rounded-sm hover:bg-surface-3 transition p-2.5 text-left min-w-0"
          aria-label={epCopied ? 'Copied!' : 'Copy endpoint to clipboard'}
          title={epCopied ? 'Copied!' : 'Copy endpoint to clipboard'}
          onclick={copyEndpoint}
        >
          <span class="band-endpoint-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="8" y="2" width="8" height="4" rx="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/></svg>
          </span>
          <span class="band-endpoint-text block">Endpoint</span>
          <span id="endpointUrl" class="band-endpoint-url block mono-t text-xs text-fg-muted mt-1 truncate">{epCopied ? 'Copied ✓' : endpoint}</span>
        </button>
        <div class="band-foot-row">
          <button id="logoutBtn" class="band-foot-ico cursor-pointer" aria-label="Sign out" title="Sign out" onclick={logout}>
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18.36 6.64a9 9 0 1 1-12.73 0"/><line x1="12" y1="2" x2="12" y2="12"/></svg>
          </button>
        </div>
      </div>
    </aside>
    <main id="main" class="flex-1 overflow-y-auto min-w-0 board" class:board-fill={panel === 'raplay'}>
      <div id="board">
        {#if panel === 'overview'}
          <div class="uv-page ui-page--flow">
            <header class="ui-page-head">
              <div class="min-w-0">
                <span class="page-head-kicker">Dashboard</span>
                <h1 class="ui-page-title" id="ovTitle">{dashName}</h1>
                <p class="ui-page-sub" id="ovSub">{ovSub}</p>
              </div>
              <div class="ui-page-actions">
                <button type="button" class="ui-btn ui-btn-ghost" id="ovLogout" onclick={logout}>Sign out</button>
              </div>
            </header>
            <div class="uv-alert" id="notice-overview" class:hidden={!noticeText.overview}>{noticeText.overview}</div>
            <div class="ui-readout" id="ovTiles">
              {#each tiles as [label, value, extra]}
                <div class="ui-readout-cell"><div class="ui-label">{label}</div><div class="ui-stat-value" class:{[extra]}={!!extra && label === 'Status'}>{value}</div></div>
              {/each}
            </div>

            <div class="ui-card mt-5 ov-bars-card">
              <div class="ui-card-head">
                <h2 class="ui-card-title">This key's credits</h2>
                <span class="ov-card-head-note">Daily quota and token usage for {dashClass}</span>
              </div>
              <div class="ui-card-body">
                <div class="ov-bars">
                  <div class="ov-bar">
                    <span class="ov-bar-label">Tier</span>
                    <span class="ov-bar-value is-accent">{dashClass}</span>
                    <span class="ov-bar-foot"><span class="is-strong">{dashName}</span><span>status</span></span>
                  </div>
                  <div class="ov-bar">
                    <span class="ov-bar-label">Requests today</span>
                    <span class="ov-bar-value">{String((lastUsage?.policy?.requests_today) ?? 0)}</span>
                    <span class="ov-bar-track"><span class="ov-bar-fill {quotaClass}" style:width={(Math.min(100, quotaPct ?? 0)).toString() + '%'}></span></span>
                    <span class="ov-bar-foot"><span>{String((lastUsage?.policy?.requests_today) ?? 0)} used</span><span>{lastUsage?.policy?.daily_quota == null ? 'Unlimited' : lastUsage.policy!.daily_quota + ' / day'}</span></span>
                  </div>
                  <div class="ov-bar">
                    <span class="ov-bar-label">Tokens used</span>
                    <span class="ov-bar-value">{fmtNumber(lastUsage?.policy?.tokens_used ?? 0)}</span>
                    <span class="ov-bar-foot"><span>{tokensFoot}</span><span>{lastUsage?.policy?.token_limit == null ? 'No token limit' : 'within token limit'}</span></span>
                  </div>
                  <div class="ov-bar">
                    <span class="ov-bar-label">Total requests</span>
                    <span class="ov-bar-value">{fmtNumber(overallRequests)}</span>
                    <span class="ov-bar-track"><span class="ov-bar-fill is-ok" style:width="100%"></span></span>
                    <span class="ov-bar-foot"><span>{fmtNumber(overallTokens)} tokens</span><span>{String(byModel.length)} models</span></span>
                  </div>
                  <div class="ov-bar">
                    <span class="ov-bar-label">Errored</span>
                    <span class="ov-bar-value">{String(errored)}</span>
                    <span class="ov-bar-track"><span class="ov-bar-fill" class:is-warn={errored > 0} style:width={errored > 0 ? '100%' : '0%'}></span></span>
                    <span class="ov-bar-foot"><span>{errored} error</span><span>{successRate == null ? '-' : successRate + '% succeeded'}</span></span>
                  </div>
                </div>
              </div>
            </div>

            <div class="ui-card mt-5 ov-flow-card">
              <div class="ov-flow-head">
                <h2 class="ui-card-title">Activity</h2>
                <span class="ov-live" class:on={flowDotOn} id="flowLive">
                  <span class="ov-live-dot" class:on={flowDotOn} aria-hidden="true"></span>
                  <span id="flowLiveText">{flowLiveText}</span>
                </span>
              </div>
              <div class="ov-flow" id="ovFlow">
                {@html flowHtml}
              </div>
            </div>

            <div class="ui-card mt-5">
              <div class="ui-card-head">
                <h2 class="ui-card-title">Key info</h2>
                <span class="ov-muted">{endpoint}</span>
              </div>
              <div class="ui-card-body">
                <div class="ov-grid-2">
                  <dl class="ov-kv">
                    <dt>Created</dt><dd>{String(lastUsage?.created_at ?? '-')}</dd>
                    <dt>Expires</dt><dd>{lastUsage?.expires_at ? String(lastUsage.expires_at).slice(0, 10) : 'None'}</dd>
                    <dt>Status</dt><dd>{stLabel}</dd>
                    <dt>Count</dt><dd>{String(lastUsage?.usage?.requests ?? 0)} requests</dd>
                  </dl>
                  <dl class="ov-kv">
                    <dt>Usage today</dt><dd>{String(lastUsage?.policy?.requests_today ?? 0)}</dd>
                    <dt>Tokens used</dt><dd>{fmtNumber(lastUsage?.policy?.tokens_used ?? 0)}</dd>
                    <dt>Avg latency</dt><dd>{fmtLatency(lastUsage?.usage?.avg_latency_ms)}</dd>
                    <dt>Cached tokens</dt><dd>{fmtNumber(lastUsage?.usage?.cached_tokens ?? 0)}</dd>
                  </dl>
                </div>
                <div class="ov-endpoint-row">
                  <span class="ov-endpoint-text">Endpoint</span>
                  <code class="ov-endpoint-code">{endpoint}</code>
                  <button type="button" class="ui-btn ui-btn-sm" id="ovCopyBtn" onclick={copyEndpoint}>
                    {epCopied ? 'Copied ✓' : 'Copy'}
                  </button>
                </div>
              </div>
            </div>
          </div>
        {/if}
        {#if panel === 'usage'}
          <div class="uv-page ui-page--flow">
            <header class="ui-page-head">
              <div class="min-w-0">
                <span class="page-head-kicker">Dashboard / Usage</span>
                <h1 class="ui-page-title" id="userName">{dashName}</h1>
                <p class="ui-page-sub" id="userSub">{userSub}</p>
              </div>
              <div class="ui-page-actions">
                <button type="button" class="ui-btn ui-btn-ghost" id="logoutHead" onclick={logout}>Sign out</button>
              </div>
            </header>
            <div class="panel-notice" id="notice-usage" class:hidden={!noticeText.usage}>{noticeText.usage}</div>
            <div class="ui-readout" id="usageTiles">
              {#each tiles as [label, value, extra]}
                <div class="ui-readout-cell"><div class="ui-label">{label}</div><div class="ui-stat-value" class:{[extra]}={!!extra && label === 'Status'}>{value}</div></div>
              {/each}
            </div>
            <div class="ui-card mt-5">
              <div class="ui-card-head">
                <h2 class="ui-card-title">Traffic flow</h2>
                <span class="ov-card-head-note">Current flow for this key</span>
              </div>
              <div class="ui-card-body">
                <div class="ov-flow" id="usageFlow">
                  {@html flowHtml}
                </div>
              </div>
            </div>
            <div class="ui-card mt-5">
              <div class="ui-card-head">
                <h2 class="ui-card-title">Daily usage</h2>
                <span class="ov-muted">{seriesReqs} requests · {fmtNumber(seriesToks)} tokens</span>
              </div>
              <div class="ui-card-body">
                {#if series.length}
                  <div class="usage-series" id="usageSeries">
                    <div class="us-bars">
                      {#each series as d}
                        <div class="us-day" title="{d.day} · {d.requests} req · {d.tokens} tok">
                          <div class="us-bar-wrap"><div class="us-bar" style:height={Math.max(seriesMax > 0 ? Math.round((d.requests / seriesMax) * 100) : 0, 2) + '%'}></div></div>
                          <div class="us-day-label">{d.day ? d.day.slice(5) : ''}</div>
                        </div>
                      {/each}
                    </div>
                    <div class="us-total">{fmtNumber(seriesReqs)} requests · {fmtNumber(seriesToks)} tokens · 14 days</div>
                  </div>
                {:else}
                  <div class="usage-series" id="usageSeries"><p class="ui-empty-text">No usage recorded in the last 14 days.</p></div>
                {/if}
              </div>
            </div>
            <div class="ui-card mt-5">
              <div class="ui-card-head">
                <h2 class="ui-card-title">Per model</h2>
                <span class="ov-muted">{fmtNumber(overallRequests)} requests · {fmtNumber(overallTokens)} tokens</span>
              </div>
              <div class="ui-table-wrap">
                <table class="ui-table ui-table-compact">
                  <thead>
                    <tr><th>Model</th><th>Provider</th><th class="text-right">Requests</th><th class="text-right">Tokens</th><th class="text-right">Cache</th><th class="text-right">Avg latency</th></tr>
                  </thead>
                  <tbody id="usageByModel">
                    {#if byModel.length}
                      {#each byModel as m}
                        <tr>
                          <td><div class="font-medium">{m.model}</div></td>
                          <td>{m.provider || ''}</td>
                          <td class="text-right">{m.requests}</td>
                          <td class="text-right">{fmtNumber(m.tokens)}</td>
                          <td class="text-right">{fmtNumber(m.cached_tokens)}</td>
                          <td class="text-right">{fmtLatency(m.avg_latency_ms)}</td>
                        </tr>
                      {/each}
                    {:else}
                      <tr><td colspan="6" class="text-fg-muted">No model usage yet</td></tr>
                    {/if}
                  </tbody>
                </table>
              </div>
            </div>
            <div class="ui-card mt-5">
              <div class="ui-card-head">
                <h2 class="ui-card-title">Log</h2>
                <span class="ov-muted">{fmtNumber(totalLogged)} entries · {errored} error</span>
              </div>
              <div class="ui-table-wrap">
                <table class="ui-table ui-table-compact">
                  <thead>
                    <tr><th>Time</th><th>Model</th><th>Provider</th><th>Status</th><th class="text-right">Latency</th></tr>
                  </thead>
                  <tbody id="usageRecent">
                    {#if logRows.length}
                      {#each logRows as u}
                        <tr>
                          <td>{fmtTime(u.timestamp)}</td>
                          <td>{u.model_requested || u.model || ''}</td>
                          <td>{u.provider_name || u.provider || ''}</td>
                          <td>{u.status_code || ''}</td>
                          <td class="text-right">{fmtLatency(u.latency_ms)}</td>
                        </tr>
                      {/each}
                    {:else}
                      <tr><td colspan="5" class="text-fg-muted">No activity yet</td></tr>
                    {/if}
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        {/if}
        {#if panel === 'models'}
          <div class="uv-page ui-page--flow">
            <header class="ui-page-head">
              <div class="min-w-0">
                <span class="page-head-kicker">Dashboard / Models</span>
                <h1 class="ui-page-title">Rename your models</h1>
                <p class="ui-page-sub" id="modelsSub">{models.length} models allowed for this key · alias & system prompt apply only to your key.</p>
              </div>
              <div class="ui-page-actions"></div>
            </header>
            <div class="panel-notice" id="notice-models" class:hidden={!noticeText.models}>{noticeText.models}</div>
            <div class="ui-card">
              <div class="ui-table-wrap">
                <table class="ui-table ui-table-compact">
                  <thead>
                    <tr><th>Model</th><th>Alias</th><th>System prompt</th><th class="text-right"></th></tr>
                  </thead>
                  <tbody id="modelsBody">
                    {#if models.length}
                      {#each models as m}
                        <tr>
                          <td>
                            <div class="font-medium">{m.model_id}</div>
                            <div class="text-xs text-fg-muted">{m.provider_name}</div>
                          </td>
                          <td><input class="ui-input text-sm w-40" aria-label="Model alias" bind:value={m.alias}></td>
                          <td><input class="ui-input text-sm w-56" aria-label="System prompt" bind:value={m.system_prompt}></td>
                          <td><button class="ui-btn ui-btn-ghost text-xs" onclick={() => saveModel(m)}>Save</button></td>
                        </tr>
                      {/each}
                    {:else}
                      <tr><td colspan="4" class="text-fg-muted">No models available for this key</td></tr>
                    {/if}
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        {/if}
        {#if panel === 'raplay'}
          <div class="ui-page board-fill">
            <div class="pg-tab">
              <div class="pg-shell">
                <div class="pg-main">
                  <header class="ui-page-head">
                    <div class="min-w-0">
                      <span class="page-head-kicker">Developer / Playground</span>
                      <h1 class="ui-page-title">Chat with the gateway directly</h1>
                      <p class="ui-page-sub">Try prompts against any routed upstream.</p>
                    </div>
                    <div class="ui-page-actions">
                      <select id="chatModel" class="ui-select min-w-[200px]" aria-label="Model" bind:value={chatModel}>
                        {#each models as m}
                          <option value={m.model_id}>{m.alias || m.model_id} ({m.provider_name})</option>
                        {/each}
                      </select>
                    </div>
                  </header>
                  <div class="panel-notice" id="notice-raplay" class:hidden={!noticeText.raplay}>{noticeText.raplay}</div>
                  <div class="pg-composer">
                    <div class="chat-log" id="chatLog" bind:this={chatLogEl}>
                      {#each chatMessages as m}
                        <div class="chat-msg {m.role}{m.role === 'assistant' && !m.text ? ' empty' : ''}">{m.text || (m.role === 'assistant' ? 'No response.' : '')}</div>
                      {/each}
                    </div>
                    <div class="pg-compose-row">
                      <input id="chatSystem" class="ui-input flex-1 min-w-[160px]" placeholder="Optional system prompt" aria-label="System prompt" spellcheck="false" autocomplete="off" bind:value={chatSystem}>
                      <input id="chatInput" class="ui-input flex-1 min-w-[200px]" placeholder="Message…" aria-label="Message" spellcheck="false" autocomplete="off" bind:value={chatInput} onkeydown={(e) => { if ((e as KeyboardEvent).key === 'Enter') sendChat(); }}>                      <button id="chatSend" class="ui-btn ui-btn-primary" disabled={sendDisabled} onclick={sendChat}>Send</button>
                    </div>
                  </div>
                  <div class="ui-card mt-5">
                    <div class="ui-card-head"><h2 class="ui-card-title">Recent conversations</h2></div>
                    <div class="ui-table-wrap">
                      <table class="ui-table ui-table-compact">
                        <thead>
                          <tr><th>Title</th><th>Model</th><th>Updated</th><th class="text-right">Messages</th></tr>
                        </thead>
                        <tbody id="chatSessions">
                          {#if sessions.length}
                            {#each sessions as s}
                              <tr>
                                <td>{s.title || '(untitled)'}</td>
                                <td>{s.model || ''}</td>
                                <td>{fmtTime(s.updated_at)}</td>
                                <td>{s.message_count || 0}</td>
                              </tr>
                            {/each}
                          {:else}
                            <tr><td colspan="4" class="text-fg-muted">No conversations yet</td></tr>
                          {/if}
                        </tbody>
                      </table>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </div>
        {/if}
      </div>
    </main>
  </div>
</div>