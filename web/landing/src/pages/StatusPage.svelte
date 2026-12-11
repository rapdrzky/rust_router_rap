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
      const next = await fetchStatus(controller.signal);
      if (!rangePinned) {
        range = defaultRange(next);
        rangePinned = true;
      }
      data = next;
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

  type RangeKey = '24h' | '7d' | '30d' | '90d';
  type BucketState = 'up' | 'down' | 'unknown';

  interface Bucket {
    id: string;
    hourly: boolean;
    up: number;
    down: number;
    unknown: number;
  }

  const stateLabels: Record<BucketState, string> = { up: 'Up', down: 'Down', unknown: 'Unknown' };
  const rangeOptions: { key: RangeKey; label: string }[] = [
    { key: '24h', label: '24h' },
    { key: '7d', label: '7d' },
    { key: '30d', label: '30d' },
    { key: '90d', label: '90d' },
  ];
  const rangeHours: Record<RangeKey, number | null> = { '24h': 24, '7d': 168, '30d': null, '90d': null };
  const rangeDays: Record<RangeKey, number> = { '24h': 0, '7d': 0, '30d': 30, '90d': 90 };
  const rangeLabels: Record<RangeKey, string> = {
    '24h': 'last 24 hours',
    '7d': 'last 7 days',
    '30d': 'last 30 days',
    '90d': 'last 90 days',
  };

  let range = $state<RangeKey>('30d');
  let rangePinned = false;
  let selected = $state<Bucket | null>(null);

  function setRange(key: RangeKey) {
    range = key;
    rangePinned = true;
    selected = null;
  }

  // A fresh deployment has hours, not months, of history; open on the smallest
  // range that already has enough bars to read instead of a near-empty strip.
  function defaultRange(status: PublicStatus): RangeKey {
    if (status.hours.length <= 24) return '24h';
    if (status.days.length <= 7) return '7d';
    return '30d';
  }

  function bucketState(bucket: Bucket): BucketState {
    if (bucket.down > 0) return 'down';
    if (bucket.up > 0) return 'up';
    return 'unknown';
  }

  const buckets = $derived.by<Bucket[]>(() => {
    if (!data) return [];
    if (range === '24h' || range === '7d') {
      return data.hours.map((hour) => ({
        id: hour.hour,
        hourly: true,
        up: hour.up_secs,
        down: hour.down_secs,
        unknown: hour.unknown_secs,
      }));
    }
    return data.days.map((day) => ({
      id: day.day,
      hourly: false,
      up: day.up_secs,
      down: day.down_secs,
      unknown: day.unknown_secs,
    }));
  });

  const visible = $derived.by(() => {
    const hours = rangeHours[range];
    return hours === null ? buckets.slice(-rangeDays[range]) : buckets.slice(-hours);
  });

  const uptimePct = $derived.by(() => {
    let up = 0;
    let down = 0;
    for (const bucket of visible) {
      up += bucket.up;
      down += bucket.down;
    }
    return up + down > 0 ? (up / (up + down)) * 100 : null;
  });

  // Incidents are capped server-side; the range decides which gaps are recent
  // enough to list. Comparing string prefixes keeps hourly and daily cutoffs
  // aligned without parsing wall-clock timestamps.
  const incidents = $derived.by(() => {
    const cutoff = visible.length > 0 ? visible[0].id : '';
    if (!cutoff || !data) return [];
    return data.incidents
      .filter((incident) => incident.from.slice(0, cutoff.length) >= cutoff)
      .slice(0, 5);
  });

  function bucketLabel(bucket: Bucket): string {
    return bucket.hourly ? `${fmtDate(bucket.id)} ${bucket.id.slice(11, 16)}` : fmtDate(bucket.id);
  }

  function bucketTitle(bucket: Bucket): string {
    const state = bucketState(bucket);
    const detail = state === 'down' ? ` · ${fmtSpan(bucket.down)}` : '';
    return `${bucketLabel(bucket)} · ${stateLabels[state]}${detail}`;
  }

  // Newer bars keep a fixed green; down bars fade with the share of the bucket
  // that was actually lost, so a two-minute restart no longer looks like a
  // whole day offline.
  function barColor(bucket: Bucket): string {
    if (bucket.down > 0) {
      const known = bucket.up + bucket.down;
      const ratio = known > 0 ? bucket.down / known : 1;
      const alpha = 0.35 + 0.55 * Math.min(1, ratio * 3);
      return `rgb(224 36 46 / ${alpha.toFixed(2)})`;
    }
    if (bucket.up > 0) return 'rgb(34 160 86 / 0.75)';
    return 'rgb(245 235 230 / 0.2)';
  }

  function fmtSpan(seconds: number): string {
    if (seconds < 60) return `${Math.max(1, Math.round(seconds))}s`;
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) return `${minutes}m`;
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return `${hours}h ${minutes % 60}m`;
    return `${Math.floor(hours / 24)}d ${hours % 24}h`;
  }

  function incidentLabel(from: string): string {
    return range === '24h' || range === '7d'
      ? `${fmtDate(from)} ${from.slice(11, 16)}`
      : fmtDate(from);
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
      <div class="card-head uptime-head">
        <div>
          <h2 class="card-title">
            Uptime
            {#if uptimePct !== null}
              <span class="uptime-pct">{uptimePct.toFixed(2)}%</span>
            {/if}
          </h2>
          <p class="card-sub">
            {#if data.history_start}
              Since {fmtDate(data.history_start)} · WIB
            {:else}
              No uptime recorded yet
            {/if}
            <span class="uptime-latency">
              DB {data.db_latency_ms.toFixed(1)} ms · API {data.server_latency_ms.toFixed(1)} ms
            </span>
          </p>
        </div>
        <div class="uptime-ranges" role="group" aria-label="Uptime range">
          {#each rangeOptions as option (option.key)}
            <button
              type="button"
              class="uptime-range"
              aria-pressed={range === option.key}
              onclick={() => setRange(option.key)}>{option.label}</button
            >
          {/each}
        </div>
      </div>
      <div class="card-body">
        {#if visible.length === 0}
          <p class="uptime-empty">
            No uptime recorded yet. Bars appear once the gateway has run.
          </p>
        {:else}
          <div class="uptime-days" aria-label="Uptime for the {rangeLabels[range]}">
            {#each visible as bucket (bucket.id)}
              <button
                type="button"
                class="uptime-day"
                style={`--bar-color: ${barColor(bucket)}`}
                data-state={bucketState(bucket)}
                title={bucketTitle(bucket)}
                aria-label={bucketTitle(bucket)}
                aria-pressed={selected?.id === bucket.id}
                onclick={() => (selected = bucket)}
                onfocus={() => (selected = bucket)}
              ></button>
            {/each}
          </div>
          <p class="uptime-detail" aria-live="polite">
            {#if selected}
              {bucketLabel(selected)} · {stateLabels[bucketState(selected)]}{bucketState(selected) ===
              'down'
                ? ` · ${fmtSpan(selected.down)}`
                : ''}
            {:else}
              Select a bar for its day and state.
            {/if}
          </p>
          <ul class="uptime-legend">
            <li><span class="uptime-day" data-state="up" aria-hidden="true"></span>Up</li>
            <li><span class="uptime-day" data-state="down" aria-hidden="true"></span>Down</li>
            <li><span class="uptime-day" data-state="unknown" aria-hidden="true"></span>Unknown</li>
          </ul>
          <p class="uptime-note">
            Uptime tracks the gateway process; upstream failures appear in
            <a href="/logs">Logs</a>.
          </p>
          <h3 class="uptime-incidents-title">Recent downtime</h3>
          {#if incidents.length > 0}
            <ul class="uptime-incidents">
              {#each incidents as incident (incident.from)}
                <li>
                  <span>{incidentLabel(incident.from)}</span>
                  <span class="uptime-incident-secs">{fmtSpan(incident.secs)}</span>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="uptime-incidents-empty">No downtime in this range.</p>
          {/if}
        {/if}
      </div>
    </div>

  {/if}
</section>
