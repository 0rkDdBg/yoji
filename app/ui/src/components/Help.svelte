<script lang="ts">
  import { onMount } from 'svelte'
  import { title } from '../lib/commands'
  import { t } from '../lib/i18n'
  import { isMac, showSequence } from '../lib/keys'
  import { mail } from '../lib/state.svelte'
  import Overlay from './Overlay.svelte'

  const MODES: [string, string][] = [
    ['global', t('到处都能用')],
    ['list', t('邮件列表')],
    ['visual', t('可视模式（V，其余同列表）')],
    ['folders', t('文件夹栏')],
    ['reader', t('阅读')],
    ['compose', t('写信')],
  ]
  let box: HTMLDivElement | undefined = $state()
  onMount(() => box?.focus())

  function onKeydown(e: KeyboardEvent) {
    if (['Escape', 'q', '?'].includes(e.key)) {
      mail.overlay = null
      e.preventDefault()
    } else if (e.key === 'j') box?.scrollBy({ top: 60 })
    else if (e.key === 'k') box?.scrollBy({ top: -60 })
  }
</script>

<Overlay wide close>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
  <div class="help" bind:this={box} tabindex="0" onkeydown={onKeydown}>
    <p class="path">{t('改键位：编辑')} <code>{mail.keymapPath}</code>{t('，保存即生效。')}</p>
    <p class="path">
      {t`鼠标：右键出菜单，拖邮件到左边的文件夹是移动，${isMac ? '⌘' : 'Ctrl'}+点、Shift+点多选，拖分栏线改宽度。按钮的提示和菜单右侧写着对应的键。`}
    </p>
    <div class="cols">
      {#each MODES as [mode, name]}
        <section>
          <h3>{name}</h3>
          <dl>
            {#each Object.entries(mail.keys.bindings[mode] ?? {}).filter(([, c]) => c) as [keys, command]}
              <dt><kbd>{showSequence(keys)}</kbd></dt>
              <dd>{title(command)}</dd>
            {/each}
          </dl>
        </section>
      {/each}
    </div>
  </div>
</Overlay>

<style>
  .help {
    overflow-y: auto;
    padding: 6px 18px 18px;
    outline: none;
  }
  .path {
    padding-right: 30px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  code {
    font-size: 12px;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: 18px;
  }
  h3 {
    font-size: 13px;
    margin: 6px 0 8px;
    color: var(--fg-dim);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 5px 10px;
    margin: 0;
    font-size: 13px;
  }
  dt {
    white-space: nowrap;
  }
  dd {
    margin: 0;
  }
</style>
