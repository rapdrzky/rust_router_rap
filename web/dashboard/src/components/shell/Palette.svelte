<script lang="ts">
  import { palette, paletteBuild, paletteMove, paletteRun, closePalette } from '../../lib/palette.svelte.ts';
  import { modalFocus } from '../../lib/ui.svelte.ts';

  let inputEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (!palette.open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        closePalette();
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        paletteMove(1);
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        paletteMove(-1);
      } else if (e.key === 'Enter') {
        e.preventDefault();
        paletteRun();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  $effect(() => {
    if (palette.open) {
      requestAnimationFrame(() => inputEl?.focus());
    }
  });
</script>

{#if palette.open}
  <div
    class="palette-layer bg-scrim"
    onclick={(e) => { if (e.target === e.currentTarget) closePalette(); }}
    onkeydown={(e) => { if (e.key === 'Escape') closePalette(); }}
    use:modalFocus={() => palette.open}
    role="dialog"
    aria-modal="true"
    tabindex="-1"
    aria-label="Command palette"
  >
    <div class="palette-box">
      <div class="palette-input-wrap">
        <svg class="palette-search-ico" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="8" /><path d="m21 21-4.35-4.35" /></svg>
        <input
          bind:this={inputEl}
          type="text"
          class="palette-input"
          bind:value={palette.query}
          oninput={paletteBuild}
          placeholder="Search commands, tabs, or models"
          spellcheck="false"
          autocomplete="off"
          role="combobox"
          aria-label="Search commands"
          aria-autocomplete="list"
          aria-controls="paletteList"
          aria-expanded={palette.rows.length > 0}
          aria-activedescendant={palette.rows.length ? `palette-opt-${palette.idx}` : undefined}
        />
        <span class="palette-kbd" aria-hidden="true">Esc</span>
      </div>
      {#if palette.rows.length}
        <div class="palette-list" id="paletteList" role="listbox" aria-label="Search results">
          {#each palette.rows as row, i (i)}
            <button
              type="button"
              id={`palette-opt-${i}`}
              class="palette-item"
              class:is-on={i === palette.idx}
              role="option"
              aria-selected={i === palette.idx}
              tabindex="-1"
              onmouseenter={() => (palette.idx = i)}
              onclick={() => { palette.idx = i; paletteRun(); }}
            >
              <span class="palette-item-type">{row.type === 'nav' ? 'Go' : row.type === 'action' ? 'Do' : 'Model'}</span>
              <span class="palette-item-main min-w-0">
                <span class="palette-item-label block truncate">{row.label}</span>
                {#if row.sub}
                  <span class="palette-item-sub block truncate">{row.sub}</span>
                {/if}
              </span>
            </button>
          {/each}
        </div>
      {:else}
        <div class="palette-empty" role="status">No results{palette.query ? ` for "${palette.query}"` : ''}</div>
      {/if}
      <div class="palette-foot" aria-hidden="true">
        <span><kbd>↑</kbd><kbd>↓</kbd> select</span>
        <span><kbd>Enter</kbd> run</span>
        <span><kbd>Esc</kbd> close</span>
      </div>
    </div>
  </div>
{/if}
