<script lang="ts">
  // Updates to a newer yoji: whether there is one, what it brings, and
  // downloading it, installing it and restarting into it.
  import { onDestroy, onMount } from 'svelte'
  import { api, listen, type UpdateInfo, type UpdateStatus } from '../lib/api'
  import { locale, t, tr } from '../lib/i18n'
  import { errorText, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  type Phase = 'loading' | 'checking' | 'latest' | 'found' | 'fetching' | 'installed' | 'restarting' | 'failed'

  let status = $state<UpdateStatus | null>(null)
  let phase = $state<Phase>('loading')
  let found = $state<UpdateInfo | null>(null)
  let got = $state(0)
  let total = $state<number | null>(null)
  let problem = $state('')
  /** Where the previous version was kept. */
  let kept = $state('')
  /** Whether this is still on screen. A download that finishes after it
   *  closed only offers the restart. */
  let open = true
  let unlisten: (() => void) | undefined

  async function check() {
    phase = 'checking'
    problem = ''
    try {
      found = await api.checkUpdate()
      phase = found ? 'found' : 'latest'
    } catch (e) {
      problem = errorText(e)
      phase = 'failed'
    }
  }

  onMount(async () => {
    unlisten = await listen<{ got: number; total: number | null }>('yoji://update-progress', (p) => {
      got = p.got
      total = p.total
    })
    try {
      status = await api.updateStatus()
    } catch (e) {
      problem = errorText(e)
      phase = 'failed'
      return
    }
    if (status.off) return
    if (status.found && status.installed) {
      found = status.found
      kept = status.installed
      phase = 'installed'
    } else if (status.found) {
      found = status.found
      phase = 'found'
    } else void check()
  })

  onDestroy(() => {
    open = false
    unlisten?.()
  })

  async function restart() {
    if (open) phase = 'restarting'
    try {
      await api.restartApp()
    } catch (e) {
      if (open) {
        problem = errorText(e)
        phase = 'failed'
      } else mail.toast(errorText(e), true)
    }
  }

  async function install() {
    phase = 'fetching'
    problem = ''
    got = 0
    total = null
    try {
      kept = await api.installUpdate()
    } catch (e) {
      if (open) {
        problem = errorText(e)
        phase = 'failed'
      } else mail.toast(t`新版本没装上：${errorText(e)}`, true)
      return
    }
    if (open) await restart()
    else {
      mail.toastAction(t`yoji ${found?.version} 换好了，重启就用上`, t('重启'), () => void restart(), 120000)
    }
  }

  const mb = (n: number) => (n / 1048576).toFixed(1)
  const day = (d: string | null) => (d ? new Date(d).toLocaleDateString(locale) : '')

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing || e.key !== 'Escape') return
    mail.overlay = null
    e.preventDefault()
    e.stopPropagation()
  }
</script>

<svelte:window onkeydowncapture={onKeydown} />

<Overlay close>
  <div class="update">
    <h3>{t('检查更新')}</h3>
    {#if status}
      <p class="now">{t`现在用的是 yoji ${status.current}`}<small>{t`（${status.platform}）`}</small></p>
    {/if}
    {#if status?.off}
      <p class="note">{t`${tr(status.off)}。`}</p>
    {:else if phase === 'loading' || phase === 'checking'}
      <p>{t('正在看有没有新版本…')}</p>
    {:else if phase === 'latest'}
      <p>{t('已经是最新的了。')}</p>
      <div class="actions"><button onclick={check}>{t('再看一次')}</button></div>
    {:else if found && phase !== 'failed'}
      <div class="found">
        <b>yoji {found.version}</b>
        {#if found.date}<small>{t`${day(found.date)} 发布`}</small>{/if}
      </div>
      {#if found.notes}<div class="notes">{found.notes}</div>{/if}
      {#if phase === 'found'}
        {#if status?.stuck}
          <p class="problem">{tr(status.stuck)}</p>
        {:else}
          <p class="note">{t`下载后先核对签名，对得上才换；旧版本留在旁边（${status?.place}.before-update）。`}</p>
        {/if}
        <div class="actions">
          <button class="primary" disabled={!!status?.stuck} onclick={install}>{t('下载并重启')}</button>
          <button onclick={() => (mail.overlay = null)}>{t('以后')}</button>
        </div>
      {:else if phase === 'fetching'}
        <div class="bar"><span style:width={total ? `${(got / total) * 100}%` : '0'}></span></div>
        <p class="note">{total ? t`正在下载 ${mb(got)} / ${mb(total)} MB…` : t`正在下载 ${mb(got)} MB…`}</p>
      {:else if phase === 'installed'}
        <p>{t('已经换好了，重启就用上。')}</p>
        <p class="note">{t`旧版本在 ${kept}，新的有问题可以换回去。`}</p>
        <div class="actions">
          <button class="primary" onclick={restart}>{t('重启')}</button>
          <button onclick={() => (mail.overlay = null)}>{t('以后')}</button>
        </div>
      {:else}
        <p>{t('换好了。等正在发的信发完就重启…')}</p>
        {#if kept}<p class="note">{t`旧版本在 ${kept}，新的有问题可以换回去。`}</p>{/if}
      {/if}
    {:else if phase === 'failed'}
      <p class="problem">{problem}</p>
      <div class="actions">
        <button onclick={() => (found && kept ? restart() : found ? install() : check())}>{t('再试一次')}</button>
      </div>
    {/if}
    {#if status && !status.off}
      <p class="foot">
        {status.auto ? t('yoji 开着时每天自动看一次，有了会提醒；在 view.toml 的 [update] 里改。') : t('不会自己看；在 view.toml 的 [update] 里改。')}
      </p>
    {/if}
  </div>
</Overlay>

<style>
  .update {
    display: flex;
    flex-direction: column;
    padding-bottom: 14px;
    font-size: 13px;
    min-width: 380px;
  }
  h3 {
    margin: 0;
    padding: 12px 16px 8px;
    font-size: 14px;
    border-bottom: 1px solid var(--line);
  }
  p {
    margin: 10px 16px 0;
    line-height: 1.6;
  }
  .now small {
    color: var(--fg-faint);
    margin-left: 2px;
  }
  .note,
  .foot {
    font-size: 12px;
    color: var(--fg-dim);
  }
  .foot {
    color: var(--fg-faint);
    margin-top: 14px;
  }
  .problem {
    font-size: 12px;
    color: var(--danger);
  }
  .found {
    display: flex;
    align-items: baseline;
    gap: 8px;
    margin: 12px 16px 0;
  }
  .found b {
    font-size: 15px;
  }
  .found small {
    color: var(--fg-faint);
  }
  .notes {
    margin: 8px 16px 0;
    padding: 8px 10px;
    max-height: 40vh;
    overflow-y: auto;
    white-space: pre-wrap;
    line-height: 1.6;
    background: var(--bg-side);
    border-radius: 6px;
  }
  .actions {
    display: flex;
    gap: 8px;
    margin: 12px 16px 0;
  }
  .bar {
    margin: 12px 16px 0;
    height: 6px;
    border-radius: 3px;
    background: var(--bg-side);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.2s;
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
</style>
