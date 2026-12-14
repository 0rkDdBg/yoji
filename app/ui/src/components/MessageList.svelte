<script lang="ts">
  import { untrack } from 'svelte'
  import { FLAGGED, SEEN } from '../lib/api'
  import { lang, t, tc } from '../lib/i18n'
  import { accountColor, accountTag, fileSize, mail } from '../lib/state.svelte'
  import { isDefault, sortLabel } from '../lib/sort'
  import { isMac } from '../lib/keys'
  import { carry, slide } from '../lib/pointer'
  import Icon from './Icon.svelte'

  // When the list mixes mail from several accounts, each row shows its
  // account.
  const mixed = $derived(mail.accounts.length > 1 && (mail.unified || !!mail.search))
  // When sorted by size, a row shows its size in place of its date.
  const bySize = $derived(mail.sort.by === 'size' && !mail.search)

  const ROW = 58
  let box: HTMLDivElement | undefined = $state()
  let scrollTop = $state(0)
  let height = $state(600)

  const start = $derived(Math.max(0, Math.floor(scrollTop / ROW) - 8))
  const end = $derived(Math.min(mail.rows.length, Math.ceil((scrollTop + height) / ROW) + 8))
  const visible = $derived(mail.rows.slice(start, end))

  // Scrolling near the end of the loaded rows loads more.
  $effect(() => {
    const [last, loaded] = [end, mail.rows.length]
    if (loaded) untrack(() => mail.loadNear(last))
  })

  // The rows actually on screen, used for jumping.
  $effect(() => {
    mail.viewport = [Math.floor(scrollTop / ROW), Math.ceil((scrollTop + height) / ROW)]
  })

  const labels = $derived(new Map((mail.jump?.labels ?? []).map(([label, index]) => [index, label])))

  let searchInput: HTMLInputElement | undefined = $state()
  $effect(() => {
    if (mail.searchFocus) searchInput?.focus()
  })

  function folderName(id: number): string {
    return mail.boxes.find((b) => b.id === id)?.name ?? ''
  }

  function onSearchKey(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Escape') {
      mail.closeSearch()
    } else if (e.key === 'Enter' || e.key === 'ArrowDown' || e.key === 'Tab') {
      // Move to the results, where j/k and every other key work. Enter also
      // queries the servers right away, without waiting for typing to stop.
      if (e.key === 'Enter') mail.searchServer()
      mail.searchFocus = false
      searchInput?.blur()
    } else {
      return
    }
    e.preventDefault()
  }

  // Keep the cursor in view.
  $effect(() => {
    const c = mail.cursor
    if (!box) return
    const top = c * ROW
    if (top < box.scrollTop) box.scrollTop = top
    else if (top + ROW > box.scrollTop + box.clientHeight) box.scrollTop = top + ROW - box.clientHeight
  })

  /** The row under the pointer, the only one that shows the buttons. */
  let hovered = $state<number | null>(null)

  /** Lets a row be dragged to a folder in the sidebar, which moves its mail
   *  there, or every ticked row when it is one of them. */
  function pull(index: number) {
    return carry({
      start: (x, y) => mail.startDrag(index, x, y),
      move: (x, y, under) => {
        const d = mail.drag
        if (!d) return
        const id = Number(under?.closest<HTMLElement>('[data-box]')?.dataset.box)
        const box = mail.boxes.find((b) => b.id === id)
        d.x = x
        d.y = y
        d.over = box && mail.canDrop(box) ? box.id : null
      },
      end: (drop) => mail.endDrag(drop),
    })
  }

  function onRowClick(e: MouseEvent, index: number) {
    if ((e.target as HTMLElement).closest('button')) return
    if (mail.mode === 'folders') mail.mode = 'list'
    if (e.shiftKey) mail.tickTo(index)
    else if (e.ctrlKey || e.metaKey) mail.tickOne(index)
    else mail.clickRow(index)
  }

  /** Maximum width the list can be dragged to, so the message beside it
   *  keeps room. */
  const widest = () => Math.max(280, innerWidth - mail.side - 360)

  function date(unix: number | null): string {
    if (!unix) return ''
    const d = new Date(unix * 1000)
    const now = new Date()
    const pad = (n: number) => String(n).padStart(2, '0')
    if (d.toDateString() === now.toDateString()) return `${pad(d.getHours())}:${pad(d.getMinutes())}`
    const yesterday = new Date(now.getTime() - 86_400_000)
    if (d.toDateString() === yesterday.toDateString()) return t('昨天')
    if (d.getFullYear() === now.getFullYear()) {
      if (lang === 'en') return d.toLocaleDateString('en', { month: 'short', day: 'numeric' })
      return `${d.getMonth() + 1}月${d.getDate()}日`
    }
    return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`
  }
</script>

<section class="pane messages" class:active={mail.mode === 'list'} class:pointing={mail.pointing} class:dragging={!!mail.drag}>
  <header>
    {#if mail.search}
      <input
        class="search"
        bind:this={searchInput}
        value={mail.search.query}
        oninput={(e) => mail.setQuery(e.currentTarget.value)}
        onkeydown={onSearchKey}
        onfocus={() => (mail.searchFocus = true)}
        onblur={() => (mail.searchFocus = false)}
        placeholder={t('搜索：词、拼音，from: to: subject: in: is:unread has:attachment after:2026-10')}
        spellcheck="false"
      />
    {:else}
      <h1>{mail.mailbox?.name ?? ''}</h1>
    {/if}
    <span class="meta">
      {#if mail.jump}
        {t('跳转：')}<kbd>{mail.jump.keys || '…'}</kbd> {mail.jump.labels ? t('按标出的字母') : mail.viewConfig.ui.pinyin === 'full' ? t('再按两个键（拼音或首字母）') : t('再按两个键（双拼）')}
      {:else if mail.visual}
        <span class="mode">{t('可视')}</span> {t`${mail.selected.size} 封`} · <kbd>o</kbd> {t('换头')} · <kbd>V</kbd> {t('结束')} · <kbd>Esc</kbd> {t('撤掉')}
      {:else if mail.selected.size}
        {t`已勾选 ${mail.selected.size} 封`}
      {:else if mail.search}
        {#if mail.search.problems.length}
          <span class="problem">{mail.search.problems.join(t('；'))}</span>
        {:else if mail.search.query.trim()}
          {mail.search.searching ? t('正在搜…') : t`找到 ${mail.rows.length}${mail.rows.length >= 500 ? '+' : ''} 封`}{#if mail.search.server === 'asking'}{t('，正在问服务器…')}{:else if mail.search.fromServer}{t`，其中 ${mail.search.fromServer} 封是服务器上找到的`}{/if}
          {#if mail.search.serverProblems.length}<span class="problem" title={mail.search.serverProblems.join('\n')}>{t('有服务器没搜成')}</span>{/if}
        {/if}
      {:else if mail.mailbox?.role === 'unread'}
        {t`${mail.mailbox.unread} 封未读`}
      {:else if mail.mailbox?.junk_like}
        {mail.mailbox.from_inbox ? t`${mail.mailbox.total} 封，${mail.mailbox.from_inbox} 封原在收件箱` : t`${mail.mailbox.total} 封`}
      {:else if mail.mailbox}
        {mail.mailbox.unread ? t`${mail.mailbox.total} 封，${mail.mailbox.unread} 封未读` : t`${mail.mailbox.total} 封`}
      {/if}
      {#if !mail.search && !mail.jump && !mail.visual && !mail.selected.size && !isDefault(mail.sort)}
        <span class="sorted">· {sortLabel(mail.sort)}</span>
      {/if}
    </span>
    <span class="tools">
      {#if mail.selected.size && !mail.visual && !mail.jump}
        <button aria-label={t('已读 / 未读')} title={mail.tip(t('已读 / 未读'), 'message.toggle_read')} onclick={() => mail.run('message.toggle_read')}><Icon name="read" /></button>
        <button aria-label={t('星标')} title={mail.tip(t('星标 / 取消星标'), 'message.toggle_flag')} onclick={() => mail.run('message.toggle_flag')}><Icon name="star" /></button>
        <button aria-label={t('归档')} title={mail.tip(t('归档'), 'message.archive')} onclick={() => mail.run('message.archive')}><Icon name="archive" /></button>
        <button aria-label={t('移动到…')} title={mail.tip(t('移动到…'), 'message.move')} onclick={() => mail.run('message.move')}><Icon name="move" /></button>
        <button aria-label={t('删除')} title={mail.tip(t('删除'), 'message.delete')} onclick={() => mail.run('message.delete')}><Icon name="trash" /></button>
        <button aria-label={t('取消勾选')} title={mail.tip(t('取消勾选'), 'select.clear')} onclick={() => mail.selected.clear()}><Icon name="x" /></button>
      {:else if mail.search}
        <button aria-label={t('退出搜索')} title={t('退出搜索（Esc）')} onclick={() => mail.closeSearch()}><Icon name="x" /></button>
      {:else if !mail.jump && !mail.visual}
        <button aria-label={t('搜索')} title={mail.tip(t('搜索'), 'search.open')} onclick={() => mail.run('search.open')}><Icon name="search" /></button>
        <button aria-label={t('立即同步')} title={mail.tip(t('立即同步'), 'sync.now')} onclick={() => mail.run('sync.now')}><Icon name="sync" /></button>
        <button
          aria-label={t('按会话折叠')}
          aria-pressed={mail.byThread}
          class:on={mail.byThread}
          title={mail.tip(mail.byThread ? t('按会话折叠（点一下逐封列出）') : t('逐封列出（点一下按会话折叠）'), 'list.toggle_threads')}
          onclick={() => mail.run('list.toggle_threads')}
        >
          <Icon name="threads" />
        </button>
        <button
          aria-label={t('排序')}
          class:on={!isDefault(mail.sort)}
          title={mail.tip(t`排序：现在${sortLabel(mail.sort)}`, 'list.sort')}
          onclick={(e) => mail.sortMenu(e.currentTarget)}
        >
          <Icon name="sort" />
        </button>
      {/if}
    </span>
  </header>
  <div class="list" bind:this={box} bind:clientHeight={height} onscroll={() => (scrollTop = box!.scrollTop)}>
    {#if !mail.rows.length}
      <p class="empty">
        {#if mail.search}{mail.search.query.trim() ? t('没有找到') : ''}{:else}{mail.mailbox ? (mail.mailbox.role === 'unread' ? t('没有未读邮件') : t('这里没有邮件')) : ''}{/if}
      </p>
    {/if}
    <div class="spacer" style:height="{mail.rows.length * ROW}px">
      {#each visible as row, i (row.location_id)}
        {@const index = start + i}
        {@const account = mixed ? (mail.accountOf(row) ?? 0) : 0}
        {@const color = mixed ? accountColor(account) : null}
        {@const email = mixed ? mail.accounts.find((a) => a.id === account)?.email : undefined}
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
          class="row"
          style:top="{index * ROW}px"
          class:cursor={index === mail.cursor}
          class:unread={!(row.flags & SEEN)}
          class:selected={mail.selected.has(row.location_id)}
          data-index={index}
          onpointerdown={(e) => pull(index)(e)}
          onpointerenter={() => (hovered = row.location_id)}
          onpointerleave={() => hovered === row.location_id && (hovered = null)}
          onclick={(e) => onRowClick(e, index)}
          ondblclick={(e) => {
            if ((e.target as HTMLElement).closest('button')) return
            mail.moveCursor(index)
            mail.run('message.open')
          }}
          oncontextmenu={(e) => {
            e.preventDefault()
            mail.rowMenu(index, { x: e.clientX, y: e.clientY })
          }}
        >
          {#if color && mail.viewConfig.accounts.bar}<span class="bar" style:background={color.mark} title={email}></span>{/if}
          {#if labels.has(index)}<span class="label">{labels.get(index)}</span>{/if}
          <div class="line1">
            {#if color && mail.viewConfig.accounts.tag === 'front'}
              <span class="chip" style:background={color.ink} title={email}>{accountTag(account)}</span>
            {/if}
            <span class="from">{row.from_name || row.from_addr || t('（没有发件人）')}</span>
            {#if row.count && row.count > 1}<span class="count" title={t`这个会话在这里有 ${row.count} 封`}>{row.count}</span>{/if}
            {#if color && mail.viewConfig.accounts.tag === 'right'}
              <span class="account" style:color={color.ink} style:border-color={color.mark} title={email}>
                {accountTag(account)}
              </span>
            {/if}
            {#if mail.search}<span class="folder">{folderName(row.mailbox_id)}</span>{/if}
            {#if row.from_inbox && mail.boxes.find((b) => b.id === row.mailbox_id)?.junk_like}
              <span class="was-inbox" title={t('在收件箱里待过，后来被服务器挪到了这里')}>{t('原在收件箱')}</span>
            {/if}
            <span class="marks">
              {#if mail.selected.has(row.location_id)}<span class="ticked" title={t('已勾选')}><Icon name="check" size={13} /></span>{/if}
              {#if row.pending}<span title={t('还没同步到服务器')}><Icon name="sync" size={13} /></span>{/if}
              {#if row.has_attachments}<span title={t('有附件')}><Icon name="clip" size={13} /></span>{/if}
              {#if row.flags & FLAGGED}<span class="star" title={tc('row', '星标')}>★</span>{/if}
            </span>
            {#if bySize && row.size != null}
              <span class="date" title={date(row.date)}>{fileSize(row.size)}</span>
            {:else}
              <span class="date">{date(row.date)}</span>
            {/if}
          </div>
          <div class="line2">
            <span class="subject">{row.subject || t('（没有标题）')}</span>
            {#if row.snippet}<span class="snippet">{row.snippet}</span>{/if}
          </div>
          {#if mail.pointing && hovered === row.location_id && !mail.drag}
            {@const read = !!(row.flags & SEEN)}
            {@const starred = !!(row.flags & FLAGGED)}
            <span class="quick">
              <button
                aria-label={t('勾选')}
                aria-pressed={mail.selected.has(row.location_id)}
                title={t`勾选（${mail.keyOf('select.toggle', 'list')}；${isMac ? '⌘' : 'Ctrl+'}点一封，Shift+点一段）`}
                onclick={(e) => (e.shiftKey ? mail.tickTo(index) : mail.toggleTick(index))}
              >
                <Icon name="tick" size={15} />
              </button>
              <button aria-label={read ? t('标为未读') : t('标为已读')} title={mail.tip(read ? t('标为未读') : t('标为已读'), 'message.toggle_read', 'list')} onclick={() => mail.runOn(row, 'message.toggle_read')}>
                <Icon name={read ? 'mail' : 'read'} size={15} />
              </button>
              <button aria-label={starred ? t('去掉星标') : t('加星标')} aria-pressed={starred} title={mail.tip(starred ? t('去掉星标') : t('加星标'), 'message.toggle_flag', 'list')} onclick={() => mail.runOn(row, 'message.toggle_flag')}>
                <Icon name="star" size={15} fill={starred} />
              </button>
              <button aria-label={t('归档')} title={mail.tip(t('归档'), 'message.archive', 'list')} onclick={() => mail.runOn(row, 'message.archive')}>
                <Icon name="archive" size={15} />
              </button>
              <button aria-label={t('删除')} title={mail.tip(t('删除'), 'message.delete', 'list')} onclick={() => mail.runOn(row, 'message.delete')}>
                <Icon name="trash" size={15} />
              </button>
            </span>
          {/if}
        </div>
      {/each}
    </div>
  </div>
  {#if mail.preview && mail.mode !== 'reader'}
    <div
      class="pane-resizer"
      title={t('拖动改变宽度，双击还原')}
      use:slide={{
        move: (x) => (mail.listWidth = Math.max(280, Math.min(x - mail.side, widest()))),
        end: () => mail.setLayout(mail.side, mail.listWidth),
        reset: () => mail.setLayout(mail.side, null),
      }}
    ></div>
  {/if}
</section>

<style>
  .pane {
    position: relative;
    display: flex;
    flex-direction: column;
    min-width: 0;
    border-right: 1px solid var(--line);
  }
  .pane > :global(.pane-resizer) {
    right: -4px;
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 12px;
    padding: 12px 10px 8px 16px;
    border-bottom: 1px solid var(--line);
  }
  h1 {
    margin: 0;
    font-size: 17px;
    font-weight: 600;
    line-height: 26px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tools {
    display: flex;
    gap: 1px;
    margin-left: auto;
    align-self: center;
  }
  .tools button,
  .quick button {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 26px;
    padding: 0;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--fg-dim);
    cursor: pointer;
  }
  .tools button:hover,
  .quick button:hover {
    background: color-mix(in srgb, var(--fg) 9%, transparent);
    color: var(--fg);
  }
  .tools button.on {
    color: var(--accent);
  }
  .sorted {
    color: var(--accent);
  }
  /* Buttons on the row under the pointer, over the end of its first line.
     They act on that row only, regardless of what is ticked. */
  .quick {
    position: absolute;
    right: 8px;
    top: 3px;
    display: flex;
    gap: 1px;
    padding-left: 22px;
    background: linear-gradient(to right, transparent, var(--row-bg) 18px);
  }
  .quick button[aria-pressed='true'] {
    color: var(--accent);
  }
  .quick button[aria-pressed='true'] :global(svg[fill='currentColor']) {
    color: #e3a008;
  }
  .ticked {
    color: var(--accent);
  }
  .search {
    flex: 1;
    min-width: 0;
    font: inherit;
    font-size: 15px;
    padding: 4px 8px;
    border: 1px solid var(--accent);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
    outline: none;
  }
  .problem {
    color: var(--danger);
  }
  .folder {
    font-size: 11px;
    color: var(--fg-dim);
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 0 5px;
    flex: none;
  }
  /* Keep the count beside the sender and push the rest to the right. */
  .from:has(+ .count) {
    flex: 0 1 auto;
  }
  .count {
    flex: none;
    margin-right: auto;
    font-size: 11px;
    color: var(--fg-dim);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 0 6px;
    line-height: 16px;
  }
  .was-inbox {
    font-size: 11px;
    color: var(--accent);
    border: 1px solid currentColor;
    border-radius: 4px;
    padding: 0 5px;
    flex: none;
  }
  .account {
    font-size: 11px;
    border: 1px solid;
    border-radius: 4px;
    padding: 0 5px;
    flex: none;
  }
  /* Account color bar along the left edge of the list. */
  .bar {
    position: absolute;
    left: 4px;
    top: 9px;
    bottom: 9px;
    width: 4px;
    border-radius: 2px;
  }
  /* Account chip before the sender, with a fixed width so the senders line
     up. */
  .chip {
    flex: none;
    width: 42px;
    overflow: hidden;
    text-overflow: ellipsis;
    text-align: center;
    font-size: 11px;
    font-weight: 600;
    line-height: 17px;
    border-radius: 3px;
    color: var(--bg);
  }
  .label {
    position: absolute;
    left: 4px;
    top: 50%;
    transform: translateY(-50%);
    z-index: 1;
    min-width: 18px;
    text-align: center;
    font: 600 13px ui-monospace, 'Cascadia Mono', Consolas, monospace;
    padding: 1px 4px;
    border-radius: 4px;
    background: #e3a008;
    color: #1c1b1a;
  }
  .meta {
    color: var(--fg-dim);
    font-size: 12px;
    min-width: 0;
  }
  .list {
    flex: 1;
    overflow-y: auto;
    position: relative;
  }
  .spacer {
    position: relative;
  }
  .empty {
    color: var(--fg-faint);
    text-align: center;
    margin-top: 40px;
  }
  .row {
    position: absolute;
    left: 0;
    right: 0;
    height: 58px;
    box-sizing: border-box;
    padding: 7px 16px 7px 14px;
    border-left: 3px solid transparent;
    border-bottom: 1px solid var(--line);
    cursor: default;
    user-select: none;
    -webkit-user-select: none;
    --row-bg: var(--bg);
    background: var(--row-bg);
  }
  /* Hover only while the mouse is in use, so a pointer left on the list is
     not a second cursor while the user moves through it with the keys. */
  .pointing .row:hover {
    --row-bg: var(--bg-hover);
  }
  .pane .row.selected {
    --row-bg: var(--bg-selected);
  }
  .dragging .row {
    cursor: grabbing;
  }
  .mode {
    padding: 0 5px;
    border-radius: 3px;
    background: var(--accent);
    color: var(--bg);
    font-size: 11px;
    font-weight: 600;
  }
  .pane .row.cursor {
    --row-bg: var(--bg-cursor);
  }
  .pane.active .row.cursor {
    border-left-color: var(--accent);
  }
  .line1,
  .line2 {
    display: flex;
    align-items: baseline;
    gap: 8px;
    white-space: nowrap;
    overflow: hidden;
  }
  .from {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--fg-dim);
  }
  .unread .from {
    color: var(--fg);
    font-weight: 600;
  }
  .unread .from::before {
    content: '';
    display: inline-block;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent);
    margin-right: 6px;
    vertical-align: 1px;
  }
  .marks {
    font-size: 12px;
    color: var(--fg-dim);
    display: flex;
    gap: 4px;
  }
  .star {
    color: #e3a008;
  }
  .date {
    font-size: 12px;
    color: var(--fg-faint);
    font-variant-numeric: tabular-nums;
  }
  .subject {
    flex: none;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .unread .subject {
    font-weight: 600;
  }
  .snippet {
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--fg-faint);
    font-size: 13px;
  }
</style>
