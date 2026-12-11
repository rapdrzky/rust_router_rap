<script lang="ts">
  import type { PageId } from '../lib/public-api';
  import BrandMark from './BrandMark.svelte';

  let { active = 'home' }: { active?: PageId | 'login' | 'keycheck' } = $props();

  const links = [
    { id: 'home', href: '/', label: 'Home' },
    { id: 'bansos', href: '/bansos', label: 'Bansos' },
    { id: 'status', href: '/status', label: 'Status' },
    { id: 'logs', href: '/logs', label: 'Logs' },
  ];

  let menuEl = $state<HTMLElement | null>(null);
  let menuOpen = $state(false);

  // Any link tap inside the sheet navigates, so the sheet should close itself.
  const navAutoClose = (node: HTMLElement) => {
    const onClick = (event: MouseEvent) => {
      if ((event.target as HTMLElement | null)?.closest('a')) menuOpen = false;
    };
    node.addEventListener('click', onClick);
    return { destroy: () => node.removeEventListener('click', onClick) };
  };

  // Escape closes the sheet and returns focus to the trigger, and a tap or
  // click outside the sheet closes it the way a native menu would.
  $effect(() => {
    if (!menuOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      menuOpen = false;
      menuEl?.querySelector('summary')?.focus();
    };
    const onPointer = (event: PointerEvent) => {
      if (!menuOpen || !menuEl) return;
      if (menuEl.contains(event.target as Node)) return;
      menuOpen = false;
    };
    window.addEventListener('keydown', onKey);
    document.addEventListener('pointerdown', onPointer);
    return () => {
      window.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', onPointer);
    };
  });
</script>

<header class="nav">
  <div class="wrap nav-inner">
    <a class="brand" href="/" aria-label="Rap Router home">
      <BrandMark />
      <span class="brand-name">Rap Router</span>
      <span class="ver">v1.0.0</span>
    </a>
    <nav class="links" aria-label="Main navigation">
      {#each links as link (link.id)}
        <a
          href={link.href}
          class:on={active === link.id}
          aria-current={active === link.id ? 'page' : undefined}>{link.label}</a>
      {/each}
    </nav>
    <div class="actions">
      <a class="btn btn-outline" class:on={active === 'keycheck'} href="/checkapikey" aria-current={active === 'keycheck' ? 'page' : undefined}>Check API Key</a>
      <a class="btn btn-solid" href="/signin">Sign In</a>
      <details class="mnav" bind:this={menuEl} bind:open={menuOpen}>
        <summary aria-label={menuOpen ? 'Close menu' : 'Open menu'} aria-expanded={menuOpen}>
          <span class="burger" aria-hidden="true"></span>
        </summary>
        <nav aria-label="Mobile menu" use:navAutoClose>
          <p class="mnav-label">Menu</p>
          {#each links as link (link.id)}
            <a
              href={link.href}
              class:on={active === link.id}
              aria-current={active === link.id ? 'page' : undefined}>
              {link.label}
              {#if active === link.id}<span class="mnav-dot" aria-hidden="true"></span>{/if}
            </a>
          {/each}
          <p class="mnav-label">Access</p>
          <div class="mnav-actions">
            <a class="btn btn-outline" class:on={active === 'keycheck'} href="/checkapikey">Check API Key</a>
            <a class="btn btn-solid" href="/signin">Sign In</a>
          </div>
        </nav>
      </details>
    </div>
  </div>
</header>
