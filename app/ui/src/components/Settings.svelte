<script lang="ts">
  // An account's compose settings: the sender name on outgoing mail, the
  // signature added below new messages, whether to write plain text, and the
  // other addresses it can send as.
  import { onMount } from 'svelte'
  import { api, type AccountSettings } from '../lib/api'
  import { isMac } from '../lib/keys'
  import { t } from '../lib/i18n'
  import { errorText, mail } from '../lib/state.svelte'
  import Editor from './Editor.svelte'
  import Overlay from './Overlay.svelte'

  let { account }: { account: number } = $props()
  let loaded = $state<AccountSettings | null>(null)
  let name = $state('')
  let signature = $state('')
  let plain = $state(false)
  let identities = $state('')
  let nameInput: HTMLInputElement | undefined = $state()

  onMount(async () => {
    try {
      const s = await api.accountSettings(account)
      name = s.display_name
      signature = s.signature
      plain = s.plain
      identities = s.identities
      loaded = s
      setTimeout(() => nameInput?.select(), 0)
    } catch (e) {
      mail.overlay = null
      mail.toast(errorText(e), true)
    }
  })

  async function save() {
    try {
      const empty = !signature.replace(/<[^>]*>/g, '').trim() && !signature.includes('<img')
      await api.setAccountSettings(account, name, empty ? '' : signature, plain, identities)
      mail.overlay = null
      mail.toast(t('账号设置已保存，下一封信开始用'))
      await mail.loadAccounts()
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return
    const mod = isMac ? e.metaKey : e.ctrlKey
    if (e.key === 'Escape') mail.overlay = null
    else if (mod && (e.key === 'Enter' || e.key.toLowerCase() === 's')) save()
    else return
    e.preventDefault()
    e.stopPropagation()
  }
</script>

<Overlay wide close>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="settings" onkeydowncapture={onKeydown}>
    <h3>{t`账号设置 · ${loaded?.email ?? ''}`}</h3>
    {#if loaded}
      <label class="row">
        <span>{t('发件人名字')}</span>
        <input bind:this={nameInput} bind:value={name} placeholder={t('收件人看到的名字，如：李雷')} spellcheck="false" />
      </label>
      <div class="row top">
        <span>{t('签名')}</span>
        <div class="sig">
          <Editor content={signature} placeholder={t('写在每封新邮件下面，可以加粗、加链接、贴图片')} onchange={(h) => (signature = h)} />
        </div>
      </div>
      <label class="row top">
        <span>{t('其他发件地址')}</span>
        <span class="field">
          <textarea bind:value={identities} rows="3" spellcheck="false" placeholder={t('一行一个，比如：\n李雷（工作） <lilei@example.com>')}></textarea>
          <small>{t('服务器允许这个账号用的别名（Gmail 的「以其他地址发送邮件」、QQ 的英文邮箱等）。写信时 Ctrl+Shift+F 换；回复发到别名的信会自动用它。服务器不认的别名会被拒收或改回本来的地址。')}</small>
        </span>
      </label>
      <label class="row check">
        <input type="checkbox" bind:checked={plain} />
        <span>{t('默认用纯文本写（每封信里还能用 Ctrl+Shift+T 切换）')}</span>
      </label>
      <footer>
        <button class="primary" onclick={save}>{t('保存')} <kbd>{isMac ? '⌘' : 'Ctrl+'}Enter</kbd></button>
        <button onclick={() => (mail.overlay = null)}>{t('取消')} <kbd>Esc</kbd></button>
      </footer>
    {/if}
  </div>
</Overlay>

<style>
  .settings {
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: auto;
  }
  h3 {
    margin: 0;
    padding: 12px 16px 8px;
    font-size: 14px;
    border-bottom: 1px solid var(--line);
  }
  .row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 16px;
  }
  .row.top {
    align-items: flex-start;
  }
  .row > span {
    flex: none;
    width: 6em;
    color: var(--fg-dim);
    font-size: 13px;
  }
  .row.check > span {
    width: auto;
  }
  .row.check input {
    padding: 0 !important;
    border: 0 !important;
    margin: 0 0 0 6.9em;
  }
  .row input:not([type]) {
    flex: 1;
    font: inherit;
    padding: 6px 8px !important;
    border: 1px solid var(--line) !important;
    border-radius: 6px;
  }
  .row > .field {
    flex: 1;
    width: auto;
    color: inherit;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .field textarea {
    font: inherit;
    font-size: 13px;
    color: var(--fg);
    background: var(--bg);
    padding: 6px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
    resize: vertical;
  }
  .field small {
    color: var(--fg-faint);
    font-size: 12px;
    line-height: 1.5;
  }
  .sig {
    flex: 1;
    height: 180px;
    display: flex;
    border: 1px solid var(--line);
    border-radius: 6px;
  }
  footer {
    display: flex;
    gap: 8px;
    padding: 10px 16px 14px;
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
