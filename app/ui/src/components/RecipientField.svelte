<script lang="ts" module>
  /** What the composer needs from a recipient field. */
  export interface Field {
    /** Turns the typed text into addresses. Returns an error message if
     *  some part is not an address. */
    commit(): string | null
    focus(): void
  }
</script>

<script lang="ts">
  // Recipient field. Shows addresses as chips and completes from the address
  // book, its groups and the people mail was exchanged with (by name,
  // address, pinyin or initials). Pasted lists, and separators typed through
  // an IME, split the text into addresses.
  import { onMount } from 'svelte'
  import { api, type Addr, type Contact } from '../lib/api'
  import { parseAddress, showAddr, splitList } from '../lib/addresses'
  import { t } from '../lib/i18n'

  interface Props {
    label: string
    addrs: Addr[]
    onchange: () => void
    onready?: (f: Field) => void
  }

  let { label, addrs = $bindable(), onchange, onready }: Props = $props()
  let text = $state('')
  let suggestions = $state<Contact[]>([])
  let at = $state(0)
  let bad = $state(false)
  let input: HTMLInputElement | undefined = $state()
  let token = 0
  let timer: ReturnType<typeof setTimeout> | null = null

  function same(a: string, b: string) {
    return a.toLowerCase() === b.toLowerCase()
  }

  function add(a: Addr) {
    if (!addrs.some((x) => same(x.addr, a.addr))) addrs = [...addrs, a]
    onchange()
  }

  function remove(i: number) {
    addrs = addrs.filter((_, k) => k !== i)
    onchange()
  }

  /** Moves a double-clicked recipient back into the text field for
   *  editing. */
  function edit(i: number) {
    if (text.trim()) commit()
    if (text.trim()) return
    text = showAddr(addrs[i])
    remove(i)
    input?.focus()
  }

  function commit(): string | null {
    const wrong: string[] = []
    for (const part of splitList(text)) {
      const a = parseAddress(part)
      if (a) add(a)
      else wrong.push(part)
    }
    text = wrong.join(', ')
    dropSuggestions()
    bad = wrong.length > 0
    return bad ? t('「{0}」不是有效的邮箱地址', wrong.join(t('、')), wrong.length) : null
  }

  /** Forgets the suggestions, and any lookup still waiting or on its way,
   *  so that a late answer cannot bring them back. */
  function dropSuggestions() {
    if (timer) clearTimeout(timer)
    token++
    suggestions = []
  }

  function query() {
    if (timer) clearTimeout(timer)
    bad = false
    const q = text.trim()
    if (!q) {
      dropSuggestions()
      return
    }
    timer = setTimeout(async () => {
      const t = ++token
      const found = await api.contacts(q, 8).catch(() => [] as Contact[])
      // The text changed or the field lost focus while looking.
      if (t !== token || text.trim() !== q || document.activeElement !== input) return
      suggestions = found.filter((c) => (c.members ? c.members.some((m) => !addrs.some((a) => same(a.addr, m.addr))) : !addrs.some((a) => same(a.addr, c.addr))))
      at = 0
    }, 80)
  }

  function pick(c: Contact) {
    // A group adds all of its members.
    for (const a of c.members ?? [{ name: c.name, addr: c.addr }]) add(a)
    text = ''
    dropSuggestions()
    input?.focus()
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.isComposing || e.keyCode === 229) return
    const plainKey = !e.ctrlKey && !e.metaKey && !e.altKey
    if (suggestions.length && plainKey) {
      const n = suggestions.length
      if (e.key === 'ArrowDown') at = (at + 1) % n
      else if (e.key === 'ArrowUp') at = (at - 1 + n) % n
      else if (e.key === 'Enter' || (e.key === 'Tab' && !e.shiftKey)) pick(suggestions[at])
      else if (e.key === 'Escape') {
        dropSuggestions()
        // Escape here closes the list, not the composer.
        e.stopPropagation()
      } else return
      e.preventDefault()
      return
    }
    if (!plainKey) return
    if (e.key === 'Enter' || e.key === ',' || e.key === ';') {
      if (text.trim()) commit()
      if (text.trim() || e.key !== 'Enter') e.preventDefault()
    } else if (e.key === 'Backspace' && !text && addrs.length) {
      remove(addrs.length - 1)
      e.preventDefault()
    }
  }

  function oninput() {
    // A pasted list, or a full-width separator typed through the IME.
    if (/[,;，；、\n]/.test(text)) commit()
    else query()
  }

  function onblur() {
    dropSuggestions()
    if (text.trim()) commit()
  }

  onMount(() => {
    onready?.({ commit, focus: () => input?.focus() })
  })
</script>

<div class="field">
  <span class="label">{label}</span>
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="chips" onclick={() => input?.focus()}>
    {#each addrs as a, i (a.addr)}
      <span class="chip" title={t`${showAddr(a)}（双击修改）`} ondblclick={() => edit(i)}>
        {a.name || a.addr}
        <button tabindex="-1" aria-label={t('去掉')} onclick={() => remove(i)}>×</button>
      </span>
    {/each}
    <input
      bind:this={input}
      bind:value={text}
      class:bad
      {onkeydown}
      {oninput}
      {onblur}
      autocomplete="off"
      spellcheck="false"
      aria-label={label}
    />
  </div>
  {#if suggestions.length}
    <ul class="suggest">
      {#each suggestions as c, i (c.members ? `group:${c.name}` : c.addr)}
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <li
          class:at={i === at}
          onmousedown={(e) => {
            e.preventDefault()
            pick(c)
          }}
          onmousemove={() => (at = i)}
        >
          {#if c.members}
            <span class="name">{c.name}</span>
            <span class="addr">{t`分组 · ${c.members.length} 人`}</span>
          {:else}
            {#if c.name}<span class="name">{c.name}</span>{/if}
            <span class="addr">{c.addr}</span>
            {#if c.saved}<span class="saved" title={t('在通讯录里')}>{t('通讯录')}</span>{/if}
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .field {
    position: relative;
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 4px 18px;
    border-bottom: 1px solid var(--line);
  }
  .label {
    flex: none;
    width: 3.2em;
    padding-top: 5px;
    color: var(--fg-dim);
    font-size: 13px;
  }
  .chips {
    flex: 1;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    min-height: 30px;
    cursor: text;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 1px 4px 1px 8px;
    border-radius: 12px;
    background: var(--bg-cursor);
    font-size: 13px;
    max-width: 100%;
  }
  .chip button {
    border: 0;
    background: none;
    color: var(--fg-dim);
    font: inherit;
    cursor: pointer;
    padding: 0 3px;
  }
  input {
    flex: 1;
    min-width: 12em;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--fg);
    font: inherit;
    padding: 4px 0;
  }
  input.bad {
    color: var(--danger);
  }
  .suggest {
    position: absolute;
    left: calc(18px + 3.2em + 8px);
    top: 100%;
    z-index: 5;
    min-width: 320px;
    max-width: 70%;
    margin: 0;
    padding: 4px;
    list-style: none;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 8px;
    box-shadow: var(--shadow);
  }
  .suggest li {
    display: flex;
    gap: 8px;
    padding: 5px 10px;
    border-radius: 6px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .suggest li.at {
    background: var(--bg-cursor);
  }
  .addr {
    color: var(--fg-dim);
  }
  .saved {
    margin-left: auto;
    color: var(--fg-faint);
    font-size: 11px;
  }
</style>
