<script lang="ts">
  import { onMount } from 'svelte';
  import { fetchBansos, fmtNumber, type Bansos } from '../lib/public-api';

  let data = $state<Bansos | null>(null);
  let error = $state('');
  let copyState = $state<'idle' | 'copied' | 'failed'>('idle');
  let controller: AbortController | undefined;

  async function load() {
    controller?.abort();
    controller = new AbortController();
    error = '';
    try {
      data = await fetchBansos(controller.signal);
    } catch (e) {
      if ((e as Error).name !== 'AbortError') error = 'Unable to load bansos data.';
    }
  }

  async function copyKey() {
    if (!data?.key) return;
    try {
      await navigator.clipboard.writeText(data.key);
      copyState = 'copied';
    } catch {
      copyState = 'failed';
    }
    window.setTimeout(() => (copyState = 'idle'), 2500);
  }

  onMount(() => {
    load();
    const timer = window.setInterval(load, 30_000);
    return () => {
      window.clearInterval(timer);
      controller?.abort();
    };
  });

  const quotaPct = $derived.by(() => {
    const quota = data?.limits?.daily_quota;
    if (!quota || quota <= 0) return null;
    return Math.min(100, Math.round(((data?.usage?.requests_today ?? 0) / quota) * 100));
  });
</script>

<section class="wrap page">
  <p class="badge">RAP ROUTER <span class="badge-sep" aria-hidden="true">•</span> BANSOS</p>
  <h1 class="page-title"><span class="accent">Bansos</span> Daily.</h1>
  {#if error}
    <div class="alert" role="alert">
      <span>{error}</span>
      <button class="btn btn-outline" type="button" onclick={load}>Retry</button>
    </div>
  {:else if !data}
    <div class="grid-2" aria-hidden="true">
      <div class="card skeleton-card"><span class="skeleton-line"></span><span class="skeleton-line short"></span></div>
      <div class="card skeleton-card"><span class="skeleton-line"></span><span class="skeleton-line short"></span></div>
    </div>
  {:else if !data.available}
    <div class="grid-2">
      <div class="card">
        <div class="card-head">
          <div><h2 class="card-title">Bansos Key Active</h2><p class="card-sub">Public community key</p></div>
        </div>
        <div class="card-body empty">
          <p class="empty-title">Not available yet</p>
          <p class="muted small">
            {#if data.reason === 'key_not_active'}
              The owner-configured key is no longer active.
            {:else if data.reason === 'not_published'}
              {data.active_keys ?? 1} active bansos key exists, but the public key has not been published yet.
            {:else}
              No public bansos key has been published yet.
            {/if}
          </p>
        </div>
      </div>
      <div class="card">
        <div class="card-head">
          <div><h2 class="card-title">Bansos Key Limits</h2><p class="card-sub">Quota and rate restrictions</p></div>
        </div>
        <div class="card-body empty">
          <p class="empty-title">Not available yet</p>
          <p class="muted small">Limits appear once a bansos key is published.</p>
        </div>
      </div>
    </div>
  {:else}
    <div class="grid-2">
      <div class="card">
        <div class="card-head">
          <div><h2 class="card-title">Bansos Key Active</h2><p class="card-sub">Public community key</p></div>
        </div>
        <div class="card-body">
          <div class="keybox">
            <code>{data.key}</code>
            <button class="btn btn-outline" type="button" onclick={copyKey}>
              <svg viewBox="0 0 16 16" aria-hidden="true" class="icon">
                <rect x="5" y="5" width="8" height="9" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.4" />
                <path d="M11 5V3.5A1.5 1.5 0 0 0 9.5 2H3.5A1.5 1.5 0 0 0 2 3.5v7A1.5 1.5 0 0 0 3.5 12H5" fill="none" stroke="currentColor" stroke-width="1.4" />
              </svg>
              {copyState === 'copied' ? 'Copied' : copyState === 'failed' ? 'Copy failed' : 'Copy'}
            </button>
          </div>
          {#if copyState === 'failed'}
            <p class="field-error">Clipboard access was denied by the browser. Select the key text and copy manually.</p>
          {/if}
          <p class="status-line"><span class="dot" aria-hidden="true"></span>Active <span class="badge-sep" aria-hidden="true">•</span> Public key</p>
          <p class="muted small">Configured by the platform owner for open access. No registration required.</p>
          <pre class="codeblock small-code"><code>client = OpenAI(
    base_url=<span class="tok-str">"https://router.rapzky.dev/v1"</span>,
    api_key=<span class="tok-str">"<span class="tok-key">{data.key}</span>"</span>,
)</code></pre>
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <div><h2 class="card-title">Bansos Key Limits</h2><p class="card-sub">Quota and rate restrictions</p></div>
        </div>
        <div class="card-body">
          {#if quotaPct !== null}
            <div class="quota">
              <div class="quota-head">
                <span>Daily requests</span>
                <span class="mono">{fmtNumber(data.usage?.requests_today ?? 0)} / {fmtNumber(data.limits?.daily_quota ?? 0)}</span>
              </div>
              <div class="bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={quotaPct} aria-label="Daily request quota used">
                <span style={`width:${quotaPct}%`}></span>
              </div>
              <p class="muted small">{quotaPct}% daily quota used</p>
            </div>
          {:else}
            <p class="muted small">No daily request quota.</p>
          {/if}

          <ul class="specs">
            <li><span>Rate limit</span><span class="mono">{data.limits?.rpm != null ? `${fmtNumber(data.limits.rpm)} requests per minute` : 'Unlimited'}</span></li>
            <li><span>Request quota</span><span class="mono">{data.limits?.daily_quota != null ? `${fmtNumber(data.limits.daily_quota)} requests daily` : 'Unlimited'}</span></li>
            <li><span>Concurrency</span><span class="mono">{data.limits?.concurrency != null ? `Max ${fmtNumber(data.limits.concurrency)} parallel` : 'Unlimited'}</span></li>
            <li><span>Lifetime tokens</span><span class="mono">{data.limits?.token_limit != null ? `${fmtNumber(data.usage?.tokens_today ?? 0)} today, limit ${fmtNumber(data.limits.token_limit)}` : `${fmtNumber(data.usage?.tokens_today ?? 0)} today`}</span></li>
            {#if data.limits?.expires_at}
              <li><span>Expiry</span><span class="mono">{data.limits.expires_at}</span></li>
            {/if}
          </ul>
        </div>
      </div>
    </div>
  {/if}
</section>
