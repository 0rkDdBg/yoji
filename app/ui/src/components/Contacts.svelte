<script lang="ts">
  // Address book: contacts with their addresses, phone numbers and groups,
  // and vCard import and export. Opened for a given address, it shows that
  // contact, or a new card for them. A contact may live in an address book
  // on a CardDAV server, synced both ways.
  import { onMount, tick } from 'svelte'
  import { api, listen, type Addr, type DavServer, type Person } from '../lib/api'
  import { locale, t, tc, tr } from '../lib/i18n'
  import { isMac } from '../lib/keys'
  import { errorText, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let { who }: { who: Addr | null } = $props()

  interface Form {
    name: string
    emails: string
    phones: string
    org: string
    groups: string
    note: string
    /** ID of the server address book, or '' for a local-only contact. */
    book: string
  }

  let people = $state<Person[]>([])
  let loaded = $state(false)
  let query = $state('')
  /** Names whose pinyin or initials match the query. */
  let pinyinHits = $state(new Set<string>())
  let group = $state<string | null>(null)
  /** The open card: a contact's id, 0 for a new one, null for none. */
  let open = $state<number | null>(null)
  /** CardDAV servers, with their address books. */
  let servers = $state<DavServer[]>([])
  let syncing = $state(false)

  const books = $derived(
    servers.flatMap((s) => s.books.map((b) => ({ ...b, label: t`${b.name}（${s.email ?? s.username}）` }))),
  )
  let form = $state<Form>(blank())
  let saved = $state('')
  let deleting = $state(false)
  let renaming = $state<string | null>(null)
  let groupName = $state('')
  let searchInput: HTMLInputElement | undefined = $state()
  let book: HTMLDivElement | undefined = $state()
  let nameInput: HTMLInputElement | undefined = $state()
  const syncState = $derived.by(() => {
    const bad = servers.find((s) => s.error)
    if (bad) return t`上次同步出错：${tr(bad.error ?? '')}`
    const at = Math.max(0, ...servers.map((s) => s.synced_at ?? 0))
    return at ? t`上次同步 ${new Date(at * 1000).toLocaleString(locale)}` : t('还没同步过')
  })

  function blank(): Form {
    const main = books.find((b) => b.main)
    return { name: '', emails: '', phones: '', org: '', groups: '', note: '', book: main ? String(main.id) : '' }
  }

  function toForm(p: Person): Form {
    return {
      name: p.name,
      emails: p.emails.join('\n'),
      phones: p.phones.join('\n'),
      org: p.org,
      groups: p.groups.join(t('，')),
      note: p.note,
      book: p.book == null ? '' : String(p.book),
    }
  }

  const lines = (s: string) => s.split(/[\n,，;；]+/).map((x) => x.trim()).filter(Boolean)
  const changed = $derived(JSON.stringify(form) !== saved)

  /** Groups with their member counts. Spellings that differ only in case
   *  count as one group. */
  const groups = $derived.by(() => {
    const by = new Map<string, [string, number]>()
    for (const p of people)
      for (const g of p.groups) {
        const k = g.toLowerCase()
        const had = by.get(k)
        by.set(k, [had?.[0] ?? g, (had?.[1] ?? 0) + 1])
      }
    return [...by.values()].sort((a, b) => a[0].localeCompare(b[0], 'zh'))
  })

  const inGroup = (p: Person, g: string) => p.groups.some((x) => x.toLowerCase() === g.toLowerCase())

  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase()
    return people.filter((p) => {
      if (group != null && !inGroup(p, group)) return false
      if (!q) return true
      return (
        p.name.toLowerCase().includes(q) ||
        pinyinHits.has(p.name) ||
        p.org.toLowerCase().includes(q) ||
        p.emails.some((e) => e.toLowerCase().includes(q)) ||
        p.phones.some((t) => t.replace(/\s/g, '').includes(q.replace(/\s/g, '')))
      )
    })
  })

  const current = $derived(open ? people.find((p) => p.id === open) : undefined)

  async function load() {
    people = await api.addressBook()
    loaded = true
  }

  async function loadServers() {
    servers = (await api.davServers().catch(() => [] as DavServer[])).filter((s) => s.kind === 'card')
  }

  async function syncNow() {
    syncing = true
    try {
      const r = await api.syncDav()
      await Promise.all([load(), loadServers()])
      if (current) show(current)
      if (r.errors.length) mail.toast(r.errors.map((p) => tr(p)).join(t('；')), true)
      else {
        const n = r.added + r.updated + r.removed + r.sent + r.deleted
        mail.toast(n ? t`同步好了：来了 ${r.added + r.updated + r.removed} 人的变化，传上去 ${r.sent + r.deleted} 人的` : t('同步好了，两边一样'))
      }
    } catch (e) {
      mail.toast(errorText(e), true)
    } finally {
      syncing = false
    }
  }

  let pinyinToken = 0
  async function onQuery() {
    const q = query.trim()
    const t = ++pinyinToken
    if (!/^[a-z]+$/i.test(q)) {
      pinyinHits = new Set()
      return
    }
    const names = people.map((p) => p.name).filter(Boolean)
    const hits = await api.pinyinMatch(q.toLowerCase(), names, 'names').catch(() => [] as boolean[])
    if (t === pinyinToken) pinyinHits = new Set(names.filter((_, i) => hits[i]))
  }

  function show(p: Person | null, fill?: Partial<Form>) {
    open = p ? p.id : 0
    form = p ? toForm(p) : { ...blank(), ...fill }
    saved = p ? JSON.stringify(form) : JSON.stringify(blank())
    deleting = false
  }

  async function startNew(fill?: Partial<Form>) {
    show(null, { groups: group ?? '', ...fill })
    await tick()
    nameInput?.focus()
  }

  async function save() {
    if (open == null) return
    const base = current ?? { id: 0, uid: '', name: '', emails: [], phones: [], org: '', note: '', groups: [], book: null }
    try {
      const p = await api.saveContact({
        ...base,
        name: form.name,
        emails: lines(form.emails),
        phones: lines(form.phones),
        org: form.org,
        groups: lines(form.groups),
        note: form.note,
        book: form.book ? Number(form.book) : null,
      })
      await load()
      show(p)
      mail.toast(base.id ? t`已保存 ${p.name || p.emails[0]}` : t`已把 ${p.name || p.emails[0]} 加到通讯录`)
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  async function remove() {
    if (!current) return
    if (!deleting) {
      deleting = true
      return
    }
    try {
      await api.deleteContacts([current.id])
      mail.toast(t`已从通讯录删除 ${current.name || current.emails[0]}`)
      open = null
      await load()
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  function write(addrs: string[]) {
    if (!addrs.length) return
    mail.overlay = null
    mail.compose('new', null, `mailto:${addrs.join(',')}`)
  }

  const groupAddrs = (g: string) => people.filter((p) => inGroup(p, g) && p.emails.length).map((p) => p.emails[0])

  async function renameGroup() {
    const from = renaming
    const to = groupName.trim()
    renaming = null
    searchInput?.focus()
    if (!from || !to || to === from) return
    try {
      const n = await api.changeGroup(from, to)
      group = to
      await load()
      if (current) show(current)
      mail.toast(t`分组「${from}」改名为「${to}」（${n} 人）`)
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  async function dissolve(g: string) {
    try {
      const n = await api.changeGroup(g, null)
      group = null
      await load()
      if (current) show(current)
      mail.toast(t`已解散分组「${g}」，${n} 人还在通讯录里`)
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  async function importFile() {
    try {
      const r = await api.importContacts()
      if (!r) return
      await load()
      mail.toast(r.updated ? t`导入了 ${r.added} 人，合并了 ${r.updated} 个已有的` : t`导入了 ${r.added} 人`)
    } catch (e) {
      mail.toast(t`没能导入：${errorText(e)}`, true)
    }
  }

  async function exportFile() {
    const ids = group != null || query.trim() ? shown.map((p) => p.id) : null
    try {
      const r = await api.exportContacts(ids)
      if (r) mail.toast(t`已导出 ${r[0]} 人到 ${r[1]}`)
    } catch (e) {
      mail.toast(t`没能导出：${errorText(e)}`, true)
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    const mod = isMac ? e.metaKey : e.ctrlKey
    if (e.key === 'Escape') {
      if (renaming) renaming = null
      else if (deleting) deleting = false
      else mail.overlay = null
    } else if (mod && (e.key === 'Enter' || e.key.toLowerCase() === 's')) save()
    else if (mod && e.key.toLowerCase() === 'n') startNew()
    else if (mod && e.key.toLowerCase() === 'f') searchInput?.focus()
    else if (e.target === searchInput && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
      const i = shown.findIndex((p) => p.id === open)
      const next = shown[Math.max(0, Math.min(shown.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))]
      if (next) show(next)
    } else if (e.target === searchInput && e.key === 'Enter' && shown.length) show(shown[0])
    else return
    e.preventDefault()
    e.stopPropagation()
  }

  // Pick up what a sync brings in while this is open.
  onMount(() => {
    const off = listen('yoji://contacts', () => {
      void load().then(() => {
        if (current && !changed) show(current)
      })
      void loadServers()
    })
    return () => void off.then((f) => f())
  })

  onMount(async () => {
    try {
      await Promise.all([load(), loadServers()])
    } catch (e) {
      mail.overlay = null
      mail.toast(errorText(e), true)
      return
    }
    const found = who && people.find((p) => p.emails.some((e) => e.toLowerCase() === who.addr.toLowerCase()))
    if (found) show(found)
    else if (who) await startNew({ name: who.name ?? '', emails: who.addr })
    else {
      if (people.length) show(people[0])
      searchInput?.focus()
    }
  })
</script>

<!-- Esc also closes it when focus is not inside (after a click on the list). -->
<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && !e.defaultPrevented && !(e.target instanceof Node && book?.contains(e.target))) mail.overlay = null
  }}
/>

<Overlay wide close>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="book" bind:this={book} onkeydowncapture={onKeydown}>
    <header>
      <h3>{t('通讯录')}</h3>
      <input
        class="search"
        bind:this={searchInput}
        bind:value={query}
        oninput={onQuery}
        placeholder={t('找人：名字、拼音、邮箱、电话')}
        spellcheck="false"
        aria-label={t('找人')}
      />
      <button onclick={() => startNew()} title={t`新建（${isMac ? '⌘' : 'Ctrl+'}N）`}>{t('新建')}</button>
      <button onclick={importFile} title={t('从 .vcf 文件导入（手机、Google、Outlook、苹果通讯录导出的都行）')}>{t('导入')}</button>
      <button onclick={exportFile} title={t('导出成 .vcf 文件；选了分组或在找人时，只导出列出来的')}>{t('导出')}</button>
      {#if servers.length}
        <button onclick={syncNow} disabled={syncing} class:bad={servers.some((s) => s.error)} title={syncState}
          >{syncing ? t('同步中…') : t('同步')}</button
        >
      {/if}
      <button onclick={() => (mail.overlay = 'dav')} title={t('和 iCloud、QQ 邮箱、Fastmail、Nextcloud 等的通讯录（CardDAV）同步')}>{t('服务器…')}</button>
    </header>
    <div class="body">
      <nav class="groups" aria-label={t('分组')}>
        <button class:on={group == null} onclick={() => (group = null)}>{t('全部')} <span>{people.length}</span></button>
        {#each groups as [g, n] (g)}
          {#if renaming === g}
            <!-- svelte-ignore a11y_autofocus -->
            <input
              class="rename"
              bind:value={groupName}
              autofocus
              onkeydown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault()
                  renameGroup()
                }
              }}
              onblur={renameGroup}
              aria-label={t('分组的新名字')}
            />
          {:else}
            <button
              class:on={group === g}
              onclick={() => (group = group === g ? null : g)}
              ondblclick={() => {
                renaming = g
                groupName = g
              }}
              title={t('双击改名')}>{g} <span>{n}</span></button
            >
          {/if}
        {/each}
        {#if group != null}
          <div class="group-actions">
            <button onclick={() => write(groupAddrs(group!))} disabled={!groupAddrs(group).length}>{t('写信给整组')}</button>
            <button
              onclick={() => {
                renaming = group
                groupName = group!
              }}>{t('改名')}</button
            >
            <button class="danger" onclick={() => dissolve(group!)} title={t('人还留在通讯录里')}>{t('解散分组')}</button>
          </div>
        {/if}
        {#if loaded && !groups.length}
          <p class="hint">{t('给人填上分组（如：同事），写信时输入分组名就能一次加上整组。')}</p>
        {/if}
      </nav>
      <ul class="people">
        {#each shown as p (p.id)}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
          <li class:at={p.id === open} onclick={() => show(p)}>
            <span class="who">{p.name || p.emails[0] || t('（没有名字）')}</span>
            <span class="addr">{p.name ? (p.emails[0] ?? p.phones[0] ?? '') : ''}</span>
          </li>
        {:else}
          {#if loaded}
            <li class="empty">{people.length ? tc('contacts', '没有找到') : t('通讯录还是空的：新建，或者导入 .vcf 文件')}</li>
          {/if}
        {/each}
      </ul>
      <section class="card">
        {#if open != null}
          <label class="row">
            <span>{t('名字')}</span>
            <input bind:this={nameInput} bind:value={form.name} spellcheck="false" />
          </label>
          <label class="row top">
            <span>{t('邮箱')}</span>
            <textarea bind:value={form.emails} rows="2" spellcheck="false" placeholder={t('一行一个，第一个是写信时用的')}></textarea>
          </label>
          <label class="row top">
            <span>{t('电话')}</span>
            <textarea bind:value={form.phones} rows="2" spellcheck="false" placeholder={t('一行一个')}></textarea>
          </label>
          <label class="row">
            <span>{t('单位')}</span>
            <input bind:value={form.org} spellcheck="false" />
          </label>
          <label class="row">
            <span>{t('分组')}</span>
            <input bind:value={form.groups} spellcheck="false" placeholder={t('用逗号隔开，如：同事，邻居')} />
          </label>
          <label class="row top">
            <span>{t('备注')}</span>
            <textarea bind:value={form.note} rows="3"></textarea>
          </label>
          {#if books.length}
            <label class="row">
              <span>{t('存在')}</span>
              <select bind:value={form.book} title={t('存在服务器的通讯录里的，会同步到那里（和手机等别的设备上）')}>
                <option value="">{t('只在本机')}</option>
                {#each books as b (b.id)}<option value={String(b.id)}>{b.label}</option>{/each}
              </select>
            </label>
          {/if}
          <footer>
            <button class="primary" onclick={save} disabled={!changed}>{t('保存')} <kbd>{isMac ? '⌘' : 'Ctrl+'}Enter</kbd></button>
            {#if current}
              <button onclick={() => write(current.emails.slice(0, 1))} disabled={!current.emails.length}>{t('写信')}</button>
              <button class="danger" onclick={remove}>{deleting ? t('确定删除？') : t('删除')}</button>
            {:else}
              <button onclick={() => (open = null)}>{t('取消')}</button>
            {/if}
          </footer>
        {:else if loaded}
          <p class="hint">{t('左边选一个人，或者新建。')}</p>
        {/if}
      </section>
    </div>
  </div>
</Overlay>

<style>
  .book {
    display: flex;
    flex-direction: column;
    height: min(560px, 66vh);
    min-height: 0;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 48px 8px 16px;
    border-bottom: 1px solid var(--line);
  }
  h3 {
    margin: 0;
    font-size: 14px;
    flex: none;
  }
  .book input,
  .book select,
  .book textarea {
    font: inherit;
    font-size: 13px;
    color: var(--fg);
    background: var(--bg);
    padding: 5px 8px !important;
    border: 1px solid var(--line) !important;
    border-radius: 6px;
    outline: none;
    min-width: 0;
  }
  .book input:focus,
  .book textarea:focus {
    border-color: var(--accent) !important;
  }
  .search {
    flex: 1;
  }
  .body {
    flex: 1;
    display: flex;
    min-height: 0;
  }
  .groups {
    flex: none;
    width: 140px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 6px;
    border-right: 1px solid var(--line);
    overflow-y: auto;
    background: var(--bg-side);
  }
  .groups > button {
    display: flex;
    justify-content: space-between;
    border: 0;
    background: none;
    padding: 5px 8px;
    text-align: left;
  }
  .groups > button.on {
    background: var(--bg-cursor);
  }
  .groups > button span {
    color: var(--fg-faint);
    font-size: 12px;
  }
  .rename {
    width: 100%;
  }
  .group-actions {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 8px;
    padding-top: 8px;
    border-top: 1px solid var(--line);
  }
  .group-actions button {
    font-size: 12px;
  }
  .people {
    flex: none;
    width: 230px;
    border-right: 1px solid var(--line);
  }
  .people li {
    flex-direction: column;
    align-items: flex-start !important;
    gap: 0 !important;
    padding: 6px 10px !important;
  }
  .people li:not(.empty):hover {
    background: var(--bg-hover);
  }
  .people li.at {
    background: var(--bg-cursor);
  }
  .who,
  .addr {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .addr {
    color: var(--fg-dim);
    font-size: 12px;
  }
  .empty {
    color: var(--fg-dim);
  }
  .card {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    padding: 6px 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 5px 16px;
  }
  .row.top {
    align-items: flex-start;
  }
  .row > span {
    flex: none;
    width: 3em;
    color: var(--fg-dim);
    font-size: 13px;
    padding-top: 4px;
  }
  .row > input,
  .row > textarea {
    flex: 1;
  }
  textarea {
    resize: vertical;
  }
  footer {
    display: flex;
    gap: 8px;
    padding: 10px 16px;
  }
  .hint {
    color: var(--fg-faint);
    font-size: 12px;
    line-height: 1.5;
    padding: 8px 16px;
    margin: 0;
  }
  .groups .hint {
    padding: 8px 4px;
  }
  button {
    font: inherit;
    font-size: 13px;
    color: var(--fg);
    background: var(--bg-side);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 10px;
    cursor: pointer;
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  button.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }
  button.primary kbd {
    background: transparent;
    color: #fff;
    border-color: rgba(255, 255, 255, 0.5);
  }
  header button.bad {
    color: var(--danger);
  }
  button.danger {
    color: var(--danger);
  }
</style>
