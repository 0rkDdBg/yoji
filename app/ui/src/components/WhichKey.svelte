<script lang="ts">
  import { title } from '../lib/commands'
  import { t } from '../lib/i18n'
  import { showSequence } from '../lib/keys'
  import { mail } from '../lib/state.svelte'
</script>

{#if mail.pending}
  <div class="which">
    <div class="prefix"><kbd>{showSequence(mail.pending.keys.join(' '))}</kbd> {t('之后可以按：')}</div>
    <dl>
      {#each mail.pending.next as [key, command]}
        <dt><kbd>{showSequence(key)}</kbd></dt>
        <dd>{command ? title(command) : '…'}</dd>
      {/each}
    </dl>
  </div>
{/if}

<style>
  .which {
    position: fixed;
    right: 16px;
    bottom: 16px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 10px;
    box-shadow: var(--shadow);
    padding: 10px 14px;
    font-size: 13px;
    z-index: 20;
  }
  .prefix {
    color: var(--fg-dim);
    margin-bottom: 6px;
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 4px 10px;
    margin: 0;
  }
  dd {
    margin: 0;
  }
</style>
