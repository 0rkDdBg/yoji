<script lang="ts">
  import { onMount } from 'svelte'
  import { COMMANDS } from '../lib/commands'
  import { t } from '../lib/i18n'
  import { PINYIN_SCORE, fuzzy, pinyinHits, reveal } from '../lib/input'
  import { showSequence } from '../lib/keys'
  import { mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let query = $state('')
  let at = $state(0)
  let input: HTMLInputElement | undefined = $state()
  let list: HTMLUListElement | undefined = $state()

  const all = Object.entries(COMMANDS).filter(([id]) => id !== 'palette.open')
  let pinyin = $state(new Set<number>())
  $effect(() => {
    const q = query
    pinyinHits(q, all.map(([, name]) => name)).then((hits) => {
      if (q === query) pinyin = hits
    })
  })

  const items = $derived(
    all
      .map(([id, name], i) => {
        const py = pinyin.has(i) ? PINYIN_SCORE : Infinity
        const score = Math.min(fuzzy(query, name) ?? Infinity, fuzzy(query, id) ?? Infinity, py)
        const keys = mail.keys.keysFor(id, mail.keyMode)
        return { id, name, score, keys }
      })
      .filter((x) => x.score !== Infinity)
      .sort((a, b) => a.score - b.score),
  )

  $effect(() => {
    query
    at = 0
    reveal(list)
  })

  onMount(() => input?.focus())

  function run(id: string) {
    mail.overlay = null
    mail.run(id)
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Escape') mail.overlay = null
    else if (e.key === 'ArrowDown' || (e.ctrlKey && e.key === 'n')) at = Math.min(at + 1, items.length - 1)
    else if (e.key === 'ArrowUp' || (e.ctrlKey && e.key === 'p')) at = Math.max(at - 1, 0)
    else if (e.key === 'Enter' && items[at]) run(items[at].id)
    else return
    e.preventDefault()
    reveal(list)
  }
</script>

<Overlay>
  <input bind:this={input} bind:value={query} onkeydown={onKeydown} placeholder={t('输入命令…')} spellcheck="false" />
  <ul bind:this={list}>
    {#each items as item, i (item.id)}
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <li class:at={i === at} onclick={() => run(item.id)} onmousemove={() => (at = i)}>
        <span>{item.name}</span>
        <span class="keys">{#each item.keys.slice(0, 2) as k}<kbd>{showSequence(k)}</kbd>{/each}</span>
      </li>
    {/each}
  </ul>
</Overlay>
