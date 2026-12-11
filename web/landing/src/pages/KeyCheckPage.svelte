<script lang="ts">
  import { fmtNumber } from '../lib/public-api';

  interface KeyCheckPolicy {
    daily_quota?: number | null;
    requests_today?: number;
    token_limit?: number | null;
    tokens_used?: number;
    rpm?: number | null;
    concurrency?: number | null;
    providers?: string[];
    scoped_providers?: string[];
    models?: string[];
  }

  interface KeyCheckData {
    id: string;
    name: string;
    class: 'normal' | 'bansos';
    status: string;
    reason: string | null;
    created_at: string;
    expires_at?: string | null;
    is_active: boolean;
    policy: KeyCheckPolicy;
  }

  let apiKey = $state('');
  let inspecting = $state(false);
  let hasErr = $state(false);
  let errMsg = $state('');
  let result = $state<KeyCheckData | null>(null);

  const maskedKey = $derived.by(() => {
    const key = apiKey.trim();
    if (key.length <= 12) return key ? '•'.repeat(key.length) : '';
    return `${key.slice(0, 8)}…${key.slice(-4)}`;
  });

  const active = $derived(Boolean(result?.is_active && result?.status === 'ok'));

  async function inspect(event: SubmitEvent) {
    event.preventDefault();
    const key = apiKey.trim();
    if (!key) {
      hasErr = true;
      errMsg = 'Enter an API key to inspect.';
      result = null;
      return;
    }
    inspecting = true;
    hasErr = false;
    errMsg = '';
    try {
      const res = await fetch('/api/keycheck', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        credentials: 'omit',
        body: JSON.stringify({ api_key: key }),
      });
      const body = await res.json().catch(() => null);
      if (!res.ok) {
        const message =
          body?.error?.message ||
          (res.status === 404
            ? 'No matching key.'
            : res.status === 429
              ? 'Too many attempts. Wait a few minutes.'
              : 'Key inspection failed.');
        throw new Error(message);
      }
      result = body.data as KeyCheckData;
    } catch (e) {
      hasErr = true;
      errMsg = (e as Error).message || 'Key inspection failed.';
      result = null;
    } finally {
      inspecting = false;
    }
  }

  const quotaUsed = $derived.by(() => {
    const p = result?.policy;
    if (!p) return null;
    if (p.daily_quota != null && p.daily_quota > 0) {
      const used = p.requests_today ?? 0;
      return { label: 'Daily requests', value: `${fmtNumber(used)} / ${fmtNumber(p.daily_quota)}`, pct: Math.min(100, Math.round((used / p.daily_quota) * 100)), note: `${Math.max(0, p.daily_quota - used)} requests left today` };
    }
    if (p.token_limit != null && p.token_limit > 0) {
      const used = p.tokens_used ?? 0;
      return { label: 'Lifetime tokens', value: `${fmtNumber(used)} / ${fmtNumber(p.token_limit)}`, pct: Math.min(100, Math.round((used / p.token_limit) * 100)), note: `${fmtNumber(Math.max(0, p.token_limit - used))} tokens left` };
    }
    return null;
  });

  const statusLabel: Record<string, string> = {
    normal: 'Standard key',
    bansos: 'Bansos community key',
  };
</script>

<section class="wrap page">
  <h1 class="page-title">Check <span class="accent">API Key</span></h1>
  <p class="lede">Paste a Rap Router key to see its status, quota, rate limit, and allowed models.</p>

  <div class="inspector card">
    <form class="inspector-form" novalidate onsubmit={inspect}>
      <label class="field inspector-field">
        <span>SECRET</span>
        <span class="inline-row">
          <input
            type="password"
            name="api_key"
            autocomplete="off"
            placeholder="Enter your apikey here"
            aria-describedby="keyErr"
            aria-invalid={hasErr}
            bind:value={apiKey} />
          <button type="submit" class="btn btn-solid" disabled={inspecting}>
            {inspecting ? 'Inspecting…' : 'Inspect Key'}
          </button>
        </span>
      </label>
      {#if hasErr}
        <p class="form-err" id="keyErr" role="alert">{errMsg}</p>
      {/if}
    </form>

    <hr class="rule" />

    {#if !result}
      <div class="empty">
        <p class="empty-title">{inspecting ? 'Inspecting key…' : 'No key inspected yet'}</p>
        <p class="muted">Inspection results appear here: status, quota, rate limit, and allowed models.</p>
      </div>
    {:else}
      <div class="result-head">
        <span class="mono result-key">{maskedKey}</span>
        <span class="pill" class:pill-ok={active}>
          <span class="dot" class:off={!active} aria-hidden="true"></span>
          {active ? 'Active' : result.status} <span class="badge-sep" aria-hidden="true">•</span> {statusLabel[result.class] ?? result.class}
        </span>
      </div>
      {#if result.reason}
        <p class="muted small result-reason">{result.reason}</p>
      {/if}

      <div class="result-grid">
        <div class="result-col">
          <p class="metric-label">Remaining quota</p>
          {#if quotaUsed}
            <p class="result-value">{quotaUsed.value}</p>
            <div class="bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={quotaUsed.pct} aria-label={`${quotaUsed.label} used`}>
              <span style={`width:${quotaUsed.pct}%`}></span>
            </div>
            <p class="muted small">{quotaUsed.note}</p>
          {:else}
            <p class="result-value">Unlimited</p>
            <p class="muted small">This key has no daily quota or token limit.</p>
          {/if}
        </div>

        <div class="result-col">
          <p class="metric-label">Rate limit</p>
          <p class="result-value">{result.policy.rpm != null ? `${fmtNumber(result.policy.rpm)} RPM` : 'No RPM'}</p>
          <p class="muted small">
            Concurrency {result.policy.concurrency != null ? `up to ${fmtNumber(result.policy.concurrency)} parallel` : 'unlimited'}
          </p>
        </div>

        <div class="result-col">
          <p class="metric-label">Allowed models</p>
          {#if result.policy.models && result.policy.models.length > 0}
            <p class="result-value">{result.policy.models.length} model</p>
            <p class="muted small">{result.policy.models.slice(0, 4).join(' • ')}{result.policy.models.length > 4 ? ' • …' : ''}</p>
          {:else}
            <p class="result-value">All models</p>
            <p class="muted small">This key is not restricted to specific models.</p>
          {/if}
          {#if result.policy.providers && result.policy.providers.length > 0}
            <p class="muted small">Providers: {result.policy.providers.join(' • ')}</p>
          {/if}
        </div>
      </div>
    {/if}
  </div>
</section>
