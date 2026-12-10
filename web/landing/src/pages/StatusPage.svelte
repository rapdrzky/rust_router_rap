<script lang="ts">
  import { onMount } from 'svelte';
  import {
    fetchStatus,
    fmtBytes,
    fmtDate,
    fmtUptime,
    type PublicStatus,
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
</script>

<section class="wrap page">
  <p class="badge">RAP ROUTER <span class="badge-sep" aria-hidden="true">•</span> STATUS</p>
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
          <p class="metric-sub">{data.resources.cpu_cores} Cores Cpu</p>
        </div>
        <div class="card metric">
          <p class="metric-label">RAM usage</p>
          <p class="metric-value">{memPct}<span class="unit">%</span></p>
          <p class="metric-sub">
            {fmtBytes(data.resources.mem_used_bytes)} - {fmtBytes(data.resources.mem_total_bytes)}
          </p>
        </div>
      {/if}
    </div>

    <div class="card status-panel">
      <div class="card-head">
        <div><h2 class="card-title">Uptime Subsystems</h2></div>
      </div>
      <div class="card-body">
        <ul class="subsystems">
          <li>
            <span class="dot" aria-hidden="true"></span>
            <span class="sub-name">Server</span>
            <span class="sub-state">{data.server_latency_ms} ms</span>
          </li>
        </ul>
      </div>
    </div>
  {/if}
</section>
