<script lang="ts">
  import { onMount } from 'svelte';
  import { request } from '../../lib/api';
  import { dateTime } from '../../lib/format';

  interface AuditRow {
    id: string;
    ts: string;
    severity: string;
    category: string;
    action: string;
    outcome: string;
    message: string;
    reason: string | null;
    key_name: string | null;
    client_ip: string | null;
    client_region: string | null;
    method: string | null;
    path: string | null;
    details_json: string;
  }

  interface AuditResponse {
    data: AuditRow[];
    total: number;
    limit: number;
    offset: number;
    has_more: boolean;
  }

  const PAGE = 50;
  let rows = $state<AuditRow[]>([]);
  let total = $state(0);
  let offset = $state(0);
  let loading = $state(true);
  let error = $state('');
  let severity = $state('');
  let category = $state('');
  let outcome = $state('');
  let query = $state('');
  let expanded = $state<Record<string, boolean>>({});

  const SEVERITIES = [
    { value: '', label: 'All severities' },
    { value: 'alert', label: 'Alert' },
    { value: 'warn', label: 'Warning' },
    { value: 'notice', label: 'Notice' },
  ];
  const CATEGORIES = [
    { value: '', label: 'All categories' },
    { value: 'access', label: 'Access' },
    { value: 'rate', label: 'Rate' },
    { value: 'key', label: 'Key' },
    { value: 'provider', label: 'Provider' },
    { value: 'config', label: 'Config' },
  ];
  const OUTCOMES = [
    { value: '', label: 'All outcomes' },
    { value: 'allow', label: 'Allow' },
    { value: 'deny', label: 'Deny' },
    { value: 'error', label: 'Error' },
  ];

  const hasMore = $derived(offset + rows.length < total);

  async function load(next = offset) {
    loading = true;
    error = '';
    const params = new URLSearchParams({
      limit: String(PAGE),
      offset: String(next),
    });
    if (severity) params.set('severity', severity);
    if (category) params.set('category', category);
    if (outcome) params.set('outcome', outcome);
    if (query.trim()) params.set('q', query.trim());
    try {
      const body = (await request('/api/audit?' + params.toString())) as AuditResponse;
      rows = Array.isArray(body.data) ? body.data : [];
      total = Number(body.total) || 0;
      offset = Number(body.offset) || 0;
      expanded = {};
    } catch (e) {
      error = 'Failed to load audit log: ' + (e as Error).message;
    } finally {
      loading = false;
    }
  }

  function applyFilters() {
    void load(0);
  }

  function clearFilters() {
    severity = '';
    category = '';
    outcome = '';
    query = '';
    void load(0);
  }

  function toggleDetail(id: string) {
    expanded = { ...expanded, [id]: !expanded[id] };
  }

  function detailsText(row: AuditRow): string {
    try {
      return JSON.stringify(JSON.parse(row.details_json), null, 2);
    } catch {
      return row.details_json;
    }
  }

  function severityClass(value: string): string {
    if (value === 'alert') return 'ui-badge ui-badge-danger';
    if (value === 'warn') return 'ui-badge ui-badge-warn';
    return 'ui-badge ui-badge-info';
  }

  function outcomeClass(value: string): string {
    if (value === 'deny') return 'ui-badge ui-badge-danger';
    if (value === 'error') return 'ui-badge ui-badge-warn';
    return 'ui-badge ui-badge-ok';
  }

  function rangeStart(): number {
    return total === 0 ? 0 : offset + 1;
  }

  function rangeEnd(): number {
    return Math.min(offset + rows.length, total);
  }

  onMount(() => {
    void load(0);
  });
</script>

<div class="ui-page">
  <header class="ui-page-head">
    <div class="min-w-0">
      <span class="page-head-kicker">System / Audit</span>
      <h1 class="ui-page-title">Audit log</h1>
      <p class="ui-page-sub">
        Trail of configuration changes, API keys, dashboard access, and rate limit denials.
        Audit rows are append-only.
      </p>
    </div>
    <div class="ui-page-actions">
      <span class="ui-summary"><span><b>{total}</b> events</span></span>
      <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={() => load()} disabled={loading}>
        {loading ? 'Loading...' : 'Reload'}
      </button>
    </div>
  </header>

  <section class="ui-panel" aria-labelledby="audit-list-title">
    <div class="ui-panel-head audit-head">
      <div class="min-w-0">
        <h2 id="audit-list-title" class="ui-panel-title">Audit history</h2>
        <p class="ui-panel-sub" aria-live="polite">
          {total === 0 ? 'No events yet.' : `${rangeStart()}-${rangeEnd()} of ${total} events.`}
        </p>
      </div>
      <div class="audit-toolbar">
        <div class="ui-search">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="8" /><path d="m21 21-4.35-4.35" /></svg>
          <label class="sr-only" for="auditSearch">Search audit log</label>
          <input
            id="auditSearch"
            type="search"
            class="ui-input ui-input-sm"
            placeholder="Search action, message, key, path"
            bind:value={query}
            onkeydown={(e) => { if (e.key === 'Enter') applyFilters(); }}
          />
        </div>
        <label class="sr-only" for="auditSeverity">Filter by severity</label>
        <select id="auditSeverity" class="ui-select ui-input-sm audit-select" bind:value={severity}>
          {#each SEVERITIES as item (item.value)}
            <option value={item.value}>{item.label}</option>
          {/each}
        </select>
        <label class="sr-only" for="auditCategory">Filter by category</label>
        <select id="auditCategory" class="ui-select ui-input-sm audit-select" bind:value={category}>
          {#each CATEGORIES as item (item.value)}
            <option value={item.value}>{item.label}</option>
          {/each}
        </select>
        <label class="sr-only" for="auditOutcome">Filter by outcome</label>
        <select id="auditOutcome" class="ui-select ui-input-sm audit-select" bind:value={outcome}>
          {#each OUTCOMES as item (item.value)}
            <option value={item.value}>{item.label}</option>
          {/each}
        </select>
        <button type="button" class="ui-btn ui-btn-sm" onclick={applyFilters} disabled={loading}>Apply</button>
        <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm" onclick={clearFilters} disabled={loading}>Clear</button>
      </div>
    </div>

    <div class="ui-panel-body audit-body">
      {#if loading}
        <div class="audit-skeleton" aria-hidden="true">
          {#each Array(6) as _}
            <div class="audit-skeleton-row">
              <span class="skeleton skeleton-line audit-sk-when"></span>
              <span class="skeleton skeleton-line audit-sk-action"></span>
              <span class="skeleton skeleton-line audit-sk-message"></span>
            </div>
          {/each}
        </div>
      {:else if error}
        <div class="inline-error" role="alert">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="M12 8v5M12 16.5v.5" /></svg>
          <span class="inline-error-text">{error}</span>
          <button type="button" class="ui-btn ui-btn-sm" onclick={() => load()}>Try again</button>
        </div>
      {:else if !rows.length}
        <div class="state-empty">
          <span class="state-empty-icon" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4 4h16v16H4z" /><path d="M8 9h8M8 13h8M8 17h5" /></svg>
          </span>
          <p class="state-empty-title">No audit events yet</p>
          <p class="state-empty-text">
            {severity || category || outcome || query ? 'No events match these filters.' : 'Events will appear after a configuration change, key change, or dashboard access.'}
          </p>
          {#if severity || category || outcome || query}
            <button type="button" class="ui-btn ui-btn-sm" onclick={clearFilters}>Clear filters</button>
          {/if}
        </div>
      {:else}
        <div class="ui-table-wrap">
          <table class="ui-table audit-table">
            <thead>
              <tr>
                <th scope="col">Time</th>
                <th scope="col">Action</th>
                <th scope="col">Outcome</th>
                <th scope="col">Key</th>
                <th scope="col">Client</th>
                <th scope="col">Message</th>
                <th scope="col"><span class="sr-only">Detail</span></th>
              </tr>
            </thead>
            <tbody>
              {#each rows as row (row.id)}
                <tr>
                  <td data-label="Time" class="cell-mono audit-when">{dateTime(row.ts)}</td>
                  <td data-label="Action">
                    <span class="audit-action">{row.action}</span>
                    <span class="audit-category">{row.category}</span>
                  </td>
                  <td data-label="Outcome">
                    <span class={outcomeClass(row.outcome)}>{row.outcome}</span>
                    <span class={severityClass(row.severity)}>{row.severity}</span>
                  </td>
                  <td data-label="Key" class="audit-key">{row.key_name ?? '-'}</td>
                  <td data-label="Client" class="audit-client">
                    <span>{row.client_ip ?? '-'}</span>
                    {#if row.client_region}<span class="audit-sub">{row.client_region}</span>{/if}
                  </td>
                  <td data-label="Message" class="audit-message">
                    <span>{row.message}</span>
                    {#if row.reason}<span class="audit-sub">{row.reason}</span>{/if}
                  </td>
                  <td class="audit-detail-cell">
                    <button
                      type="button"
                      class="ui-btn ui-btn-ghost ui-btn-sm"
                      aria-expanded={!!expanded[row.id]}
                      aria-controls={`audit-detail-${row.id}`}
                      onclick={() => toggleDetail(row.id)}
                    >
                      {expanded[row.id] ? 'Close' : 'Details'}
                    </button>
                  </td>
                </tr>
                {#if expanded[row.id]}
                  <tr class="audit-detail-row">
                    <td colspan="7" id={`audit-detail-${row.id}`}>
                      {#if row.method || row.path}
                        <p class="audit-request">{row.method ?? ''} {row.path ?? ''}</p>
                      {/if}
                      <pre class="ui-code">{detailsText(row)}</pre>
                    </td>
                  </tr>
                {/if}
              {/each}
            </tbody>
          </table>
        </div>
        <div class="audit-foot">
          <span class="ui-summary">
            <span><b>{rangeStart()}</b>-<b>{rangeEnd()}</b> of <b>{total}</b></span>
          </span>
          <div class="ui-page-actions">
            <button type="button" class="ui-btn ui-btn-sm" disabled={offset === 0 || loading} onclick={() => load(Math.max(0, offset - PAGE))}>Previous</button>
            <button type="button" class="ui-btn ui-btn-sm" disabled={!hasMore || loading} onclick={() => load(offset + PAGE)}>Next</button>
          </div>
        </div>
      {/if}
    </div>
  </section>
</div>

<style>
  .audit-head {
    align-items: stretch;
    flex-direction: column;
    gap: var(--space-3);
  }
  .audit-toolbar {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    justify-content: flex-start;
  }
  .audit-toolbar .ui-search { max-width: 260px; }
  .audit-select { width: auto; min-width: 112px; }
  .audit-body { padding: 0; }
  .audit-when { white-space: nowrap; }
  .audit-action { display: block; color: var(--text); font-weight: 600; }
  .audit-category, .audit-sub {
    display: block;
    color: var(--text-muted);
    font-size: var(--text-xs);
    line-height: var(--leading-xs);
  }
  .audit-key, .audit-client { color: var(--text-muted); font-family: var(--font-mono); font-size: var(--text-xs); }
  .audit-message { white-space: normal; min-width: 240px; }
  .audit-detail-cell { width: 1%; white-space: nowrap; text-align: right; }
  .audit-detail-row td { padding: var(--space-3) var(--space-4); background: var(--surface-1); }
  .audit-detail-row .ui-code { margin: 0; max-height: 320px; overflow: auto; }
  .audit-request { margin: 0 0 var(--space-2); font: 500 var(--text-xs)/var(--leading-xs) var(--font-mono); color: var(--text-muted); }
  .audit-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    padding: var(--space-3) var(--space-4);
    border-top: 1px solid var(--line);
  }
  .audit-skeleton { padding: var(--space-3) var(--space-4); }
  .audit-skeleton-row {
    display: grid;
    grid-template-columns: 150px 220px minmax(0, 1fr);
    gap: var(--space-4);
    padding: var(--space-3) 0;
    border-bottom: 1px solid var(--line-soft);
  }
  .audit-sk-when { width: 80%; }
  .audit-sk-action { width: 70%; }
  .audit-sk-message { width: 55%; }
  @media (max-width: 900px) {
    .audit-toolbar { justify-content: flex-start; width: 100%; }
    .audit-select { flex: 1 1 132px; }
    .audit-table thead { display: none; }
    .audit-table, .audit-table tbody, .audit-table tr, .audit-table td { display: block; width: 100%; }
    .audit-table tbody tr {
      padding: var(--space-3) var(--space-4);
      border-bottom: 1px solid var(--line-soft);
    }
    .audit-table tbody tr:hover { background: transparent; }
    .audit-table td {
      display: grid;
      grid-template-columns: 88px minmax(0, 1fr);
      gap: var(--space-3);
      padding: 3px 0;
      border: 0;
      white-space: normal;
    }
    .audit-table td::before {
      content: attr(data-label);
      font: 600 var(--text-2xs)/var(--leading-2xs) var(--font-mono);
      letter-spacing: var(--label-tracking-caps);
      text-transform: uppercase;
      color: var(--text-faint);
      padding-top: 2px;
    }
    .audit-table .audit-detail-cell { display: block; padding-top: var(--space-2); text-align: left; }
    .audit-table .audit-detail-cell::before { display: none; }
    .audit-detail-row td { display: block; padding: 0; }
    .audit-detail-row td::before { display: none; }
    .audit-detail-row .ui-code { max-height: 260px; }
    .audit-skeleton-row { grid-template-columns: 1fr; gap: var(--space-2); }
    .audit-foot { align-items: flex-start; flex-direction: column; }
  }
</style>
