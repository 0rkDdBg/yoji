<script lang="ts">
  // Context menu at the pointer, used for a right click on a message, the ⋯
  // button of the open message and the sidebar's settings. Each item runs
  // the same command as its keys and shows them. While the menu is open it
  // takes every key.
  import { onMount } from 'svelte'
  import { mail } from '../lib/state.svelte'

  let box: HTMLDivElement | undefined = $state()
  let at = $state(-1)
  let pos = $state({ left: 0, top: 0 })

  // Keep the menu inside the window. Flip it above the pointer when it would
  // run off the bottom.
  $effect(() => {
    const m = mail.menu
    if (!m || !box) return
    at = -1
    const r = box.getBoundingClientRect()
    pos = {
      left: Math.max(4, Math.min(m.x, innerWidth - r.width - 4)),
      top: Math.max(4, m.y + r.height > innerHeight - 4 ? (m.above ?? m.y) - r.height : m.y),
    }
  })

  function pick(i: number) {
    const item = mail.menu?.items[i]
    if (!item || item.disabled) return
    mail.menu = null
    item.run?.()
  }

  function step(delta: number) {
    const items = mail.menu?.items ?? []
    for (let n = 0, i = at; n < items.length; n++) {
      i = (i + delta + items.length) % items.length
      const item = items[i]
      if (item && !item.disabled) {
        at = i
        return
      }
    }
  }

  function key(k: string) {
    if (k === 'ArrowDown' || k === 'j') step(1)
    else if (k === 'ArrowUp' || k === 'k') step(-1)
    else if (k === 'Enter' || k === ' ') pick(at)
    else if (!['Shift', 'Control', 'Alt', 'Meta'].includes(k)) mail.menu = null
  }

  function onKeydown(e: KeyboardEvent) {
    if (!mail.menu) return
    e.preventDefault()
    e.stopPropagation()
    if (!e.isComposing) key(e.key)
  }

  // Keys pressed while the message frame has focus arrive as messages, not
  // as key events here.
  onMount(() => {
    mail.menuKey = key
    return () => (mail.menuKey = null)
  })
</script>

<svelte:window onkeydowncapture={onKeydown} onblur={() => (mail.menu = null)} onresize={() => (mail.menu = null)} />

{#if mail.menu}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="shade"
    onmousedown={() => (mail.menu = null)}
    oncontextmenu={(e) => {
      e.preventDefault()
      mail.menu = null
    }}
  ></div>
  <div class="menu" role="menu" bind:this={box} style:left="{pos.left}px" style:top="{pos.top}px">
    {#each mail.menu.items as item, i}
      {#if !item}
        <hr />
      {:else if item.disabled && !item.run}
        <div class="title">{item.label}</div>
      {:else}
        <button
          role="menuitem"
          class:at={i === at}
          class:danger={item.danger}
          disabled={item.disabled}
          onclick={() => pick(i)}
          onmousemove={() => (at = i)}
        >
          <span>{#if item.checked != null}<i class="mark">{item.checked ? '✓' : ''}</i>{/if}{item.label}</span>
          {#if item.keys}<kbd>{item.keys}</kbd>{/if}
        </button>
      {/if}
    {/each}
  </div>
{/if}

<style>
  .shade {
    position: fixed;
    inset: 0;
    z-index: 40;
  }
  .menu {
    position: fixed;
    z-index: 41;
    min-width: 190px;
    max-width: 340px;
    max-height: calc(100vh - 8px);
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    padding: 4px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 8px;
    box-shadow: var(--shadow);
    font-size: 13px;
  }
  button {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 24px;
    padding: 5px 10px;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--fg);
    font: inherit;
    text-align: left;
    white-space: nowrap;
    cursor: default;
  }
  button span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  button.at {
    background: var(--bg-cursor);
  }
  .mark {
    display: inline-block;
    width: 1.3em;
    font-style: normal;
    color: var(--accent);
  }
  button.danger {
    color: var(--danger);
  }
  button:disabled {
    color: var(--fg-faint);
  }
  kbd {
    flex: none;
    border: 0;
    background: none;
    padding: 0;
    color: var(--fg-faint);
  }
  .title {
    padding: 4px 10px 2px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  hr {
    width: 100%;
    margin: 4px 0;
    border: 0;
    border-top: 1px solid var(--line);
  }
</style>
