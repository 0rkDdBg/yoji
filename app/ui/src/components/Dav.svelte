<script lang="ts">
  // Address books and calendars on CardDAV and CalDAV servers. Shows which
  // are set up, how their last sync went, and where new contacts and accepted
  // invitations go, and lets the user add one.
  import { onMount } from 'svelte'
  import { api, type DavKnown, type DavServer } from '../lib/api'
  import { locale, t, tr } from '../lib/i18n'
  import { errorText, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let servers = $state<DavServer[]>([])
  let problem = $state('')
  let busy = $state(false)
  /** The server whose 删除 button was pressed once. */
  let removing = $state<number | null>(null)

  // Form for adding a server.
  let account = $state<number | null>(mail.accounts[0]?.id ?? null)
  let kind = $state<'card' | 'cal'>('card')
  let url = $state('')
  let username = $state('')
  let password = $state('')
  let known = $state<DavKnown | null>(null)

  const NOUN = { card: t('通讯录'), cal: t('日历') }

  async function load() {
    try {
      servers = await api.davServers()
    } catch (e) {
      problem = errorText(e)
    }
  }

  /** Fills the form with what the account's provider is known to offer. */
  async function fill() {
    known = null
    if (account == null) {
      url = ''
      username = ''
      return
    }
    try {
      known = await api.davKnown(account)
      url = (kind === 'card' ? known.card : known.cal) ?? ''
      username = known.username
    } catch (e) {
      problem = errorText(e)
    }
  }

  onMount(() => {
    void load()
    void fill()
  })

  const ago = (at: number | null) => {
    if (!at) return t('还没同步过')
    const s = Math.floor(Date.now() / 1000) - at
    if (s < 60) return t('刚刚同步')
    if (s < 3600) return t`${Math.floor(s / 60)} 分钟前同步`
    const d = new Date(at * 1000)
    return t`${d.toLocaleDateString(locale)} ${d.toTimeString().slice(0, 5)} 同步`
  }

  async function add() {
    busy = true
    problem = ''
    try {
      const s = await api.addDav(kind, account, url, username, password || null)
      password = ''
      await load()
      if (kind === 'cal') mail.calendarsChanged()
      const names = s.books.map((b) => b.name).join(t('、'))
      mail.toast(kind === 'card' ? t`找到了 ${s.books.length} 个通讯录：${names}` : t`找到了 ${s.books.length} 个日历：${names}`)
    } catch (e) {
      problem = errorText(e)
    } finally {
      busy = false
    }
  }

  async function syncNow() {
    busy = true
    problem = ''
    try {
      const r = await api.syncDav()
      await load()
      const parts = [
        r.added && t`新来 ${r.added} 人`,
        r.updated && t`更新 ${r.updated} 人`,
        r.removed && t`去掉 ${r.removed} 人`,
        r.sent && t`传上去 ${r.sent} 人`,
        r.deleted && t`在服务器上删了 ${r.deleted} 人`,
      ].filter(Boolean)
      if (r.errors.length) problem = r.errors.map((p) => tr(p)).join(t('；'))
      else mail.toast(parts.length ? t`同步好了：${parts.join(t('，'))}` : t('同步好了，两边一样'))
    } catch (e) {
      problem = errorText(e)
    } finally {
      busy = false
    }
  }

  async function makeMain(book: number) {
    try {
      await api.mainBook(book)
      await load()
      mail.calendarsChanged()
    } catch (e) {
      problem = errorText(e)
    }
  }

  async function remove(s: DavServer) {
    if (removing !== s.id) {
      removing = s.id
      return
    }
    removing = null
    try {
      await api.removeDav(s.id)
      await load()
      if (s.kind === 'cal') mail.calendarsChanged()
      mail.toast(s.kind === 'card' ? t('不再同步它了：它带来的联系人从这里去掉，服务器上的还在') : t('不再往这个日历里放会议了'))
    } catch (e) {
      problem = errorText(e)
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Escape') {
      if (removing != null) removing = null
      else mail.overlay = null
    } else return
    e.preventDefault()
    e.stopPropagation()
  }
</script>

<svelte:window onkeydowncapture={onKeydown} />

<Overlay close wide>
  <div class="dav">
    <h3>{t('通讯录和日历同步')}</h3>
    <p class="why">
      {t('通讯录（CardDAV）：服务器上的联系人和这里的通讯录两边同步，这里改了、删了，那边也改、也删；新建的人存到勾着的那个通讯录。')}
      {t('日历（CalDAV）：接受会议邀请时放进勾着的日历，拒绝或会议取消时拿出来。')}
    </p>
    {#if servers.length}
      <div class="actions">
        <button class="primary" disabled={busy} onclick={syncNow}>{busy ? t('正在同步…') : t('立即同步')}</button>
        <span class="note">{t('平时每 15 分钟同步一次，这里改了人几秒后就同步。')}</span>
      </div>
    {/if}
    {#if problem}<p class="problem">{problem}</p>{/if}
    {#each servers as s (s.id)}
      <section>
        <div class="head">
          <span class="kind">{NOUN[s.kind]}</span>
          <b>{s.email ?? s.username}</b>
          <small title={s.url}>{s.url}</small>
          <span class="status" class:bad={s.error}>{s.error != null ? tr(s.error) : ago(s.synced_at)}</span>
          <button class:armed={removing === s.id} onclick={() => remove(s)}>
            {removing === s.id ? t('真不同步了？') : t('删除')}
          </button>
        </div>
        <ul>
          {#each s.books as b (b.id)}
            <li>
              <label>
                <input type="radio" name={`main-${s.kind}`} checked={b.main} onchange={() => makeMain(b.id)} />
                {#if b.color}<span class="dot" style:background={b.color}></span>{/if}
                {b.name}
                {#if s.kind === 'card'}<small>{t`${b.count} 人`}</small>{/if}
                {#if b.main}<small class="main">{s.kind === 'card' ? t('新建的人存这里') : t('会议放这里')}</small>{/if}
              </label>
            </li>
          {/each}
        </ul>
      </section>
    {/each}
    <form
      class="add"
      onsubmit={(e) => {
        e.preventDefault()
        if (!busy) void add()
      }}
    >
      <h4>{t('添加')}</h4>
      <div class="row">
        <select bind:value={account} onchange={fill} aria-label={t('邮箱账号')}>
          {#each mail.accounts as a (a.id)}<option value={a.id}>{a.email}</option>{/each}
          <option value={null}>{t('别的服务器')}</option>
        </select>
        <select bind:value={kind} onchange={fill} aria-label={t('种类')}>
          <option value="card">{NOUN.card}</option>
          <option value="cal">{NOUN.cal}</option>
        </select>
      </div>
      <label class="row"><span>{t('地址')}</span><input bind:value={url} placeholder="https://dav.example.com/" spellcheck="false" /></label>
      <label class="row"><span>{t('用户名')}</span><input bind:value={username} spellcheck="false" autocomplete="off" /></label>
      <label class="row">
        <span>{t('密码')}</span>
        <input
          type="password"
          bind:value={password}
          autocomplete="off"
          placeholder={account == null ? '' : t('留空就用这个邮箱的密码（授权码）')}
        />
      </label>
      {#if account != null && known && !(kind === 'card' ? known.card : known.cal)}
        <p class="note">
          {kind === 'card'
            ? t('这个邮箱的服务商没有通讯录同步（CardDAV/CalDAV）；有别的服务器的话，填它的地址。')
            : t('这个邮箱的服务商没有日历同步（CardDAV/CalDAV）；有别的服务器的话，填它的地址。')}
        </p>
      {:else if known?.oauth}
        <p class="note">
          {kind === 'card'
            ? t('这个账号是在浏览器里登录的，那份登录多半进不了通讯录：不行的话，在服务商那里建一个应用专用密码填在这里。')
            : t('这个账号是在浏览器里登录的，那份登录多半进不了日历：不行的话，在服务商那里建一个应用专用密码填在这里。')}
        </p>
      {:else if url.includes('qq.com')}
        <p class="note">{t('QQ 邮箱要先在网页版 设置 → 账号 里开启 CardDAV/CalDAV 服务，授权码和收信的一样能用。')}</p>
      {/if}
      <div class="row end">
        <button class="primary" type="submit" disabled={busy || !url.trim() || !username.trim()}>{busy ? t('正在连接…') : t('连接')}</button>
      </div>
    </form>
  </div>
</Overlay>

<style>
  .dav {
    display: flex;
    flex-direction: column;
    max-height: 80vh;
    overflow-y: auto;
    padding-bottom: 14px;
  }
  h3 {
    margin: 0;
    padding: 12px 16px 8px;
    font-size: 14px;
    border-bottom: 1px solid var(--line);
  }
  h4 {
    margin: 0 0 6px;
    font-size: 13px;
  }
  .why,
  .note,
  .problem {
    margin: 10px 16px 0;
    font-size: 12px;
    line-height: 1.6;
    color: var(--fg-dim);
  }
  .note {
    color: var(--fg-faint);
  }
  .problem {
    color: var(--danger);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 16px 0;
  }
  .actions .note {
    margin: 0;
  }
  section {
    margin: 10px 16px 0;
    padding-top: 8px;
    border-top: 1px solid var(--line);
    font-size: 13px;
  }
  .head {
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
  }
  .head small {
    color: var(--fg-faint);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
    flex: 1;
  }
  .status {
    flex: none;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .status.bad {
    color: var(--danger);
    flex: 1;
  }
  .kind {
    flex: none;
    font-size: 11px;
    padding: 0 5px;
    border: 1px solid var(--line);
    border-radius: 4px;
    color: var(--fg-dim);
  }
  .dav ul {
    list-style: none;
    margin: 4px 0 0;
    padding: 0;
  }
  .dav ul li {
    padding: 3px 0;
    border: none;
  }
  .dav ul label {
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
  }
  .dav ul small {
    color: var(--fg-faint);
  }
  .dav ul small.main {
    color: var(--acct-green-ink);
  }
  .dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
  }
  .add {
    margin: 14px 16px 0;
    padding-top: 10px;
    border-top: 1px solid var(--line);
  }
  .add .note {
    margin: 6px 0 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 6px;
    font-size: 13px;
  }
  .row.end {
    justify-content: flex-end;
  }
  .row > span {
    flex: none;
    width: 4em;
    color: var(--fg-dim);
  }
  .row input,
  .row select {
    font: inherit;
    padding: 4px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
  }
  .row input {
    flex: 1;
  }
  button {
    font: inherit;
    font-size: 12px;
    color: var(--fg);
    background: var(--bg-side);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 3px 10px;
    cursor: pointer;
    flex: none;
  }
  button:disabled {
    opacity: 0.6;
    cursor: default;
  }
  button.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }
  button.armed {
    color: var(--danger);
    border-color: var(--danger);
  }
</style>
