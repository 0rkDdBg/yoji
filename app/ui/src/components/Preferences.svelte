<script lang="ts">
  // Settings window. It gathers what the config files and the scattered
  // menus hold in one place. A change is written to the user's view.toml or
  // rules.toml as that single line, and the rest of the file stays as it
  // was. Other settings are kept elsewhere by yoji (on this machine, in the
  // store), or open the window that handles them.
  import { onMount } from 'svelte'
  import { api, type ConfigFile, type Encryption, type UpdateStatus } from '../lib/api'
  import { PALETTE, accountColor, errorText, mail } from '../lib/state.svelte'
  import { resolve, t, tc, tr } from '../lib/i18n'
  import Overlay from './Overlay.svelte'

  const SECTIONS = [
    ['list', t('列表')],
    ['compose', t('写信')],
    ['notify', t('新邮件通知')],
    ['window', t('窗口和启动')],
    // Not translated, so users can find their language whatever the current
    // one is.
    ['lang', 'Language · 语言'],
    ['accounts', t('账号')],
    ['images', t('远程图片')],
    ['security', t('安全')],
    ['filters', t('过滤规则')],
    ['update', t('更新')],
    ['keys', t('键位')],
  ] as const
  type Section = (typeof SECTIONS)[number][0]

  const COLOR_NAMES: Record<string, string> = {
    orange: t('橙'),
    teal: t('青'),
    purple: t('紫'),
    magenta: t('品红'),
    green: t('绿'),
    brown: t('棕'),
  }

  let at = $state<Section>(SECTIONS.some(([s]) => s === mail.prefsAt) ? (mail.prefsAt as Section) : 'list')
  let problem = $state('')
  let nav: HTMLElement | undefined = $state()

  // Settings that are not in the config files, fetched when the window
  // opens.
  let autostart = $state<boolean | null>(null)
  let defaultMail = $state<boolean | null>(null)
  let senders = $state<string[] | null>(null)
  let encryption = $state<Encryption | null>(null)
  let update = $state<UpdateStatus | null>(null)

  const view = $derived(mail.viewConfig)
  const rules = $derived(mail.rulesLoaded)

  onMount(() => {
    setTimeout(() => nav?.querySelector<HTMLButtonElement>('[aria-current="true"]')?.focus(), 0)
    api.autostart().then((v) => (autostart = v), () => {})
    api.defaultMailApp().then((v) => (defaultMail = v), () => {})
    api.imageSenders().then((v) => (senders = v), () => (senders = []))
    api.encryption().then((v) => (encryption = v), () => {})
    api.updateStatus().then((v) => (update = v), () => {})
    if (!mail.rulesLoaded) api.rules().then((r) => (mail.rulesLoaded = r), () => {})
  })

  function go(s: Section) {
    at = s
    mail.prefsAt = s
    problem = ''
  }

  /** Sets one value in view.toml. `null` resets it to the default. */
  async function setView(keys: string[], value: unknown) {
    problem = ''
    try {
      const v = await api.setView(keys, value)
      mail.viewConfig = v.view
      mail.viewPath = v.path
    } catch (e) {
      problem = errorText(e)
    }
  }

  async function setLang(value: string) {
    await setView(['ui', 'lang'], value)
    if (!problem) mail.followLang(value)
  }

  async function setRules(keys: string[], value: unknown) {
    problem = ''
    try {
      mail.rulesLoaded = await api.setRules(keys, value)
    } catch (e) {
      problem = errorText(e)
    }
  }

  async function open(name: ConfigFile, defaults = false) {
    problem = ''
    try {
      const path = await api.openConfig(name, defaults)
      mail.toast(defaults ? t`默认值在 ${path}（只供参考，改它没用）` : t`已打开 ${path}`)
    } catch (e) {
      problem = errorText(e)
    }
  }

  /** Closes the settings and runs `command` in the window that handles
   *  it. */
  function run(command: string) {
    mail.overlay = null
    mail.run(command)
  }

  function openOverlay(o: 'proxy' | 'keys' | 'dav' | 'update' | 'help') {
    mail.overlay = o
  }

  function accountSettings(id: number) {
    mail.settingsFor = id
    mail.overlay = 'settings'
  }

  // --- 列表: account colors.

  /** Returns the key of an account's color in view.toml, spelled as it is
   *  there. */
  function colorKey(email: string): string {
    return Object.keys(view.accounts.colors).find((k) => k.toLowerCase() === email.toLowerCase()) ?? email
  }

  function colorOf(email: string): string | null {
    const k = colorKey(email)
    return k in view.accounts.colors ? view.accounts.colors[k] : null
  }

  function pickColor(email: string, choice: string) {
    if (choice === 'custom') {
      // Start from a color like the current one.
      const now = colorOf(email)
      void setView(['accounts', 'colors', colorKey(email)], now?.startsWith('#') ? now : '#1e88e5')
    } else {
      void setView(['accounts', 'colors', colorKey(email)], choice === 'auto' ? null : choice)
    }
  }

  // --- 窗口和启动.

  async function toggleAutostart(on: boolean) {
    problem = ''
    try {
      await api.setAutostart(on)
      autostart = on
    } catch (e) {
      problem = errorText(e)
      autostart = !on
    }
  }

  async function makeDefaultMail() {
    problem = ''
    try {
      mail.toast(tr(await api.setDefaultMailApp()))
      defaultMail = await api.defaultMailApp()
    } catch (e) {
      problem = errorText(e)
    }
  }

  // --- 远程图片.

  async function dropSender(p: string) {
    await mail.allowImages(p, false)
    senders = await api.imageSenders().catch(() => senders)
  }

  // --- 更新.

  let updateUrl = $state(mail.viewConfig.update.url)

  function saveUpdateUrl() {
    const url = updateUrl.trim()
    if (url === view.update.url) return
    if (url && !/^https?:\/\/\S+$/.test(url)) {
      problem = t('更新地址要是 http(s):// 开头的一个 latest.json 地址')
      return
    }
    void setView(['update', 'url'], url || null)
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    const inNav = !!nav && nav.contains(document.activeElement)
    if (e.key === 'Escape') {
      mail.overlay = null
    } else if (inNav && (e.key === 'ArrowDown' || e.key === 'j' || e.key === 'ArrowUp' || e.key === 'k')) {
      const i = SECTIONS.findIndex(([s]) => s === at)
      const step = e.key === 'ArrowDown' || e.key === 'j' ? 1 : -1
      const next = SECTIONS[(i + step + SECTIONS.length) % SECTIONS.length][0]
      go(next)
      setTimeout(() => nav?.querySelector<HTMLButtonElement>(`[data-s="${next}"]`)?.focus(), 0)
    } else return
    e.preventDefault()
    e.stopPropagation()
  }

  const where = $derived(at === 'notify' || at === 'filters' ? 'rules' : at === 'keys' ? 'keymap' : 'view')
  const wherePath = $derived(where === 'rules' ? mail.rulesPath : where === 'keymap' ? mail.keymapPath : mail.viewPath)
  /** Whether the section's settings live in one of the user's files. */
  const inFile = $derived(['list', 'compose', 'notify', 'window', 'lang', 'filters', 'update', 'keys'].includes(at))
  /** The footer sentence, split where the file path goes. */
  const kept = $derived(
    (at === 'list'
      ? t('按会话折叠以外的这些设置存在 {0}，也可以直接改这个文件。')
      : at === 'notify' || at === 'filters'
        ? t('规则存在 {0}，也可以直接改这个文件。')
        : at === 'keys'
          ? t('键位存在 {0}，也可以直接改这个文件。')
          : t('这些设置存在 {0}，也可以直接改这个文件。')
    ).split('{0}'),
  )
</script>

<svelte:window onkeydowncapture={onKeydown} />

<Overlay close wide>
  <div class="prefs">
    <h3>{t('设置')}</h3>
    <div class="body">
      <nav bind:this={nav} aria-label={t('设置分类')}>
        {#each SECTIONS as [s, label] (s)}
          <button
            data-s={s}
            aria-current={at === s}
            class:at={at === s}
            onclick={(e) => {
              go(s)
              // yoji's buttons leave focus where it was. Here j/k should
              // continue from the section picked.
              e.currentTarget.focus()
            }}>{label}</button
          >
        {/each}
      </nav>
      <section aria-label={SECTIONS.find(([s]) => s === at)?.[1]}>
        {#if problem}<p class="problem" role="alert">{problem}</p>{/if}

        {#if at === 'list'}
          <label class="row">
            <span><b>{t('按会话折叠')}</b><small>{mail.keyOf('list.toggle_threads', 'list') ? t`同一个会话的几封信合成一行；关掉就一封一行。只记在这台电脑上；列表里按 ${mail.keyOf('list.toggle_threads', 'list')} 也能切换` : t('同一个会话的几封信合成一行；关掉就一封一行。只记在这台电脑上')}</small></span>
            <input type="checkbox" checked={mail.byThread} onchange={(e) => mail.setThreads(e.currentTarget.checked)} />
          </label>
          <label class="row">
            <span><b>{t('拼音跳转')}</b><small>{t('按 s 或 S 之后的两个键怎么读')}</small></span>
            <select value={view.ui.pinyin} onchange={(e) => setView(['ui', 'pinyin'], e.currentTarget.value)}>
              <option value="full">{t('全拼和首字母')}</option>
              <option value="xiaohe">{t('小鹤双拼')}</option>
              <option value="ziranma">{t('自然码双拼')}</option>
              <option value="microsoft">{t('微软双拼')}</option>
              <option value="ziguang">{t('紫光双拼')}</option>
              <option value="abc">{t('智能 ABC 双拼')}</option>
              <option value="jiajia">{t('拼音加加双拼')}</option>
            </select>
          </label>
          <h4>{t('几个账号的信在一起时')}</h4>
          <p class="hint">{t('所有收件箱、所有未读、搜索结果里，怎么看出每封信是哪个账号的。只有一个账号时什么都不标。')}</p>
          <label class="row">
            <span><b>{t('账号颜色竖条')}</b><small>{t('每行最左边一道账号颜色；侧栏账号前的圆点也变成竖条，当图例看')}</small></span>
            <input type="checkbox" checked={view.accounts.bar} onchange={(e) => setView(['accounts', 'bar'], e.currentTarget.checked)} />
          </label>
          <label class="row">
            <span><b>{t('账号名')}</b><small>{t('163、gmail 这样的短名字放在哪')}</small></span>
            <select value={view.accounts.tag} onchange={(e) => setView(['accounts', 'tag'], e.currentTarget.value)}>
              <option value="right">{t('日期前，描边小字')}</option>
              <option value="front">{t('发件人前，实心色块')}</option>
              <option value="none">{t('不显示')}</option>
            </select>
          </label>
          {#if mail.accounts.length}
            <div class="row top">
              <span><b>{t('账号颜色')}</b><small>{t('没选的按添加顺序取还没被占的颜色')}</small></span>
              <ul class="colors">
                {#each mail.accounts as a (a.id)}
                  {@const c = colorOf(a.email)}
                  <li>
                    <i class="swatch" style:background={accountColor(a.id).mark}></i>
                    <span class="email">{a.email}</span>
                    <select
                      aria-label={t`${a.email} 的颜色`}
                      value={c == null ? 'auto' : c.startsWith('#') ? 'custom' : c}
                      onchange={(e) => pickColor(a.email, e.currentTarget.value)}
                    >
                      <option value="auto">{t('自动')}</option>
                      {#each PALETTE as p (p)}<option value={p}>{COLOR_NAMES[p] ?? p}</option>{/each}
                      <option value="custom">{t('自定…')}</option>
                    </select>
                    {#if c?.startsWith('#')}
                      <input
                        type="color"
                        aria-label={t`${a.email} 的色值`}
                        value={c.length === 4 ? `#${c[1]}${c[1]}${c[2]}${c[2]}${c[3]}${c[3]}` : c}
                        onchange={(e) => setView(['accounts', 'colors', colorKey(a.email)], e.currentTarget.value)}
                      />
                    {/if}
                  </li>
                {/each}
              </ul>
            </div>
          {/if}
        {:else if at === 'compose'}
          <label class="row">
            <span><b>{t('撤回发送')}</b><small>{t('按了发送以后等这么久才真的发出去，这期间按 u 能撤回来接着改')}</small></span>
            <select value={String(view.compose.undo_send)} onchange={(e) => setView(['compose', 'undo_send'], Number(e.currentTarget.value))}>
              {#each [...new Set([0, 5, 10, 20, 30, 60, view.compose.undo_send])].sort((x, y) => x - y) as s (s)}
                <option value={String(s)}>{s ? t`${s} 秒` : t('不等，立刻发')}</option>
              {/each}
            </select>
          </label>
          <label class="row">
            <span><b>{t('Vim 键位')}</b><small>{t('正文里用 Vim 的键位：i 打字，Esc 回普通模式，:x 存草稿并关闭')}</small></span>
            <input type="checkbox" checked={view.compose.vim} onchange={(e) => setView(['compose', 'vim'], e.currentTarget.checked)} />
          </label>
        {:else if at === 'notify'}
          {#if rules}
            <label class="row">
              <span><b>{t('新邮件发通知')}</b><small>{t('一个会话一条；点通知打开那封信，信读了通知就收起')}</small></span>
              <input type="checkbox" checked={rules.notify.enabled} onchange={(e) => setRules(['notify', 'enabled'], e.currentTarget.checked)} />
            </label>
            <label class="row">
              <span><b>{t('合成一条')}</b><small>{t('一次来了超过这么多个会话的新邮件，只发一条「收到 N 封新邮件」')}</small></span>
              <select value={String(rules.notify.max_cards)} onchange={(e) => setRules(['notify', 'max_cards'], Number(e.currentTarget.value))}>
                {#each [...new Set([1, 2, 3, 5, 8, rules.notify.max_cards])].sort((x, y) => x - y) as s (s)}
                  <option value={String(s)}>{tc('cards', '{0} 个', s)}</option>
                {/each}
              </select>
            </label>
            <p class="hint">{t('通知停留多久、响不响，在系统设置的通知里改。')}</p>
          {/if}
        {:else if at === 'window'}
          <label class="row">
            <span><b>{t('关掉窗口后留在后台')}</b><small>{t('接着收信、发通知、到点发定时的信；点 Dock 或托盘里的图标窗口就回来。关掉这项就是关窗口即退出')}</small></span>
            <input type="checkbox" checked={view.window.background} onchange={(e) => setView(['window', 'background'], e.currentTarget.checked)} />
          </label>
          <label class="row">
            <span><b>{t('开机自动启动')}</b><small>{t('不弹窗口，留在后台收信')}</small></span>
            <input type="checkbox" disabled={autostart == null} checked={!!autostart} onchange={(e) => toggleAutostart(e.currentTarget.checked)} />
          </label>
          <div class="row">
            <span><b>{t('默认邮件程序')}</b><small>{t('点网页上的 mailto: 链接在 yoji 里写信')}</small></span>
            {#if defaultMail}<em>{t('yoji 就是')}</em>{:else}<button disabled={defaultMail == null} onclick={makeDefaultMail}>{t('设为默认')}</button>{/if}
          </div>
        {:else if at === 'lang'}
          <label class="row">
            <span><b>{t('界面语言')}</b><small>{t('改了以后窗口重新载入一次。错误提示和配置文件里的说明目前只有中文')}</small></span>
            <select value={view.ui.lang} onchange={(e) => setLang(e.currentTarget.value)}>
              <option value="auto">{t`跟系统（${resolve('auto') === 'zh' ? '中文' : 'English'}）`}</option>
              <option value="zh">中文</option>
              <option value="en">English</option>
            </select>
          </label>
        {:else if at === 'accounts'}
          <ul class="accounts">
            {#each mail.accounts as a (a.id)}
              <li>
                <i class="swatch" style:background={accountColor(a.id).mark}></i>
                <span class="email">{a.email}</span>
                <button onclick={() => accountSettings(a.id)}>{t('设置…')}</button>
              </li>
            {/each}
          </ul>
          <p class="hint">{t('账号的设置：名字、签名、服务器、密码、发信地址、定时同步的文件夹……')}</p>
          <div class="actions">
            <button onclick={() => run('account.add')}>{t('添加账号…')}</button>
            <button onclick={() => openOverlay('dav')}>{t('通讯录和日历同步…')}</button>
          </div>
        {:else if at === 'images'}
          <div class="row">
            <span><b>{t('图片代理')}</b><small>{mail.imageProxy ? t`远程图片经 ${mail.imageProxy} 自动加载` : t('没设：远程图片不自动加载，看信时按键直连加载')}</small></span>
            <button onclick={() => openOverlay('proxy')}>{mail.imageProxy ? t('改…') : tc('proxy', '设置…')}</button>
          </div>
          <div class="row top">
            <span><b>{t('自动加载图片的发件人')}</b><small>{t('没设代理时，这些人的远程图片也自动加载（直连）。看信时可以加')}</small></span>
            <ul class="senders">
              {#each senders ?? [] as p (p)}
                <li>
                  <span>{p}{#if p.startsWith('@')}<small>{t('这个域名的所有人')}</small>{/if}</span>
                  <button aria-label={t`去掉 ${p}`} onclick={() => dropSender(p)}>{t('去掉')}</button>
                </li>
              {:else}
                <li><em>{senders ? t('没有') : '…'}</em></li>
              {/each}
            </ul>
          </div>
        {:else if at === 'security'}
          <div class="row">
            <span><b>{t('本地数据加密')}</b><small>{encryption == null
                ? '…'
                : !encryption.available
                  ? t('这个版本的 yoji 不能加密本地数据（目前只有 macOS 版能）')
                  : encryption.on
                    ? encryption.converting
                      ? t('数据库和邮件文件用钥匙串里的密钥加密着；邮件文件还在后台处理')
                      : t('数据库和邮件文件用钥匙串里的密钥加密着')
                    : t('没加密：拿到这个文件夹的人能读到邮件')}</small></span>
            {#if encryption?.available}<button onclick={() => run('app.encryption')}>{encryption.on ? t('解密…') : t('加密…')}</button>{/if}
          </div>
          <div class="row">
            <span><b>{t('加密密钥')}</b><small>{t('签名和加密邮件用的 OpenPGP 密钥、S/MIME 证书：导入、生成、导出')}</small></span>
            <button onclick={() => openOverlay('keys')}>{t('管理…')}</button>
          </div>
        {:else if at === 'filters'}
          {#if rules}
            {#if rules.error}<p class="problem">{t`rules.toml 有错，暂用默认：${tr(rules.error)}`}</p>{/if}
            <p class="hint">{t('新邮件进收件箱时按顺序看，命中的照做；碰到第一条有去处的就停。要改在 rules.toml 里写 [[filter]]，写法见「默认值」。')}</p>
            <ol class="filters">
              {#each rules.filters as f, i (i)}
                <li>
                  <span class="when">{#each f.when as w, j (j)}{#if j}<small class="or">{t('或')}</small>{/if}<code>{w}</code>{/each}</span>
                  <span class="does">→ {f.does}{#if f.account}<small>{t`（只管 ${f.account}）`}</small>{/if}</span>
                </li>
              {:else}
                <li><em>{t('还没有过滤规则')}</em></li>
              {/each}
            </ol>
            <p class="hint">{t`另有 ${rules.never_junk} 条「不进垃圾箱」的发件人规则（never_junk）。`}</p>
            <div class="actions">
              <button disabled={!mail.mailbox || !rules.filters.length} onclick={() => run('rules.run')}>
                {mail.mailbox ? t`对「${mail.mailbox.name}」运行一遍` : t('对当前文件夹运行一遍')}
              </button>
            </div>
          {/if}
        {:else if at === 'update'}
          <div class="row">
            <span><b>{t('现在的版本')}</b><small>{update ? t`yoji ${update.current}（${update.platform}）` : '…'}{update?.off ? t`；${tr(update.off)}` : ''}</small></span>
            <button onclick={() => openOverlay('update')}>{t('检查更新…')}</button>
          </div>
          <label class="row">
            <span><b>{t('每天自动看一次')}</b><small>{t('有新版本时右下角提示，点了才下载、才装')}</small></span>
            <input type="checkbox" checked={view.update.check} onchange={(e) => setView(['update', 'check'], e.currentTarget.checked)} />
          </label>
          <div class="row top">
            <span><b>{t('更新地址')}</b><small>{t('一个 latest.json 的地址；空着用这份 yoji 编进去的。不管从哪下，签名对得上才装')}</small></span>
            <input
              class="text"
              aria-label={t('更新地址')}
              bind:value={updateUrl}
              placeholder={update?.url ?? t('没有编进去的地址')}
              spellcheck="false"
              onblur={saveUpdateUrl}
              onkeydown={(e) => e.key === 'Enter' && !e.isComposing && (e.currentTarget.blur(), e.preventDefault())}
            />
          </div>
        {:else if at === 'keys'}
          <p class="hint">
            {t('每个键做什么都写在 keymap.toml 里：只写想改的那几行，同名的键覆盖默认的，写成 "" 是取消这个键。保存即生效。')}
          </p>
          <div class="actions">
            <button onclick={() => openOverlay('help')}>{t('键位一览')}</button>
          </div>
        {/if}

        {#if inFile}
          <footer>
            <span title={wherePath}>{kept[0]}<code>{wherePath || `${where}.toml`}</code>{kept[1]}</span>
            <span class="buttons">
              <button onclick={() => open(where)}>{t('打开')}</button>
              <button onclick={() => open(where, true)}>{t('默认值')}</button>
            </span>
          </footer>
        {/if}
      </section>
    </div>
  </div>
</Overlay>

<style>
  .prefs {
    display: flex;
    flex-direction: column;
    height: min(600px, 70vh);
    font-size: 13px;
  }
  h3 {
    margin: 0;
    padding: 12px 16px 8px;
    font-size: 14px;
    border-bottom: 1px solid var(--line);
  }
  .body {
    flex: 1;
    display: flex;
    min-height: 0;
  }
  nav {
    /* As wide as the longest name. The English names are longer. */
    flex: 0 0 auto;
    min-width: 132px;
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 8px 6px;
    border-right: 1px solid var(--line);
    background: var(--bg-side);
    overflow-y: auto;
  }
  nav button {
    text-align: left;
    border: 0;
    background: none;
    padding: 6px 10px;
    border-radius: 6px;
    font-size: 13px;
  }
  nav button:hover {
    background: var(--bg-hover);
  }
  nav button.at {
    background: var(--bg-cursor);
    font-weight: 600;
  }
  nav button:focus-visible {
    outline: none;
  }
  /* While a section has focus, the keys move through the sections. */
  nav:focus-within button.at {
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  section {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow-y: auto;
    padding: 4px 18px 14px;
  }
  h4 {
    margin: 18px 0 0;
    font-size: 13px;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 11px 0;
    border-bottom: 1px solid var(--line);
  }
  .row.top {
    align-items: flex-start;
  }
  .row > span:first-child {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
    flex: 1 1 50%;
  }
  .row small,
  .hint,
  .senders small,
  .filters small {
    color: var(--fg-dim);
    font-size: 12px;
    line-height: 1.5;
  }
  .hint {
    margin: 10px 0 0;
  }
  .problem {
    margin: 10px 0 0;
    font-size: 12px;
    color: var(--danger);
  }
  em {
    color: var(--fg-faint);
    font-style: normal;
  }
  code {
    font-family: var(--mono, ui-monospace, monospace);
    font-size: 12px;
    background: var(--bg-side);
    border-radius: 4px;
    padding: 1px 5px;
  }
  .prefs input[type='checkbox'] {
    flex: none;
    width: 16px;
    height: 16px;
    margin: 0;
    padding: 0;
    border: 0;
    accent-color: var(--accent);
    cursor: pointer;
  }
  .prefs input[type='color'] {
    flex: none;
    width: 28px;
    height: 22px;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: 4px;
    background: none;
    cursor: pointer;
  }
  .prefs input.text {
    flex: 1 1 50%;
    min-width: 0;
    font-size: 12px;
    padding: 5px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
    font-family: var(--mono, ui-monospace, monospace);
  }
  .prefs input.text:focus {
    border-color: var(--accent);
  }
  select {
    font: inherit;
    font-size: 12px;
    color: var(--fg);
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 3px 6px;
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
    white-space: nowrap;
  }
  nav button {
    font-size: 13px;
  }
  button:disabled {
    opacity: 0.6;
    cursor: default;
  }
  button:focus-visible,
  select:focus-visible,
  input:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .colors,
  .accounts,
  .senders {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .accounts {
    margin-top: 12px;
  }
  .prefs .colors li,
  .prefs .accounts li,
  .prefs .senders li {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0;
    justify-content: flex-start;
  }
  .prefs .accounts li {
    padding: 6px 0;
    border-bottom: 1px solid var(--line);
  }
  .prefs .senders li {
    justify-content: space-between;
  }
  .senders li > span {
    display: flex;
    gap: 6px;
    align-items: baseline;
  }
  .swatch {
    flex: none;
    width: 10px;
    height: 10px;
    border-radius: 3px;
  }
  .email {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .filters {
    margin: 10px 0 0;
    padding: 0 0 0 20px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .prefs .filters li {
    display: list-item;
    padding: 4px 0;
    line-height: 1.7;
  }
  .does {
    margin-left: 6px;
  }
  .or {
    margin: 0 5px;
  }
  .actions {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }
  footer {
    margin-top: auto;
    padding-top: 16px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    font-size: 12px;
    color: var(--fg-faint);
  }
  footer > span:first-child {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .buttons {
    display: flex;
    gap: 6px;
  }
</style>
