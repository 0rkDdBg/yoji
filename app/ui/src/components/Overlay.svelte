<script lang="ts">
  import type { Snippet } from 'svelte'
  import { t } from '../lib/i18n'
  import { mail } from '../lib/state.svelte'

  interface Props {
    children: Snippet
    wide?: boolean
    /** Shows a × in the corner, for overlays with a heading there. */
    close?: boolean
    /** Cannot be dismissed: there is nothing usable behind it (no account
     *  yet). */
    stay?: boolean
    /** Covers most of the window, for content to look at. */
    full?: boolean
  }
  let { children, wide = false, close = false, stay = false, full = false }: Props = $props()

  // A click outside closes it, but only when the button is both pressed and
  // released outside. A text-selection drag that ends outside does not
  // count.
  let pressedOutside = false
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="backdrop"
  class:full
  onmousedown={(e) => (pressedOutside = e.target === e.currentTarget)}
  onclick={(e) => e.target === e.currentTarget && pressedOutside && !stay && (mail.overlay = null)}
>
  <div class="panel" class:wide class:full data-writing>
    {#if close && !stay}
      <button class="close" aria-label={t('关闭')} title={t('关闭（Esc）')} onclick={() => (mail.overlay = null)}>×</button>
    {/if}
    {@render children()}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: var(--overlay);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 12vh;
    z-index: 10;
  }
  .panel {
    position: relative;
    width: min(560px, 92vw);
    max-height: 70vh;
    display: flex;
    flex-direction: column;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 10px;
    box-shadow: var(--shadow);
    overflow: hidden;
  }
  .panel.wide {
    width: min(820px, 94vw);
  }
  .backdrop.full {
    padding-top: 4vh;
  }
  .panel.full {
    width: min(1100px, 96vw);
    height: 90vh;
    max-height: 90vh;
  }
  .close {
    position: absolute;
    top: 7px;
    right: 8px;
    z-index: 1;
    width: 26px;
    height: 26px;
    border: 0;
    border-radius: 6px;
    background: none;
    color: var(--fg-dim);
    font: inherit;
    font-size: 18px;
    line-height: 1;
    cursor: pointer;
  }
  .close:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  .panel :global(input) {
    font: inherit;
    font-size: 15px;
    padding: 12px 16px;
    border: 0;
    border-bottom: 1px solid var(--line);
    background: transparent;
    color: var(--fg);
    outline: none;
  }
  .panel :global(ul) {
    list-style: none;
    margin: 0;
    padding: 4px;
    overflow-y: auto;
    scroll-padding: 4px;
  }
  .panel :global(li) {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    padding: 7px 12px;
    border-radius: 6px;
    cursor: default;
  }
  .panel :global(li.at) {
    background: var(--bg-cursor);
  }
  .panel :global(.keys) {
    display: flex;
    gap: 4px;
    color: var(--fg-dim);
    font-size: 12px;
  }
</style>
