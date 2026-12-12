<script lang="ts">
  // Proxy for remote images. With one set, the images in the message shown
  // load automatically, and the sender sees the proxy's address instead of
  // this machine's. The setting is kept per machine.
  import { onMount } from 'svelte'
  import { api } from '../lib/api'
  import { t, tr } from '../lib/i18n'
  import { errorText, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let proxy = $state(mail.imageProxy ?? '')
  let problem = $state('')
  /** Set when the proxy was saved but the check found that images may still
   *  be fetched directly. */
  let warning = $state('')
  let busy = $state(false)
  let input: HTMLInputElement | undefined = $state()

  onMount(() => setTimeout(() => input?.select(), 0))

  /** The sentence about loading images manually, split where the keys go. */
  const byHand = t('不设的话图片不自动加载，按 {0} 直连加载（发件人能看到你的 IP）。').split('{0}')

  async function save(value: string) {
    busy = true
    problem = ''
    warning = ''
    try {
      const set = await api.setImageProxy(value)
      mail.imageProxy = set.proxy
      mail.loadImages(false, true)
      if (set.warn) {
        warning = tr(set.check)
        return
      }
      mail.overlay = null
      mail.toast(set.proxy ? t`图片经 ${set.proxy} 自动加载。${tr(set.check)}` : t('已去掉图片代理：图片不再自动加载'))
    } catch (e) {
      problem = errorText(e)
    } finally {
      busy = false
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Escape') mail.overlay = null
    else if (e.key === 'Enter' && warning) mail.overlay = null
    else if (e.key === 'Enter' && !busy) save(proxy)
    else return
    e.preventDefault()
    e.stopPropagation()
  }
</script>

<Overlay close>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="proxy" onkeydowncapture={onKeydown}>
    <h3>{t('图片代理')}</h3>
    <p class="why">
      {t('设了代理，看信时远程图片自动经它加载，发件人看到的是代理的地址，不是你的。追踪像素照样不取。')}
      {byHand[0]}<kbd>{t('空格')}</kbd> <kbd>i</kbd>{byHand[1]}
    </p>
    <label class="row">
      <span>{t('地址')}</span>
      <input
        bind:this={input}
        bind:value={proxy}
        placeholder={t('socks5://127.0.0.1:7890 或 http://127.0.0.1:7890')}
        spellcheck="false"
      />
    </label>
    {#if problem}<p class="problem">{problem}</p>{/if}
    {#if warning}<p class="warning">{t`已保存，但是：${warning}。`}</p>{/if}
    <p class="note">
      {t('代理要用全局模式，或者开一个固定走节点的端口：按规则分流的话，国内网站的图片会直连。')}
      {t('保存时会经代理和直连各访问一次 ip.3322.net，看出口是不是同一个地址。设置只存在这台电脑上；图片会用掉代理的流量，同一张图取过一次就存在本地。')}
    </p>
    <footer>
      {#if warning}
        <button class="primary" onclick={() => (mail.overlay = null)}>{t('知道了')} <kbd>Enter</kbd></button>
        <button onclick={() => save('')}>{t('不用代理')}</button>
      {:else}
        <button class="primary" disabled={busy} onclick={() => save(proxy)}>{busy ? t('正在核对代理…') : t('保存')} <kbd>Enter</kbd></button>
        {#if mail.imageProxy}<button disabled={busy} onclick={() => save('')}>{t('不用代理')}</button>{/if}
        <button onclick={() => (mail.overlay = null)}>{t('取消')} <kbd>Esc</kbd></button>
      {/if}
    </footer>
  </div>
</Overlay>

<style>
  .proxy {
    display: flex;
    flex-direction: column;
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
    font-size: 13px;
    line-height: 1.6;
    color: var(--fg-dim);
  }
  .note {
    font-size: 12px;
    color: var(--fg-faint);
  }
  .problem {
    color: var(--danger);
  }
  .warning {
    margin: 10px 16px 0;
    padding: 8px 10px;
    font-size: 13px;
    line-height: 1.6;
    color: var(--fg);
    background: color-mix(in srgb, var(--danger) 10%, transparent);
    border-left: 3px solid var(--danger);
    border-radius: 4px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px 16px 0;
  }
  .row > span {
    flex: none;
    color: var(--fg-dim);
    font-size: 13px;
  }
  .row input {
    flex: 1;
    font: inherit;
    padding: 6px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
  }
  footer {
    display: flex;
    gap: 8px;
    padding: 12px 16px 14px;
  }
  button {
    font: inherit;
    color: var(--fg);
    background: var(--bg-side);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 12px;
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
</style>
