<script lang="ts">
  // Previews a message's attachments (images, PDFs and text) without saving
  // them. ←/→ step through the attachments, o opens the current one in its
  // default app, s saves it, Esc or Space closes.
  import { onMount } from 'svelte'
  import { api, type Attachment, type Preview } from '../lib/api'
  import { previewable } from '../lib/attachments'
  import { t } from '../lib/i18n'
  import { errorText, fileSize, mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  let { message, files, start }: { message: number; files: Attachment[]; start: number } = $props()
  let at = $state(0)
  let shown = $state<Preview | null>(null)
  let problem = $state<string | null>(null)
  let box: HTMLDivElement | undefined = $state()

  const file = $derived(files[at])

  onMount(() => {
    at = start
    box?.focus()
  })

  // Load each attachment as it comes up. Drop a late response for one the
  // user has already moved past.
  $effect(() => {
    const a = file
    shown = null
    problem = null
    if (!a) return
    if (!previewable(a)) {
      problem = t`${a.content_type} 没法在这里看`
      return
    }
    api
      .previewAttachment(message, a.index)
      .then((p) => file === a && (shown = p))
      .catch((e) => file === a && (problem = errorText(e)))
  })

  function go(by: number) {
    if (files.length > 1) at = (at + by + files.length) % files.length
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing || e.metaKey || e.ctrlKey || e.altKey) return
    if (e.key === 'Escape' || e.key === ' ' || e.key === 'q') mail.overlay = null
    else if (e.key === 'ArrowRight' || e.key === 'ArrowDown' || e.key === 'l' || e.key === 'j') go(1)
    else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp' || e.key === 'h' || e.key === 'k') go(-1)
    else if (e.key === 'o' && file) mail.attachment(message, file.index, false)
    else if (e.key === 's' && file) mail.attachment(message, file.index, true)
    else return
    e.preventDefault()
    e.stopPropagation()
  }
</script>

<Overlay full close>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
  <div class="look" bind:this={box} tabindex="0" onkeydown={onKeydown}>
    <header>
      {#if files.length > 1}
        <button class="step" aria-label={t('上一个')} title={t('上一个（←）')} onclick={() => go(-1)}>‹</button>
        <span class="count">{at + 1} / {files.length}</span>
        <button class="step" aria-label={t('下一个')} title={t('下一个（→）')} onclick={() => go(1)}>›</button>
      {/if}
      <span class="name" title={file?.name ?? ''}>{file?.name ?? t('（没有名字）')}</span>
      {#if file}<small>{fileSize(file.size)}</small>{/if}
      <span class="gap"></span>
      {#if file}
        <button title={t('用系统里的程序打开（o）')} onclick={() => mail.attachment(message, file.index, false)}>{t('打开')}</button>
        <button title={t('另存为（s）')} onclick={() => mail.attachment(message, file.index, true)}>{t('另存为')}</button>
        {#if files.length > 1}
          <button title={t('这封邮件的附件都存到一个文件夹')} onclick={() => mail.saveAttachments(message)}>{t('全部保存')}</button>
        {/if}
      {/if}
    </header>
    <div class="body">
      {#if problem}
        <p class="note">{problem}<br /><small>{t('可以「打开」用系统里的程序看，或者另存为。')}</small></p>
      {:else if !shown}
        <p class="note">{t('正在读取…')}</p>
      {:else if shown.kind === 'image'}
        <div class="image"><img src={shown.src} alt={shown.name} /></div>
      {:else if shown.kind === 'pdf'}
        <iframe src={shown.src} title={shown.name}></iframe>
      {:else}
        <pre>{shown.src}</pre>
        {#if shown.cut}<p class="note">{t('太长了，只显示了开头；全文请打开来看。')}</p>{/if}
      {/if}
    </div>
  </div>
</Overlay>

<style>
  .look {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
    outline: none;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 44px 8px 12px;
    border-bottom: 1px solid var(--line);
    min-width: 0;
  }
  .name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  header small,
  .count {
    color: var(--fg-dim);
    font-size: 12px;
    white-space: nowrap;
  }
  .gap {
    flex: 1;
  }
  header button {
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--panel);
    color: var(--fg);
    font: inherit;
    font-size: 13px;
    padding: 3px 10px;
    cursor: pointer;
    white-space: nowrap;
  }
  header button:hover {
    background: var(--bg-hover);
  }
  header .step {
    padding: 0 8px;
    font-size: 16px;
    line-height: 22px;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: auto;
    background: var(--bg-side);
  }
  .image {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 12px;
    min-height: 0;
  }
  .image img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
    background: repeating-conic-gradient(#0000000d 0% 25%, transparent 0% 50%) 0 0 / 16px 16px;
  }
  iframe {
    flex: 1;
    border: 0;
    width: 100%;
    background: #fff;
  }
  pre {
    margin: 0;
    padding: 12px 16px;
    font: 13px/1.5 ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--fg);
    background: var(--bg);
    flex: 1;
    user-select: text;
  }
  .note {
    margin: auto;
    padding: 24px;
    text-align: center;
    color: var(--fg-dim);
  }
</style>
