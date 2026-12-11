<script lang="ts">
  import { onMount, tick } from 'svelte';
  import {
    fetchLogs,
    fmtClock,
    fmtDate,
    fmtDuration,
    fmtNumber,
    type PublicLog,
  } from '../lib/public-api';

  /** The view never scrolls, so the page size is whatever fits the card:
   *  measured from the rendered header and one row, so the phone card layout
   *  (much taller rows) is counted correctly too. */
  const LIMIT_MIN = 1;
  const LIMIT_MAX = 25;
  let pageSize = $state(10);
  const LIVE_THROTTLE_MS = 1_500;
  const STATUS_OPTIONS = ['all', '2xx', '4xx', '5xx'] as const;
  const PERIOD_OPTIONS = ['1h', '24h', '7d', 'all'] as const;
  const DEFAULT_STATUS = 'all';
  const DEFAULT_PERIOD = '24h';

  /** Model cell shows the leaf name only: 'sonami/mis/zai-glm-5-3-flash' -> 'zai-glm-5-3-flash'. */
  function modelLeaf(model: string | null | undefined): string {
    const m = (model || '').trim();
    if (!m) return '-';
    const slash = m.lastIndexOf('/');
    return slash >= 0 ? m.slice(slash + 1) || m : m;
  }

  let rows = $state<PublicLog[]>([]);
  let total = $state(0);
  let loading = $state(true);
  let error = $state('');
  let paused = $state(false);
  let page = $state(0);

  let status = $state<string>(DEFAULT_STATUS);
  let period = $state<string>(DEFAULT_PERIOD);
  let scroller: HTMLDivElement | undefined = $state();

  /** Rows that fit the fixed row box without scrolling. */
  function rowsThatFit(): number {
    if (!scroller) return pageSize;
    const head = scroller.querySelector('thead')?.getBoundingClientRect().height ?? 0;
    const tbody = scroller.querySelector('tbody');
    const first = scroller.querySelector('tbody tr');
    if (!tbody || !first) return pageSize;
    const bodyStyle = getComputedStyle(tbody);
    const pad = parseFloat(bodyStyle.paddingTop) + parseFloat(bodyStyle.paddingBottom);
    const gap = parseFloat(getComputedStyle(first).marginBottom) || 0;
    const pitch = first.getBoundingClientRect().height + gap;
    if (pitch <= 0 || Number.isNaN(pitch)) return pageSize;
    const available = scroller.clientHeight - head - pad - 2;
    return Math.max(LIMIT_MIN, Math.min(LIMIT_MAX, Math.floor(available / pitch)));
  }

  /** Resize the page to the box; a change reloads once with the new limit. */
  function refit() {
    // While a request is in flight the table shows the loading placeholder,
    // whose height differs from a data row: measuring it would pick the wrong
    // page size and abort the request that is already on its way.
    if (loading) return;
    const next = rowsThatFit();
    if (next === pageSize) return;
    pageSize = next;
    // A deep link or a paged view keeps its position; only the page size
    // changes, so the fetched offset moves with it.
    load();
  }

  /** Timestamps of rows that appeared since the last load, for the short fade. */
  const newIds = new Set<string>();
  let newTimer: number | undefined;

  function clearNewIds() {
    newIds.clear();
    window.clearTimeout(newTimer);
    newTimer = undefined;
  }

  let controller: AbortController | undefined;
  let sequence = 0;
  let liveTimer: number | undefined;
  let liveQueued = false;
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
    let settled = false;
    loading = true;
    try {
      const result = await fetchLogs(
        { limit: pageSize, offset: page * pageSize, period, status },
        controller.signal,
      );
      if (id !== sequence) return;
      if (page === 0) {
        const previous = new Set(rows.map((row) => row.timestamp));
        const topChanged = rows.length > 0 && result.data[0]?.timestamp !== rows[0]?.timestamp;
        // On the very first load there is nothing to compare against, so the
        // page is not marked new.
        if (rows.length > 0 && topChanged) {
          for (const row of result.data) {
            if (!previous.has(row.timestamp)) newIds.add(row.timestamp);
          }
        }
      }
      rows = result.data;
      total = result.total;
      error = '';
      if (newIds.size && !newTimer) {
        newTimer = window.setTimeout(clearNewIds, 4_000);
      }
      // The box is fixed, so re-measure how many of these rows it holds and
      // reload once if the estimate was off (first paint, viewport resize).
      await tick();
      settled = id === sequence;
    } catch (e) {
      if (id !== sequence || (e as Error).name === 'AbortError') return;
      error = 'Unable to load request logs.';
    } finally {
      if (id === sequence) loading = false;
    }
    // Measure once the rows are painted and `loading` is back to false.
    if (settled) refit();
  }

  /** Restore filters from the query string, ignoring unknown values. */
  function readUrlState() {
    const params = new URLSearchParams(window.location.search);
    const nextStatus = params.get('status');
    if (nextStatus !== null && STATUS_OPTIONS.some((value) => value === nextStatus)) {
      status = nextStatus;
    }
    const nextPeriod = params.get('period');
    if (nextPeriod !== null && PERIOD_OPTIONS.some((value) => value === nextPeriod)) {
      period = nextPeriod;
    }
    const nextPage = Number(params.get('page'));
    if (Number.isInteger(nextPage) && nextPage > 0) page = nextPage - 1;
  }

  /** Mirror the current view into the URL without adding a history entry. */
  function syncUrl() {
    const params = new URLSearchParams();
    if (status !== DEFAULT_STATUS) params.set('status', status);
    if (period !== DEFAULT_PERIOD) params.set('period', period);
    if (page > 0) params.set('page', String(page + 1));
    const query = params.toString();
    const next = `${window.location.pathname}${query ? `?${query}` : ''}${window.location.hash}`;
    const current = `${window.location.pathname}${window.location.search}${window.location.hash}`;
    if (next !== current) history.replaceState(history.state, '', next);
  }

  function applyFilters() {
    page = 0;
    syncUrl();
    load();
  }

  function setStatusFilter(next: string) {
    status = next;
    applyFilters();
  }

  function movePage(delta: number) {
    page = Math.max(0, page + delta);
    syncUrl();
    load();
  }

  function resetFilters() {
    status = DEFAULT_STATUS;
    period = DEFAULT_PERIOD;
    applyFilters();
  }

  onMount(() => {
    readUrlState();
    syncUrl();
    load();
    // The row box size changes with the viewport; refit keeps the page count
    // pinned to it so nothing ever needs to scroll.
    let observer: ResizeObserver | undefined;
    tick().then(() => {
      if (!scroller) return;
      observer = new ResizeObserver(() => refit());
      observer.observe(scroller);
    });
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
      observer?.disconnect();
      window.clearInterval(poll);
      window.clearTimeout(liveTimer);
      events.close();
      controller?.abort();
    };
  });

  const totalPages = $derived(Math.max(1, Math.ceil(total / pageSize)));
  /** True when the status chip or the period select narrows the default view. */
  const filtered = $derived(status !== DEFAULT_STATUS || period !== DEFAULT_PERIOD);
  const firstRow = $derived(total === 0 ? 0 : page * pageSize + 1);
  const lastRow = $derived(page * pageSize + rows.length);
</script>

<section class="wrap page">
  <h1 class="page-title"><span class="accent">Logs</span> Server.</h1>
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

    {#if filtered}
      <button class="btn btn-outline" type="button" onclick={resetFilters}>Reset filter</button>
    {/if}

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
    <!-- Fixed row area: the page size is fitted to it, so it never scrolls. -->
    <div class="table-scroll" bind:this={scroller} role="region" aria-label="Request logs table">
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
          {#if loading && !rows.length}
            <tr>
              <td colspan="6" class="table-empty">Loading logs...</td>
            </tr>
          {:else if !rows.length}
            <tr>
              <td colspan="6" class="table-empty">
                {#if filtered}
                  No requests match this filter.
                  <span class="table-empty-hint">Try All status or a wider period.</span>
                {:else}
                  No requests in this period.
                  <span class="table-empty-hint">Send a request to the gateway and it shows up here.</span>
                {/if}
              </td>
            </tr>
          {:else}
            {#each rows as row}
              <tr class:is-new={newIds.has(row.timestamp)}>
                <td class="mono time" data-label="Timestamp">{fmtDate(row.timestamp)}, {fmtClock(row.timestamp)}</td>
                <td data-label="Model">{modelLeaf(row.model)}</td>
                <td data-label="Status">
                  <span class="status-cell" class:ok={row.status_code < 400} class:warn={row.status_code >= 400 && row.status_code < 500} class:err={row.status_code >= 500}>
                    <span class="dot" aria-hidden="true"></span>{row.status_code}
                  </span>
                </td>
                <td class="num mono" data-label="Latency">{row.latency_ms} ms</td>
                <td class="num mono" data-label="TTFT">{row.ttft_ms === null ? '—' : fmtDuration(row.ttft_ms)}</td>
                <td class="num mono" data-label="Tokens">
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
