<script lang="ts">
  import { t } from '../lib/i18n'
  import { mail } from '../lib/state.svelte'
</script>

<div class="toasts" aria-live="polite">
  {#each mail.toasts as toast (toast.id)}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="toast" class:error={toast.error} onpointerenter={() => mail.holdToast(toast.id, true)} onpointerleave={() => mail.holdToast(toast.id, false)}>
      <span>{toast.text}</span>
      {#if toast.action}
        <button
          class="undo"
          onclick={() => {
            mail.dismiss(toast.id)
            toast.action?.run()
          }}>{toast.action.label}</button
        >
      {/if}
      {#if toast.undo}
        <button class="undo" onclick={() => mail.undoFrom(toast.id)} title={mail.tip(t('撤销'), 'action.undo')}>
          <kbd>{mail.keyOf('action.undo') || 'u'}</kbd> {t('撤销')}
        </button>
      {/if}
      <button class="close" aria-label={t('关掉这条提示')} onclick={() => mail.dismiss(toast.id)}>×</button>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    left: 50%;
    bottom: 18px;
    transform: translateX(-50%);
    display: flex;
    flex-direction: column;
    gap: 6px;
    align-items: center;
    z-index: 30;
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: baseline;
    gap: 10px;
    background: var(--fg);
    color: var(--bg);
    padding: 7px 8px 7px 14px;
    border-radius: 8px;
    font-size: 13px;
    box-shadow: var(--shadow);
    max-width: 70vw;
    pointer-events: auto;
  }
  .toast.error {
    background: var(--danger);
    color: #fff;
  }
  button {
    flex: none;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
    border-radius: 5px;
  }
  .undo {
    padding: 1px 6px;
    margin: -1px 0;
    font-weight: 600;
    box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor 45%, transparent);
  }
  .undo:hover,
  .close:hover {
    background: color-mix(in srgb, currentColor 18%, transparent);
  }
  .undo kbd {
    background: transparent;
    color: inherit;
    border-color: currentColor;
    font-weight: 400;
  }
  .close {
    padding: 0 6px;
    opacity: 0.6;
  }
  .close:hover {
    opacity: 1;
  }
</style>
