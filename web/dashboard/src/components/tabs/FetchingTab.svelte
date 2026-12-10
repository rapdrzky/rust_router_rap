<script lang="ts">
  import { showToast } from '../../lib/ui.svelte.ts';
  import { showConfirm } from '../../lib/confirm.svelte.ts';
  import * as fmt from '../../lib/format.ts';

  interface PfResult {
    ok: boolean;
    latency: number | null;
    message?: string;
  }

  interface PfModel {
    id: string;
    display_name?: string;
    context_window?: number;
    [k: string]: unknown;
  }

  function apiError(body: unknown, fallback: string): string {
    if (body && typeof body === 'object') {
      const b = body as { error?: unknown };
      if (b.error) {
        const e = b.error;
        if (typeof e === 'string') return e;
        if (e && typeof e === 'object') {
          const o = e as { message?: unknown; code?: unknown };
          if (typeof o.message === 'string') return o.message;
          if (typeof o.code === 'string') return o.code;
        }
      }
    }
    return fallback || '';
  }

  function pfDuration(ms: number | null | undefined): string {
    const n = Number(ms);
    if (ms == null || Number.isNaN(n) || !Number.isFinite(n)) return '-';
    return n >= 1000 ? (n / 1000).toFixed(1) + 's' : Math.round(n) + 'ms';
  }

  function clickOutside(node: HTMLElement, cb: () => void) {
    function fn(e: Event) {
      if (!node.contains(e.target as Node)) cb();
    }
    document.addEventListener('click', fn, true);
    return {
      destroy() {
        document.removeEventListener('click', fn, true);
      },
    };
  }

  let pfBaseUrl = $state('');
  let pfApiKey = $state('');
  let pfBusy = $state(false);
  let pfError = $state('');
  let pfModels = $state<PfModel[]>([]);
  let pfResult = $state<Record<string, PfResult>>({});
  let pfTesting = $state<string | null>(null);
  let pfTestingAll = $state(false);
  let pfTestingIndex = $state(0);
  let pfTestingTotal = $state(0);
  let menuOpen = $state(false);

  async function listModels() {
    const base_url = pfBaseUrl.trim();
    if (!base_url) { showToast('Enter an endpoint', 'error'); return; }
    pfBusy = true;
    pfError = '';
    pfModels = [];
    pfResult = {};
    try {
      const r = await fetch('/api/providers/preflight/models', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ base_url, api_key: pfApiKey.trim() }),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(apiError(d, 'HTTP ' + r.status));
      if ((d as { error?: unknown }).error) {
        pfError = apiError(d, '');
        showToast(pfError, 'error');
        return;
      }
      pfModels = (d as { models?: PfModel[] }).models || [];
      showToast('Found ' + pfModels.length + (pfModels.length === 1 ? ' model' : ' models'), pfModels.length ? 'success' : 'info');
    } catch (e) {
      pfError = (e as Error).message;
      showToast('Fetch failed: ' + pfError, 'error');
    } finally {
      pfBusy = false;
    }
  }

  async function testModel(m: PfModel) {
    const base_url = pfBaseUrl.trim();
    if (!base_url) { showToast('Enter an endpoint', 'error'); return; }
    pfTesting = m.id;
    try {
      const r = await fetch('/api/providers/preflight/models/' + encodeURIComponent(m.id) + '/test', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ base_url, api_key: pfApiKey.trim() }),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(apiError(d, 'HTTP ' + r.status));
      const body = d as { valid?: unknown; latency_ms?: unknown; message?: unknown };
      pfResult = {
        ...pfResult,
        [m.id]: { ok: body.valid === true, latency: body.latency_ms as number | null, message: String(body.message || '') },
      };
    } catch (e) {
      pfResult = { ...pfResult, [m.id]: { ok: false, latency: null, message: (e as Error).message } };
    } finally {
      pfTesting = null;
    }
  }

  async function testAllModels() {
    if (pfTestingAll || !pfModels.length) return;
    pfTestingAll = true;
    pfTestingTotal = pfModels.length;
    try {
      for (let i = 0; i < pfModels.length; i++) {
        pfTestingIndex = i + 1;
        await testModel(pfModels[i]);
      }
    } finally {
      pfTestingAll = false;
      pfTestingIndex = 0;
      pfTestingTotal = 0;
    }
  }

  function testAllPct(): number {
    return pfTestingTotal ? Math.round((pfTestingIndex / pfTestingTotal) * 100) : 0;
  }

  function pfSummary() {
    const all = pfModels.map((m) => pfResult[m.id]).filter(Boolean);
    const ok = all.filter((r) => r.ok).length;
    return { total: pfModels.length, tested: all.length, ok, fail: all.length - ok };
  }

  function pfPrefix(id: string): string {
    const i = String(id || '').indexOf('/');
    return i > 0 ? id.slice(0, i) : '';
  }

  function pfBaseId(id: string): string {
    const i = String(id || '').indexOf('/');
    return i >= 0 ? id.slice(i + 1) : id;
  }

  function copyActiveModels() {
    const active = pfModels
      .filter((m) => pfResult[m.id] && pfResult[m.id].ok)
      .map((m) => m.id);
    if (!active.length) { showToast('No active models to copy', 'info'); return; }
    navigator.clipboard.writeText(active.join('\n'))
      .then(() => showToast('Copied ' + active.length + (active.length === 1 ? ' active model' : ' active models'), 'success'))
      .catch(() => showToast('Copy blocked by the browser', 'error'));
}

  async function deleteFailedModels() {
    const failedIds = new Set(
      pfModels
        .filter((m) => pfResult[m.id] && !pfResult[m.id].ok)
        .map((m) => m.id),
    );
    if (!failedIds.size) return;
    const ok = await showConfirm(
      'Delete failed models',
      'Delete ' + failedIds.size + (failedIds.size === 1 ? ' failed model' : ' failed models') + ' from this check? This cannot be undone.',
      'Delete',
      { tone: 'danger' },
    );
    if (!ok) return;
    pfModels = pfModels.filter((m) => !failedIds.has(m.id));
    pfResult = Object.fromEntries(
      Object.entries(pfResult).filter(([id]) => !failedIds.has(id)),
    );
    showToast('Deleted ' + failedIds.size + (failedIds.size === 1 ? ' failed model' : ' failed models'), 'success');
  }
</script>

<div class="ui-page fetch-page">
  <header class="ui-page-head fetch-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">Gateway / Fetching</span>
      <h1 class="ui-page-title">Model discovery</h1>
      <p class="ui-page-sub">Pull the catalog from any OpenAI-compatible endpoint.</p>
    </div>
  </header>
  <section class="ui-card fetch-endpoint-card" aria-labelledby="fetch-endpoint-title">
    <div class="ui-card-head">
      <h2 id="fetch-endpoint-title" class="ui-card-title">Endpoint</h2>
    </div>
    <form onsubmit={(e) => { e.preventDefault(); listModels(); }} class="ui-card-body fetch-endpoint-form">
      <div class="fetch-fields">
        <div class="ui-field">
          <label for="pfBaseUrl">Endpoint</label>
          <input id="pfBaseUrl" bind:value={pfBaseUrl} type="text" class="ui-input ui-mono" spellcheck="false" placeholder="https://upstream.example.com/v1">
        </div>
        <div class="ui-field">
          <label for="pfApiKey">API Key</label>
          <input id="pfApiKey" bind:value={pfApiKey} type="password" autocomplete="off" class="ui-input" spellcheck="false" placeholder="rr_nokey_**********">
        </div>
      </div>
      <div class="fetch-form-actions">
        <button type="submit" class="ui-btn ui-btn-primary" class:is-loading={pfBusy} disabled={pfBusy}>
          <span>{pfBusy ? 'Fetching' : 'Fetch models'}</span>
        </button>
      </div>
      {#if pfError}
        <div class="inline-error" role="alert">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5v.5"/></svg>
          <span class="inline-error-text">{pfError}</span>
        </div>
      {/if}
    </form>
  </section>
  {#if !pfModels.length}
    <section class="ui-card" aria-labelledby="fetch-empty-title">
      <div class="ui-card-head">
        <h2 id="fetch-empty-title" class="ui-card-title">Model</h2>
      </div>
      <div class="ui-card-body fetch-models-body">
        {#if pfBusy}
          <div class="pf-skel" aria-hidden="true">
            {#each [0, 1, 2] as i (i)}
              <div class="pf-skel-row">
                <div class="pf-skel-id">
                  <span class="skeleton skeleton-line"></span>
                  <span class="skeleton skeleton-line-sm"></span>
                </div>
                <span class="skeleton pf-skel-meta"></span>
                <span class="skeleton pf-skel-cta"></span>
              </div>
            {/each}
          </div>
        {:else if pfError}
          <div class="inline-error" role="alert">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5v.5"/></svg>
            <span class="inline-error-text">{pfError}</span>
          </div>
        {:else}
          <div class="state-empty">
            <span class="state-empty-icon">
              <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3l8 4.5v9L12 21l-8-4.5v-9L12 3z"/><path d="M12 12l8-4.5M12 12v9M12 12L4 7.5"/></svg>
            </span>
            <p class="state-empty-title">No models yet</p>
            <p class="state-empty-text">Enter an endpoint above, then fetch.</p>
          </div>
        {/if}
      </div>
    </section>
  {/if}
  {#if pfModels.length}
    <section class="ui-card fetch-models-card" aria-labelledby="fetch-models-title">
      <div class="ui-card-head fetch-models-head">
        <div class="fetch-models-id">
          <h2 id="fetch-models-title" class="ui-card-title">
            Model
            <span class="ui-badge ui-badge-neutral ui-num">{fmt.number(pfModels.length)}</span>
          </h2>
          <p class="fetch-models-sub">Tested against the endpoint above.</p>
        </div>
        <div class="ui-page-actions">
          <button type="button" onclick={() => testAllModels()} class="ui-btn ui-btn-secondary ui-btn-sm" class:is-loading={pfTestingAll} disabled={pfTestingAll}>
            <span class:ui-num={pfTestingAll}>{pfTestingAll ? ('Testing ' + pfTestingIndex + '/' + pfTestingTotal) : 'Test all'}</span>
          </button>
          <button type="button" onclick={() => copyActiveModels()} class="ui-btn ui-btn-ghost ui-btn-sm" disabled={!pfSummary().ok} title="Copy active model IDs">Copy active</button>
          <div class="ui-menu-wrap" use:clickOutside={() => (menuOpen = false)}>
            <button type="button" class="ui-icon-btn ui-icon-btn-sm" onclick={() => (menuOpen = !menuOpen)} aria-expanded={menuOpen} aria-label="More actions">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="12" cy="5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="19" r="1.7"/></svg>
            </button>
            {#if menuOpen}
              <div class="ui-menu">
                <button type="button" class="is-danger" onclick={() => { deleteFailedModels(); menuOpen = false; }} disabled={!pfSummary().fail} title="Delete failed models">Delete failed</button>
              </div>
            {/if}
          </div>
        </div>
      </div>
      <div class="ui-card-body fetch-models-body">
        {#if pfSummary().tested || pfTestingAll}
          <div class="fetch-progress-row">
            {#if pfSummary().tested}
              <div class="ui-summary">
                <span>Tested <b>{fmt.number(pfSummary().tested)}</b> of <b>{fmt.number(pfSummary().total)}</b></span>
                <span>Passed <b>{fmt.number(pfSummary().ok)}</b></span>
                <span>Failed <b>{fmt.number(pfSummary().fail)}</b></span>
              </div>
            {/if}
            {#if pfTestingAll}
              <div class="fetch-progress">
                <div class="ui-progress flex-1" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={testAllPct()} aria-label="Test-all progress">
                  <span style={`width: ${testAllPct()}%`}></span>
                </div>
                <span class="pf-pct ui-num">{testAllPct()}%</span>
              </div>
            {/if}
          </div>
        {/if}
        <div class="fetch-models-list divide-y divide-line">
          {#each pfModels as m (m.id)}
            <div class="pf-row">
              <div class="fetch-row-id">
                <div class="flex items-center gap-2 min-w-0">
                  {#if pfPrefix(m.id)}
                    <span class="pf-tag">{pfPrefix(m.id)}</span>
                  {/if}
                  <span class="fetch-row-name">{pfBaseId(m.id)}</span>
                </div>
                {#if m.display_name && m.display_name !== m.id}
                  <div class="fetch-row-sub ui-muted">{m.display_name}</div>
                {/if}
              </div>
              {#if m.context_window}
                <div class="fetch-row-ctx ui-num ui-muted">{fmt.number(m.context_window)} context</div>
              {/if}
              {#if pfResult[m.id]}
                {#if pfResult[m.id].ok}
                <span class="ui-status ui-status-ok">{pfDuration(pfResult[m.id].latency)}</span>
                {:else}
                  <span class="ui-status ui-status-danger" title={pfResult[m.id].message || ''}>Failed</span>
                {/if}
              {:else}
                <span class="ui-status ui-status-idle">Not tested</span>
              {/if}
              <button type="button" onclick={() => testModel(m)} class="ui-btn ui-btn-ghost ui-btn-sm fetch-row-cta" class:is-loading={pfTesting === m.id} disabled={pfTesting === m.id}>
                <span>{pfTesting === m.id ? 'Testing' : 'Test'}</span>
              </button>
            </div>
          {/each}
        </div>
      </div>
    </section>
  {/if}
</div>
