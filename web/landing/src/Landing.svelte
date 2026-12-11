<script lang="ts">
  import { onMount, tick } from 'svelte';
  import SiteNav from './components/SiteNav.svelte';
  import SiteFooter from './components/SiteFooter.svelte';
  import HomePage from './pages/HomePage.svelte';
  import BansosPage from './pages/BansosPage.svelte';
  import StatusPage from './pages/StatusPage.svelte';
  import LogsPage from './pages/LogsPage.svelte';
  import OwnerLoginPage from './pages/OwnerLoginPage.svelte';
  import KeyCheckPage from './pages/KeyCheckPage.svelte';
  import type { PageId } from './lib/public-api';
  import { isPublicPage, routeFromPath, type RoutePage } from './lib/routes';

  let { page: initialPage = 'home' }: { page?: RoutePage } = $props();
  // The prop seeds the router; later navigation is owned by history/popstate.
  // svelte-ignore state_referenced_locally
  let page = $state<RoutePage>(initialPage);

  const titles: Record<RoutePage, string> = {
    home: 'Home | Rap Router',
    bansos: 'Bansos | Rap Router',
    status: 'Status | Rap Router',
    logs: 'Logs | Rap Router',
    login: 'Sign In | Rap Router',
    keycheck: 'Check Api Key | Rap Router',
  };

  type ViewTransitionDocument = Document & {
    startViewTransition?: (
      callback: () => void | Promise<void>,
    ) => { finished: Promise<void>; skipTransition: () => void };
  };

  type NavJob = { next: PageId; href?: string; push: boolean };
  let navBusy = false;
  let navQueued: NavJob | null = null;
  let activeTransition: { skipTransition: () => void } | null = null;

  const reduceMotion = () =>
    window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const supportsViewTransition = () =>
    typeof (document as ViewTransitionDocument).startViewTransition === 'function';

  function applyPage(next: RoutePage) {
    page = next;
    document.title = titles[next];
    document.body.dataset.page = next;
  }

  async function commitPage(job: NavJob) {
    if (job.push && job.href) {
      history.pushState({ page: job.next }, '', job.href);
    }
    applyPage(job.next);
    window.scrollTo({ top: 0, left: 0, behavior: 'instant' });
    await tick();
  }

  async function animateSwap(commit: () => Promise<void>) {
    if (reduceMotion()) {
      await commit();
      return;
    }
    if (supportsViewTransition()) {
      activeTransition?.skipTransition();
      const transition = (document as ViewTransitionDocument).startViewTransition!(
        commit,
      );
      activeTransition = transition;
      await transition.finished.catch(() => {});
      if (activeTransition === transition) activeTransition = null;
      return;
    }
    const main = document.getElementById('main');
    if (!main?.animate) {
      await commit();
      return;
    }
    // Fallback for browsers without View Transitions: one page at a time, so
    // text never double-exposes. The old page fades out, then the new one
    // rises, matching the single view-transition direction.
    const out = main.animate(
      [
        { opacity: 1, transform: 'none' },
        { opacity: 0, transform: 'none' },
      ],
      { duration: 120, easing: 'ease-in', fill: 'forwards' },
    );
    await out.finished.catch(() => {});
    await commit();
    out.cancel();
    const enter = main.animate(
      [
        { opacity: 0, transform: 'translateY(8px)' },
        { opacity: 1, transform: 'none' },
      ],
      { duration: 200, easing: 'cubic-bezier(0.22,0.61,0.36,1)', fill: 'forwards' },
    );
    await enter.finished.catch(() => {});
    enter.cancel();
  }

  async function navigate(job: NavJob) {
    if (navBusy) {
      navQueued = job;
      return;
    }
    navBusy = true;
    try {
      await animateSwap(() => commitPage(job));
    } catch {
      // The page was swapped by a newer navigation.
    } finally {
      navBusy = false;
      const next = navQueued;
      navQueued = null;
      if (next) void navigate(next);
    }
  }

  function go(next: PageId, href: string) {
    if (next === page) return;
    void navigate({ next, href, push: true });
  }

  function onWindowClick(event: MouseEvent) {
    if (
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    ) {
      return;
    }
    const target = event.target instanceof Element ? event.target : null;
    const anchor = target?.closest('a');
    if (!(anchor instanceof HTMLAnchorElement)) return;
    if ((anchor.target && anchor.target !== '_self') || anchor.hasAttribute('download')) return;

    const url = new URL(anchor.href, window.location.href);
    if (url.origin !== window.location.origin) return;
    const next = routeFromPath(url.pathname);
    if (!next || !isPublicPage(next)) return;

    if (next === page) {
      // In-page anchors keep their native jump/scroll behavior.
      if (url.hash) return;
      event.preventDefault();
      anchor.closest('details.mnav')?.removeAttribute('open');
      if (window.location.hash) {
        history.replaceState(history.state, '', url.pathname + url.search);
      }
      window.scrollTo({ top: 0, left: 0, behavior: reduceMotion() ? 'instant' : 'smooth' });
      return;
    }

    event.preventDefault();
    anchor.closest('details.mnav')?.removeAttribute('open');
    go(next, url.pathname + url.search + url.hash);
  }

  function onPopState() {
    const next = routeFromPath(window.location.pathname);
    if (!next || !isPublicPage(next) || next === page) return;
    void navigate({ next, push: false });
  }

  onMount(() => {
    applyPage(page);
  });
</script>

<svelte:window onclick={onWindowClick} onpopstate={onPopState} />

<a class="skip-link" href="#main">Skip to content</a>
<SiteNav active={page} />

<main id="main">
  {#if page === 'bansos'}
    <BansosPage />
  {:else if page === 'status'}
    <StatusPage />
  {:else if page === 'logs'}
    <LogsPage />
  {:else if page === 'login'}
    <OwnerLoginPage />
  {:else if page === 'keycheck'}
    <KeyCheckPage />
  {:else}
    <HomePage />
  {/if}
</main>

<SiteFooter />
