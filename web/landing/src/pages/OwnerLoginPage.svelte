<script lang="ts">
  import BrandMark from '../components/BrandMark.svelte';

  // The login page serves two audiences: dashboard users (API key) and the
  // gateway owner (admin password). Users are the common case, so they are the
  // default; the owner flips the mode with the link below the form.
  let mode = $state<'owner' | 'key'>('key');
  let credential = $state('');
  let showPw = $state(false);
  let submitting = $state(false);
  let hasErr = $state(false);
  let errMsg = $state('');

  function switchMode() {
    mode = mode === 'owner' ? 'key' : 'owner';
    credential = '';
    showPw = false;
    hasErr = false;
    errMsg = '';
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (submitting) return;
    if (!credential.trim()) {
      hasErr = true;
      errMsg = mode === 'owner' ? 'Enter the admin password.' : 'Enter your API key.';
      return;
    }
    submitting = true;
    hasErr = false;
    errMsg = '';
    const owner = mode === 'owner';
    try {
      const res = await fetch(owner ? '/api/login' : '/api/user/session', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify(owner ? { password: credential } : { api_key: credential }),
      });
      const body = await res.json().catch(() => null);
      if (!res.ok) {
        const message =
          body?.error?.message ||
          (res.status === 409
            ? 'Password login is not configured on this gateway.'
            : res.status === 429
              ? 'Too many attempts. Wait a few minutes.'
              : owner
                ? 'Wrong password.'
                : 'That key was not accepted.');
        throw new Error(message);
      }
      window.location.href = owner || body?.data?.role === 'admin' ? '/ringkasan' : '/user';
    } catch (e) {
      hasErr = true;
      errMsg = (e as Error).message || 'Sign in failed.';
    } finally {
      submitting = false;
    }
  }
</script>

<section class="wrap auth-wrap">
  <div class="authcard">
    <div class="auth-emblem" aria-hidden="true">
      <BrandMark />
    </div>
    <p class="badge">{mode === 'owner' ? 'OWNER ACCESS' : 'USER ACCESS'}</p>
    <h1 class="auth-title">{mode === 'owner' ? 'Owner sign in' : 'Sign in to'}{' '}<span class="accent">Rap Router</span></h1>
    <p class="auth-sub">
      {mode === 'owner'
        ? 'Use the admin password to open the operator dashboard.'
        : 'Inspect usage and quotas with your Rap Router API key.'}
    </p>

    <form class="auth-form" novalidate onsubmit={submit}>
      <label class="field">
        <span>{mode === 'owner' ? 'Password' : 'API key'}</span>
        <span class="pw-wrap">
          <input
            type={showPw ? 'text' : 'password'}
            name={mode === 'owner' ? 'password' : 'apikey'}
            autocomplete={mode === 'owner' ? 'current-password' : 'off'}
            required
            placeholder={mode === 'owner' ? '••••••••••••' : 'rr_nokey_xxx'}
            aria-describedby={hasErr ? 'loginErr' : undefined}
            aria-invalid={hasErr}
            bind:value={credential} />
          <button
            type="button"
            class="pw-toggle"
            aria-pressed={showPw}
            aria-label={`${showPw ? 'Hide' : 'Show'} ${mode === 'owner' ? 'password' : 'API key'}`}
            onclick={() => (showPw = !showPw)}>
            <svg viewBox="0 0 16 16" class="icon" aria-hidden="true">
              {#if showPw}
                <path d="M2 8s2.4-4.5 6-4.5S14 8 14 8s-2.4 4.5-6 4.5S2 8 2 8Z" fill="none" stroke="currentColor" stroke-width="1.4" />
                <circle cx="8" cy="8" r="2" fill="none" stroke="currentColor" stroke-width="1.4" />
                <path d="M3 13 13 3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
              {:else}
                <path d="M2 8s2.4-4.5 6-4.5S14 8 14 8s-2.4 4.5-6 4.5S2 8 2 8Z" fill="none" stroke="currentColor" stroke-width="1.4" />
                <circle cx="8" cy="8" r="2" fill="none" stroke="currentColor" stroke-width="1.4" />
              {/if}
            </svg>
          </button>
        </span>
      </label>

      {#if hasErr}
        <p class="form-err" id="loginErr" role="alert">{errMsg}</p>
      {/if}

      <button type="submit" class="btn btn-solid btn-lg auth-submit" disabled={submitting}>
        {submitting ? 'Signing in…' : 'Sign In'}
      </button>
      <div class="auth-alt-row">
        <span class="auth-alt-label">{mode === 'owner' ? 'Have an API key?' : 'Gateway owner?'}</span>
        <button type="button" class="auth-alt" onclick={switchMode}>
          {mode === 'owner' ? 'User sign in' : 'Owner sign in'}
        </button>
      </div>
    </form>
  </div>
</section>
