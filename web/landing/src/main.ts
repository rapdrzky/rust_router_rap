import './public.css';
import { hydrate, mount } from 'svelte';
import Landing from './Landing.svelte';
import { routeFromPath } from './lib/routes';

document.documentElement.classList.add('js');

const target = document.getElementById('app');
if (target) {
  const page = routeFromPath(window.location.pathname) ?? 'home';

  document.body.dataset.page = page;

  // Only the landing entry is prerendered. Deep links and the other pages mount
  // fresh so the server-rendered home markup is never hydrated under them.
  if (page === 'home' && target.firstElementChild) {
    hydrate(Landing, { target, props: { page } });
  } else {
    target.replaceChildren();
    mount(Landing, { target, props: { page } });
  }
}
