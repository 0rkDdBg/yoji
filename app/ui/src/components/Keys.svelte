<script lang="ts">
  // Keys for signed and encrypted mail. Lists the user's own OpenPGP keys
  // and other people's, and the S/MIME certificates that came with signed
  // mail. Keys can be imported from files, generated and exported.
  import { onMount } from 'svelte'
  import { api, type CryptoKey } from '../lib/api'
  import { locale, t, tr } from '../lib/i18n'
  import { errorText, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let keys = $state<CryptoKey[]>([])
  let smime = $state(false)
  let problem = $state('')
  let busy = $state(false)
  /** Files whose secret keys are waiting for their passphrase. */
  let locked = $state<{ paths: string[]; names: string[] } | null>(null)
  let passphrase = $state('')
  /** The key whose 删除 button was pressed once. */
  let deleting = $state<string | null>(null)
  let input: HTMLInputElement | undefined = $state()

  const SOURCE: Record<string, string> = {
    import: t('导入的'),
    generated: t('在 yoji 里生成的'),
    autocrypt: t('对方邮件头里带来的（Autocrypt）'),
    signed: t('对方签名的信带来的'),
  }

  /** Accounts without a secret OpenPGP key of their own. */
  const keyless = $derived(
    mail.accounts.filter((a) => !keys.some((k) => k.secret && k.kind === 'pgp' && k.addrs.includes(a.email.toLowerCase()))),
  )

  async function load() {
    try {
      const list = await api.cryptoKeys()
      keys = list.keys
      smime = list.smime
    } catch (e) {
      problem = errorText(e)
    }
  }

  onMount(() => void load())

  /** Formats the last 16 hex digits in groups of four, as GnuPG shows a key
   *  ID. */
  const short = (fp: string) => fp.slice(-16).replace(/(.{4})(?=.)/g, '$1 ')
  const day = (at: number | null) => (at ? new Date(at * 1000).toLocaleDateString(locale) : '')

  async function importKeys(paths: string[] | null = null, pass: string | null = null) {
    busy = true
    problem = ''
    try {
      const got = await api.importKeys(paths, pass)
      if (!got) return
      await load()
      if (got.locked.length) {
        locked = { paths: got.paths, names: got.locked }
        passphrase = ''
        setTimeout(() => input?.focus(), 0)
      } else {
        locked = null
      }
      if (got.problems.length) problem = got.problems.map((p) => tr(p)).join(t('；'))
      if (got.added.length) {
        const own = got.added.filter((k) => k.secret).length
        mail.toast(own ? t`导入了 ${got.added.length} 把（${own} 把是你自己的私钥）` : t`导入了 ${got.added.length} 把`)
      }
    } catch (e) {
      problem = errorText(e)
    } finally {
      busy = false
    }
  }

  async function generate(account: number, email: string) {
    busy = true
    problem = ''
    try {
      await api.generateKey(account)
      await load()
      mail.toast(t`给 ${email} 生成了 OpenPGP 密钥：写信时点「签名」「加密」就用它，发出的信会在 Autocrypt 头里带上公钥`)
    } catch (e) {
      problem = errorText(e)
    } finally {
      busy = false
    }
  }

  async function exportKey(k: CryptoKey) {
    try {
      const path = await api.exportKey(k.fingerprint)
      if (path) mail.toast(t`公钥存到了 ${path}`)
    } catch (e) {
      problem = errorText(e)
    }
  }

  async function remove(k: CryptoKey) {
    if (deleting !== k.fingerprint) {
      deleting = k.fingerprint
      return
    }
    deleting = null
    try {
      await api.deleteKey(k.fingerprint)
      await load()
      mail.toast(k.secret ? t`删掉了 ${k.label} 的私钥：加密给它的信再也解不开了` : t`删掉了 ${k.label}`)
    } catch (e) {
      problem = errorText(e)
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Escape') {
      if (locked) locked = null
      else mail.overlay = null
    } else if (e.key === 'Enter' && locked && !busy) void importKeys(locked.paths, passphrase)
    else return
    e.preventDefault()
    e.stopPropagation()
  }
</script>

<!-- Focus can end up nowhere when the button that had it is removed. -->
<svelte:window onkeydowncapture={onKeydown} />

<Overlay close wide>
  <div class="keyring">
    <h3>{t('加密密钥')}</h3>
    <p class="why">
      {t('写信时点「签名」「加密」用这里的密钥。OpenPGP：你自己的私钥（导入或生成）签名、解密，别人的公钥用来加密给他们；')}
      {t('对方的公钥也会从他们发来的信头（Autocrypt）里自动记下。')}{#if smime}{t('S/MIME：你自己的证书放在系统钥匙串里（双击 .p12 导入），对方的证书从他们签名的信里自动记下。')}{:else}{t('这个版本不支持 S/MIME。')}{/if}
    </p>
    <div class="actions">
      <button class="primary" disabled={busy} onclick={() => importKeys()}>{t('导入密钥或证书…')}</button>
      {#each keyless as a (a.id)}
        <button disabled={busy} onclick={() => generate(a.id, a.email)}>{t`给 ${a.email} 生成 OpenPGP 密钥`}</button>
      {/each}
    </div>
    {#if locked}
      <label class="row">
        <span>{t`${locked.names.join(t('、'))} 的口令`}</span>
        <input bind:this={input} type="password" bind:value={passphrase} autocomplete="off" />
        <button class="primary" disabled={busy} onclick={() => importKeys(locked?.paths ?? null, passphrase)}>{t('导入')} <kbd>Enter</kbd></button>
      </label>
      <p class="note">{t('口令只用这一次：导入后 yoji 换上自己的随机口令锁住私钥，那个口令存在系统钥匙串里。')}</p>
    {/if}
    {#if problem}<p class="problem">{problem}</p>{/if}
    <ul>
      {#each keys as k (k.fingerprint)}
        <li class:own={k.secret}>
          <div class="what">
            <span class="kind">{k.kind === 'pgp' ? 'OpenPGP' : 'S/MIME'}</span>
            {#if k.secret}<span class="mine">{t('我的')}</span>{/if}
            <b>{k.label || k.addrs[0] || t('（没有名字）')}</b>
            <small>{k.addrs.join(t('、'))}</small>
          </div>
          <div class="detail">
            <code title={k.fingerprint}>{short(k.fingerprint)}</code>
            {SOURCE[k.source] ?? k.source}{#if k.created}{t`，${day(k.created)} 生成`}{/if}{#if k.expires}{t`，${day(k.expires)} 到期`}{/if}
          </div>
          <div class="buttons">
            <button onclick={() => exportKey(k)}>{t('导出公钥')}</button>
            <button class:armed={deleting === k.fingerprint} onclick={() => remove(k)}>
              {deleting === k.fingerprint ? (k.secret ? t('真删？私钥删了就解不开了') : t('再按一次删除')) : t('删除')}
            </button>
          </div>
        </li>
      {:else}
        <li class="empty">{t('还没有密钥。')}</li>
      {/each}
    </ul>
  </div>
</Overlay>

<style>
  .keyring {
    display: flex;
    flex-direction: column;
    max-height: 80vh;
  }
  h3 {
    margin: 0;
    padding: 12px 16px 8px;
    font-size: 14px;
    border-bottom: 1px solid var(--line);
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
    flex-wrap: wrap;
    gap: 8px;
    padding: 10px 16px 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 16px 0;
    font-size: 13px;
  }
  .row > span {
    flex: none;
    color: var(--fg-dim);
  }
  .row input {
    flex: 1;
    font: inherit;
    padding: 5px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
  }
  .keyring ul {
    list-style: none;
    margin: 10px 0 0;
    padding: 0 16px 14px;
    overflow-y: auto;
  }
  /* Overrides the overlay's own list row styles. */
  .keyring ul li {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 2px 12px;
    padding: 8px 0;
    border-top: 1px solid var(--line);
    font-size: 13px;
  }
  .keyring ul li.empty {
    display: block;
    color: var(--fg-faint);
  }
  .what {
    grid-column: 1;
    grid-row: 1;
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
  }
  .what small {
    color: var(--fg-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .kind,
  .mine {
    flex: none;
    font-size: 11px;
    padding: 0 5px;
    border: 1px solid var(--line);
    border-radius: 4px;
    color: var(--fg-dim);
  }
  .mine {
    color: var(--acct-green-ink);
    border-color: var(--acct-green);
  }
  .what b {
    white-space: nowrap;
  }
  .detail {
    grid-column: 1;
    grid-row: 2;
    font-size: 12px;
    color: var(--fg-faint);
  }
  .detail code {
    margin-right: 6px;
    color: var(--fg-dim);
  }
  .buttons {
    grid-column: 2;
    grid-row: 1 / span 2;
    white-space: nowrap;
    display: flex;
    align-items: center;
    gap: 6px;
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
  button.primary kbd {
    background: transparent;
    color: #fff;
    border-color: rgba(255, 255, 255, 0.5);
  }
  button.armed {
    color: var(--danger);
    border-color: var(--danger);
  }
</style>
