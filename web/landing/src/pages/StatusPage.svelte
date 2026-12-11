<script lang="ts">
  import { onMount } from 'svelte';
  import {
    fetchStatus,
    fmtBytes,
    fmtDate,
    fmtDuration,
    fmtNumber,
    fmtUptime,
    type PublicStatus,
    type UptimeDay,
  } from '../lib/public-api';

  let data = $state<PublicStatus | null>(null);
  let error = $state('');
  let controller: AbortController | undefined;

  async function load() {
    controller?.abort();
    controller = new AbortController();
    error = '';
    try {
      data = await fetchStatus(controller.signal);
    } catch (e) {
      if ((e as Error).name !== 'AbortError') error = 'Unable to load gateway status.';
    }
  }

  onMount(() => {
    load();
    const timer = window.setInterval(load, 15_000);
    return () => {
      window.clearInterval(timer);
      controller?.abort();
    };
  });

  const memPct = $derived.by(() => {
    const resources = data?.resources;
    if (!resources || resources.mem_total_bytes <= 0) return null;
    return Math.round((resources.mem_used_bytes / resources.mem_total_bytes) * 1000) / 10;
  });

  type DayState = 'up' | 'down' | 'unknown';
  const dayLabels: Record<DayState, string> = { up: 'Up', down: 'Down', unknown: 'Unknown' };

  function dayState(day: UptimeDay): DayState {
    if (day.down_secs > 0) return 'down';
    if (day.up_secs > 0) return 'up';
    return 'unknown';
  }

  function dayTitle(day: UptimeDay): string {
    return `${fmtDate(day.day)} · ${dayLabels[dayState(day)]}`;
  }

  function checkState(ok: boolean): 'ok' | 'degraded' {
    return ok ? 'ok' : 'degraded';
  }
</script>

<section class="wrap page">
  <h1 class="page-title"><span class="accent">Status</span> Server.</h1>
  {#if error}
    <div class="alert" role="alert">
      <span>{error}</span>
      <button class="btn btn-outline" type="button" onclick={load}>Retry</button>
    </div>
  {:else if !data}
    <div class="metrics" aria-hidden="true">
      {#each [1, 2, 3, 4, 5, 6] as tile (tile)}
        <div class="card metric skeleton-card"><span class="skeleton-line short"></span><span class="skeleton-line"></span></div>
      {/each}
    </div>
  {:else}
    <div class="metrics">
      <div class="card metric">
        <p class="metric-label">Current uptime</p>
        <p class="metric-value">{fmtUptime(data.uptime_secs)}</p>
        <p class="metric-sub">Since the process started</p>
      </div>
      <div class="card metric">
        <p class="metric-label">Last restart</p>
        <p class="metric-value">{data.started_at ? data.started_at.slice(11, 16) : 'Unknown'}</p>
        <p class="metric-sub">
          {data.started_at ? `${fmtDate(data.started_at)} · WIB` : 'No start recorded'}
        </p>
      </div>
      {#if data.resources}
        <div class="card metric">
          <p class="metric-label">CPU usage</p>
          <p class="metric-value">{data.resources.cpu_percent}<span class="unit">%</span></p>
          <p class="metric-sub">{data.resources.cpu_cores} cores</p>
        </div>
        <div class="card metric">
          <p class="metric-label">RAM usage</p>
          <p class="metric-value">{memPct}<span class="unit">%</span></p>
          <p class="metric-sub">
            {fmtBytes(data.resources.mem_used_bytes)} / {fmtBytes(data.resources.mem_total_bytes)}
          </p>
        </div>
      {/if}
    </div>

    <div class="card status-panel">
      <div class="card-head">
        <div><h2 class="card-title">30 day uptime</h2></div>
      </div>
      <div class="card-body">
        <div class="uptime-days" role="list" aria-label="Uptime for the last 30 WIB days">
          {#each data.days as day (day.day)}
            <span
              class="uptime-day"
              data-state={dayState(day)}
              role="listitem"
              title={dayTitle(day)}
              aria-label={dayTitle(day)}
            ></span>
          {/each}
        </div>
        <ul class="uptime-legend">
          <li><span class="uptime-day" data-state="up" aria-hidden="true"></span>Up</li>
          <li><span class="uptime-day" data-state="down" aria-hidden="true"></span>Down</li>
          <li><span class="uptime-day" data-state="unknown" aria-hidden="true"></span>Unknown</li>
        </ul>
      </div>
    </div>

    <div class="card status-panel">
      <div class="card-head">
        <div><h2 class="card-title">Checks</h2></div>
      </div>
      <div class="card-body">
        <ul class="checks">
          <li>
            <span class="dot" data-state={checkState(data.db_ok)} aria-hidden="true"></span>
            <span class="check-name">Database</span>
            <span class="check-state" data-state={checkState(data.db_ok)}>
              {data.db_ok ? `OK · ${fmtDuration(data.db_latency_ms)}` : 'Degraded'}
            </span>
          </li>
          <li>
            <span class="dot" data-state={checkState(data.providers_configured > 0)} aria-hidden="true"></span>
            <span class="check-name">Providers configured</span>
            <span class="check-state" data-state={checkState(data.providers_configured > 0)}>
              {data.providers_configured > 0
                ? `${fmtNumber(data.providers_configured)} configured`
                : 'None configured'}
            </span>
          </li>
          <li>
            <span class="dot" data-state="ok" aria-hidden="true"></span>
            <span class="check-name">Server response</span>
            <span class="check-state" data-state="ok">{fmtDuration(data.server_latency_ms)}</span>
          </li>
        </ul>
      </div>
    </div>
  {/if}
</section>
