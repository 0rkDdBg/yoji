<script lang="ts">
  // A short list to pick from with the keyboard, such as the outbox or a
  // message's attachments. Enter picks an item, Mod+Enter (or Mod+s) picks it
  // with the alternative action.
  import { onMount, tick } from 'svelte'
  import { t } from '../lib/i18n'
  import { reveal } from '../lib/input'
  import { isMac } from '../lib/keys'
  import { type Choice, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let { choice }: { choice: Choice } = $props()
  let at = $state(0)
  let box: HTMLDivElement | undefined = $state()
  let list: HTMLUListElement | undefined = $state()
  let input: HTMLInputElement | undefined = $state()
  let typed = $state('')
  /** How the list will interpret the typed text. */
  const preview = $derived(choice.input && typed.trim() ? choice.input.preview(typed) : null)

  onMount(async () => {
    typed = choice.input?.value ?? ''
    ;(input ?? box)?.focus()
    // Select the initial value so that typing replaces it.
    await tick()
    input?.select()
  })
  // A pick can lead to another list (choose, then confirm), which starts at
  // the top.
  $effect(() => {
    void choice
    at = 0
    reveal(list)
  })

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    const mod = isMac ? e.metaKey : e.ctrlKey
    const n = choice.items.length
    // In the text field, letters and digits are typing.
    const typing = e.target === input
    if (typing && e.key === 'Enter' && typed.trim()) {
      choice.input?.submit(typed)
    } else if (typing && e.key !== 'Escape' && e.key !== 'Enter' && e.key !== 'ArrowDown' && e.key !== 'ArrowUp' && !e.ctrlKey) {
      return
    } else if (e.key === 'Escape' || e.key === 'q') mail.overlay = null
    else if (e.key === 'ArrowDown' || e.key === 'j' || (e.ctrlKey && e.key === 'n')) at = Math.min(at + 1, n - 1)
    else if (e.key === 'ArrowUp' || e.key === 'k' || (e.ctrlKey && e.key === 'p')) at = Math.max(at - 1, 0)
    else if (e.key === 'Enter') choice.pick(at, mod)
    else if (mod && e.key.toLowerCase() === 's') choice.pick(at, true)
    else if (/^[1-9]$/.test(e.key) && Number(e.key) <= n) choice.pick(Number(e.key) - 1, false)
    else return
    e.preventDefault()
    e.stopPropagation()
    reveal(list)
  }
</script>

<Overlay close>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
  <div class="choose" bind:this={box} tabindex="0" onkeydown={onKeydown}>
    <h3>{choice.title}</h3>
    {#if choice.input}
      <div class="typed">
        <input bind:this={input} bind:value={typed} placeholder={choice.input.placeholder} spellcheck="false" />
        {#if preview}<small class:warn={preview.bad}>{preview.text}</small>{/if}
      </div>
    {/if}
    <ul bind:this={list}>
      {#each choice.items as item, i}
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <li class:at={i === at} onclick={() => choice.pick(i, false)} onmousemove={() => (at = i)}>
          <span class="n">{i + 1}</span>
          <span class="text">
            <span class="label">{item.label}</span>
            {#if item.detail}<small class:warn={item.warn}>{item.detail}</small>{/if}
          </span>
          {#if choice.alt}
            <button
              class="alt"
              onclick={(e) => {
                e.stopPropagation()
                choice.pick(i, true)
              }}
            >
              {choice.alt}
            </button>
          {/if}
        </li>
      {/each}
    </ul>
    <p class="hint">{choice.hint} · {choice.input ? (choice.items.length ? t('↑↓ 选') : t('回车确定')) : t('数字直接选')} · {t('Esc 关闭')}</p>
  </div>
</Overlay>

<style>
  .typed {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 8px 16px;
    border-bottom: 1px solid var(--line);
  }
  .typed input {
    font: inherit;
    color: var(--fg);
    background: var(--bg-side);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 5px 8px;
    outline: none;
  }
  .typed input:focus-visible {
    border-color: var(--accent);
  }
  .typed small {
    color: var(--accent);
    font-size: 12px;
  }
  .typed small.warn {
    color: var(--danger);
  }
  .choose {
    display: flex;
    flex-direction: column;
    min-height: 0;
    outline: none;
  }
  h3 {
    margin: 0;
    padding: 12px 40px 8px 16px;
    font-size: 14px;
    border-bottom: 1px solid var(--line);
  }
  li {
    justify-content: flex-start !important;
  }
  .n {
    flex: none;
    width: 1.2em;
    color: var(--fg-faint);
    font-variant-numeric: tabular-nums;
  }
  .text {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  /* Mouse equivalent of Mod+Enter, shown on the current line. */
  .alt {
    flex: none;
    padding: 2px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--panel);
    color: var(--fg-dim);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
    visibility: hidden;
  }
  li.at .alt {
    visibility: visible;
  }
  .alt:hover {
    color: var(--fg);
    border-color: var(--fg-dim);
  }
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  small {
    color: var(--fg-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  small.warn {
    color: var(--danger);
  }
  .hint {
    margin: 0;
    padding: 8px 16px 10px;
    font-size: 12px;
    color: var(--fg-faint);
    border-top: 1px solid var(--line);
  }
</style>
