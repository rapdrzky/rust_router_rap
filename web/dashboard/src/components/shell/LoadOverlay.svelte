<script lang="ts">
  import { dash } from '../../lib/dash.svelte.ts';
</script>

{#if dash.loading.init}
  <div class="load-overlay" id="loadOverlay" role="status" aria-live="polite" aria-busy="true">
    <div class="load-inner">
      <div
        class="load-ring"
        id="loadRing"
        role="progressbar"
        aria-label="Loading Rap Router"
        aria-valuemin="1"
        aria-valuemax="100"
        aria-valuenow={dash.loadProgress ?? 1}
        aria-valuetext={`${dash.loadProgress ?? 1}%`}
      >
        <svg viewBox="0 0 120 120" aria-hidden="true">
          <circle class="load-ring-track" cx="60" cy="60" r="52"></circle>
          <circle class="load-ring-bar" cx="60" cy="60" r="52"></circle>
        </svg>
        <span class="load-ring-pct" id="loadRingPct" aria-hidden="true">{dash.loadProgress ?? 1}%</span>
      </div>
      <div class="load-copy">
        <h2 class="load-title">Loading Rap Router</h2>
        <div class="ui-progress load-track" aria-hidden="true">
          <span style={`width: ${Math.max(1, Math.min(100, dash.loadProgress ?? 1))}%`}></span>
        </div>
        <p class="load-hint">Preparing overview, providers, and API keys.</p>
      </div>
    </div>
  </div>
{/if}
