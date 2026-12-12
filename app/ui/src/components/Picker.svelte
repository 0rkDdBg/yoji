<script lang="ts">
  import { onMount } from 'svelte'
  import { t } from '../lib/i18n'
  import { PINYIN_SCORE, fuzzy, pinyinHits, reveal } from '../lib/input'
  import { boxSearchText, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let query = $state('')
  let at = $state(0)
  let input: HTMLInputElement | undefined = $state()
  let list: HTMLUListElement | undefined = $state()

  // Messages can only be moved within their own account.
  const accounts = $derived(new Set(mail.moving.rows.map((r) => mail.accountOf(r))))
  const boxes = $derived(
    mail.boxes.filter(
      (b) =>
        mail.picking === 'goto' ||
        (mail.picking === 'import' && b.account_id > 0) ||
        (accounts.size === 1 && accounts.has(b.account_id) && b.id !== mail.mailboxId),
    ),
  )
  let pinyin = $state(new Set<number>())
  $effect(() => {
    const q = query
    pinyinHits(q, boxes.map((b) => b.name)).then((hits) => {
      if (q === query) pinyin = hits
    })
  })
  const items = $derived(
    boxes
      .map((b, i) => {
        const direct = fuzzy(query, boxSearchText(b))
        const score = Math.min(direct ?? Infinity, pinyin.has(i) ? PINYIN_SCORE : Infinity)
        return { box: b, score }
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

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Escape') mail.overlay = null
    else if (e.key === 'ArrowDown' || (e.ctrlKey && e.key === 'n')) at = Math.min(at + 1, items.length - 1)
    else if (e.key === 'ArrowUp' || (e.ctrlKey && e.key === 'p')) at = Math.max(at - 1, 0)
    else if (e.key === 'Enter' && items[at]) mail.picked(items[at].box)
    else return
    e.preventDefault()
    reveal(list)
  }

  const placeholder = $derived(
    mail.picking === 'move'
      ? t`移动 ${mail.moving.rows.length} 封到…`
      : mail.picking === 'copy'
        ? t`复制 ${mail.moving.rows.length} 封到…`
        : mail.picking === 'import'
          ? t('导入到哪个文件夹…')
          : t('跳到文件夹…'),
  )
</script>

<Overlay>
  <input bind:this={input} bind:value={query} onkeydown={onKeydown} {placeholder} spellcheck="false" />
  <ul bind:this={list}>
    {#each items as item, i (item.box.id)}
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <li class:at={i === at} onclick={() => mail.picked(item.box)} onmousemove={() => (at = i)}>
        <span>{item.box.name}</span>
        {#if mail.accounts.length > 1 && item.box.account_id > 0}
          <span class="keys">{mail.accounts.find((a) => a.id === item.box.account_id)?.email}</span>
        {/if}
      </li>
    {/each}
  </ul>
</Overlay>
