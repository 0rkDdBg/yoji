<script lang="ts">
  // Adds an account, or gives one a new password or sign-in. The servers
  // come from the provider table by the address's domain, and can be
  // changed. For a domain yoji does not know, they are looked up on the
  // network, and otherwise filled in by hand.
  // Gmail and Outlook can sign in in the browser (OAuth), with a client the
  // user registered, because yoji ships no OAuth client of its own.
  import { onMount, untrack } from 'svelte'
  import { api, type Auth, type Found, type OAuthClients, type ProviderView, type Security, type ServerSettings } from '../lib/api'
  import { t, tr } from '../lib/i18n'
  import { errorText, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  const current = $derived(mail.accounts.find((a) => a.id === mail.passwordFor) ?? null)
  let email = $state('')
  let password = $state('')
  let busy = $state(false)
  /** Waiting for the user to sign in in the browser. */
  let waiting = $state(false)
  let error = $state('')
  let first: HTMLInputElement | undefined = $state()
  let found = $state<ProviderView | null>(null)
  /** The servers shown. Filled in from the provider when the address
   *  changes. */
  let settings = $state<ServerSettings | null>(null)
  let showServers = $state(false)
  /** Servers found on the network for a domain yoji does not know. */
  let discovered = $state<Found | null>(null)
  let finding = $state(false)
  let discovering: Promise<void> | null = null
  /** Whether the user changed the servers. Settings found later then leave
   *  them alone. */
  let edited = false
  let lookedUp = ''
  let method = $state<Auth>('password')
  let clients = $state<OAuthClients>({ google: false, microsoft: false })
  let clientId = $state('')
  let clientSecret = $state('')

  onMount(() => {
    first?.focus()
    api.oauthClients().then((c) => (clients = c), () => {})
    if (current && current.auth !== 'password') method = current.auth
  })

  /** Help text while the browser is open, by sign-in provider. */
  const OPENED: Record<Exclude<Auth, 'password'>, string> = {
    google: t('已在浏览器里打开 Google 的登录页。登录并同意以后回到这里；五分钟内没登录完就作废。'),
    microsoft: t('已在浏览器里打开微软的登录页。登录并同意以后回到这里；五分钟内没登录完就作废。'),
  }
  /** Help text before the browser opens. */
  const OPENS: Record<Exclude<Auth, 'password'>, string> = {
    google: t('点「在浏览器里登录」会在系统浏览器里打开 Google 的登录页。yoji 不经手密码，只把登录凭据存在系统的凭据管理器里。'),
    microsoft: t('点「在浏览器里登录」会在系统浏览器里打开微软的登录页。yoji 不经手密码，只把登录凭据存在系统的凭据管理器里。'),
  }
  /** The choices for an address on a custom domain. */
  const HOSTED: Record<Exclude<Auth, 'password'>, string> = { google: 'Google Workspace', microsoft: 'Microsoft 365' }
  const REGISTER: Record<Exclude<Auth, 'password'>, string> = {
    google: t(
      '先在 console.cloud.google.com 建一个项目，启用 Gmail API；「OAuth 同意屏幕」选「外部」，把自己加为测试用户；再在「凭据」里创建 OAuth 客户端 ID，类型选「桌面应用」，把客户端 ID 和密钥填在这里。应用停在「测试」状态时，登录 7 天后要重来，发布后就不会。',
    ),
    microsoft: t(
      '先在 entra.microsoft.com 的「应用注册」里新注册一个应用，账户类型选「任何组织目录中的帐户和个人 Microsoft 帐户」，重定向 URI 选「公共客户端/本机」，填 http://localhost；把「应用程序(客户端) ID」填在这里。',
    ),
  }

  /** Guesses servers for a domain yoji does not know, with imap. and smtp.
   *  in front. */
  function guess(address: string): ServerSettings {
    const domain = address.split('@')[1]?.trim().toLowerCase() ?? ''
    return {
      imap_host: domain ? `imap.${domain}` : '',
      imap_port: 993,
      imap_security: 'tls',
      smtp_host: domain ? `smtp.${domain}` : '',
      smtp_port: 465,
      smtp_security: 'tls',
      username: address.trim(),
    }
  }

  let looking: Promise<void> = Promise.resolve()

  /** Looks up the address once per address. A lookup under way is
   *  awaited. */
  function lookUp(): Promise<void> {
    const address = email.trim()
    if (address === lookedUp || !address.includes('@')) return looking
    lookedUp = address
    looking = lookUpNow(address)
    return looking
  }

  async function lookUpNow(address: string) {
    try {
      const view = await api.provider(address)
      if (address !== email.trim()) return
      found = view
      const p = view.provider
      settings = p ? { ...p.settings } : guess(address)
      showServers = !p
      edited = false
      discovered = null
      // Use the browser where a password will not do, or where a client is
      // available to sign in with.
      method = p?.oauth && (!p.password || clients[p.oauth as 'google' | 'microsoft']) ? p.oauth : 'password'
      discovering = p ? null : discover(address)
    } catch {
      found = null
    }
  }

  async function discover(address: string) {
    finding = true
    try {
      const f = await api.autoconfig(address)
      if (address !== email.trim()) return
      discovered = f
      if (f && !edited) {
        settings = { ...f.settings }
        showServers = false
      }
      // Mail hosted at Google or Microsoft signs in there.
      if (f) method = f.hosted ?? 'password'
    } catch {
      // Nothing found, so the guesses stay.
    } finally {
      if (address === email.trim()) finding = false
    }
  }

  const SOURCE: Record<Found['source'], string> = {
    domain: t('这个域名自己公布的设置'),
    ispdb: t('Thunderbird 的服务器数据库里查到的'),
    mx: t('按这个域名的收信服务器认出来的'),
  }

  const provider = $derived(found?.provider ?? null)
  /** The ways the address can log in, when there is a choice. */
  const methods = $derived.by((): Auth[] => {
    if (current) return []
    // Settings found on the network leave either one way, or the host's
    // sign-in and a password.
    if (!provider && discovered) return discovered.hosted ? [discovered.hosted, 'password'] : []
    if (!provider) return found ? ['password', 'google', 'microsoft'] : []
    if (!provider.oauth) return []
    return provider.password ? [provider.oauth, 'password'] : []
  })
  const oauth = $derived(method === 'password' ? null : method)
  const needsClient = $derived(oauth != null && !clients[oauth])
  const secretName = $derived(current ? t('授权码') : (provider?.secret_name ?? t('授权码 / 密码')))

  async function submit(e: Event) {
    e.preventDefault()
    error = ''
    // The form closes on success, so keep the account it was for.
    const account = untrack(() => current)
    if (!account) {
      await lookUp()
      // Wait for servers still being looked up. If they sign in in the
      // browser, show that first.
      const before = method
      await discovering
      if (method !== before) return
    }
    busy = true
    try {
      if (oauth) {
        if (needsClient) {
          await api.setOAuthClient(oauth, clientId, clientSecret)
          clients = { ...clients, [oauth]: true }
        }
        waiting = true
        if (account) await api.signInAgain(account.id)
        // A custom domain hosted at Google or Microsoft gets their servers.
        else await api.addOAuthAccount(email, oauth, provider ? numbered(settings) : null)
      } else if (account) {
        await api.setPassword(account.id, password)
      } else {
        await api.addAccount(email, password, numbered(settings))
      }
      mail.overlay = null
      await mail.loadAccounts()
      if (!mail.mailboxId) await mail.openHome()
      mail.toast(account ? (oauth ? t('已重新登录') : t('授权码已更新，正在重新登录')) : t('账号已添加，正在同步'))
    } catch (err) {
      error = errorText(err)
    } finally {
      busy = false
      waiting = false
    }
  }

  function numbered(s: ServerSettings | null): ServerSettings | null {
    return s && { ...s, imap_port: Number(s.imap_port), smtp_port: Number(s.smtp_port) }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key === 'Escape' && mail.accounts.length && !waiting) mail.overlay = null
  }

  const SECURITY: [Security, string][] = [
    ['tls', 'SSL/TLS'],
    ['starttls', 'STARTTLS'],
  ]
</script>

<Overlay close stay={!mail.accounts.length || waiting}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form onsubmit={submit} onkeydown={onKeydown}>
    <h2>
      {#if !current}{t('添加邮箱')}{:else if current.auth !== 'password'}{t`重新登录 ${current.email}`}{:else}{t`重新输入 ${current.email} 的授权码`}{/if}
    </h2>
    {#if !current}
      <label>
        {t('邮箱地址')}
        <input
          bind:this={first}
          bind:value={email}
          onblur={lookUp}
          oninput={() => (error = '')}
          type="email"
          placeholder="you@163.com"
          autocomplete="username"
          required
        />
      </label>
      {#if provider}<p class="provider">{provider.name}</p>
      {:else if discovered}<p class="provider">{tr(discovered.name)}<span>{t`（${SOURCE[discovered.source]}）`}</span></p>
      {:else if finding}<p class="provider"><span>{t('正在查找服务器设置…')}</span></p>{/if}
    {/if}
    {#if methods.length}
      <div class="methods" role="radiogroup" aria-label={t('登录方式')}>
        {#each methods as m (m)}
          <label class="method">
            <input type="radio" bind:group={method} value={m} />
            {#if m === 'password'}{provider ? provider.secret_name : t('密码')}
            {:else if provider}{t('在浏览器里登录')}
            {:else}{HOSTED[m]}{/if}
          </label>
        {/each}
      </div>
    {/if}
    {#if oauth}
      {#if needsClient}
        <p class="help">{REGISTER[oauth]}</p>
        <div class="client">
          <label>
            {t('客户端 ID')}
            <input bind:value={clientId} spellcheck="false" autocomplete="off" required />
          </label>
          {#if oauth === 'google'}
            <label>
              {t('客户端密钥')}
              <input bind:value={clientSecret} spellcheck="false" autocomplete="off" required />
            </label>
          {/if}
        </div>
      {/if}
      <p class="help">
        {#if waiting}
          {OPENED[oauth]}
        {:else}
          {OPENS[oauth]}
        {/if}
        {#if oauth === 'google'}{t('Gmail 要经代理才连得上，换取凭据的请求也走图片代理。')}{/if}
      </p>
    {:else}
      <label>
        {secretName}
        {#if current}
          <input bind:this={first} bind:value={password} type="password" autocomplete="current-password" required />
        {:else}
          <input bind:value={password} onfocus={lookUp} type="password" autocomplete="current-password" required />
        {/if}
      </label>
      <p class="help">
        {#if provider}
          {provider.help}
        {:else if discovered}
          {t('企业邮箱要先由管理员开启 IMAP；开了安全登录（微信动态码、二次验证等）的话，要在网页版的设置里生成「客户端专用密码」填这里，不是登录密码。')}
        {:else}
          {t('163 / 126 / QQ 邮箱要用「授权码」，不是登录密码：在网页版的设置里开启 IMAP 服务，再新增一个授权码。Gmail 用应用专用密码，Proton 用 Bridge 给的密码。')}
        {/if}
        {t('密码只存在系统的凭据管理器里。')}
      </p>
    {/if}
    {#if !current && settings && !(oauth && !provider) && !waiting}
      <button type="button" class="toggle" onclick={() => (showServers = !showServers)}>
        {showServers ? '▾' : '▸'} {provider || discovered
          ? t('服务器设置')
          : finding
            ? t('服务器设置（查找中，先按常见写法猜）')
            : t('服务器设置（没查到这个邮箱的设置，按常见写法猜的，请确认）')}
      </button>
      {#if showServers}
        <div class="servers" oninput={() => (edited = true)}>
          <span>{t('收信 IMAP')}</span>
          <input bind:value={settings.imap_host} aria-label={t('IMAP 服务器')} spellcheck="false" />
          <input bind:value={settings.imap_port} aria-label={t('IMAP 端口')} class="port" inputmode="numeric" />
          <select bind:value={settings.imap_security} aria-label={t('IMAP 加密')}>
            {#each SECURITY as [value, name] (value)}<option {value}>{name}</option>{/each}
          </select>
          <span>{t('发信 SMTP')}</span>
          <input bind:value={settings.smtp_host} aria-label={t('SMTP 服务器')} spellcheck="false" />
          <input bind:value={settings.smtp_port} aria-label={t('SMTP 端口')} class="port" inputmode="numeric" />
          <select bind:value={settings.smtp_security} aria-label={t('SMTP 加密')}>
            {#each SECURITY as [value, name] (value)}<option {value}>{name}</option>{/each}
          </select>
          <span>{t('用户名')}</span>
          <input class="wide" bind:value={settings.username} aria-label={t('用户名')} spellcheck="false" />
        </div>
      {/if}
    {/if}
    {#if error}<p class="error">{error}</p>{/if}
    <div class="buttons">
      {#if waiting}
        <button type="button" class="cancel" onclick={() => api.cancelSignIn()}>{t('取消登录')}</button>
      {:else if mail.accounts.length}
        <button type="button" class="cancel" onclick={() => (mail.overlay = null)}>{t('取消')}</button>
      {/if}
      <button type="submit" class="submit" disabled={busy}>
        {#if waiting}{t('等浏览器里登录完…')}{:else if busy}{t('正在登录…')}{:else if oauth}{t('在浏览器里登录')}{:else}{current ? t('保存') : t('添加')}{/if}
      </button>
    </div>
  </form>
</Overlay>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 18px 20px 20px;
  }
  h2 {
    margin: 0 30px 4px 0;
    font-size: 16px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    color: var(--fg-dim);
  }
  input,
  select {
    font: inherit;
    color: var(--fg);
    background: var(--bg);
    border: 1px solid var(--line) !important;
    border-radius: 6px;
    padding: 8px 10px !important;
  }
  .provider {
    margin: -4px 0 0;
    font-size: 12px;
    color: var(--accent);
  }
  .provider span {
    color: var(--fg-dim);
  }
  .help {
    font-size: 12px;
    color: var(--fg-dim);
    margin: 0;
  }
  .methods {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 16px;
  }
  .method {
    flex-direction: row;
    align-items: center;
    gap: 6px;
    color: var(--fg);
    cursor: pointer;
  }
  .method input {
    margin: 0;
    accent-color: var(--accent);
  }
  .client {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .error {
    color: var(--danger);
    font-size: 13px;
    margin: 0;
  }
  .toggle {
    align-self: flex-start;
    font: inherit;
    font-size: 13px;
    color: var(--fg-dim);
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
  }
  .servers {
    display: grid;
    grid-template-columns: auto 1fr 5em auto;
    gap: 6px 8px;
    align-items: center;
    font-size: 13px;
    color: var(--fg-dim);
  }
  .servers input,
  .servers select {
    padding: 5px 8px !important;
    min-width: 0;
  }
  .servers .wide {
    grid-column: 2 / 5;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .cancel {
    font: inherit;
    padding: 7px 14px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg-side);
    color: var(--fg);
    cursor: pointer;
  }
  .submit {
    font: inherit;
    padding: 7px 18px;
    border: 0;
    border-radius: 6px;
    background: var(--accent);
    color: #fff;
    cursor: pointer;
  }
  .submit:disabled {
    opacity: 0.6;
  }
</style>
