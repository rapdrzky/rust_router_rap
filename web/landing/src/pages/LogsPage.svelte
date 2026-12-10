<script lang="ts">
  import { onMount } from 'svelte';
  import {
    fetchLogs,
    fmtClock,
    fmtDate,
    fmtDuration,
    fmtNumber,
    type PublicLog,
  } from '../lib/public-api';

  const LIMIT = 10;
  const LIVE_THROTTLE_MS = 1_500;

  let rows = $state<PublicLog[]>([]);
  let total = $state(0);
  let loading = $state(true);
  let error = $state('');
  let paused = $state(false);
  let page = $state(0);

  let status = $state('all');
  let period = $state('24h');

  let controller: AbortController | undefined;
  let sequence = 0;
  let liveTimer: number | undefined;
  let liveQueued = false;

  /// Reloads the first page when a new row is written. Bursts are coalesced:
  /// one request at a time, one trailing reload after the throttle window.
  function refreshNewest() {
    if (paused || page !== 0) return;
    if (liveTimer !== undefined) {
      liveQueued = true;
      return;
    }
    load();
    liveTimer = window.setTimeout(() => {
      liveTimer = undefined;
      if (liveQueued) {
        liveQueued = false;
        refreshNewest();
      }
    }, LIVE_THROTTLE_MS);
  }

  async function load() {
    controller?.abort();
    controller = new AbortController();
    const id = ++sequence;
    loading = true;
    try {
      const result = await fetchLogs(
        { limit: LIMIT, offset: page * LIMIT, period, status },
        controller.signal,
      );
      if (id !== sequence) return;
      rows = result.data;
      total = result.total;
      error = '';
    } catch (e) {
      if (id !== sequence || (e as Error).name === 'AbortError') return;
      error = 'Unable to load request logs.';
    } finally {
      if (id === sequence) loading = false;
    }
  }

  function applyFilters() {
    page = 0;
    load();
  }

  function setStatusFilter(next: string) {
    status = next;
    applyFilters();
  }

  function movePage(delta: number) {
    page = Math.max(0, page + delta);
    load();
  }

  onMount(() => {
    load();
    const poll = window.setInterval(() => {
      if (!paused && !loading) load();
    }, 5_000);
    // The gateway publishes every logged usage on this stream, so a new row
    // reaches the top of the first page as soon as it is written.
    const events = new EventSource('/api/public/usages/stream');
    events.addEventListener('usage', (event) => {
      const payload = JSON.parse((event as MessageEvent<string>).data) as {
        row?: unknown;
      };
      if (payload.row) refreshNewest();
    });
    return () => {
      window.clearInterval(poll);
      window.clearTimeout(liveTimer);
      events.close();
      controller?.abort();
    };
  });

  const totalPages = $derived(Math.max(1, Math.ceil(total / LIMIT)));
  const firstRow = $derived(total === 0 ? 0 : page * LIMIT + 1);
  const lastRow = $derived(page * LIMIT + rows.length);
</script>

<section class="wrap page">
  <p class="badge">RAP ROUTER <span class="badge-sep" aria-hidden="true">•</span> LOGS</p>
  <h1 class="page-title">Request <span class="accent">Logs</span></h1>
  <p class="lede">Every gateway call, newest first, with live updates as requests complete.</p>

  <div class="toolbar">
    <div class="chip-group" role="group" aria-label="Filter by status">
      <button
        type="button"
        class="chip"
        class:is-on={status === 'all'}
        aria-pressed={status === 'all'}
        onclick={() => setStatusFilter('all')}>All</button>
      <button
        type="button"
        class="chip chip-ok"
        class:is-on={status === '2xx'}
        aria-pressed={status === '2xx'}
        onclick={() => setStatusFilter('2xx')}>2xx</button>
      <button
        type="button"
        class="chip chip-warn"
        class:is-on={status === '4xx'}
        aria-pressed={status === '4xx'}
        onclick={() => setStatusFilter('4xx')}>4xx</button>
      <button
        type="button"
        class="chip chip-err"
        class:is-on={status === '5xx'}
        aria-pressed={status === '5xx'}
        onclick={() => setStatusFilter('5xx')}>5xx</button>
    </div>

    <label class="period">
      <span class="sr-only">Period</span>
      <select
        value={period}
        onchange={(event) => {
          period = (event.currentTarget as HTMLSelectElement).value;
          applyFilters();
        }}>
        <option value="1h">Last 1 hour</option>
        <option value="24h">Last 24 hours</option>
        <option value="7d">Last 7 days</option>
        <option value="all">All time</option>
      </select>
      <svg class="period-caret" viewBox="0 0 12 12" aria-hidden="true">
        <path d="m3 5 3 3 3-3" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" />
      </svg>
    </label>

    <button
      class="btn btn-outline live-btn"
      type="button"
      aria-pressed={paused}
      onclick={() => {
        paused = !paused;
        if (!paused) load();
      }}>
      <span class="live-dot" class:live-dot-paused={paused} aria-hidden="true"></span>
      {paused ? 'Resume' : 'Pause'}
    </button>
  </div>

  {#if error}
    <div class="alert" role="alert">
      <span>{error}</span>
      <button class="btn btn-outline" type="button" onclick={load}>Retry</button>
    </div>
  {/if}

  <div class="card table-card">
    <!-- Scrollable region: focusable so keyboard users can pan a wide table. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="table-scroll" tabindex="0" role="region" aria-label="Request logs table">
      <table>
        <thead>
          <tr>
            <th scope="col">Timestamp</th>
            <th scope="col">Model</th>
            <th scope="col">Status</th>
            <th scope="col" class="num">Latency</th>
            <th scope="col" class="num">Time to first token</th>
            <th scope="col" class="num">Tokens (in + out + cached)</th>
          </tr>
        </thead>
        <tbody>
          {#if rows.length === 0}
            <tr>
              <td colspan="6" class="table-empty">
                {#if loading}
                  Loading logs...
                {:else}
                  No requests match this filter.
                  <span class="table-empty-hint">Try All status or a wider period.</span>
                {/if}
              </td>
            </tr>
          {:else}
            {#each rows as row}
              <tr>
                <td class="mono time">{fmtDate(row.timestamp)}, {fmtClock(row.timestamp)}</td>
                <td>{row.model || '-'}</td>
                <td>
                  <span class="status-cell" class:ok={row.status_code < 400} class:warn={row.status_code >= 400 && row.status_code < 500} class:err={row.status_code >= 500}>
                    <span class="dot" aria-hidden="true"></span>{row.status_code}
                  </span>
                </td>
                <td class="num mono">{row.latency_ms} ms</td>
                <td class="num mono">{row.ttft_ms === null ? '—' : fmtDuration(row.ttft_ms)}</td>
                <td class="num mono">
                  {fmtNumber(row.prompt_tokens)} + {fmtNumber(row.completion_tokens)} + {fmtNumber(row.cached_tokens)}
                </td>
              </tr>
            {/each}
          {/if}
        </tbody>
      </table>
    </div>
    <div class="table-foot">
      <span class="muted small">
        Showing {firstRow} to {lastRow} of {fmtNumber(total)} requests
        <span class="badge-sep" aria-hidden="true">•</span>
        Page {page + 1} of {fmtNumber(totalPages)}
      </span>
      <div class="pager">
        <button class="btn btn-outline btn-sm" type="button" disabled={page === 0} onclick={() => movePage(-1)}>Previous</button>
        <button class="btn btn-outline btn-sm" type="button" disabled={page + 1 >= totalPages} onclick={() => movePage(1)}>Next</button>
      </div>
    </div>
  </div>
</section>
