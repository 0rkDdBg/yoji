<script lang="ts">
  // Formatting toolbar above the rich-text editor. Every button keeps the
  // editor's focus and selection. The shortcuts in the titles are the
  // editor's own.
  import type { Editor } from '@tiptap/core'
  import { t, tc } from '../lib/i18n'
  import { showSequence } from '../lib/keys'
  import Icon from './Icon.svelte'

  interface Props {
    editor: Editor | null
    /** Incremented when the selection changes, to refresh what is active. */
    tick: number
    onlink: () => void
    onimage: () => void
  }

  let { editor, tick, onlink, onimage }: Props = $props()

  /** Text colors chosen to be legible on the white background most mail is
   *  read on. */
  const COLORS: [string, string | null][] = [
    [t('默认'), null],
    [t('灰'), '#6b6b6b'],
    [t('红'), '#d93025'],
    [t('橙'), '#e8710a'],
    [t('绿'), '#188038'],
    [t('蓝'), '#1a73e8'],
    [t('紫'), '#8e24aa'],
  ]
  const MARKS: [string, string | null][] = [
    [t('无'), null],
    [t('黄'), '#fff3a3'],
    [t('绿'), '#d4f2d8'],
    [t('蓝'), '#d6e6fd'],
    [t('粉'), '#fbd5e4'],
    [t('灰'), '#e8e6e3'],
  ]
  const SIZES: [string, string][] = [
    [t('小'), '12px'],
    [t('正常'), ''],
    [t('大'), '18px'],
    [t('特大'), '24px'],
  ]

  let menu = $state<'color' | 'table' | null>(null)
  let bar: HTMLDivElement

  const k = (s: string) => showSequence(s)

  /** Formatting active at the cursor. */
  const on = $derived.by(() => {
    void tick
    const e = editor
    if (!e) return null
    const level = [1, 2, 3].find((l) => e.isActive('heading', { level: l }))
    const style = e.getAttributes('textStyle')
    return {
      bold: e.isActive('bold'),
      italic: e.isActive('italic'),
      underline: e.isActive('underline'),
      strike: e.isActive('strike'),
      bullets: e.isActive('bulletList'),
      numbers: e.isActive('orderedList'),
      quote: e.isActive('blockquote'),
      code: e.isActive('codeBlock') || e.isActive('code'),
      link: e.isActive('link'),
      table: e.isActive('table'),
      block: level ? `h${level}` : 'p',
      size: (style.fontSize as string | undefined) ?? '',
      color: (style.color as string | undefined) ?? null,
      align: (['center', 'right'] as const).find((a) => e.isActive({ textAlign: a })) ?? 'left',
    }
  })

  function run(f: (e: Editor) => void) {
    if (!editor) return
    f(editor)
    menu = null
  }

  function setBlock(v: string) {
    run((e) => {
      const c = e.chain().focus()
      if (v === 'p') c.setParagraph().run()
      else c.setHeading({ level: Number(v.slice(1)) as 1 | 2 | 3 }).run()
    })
  }

  function setSize(v: string) {
    run((e) => (v ? e.chain().focus().setFontSize(v).run() : e.chain().focus().unsetFontSize().run()))
  }

  function setAlign(v: string) {
    run((e) => e.chain().focus().setTextAlign(v).run())
  }

  function setColor(c: string | null) {
    run((e) => (c ? e.chain().focus().setColor(c).run() : e.chain().focus().unsetColor().run()))
  }

  function setMark(c: string | null) {
    run((e) => (c ? e.chain().focus().setBackgroundColor(c).run() : e.chain().focus().unsetBackgroundColor().run()))
  }

  function table(action: string) {
    run((e) => {
      const c = e.chain().focus()
      if (action === 'insert') c.insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run()
      else if (action === 'row') c.addRowAfter().run()
      else if (action === 'col') c.addColumnAfter().run()
      else if (action === 'del-row') c.deleteRow().run()
      else if (action === 'del-col') c.deleteColumn().run()
      else if (action === 'header') c.toggleHeaderRow().run()
      else if (action === 'del') c.deleteTable().run()
    })
  }

  /** Toggles a menu. Opened from the keyboard (a click without a mouse),
   *  the menu takes focus. Opened with the mouse, focus stays in the
   *  editor. */
  function toggle(which: 'color' | 'table', e: MouseEvent) {
    if (which === 'table' && !on?.table) {
      table('insert')
      return
    }
    menu = menu === which ? null : which
    if (menu && e.detail === 0) setTimeout(() => bar.querySelector<HTMLButtonElement>('.menu button')?.focus(), 0)
  }

  /** Closes an open menu on Escape, instead of the composer. The key is
   *  caught in the capture phase, before the composer sees it. */
  function onKeydown(e: KeyboardEvent) {
    if (e.key === 'Escape' && menu && !e.isComposing) {
      e.preventDefault()
      e.stopPropagation()
      menu = null
      editor?.commands.focus()
    }
  }

  function onWindowDown(e: MouseEvent) {
    if (menu && !bar.contains(e.target as Node)) menu = null
  }

  /** Keeps focus in the editor when a button is pressed. The selects take
   *  focus. */
  function keep(e: MouseEvent) {
    if (!(e.target as HTMLElement).closest('select')) e.preventDefault()
  }
</script>

<svelte:window onmousedown={onWindowDown} onkeydowncapture={onKeydown} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="bar" role="toolbar" aria-label={t('格式')} tabindex="-1" bind:this={bar} onmousedown={keep}>
  <select aria-label={t('段落样式')} title={t('段落或标题')} value={on?.block ?? 'p'} onchange={(e) => setBlock(e.currentTarget.value)}>
    <option value="p">{t('正文')}</option>
    <option value="h1">{t('标题 1')}</option>
    <option value="h2">{t('标题 2')}</option>
    <option value="h3">{t('标题 3')}</option>
  </select>
  <select aria-label={t('字号')} title={t('字号')} value={on?.size ?? ''} onchange={(e) => setSize(e.currentTarget.value)}>
    {#each SIZES as [label, v] (label)}
      <option value={v}>{label}</option>
    {/each}
  </select>
  <span class="sep"></span>
  <button class="b" aria-pressed={on?.bold} title={t`粗体（${k('Mod+b')}）`} onclick={() => run((e) => e.chain().focus().toggleBold().run())}>B</button>
  <button class="i" aria-pressed={on?.italic} title={t`斜体（${k('Mod+i')}）`} onclick={() => run((e) => e.chain().focus().toggleItalic().run())}>I</button>
  <button class="u" aria-pressed={on?.underline} title={t`下划线（${k('Mod+u')}）`} onclick={() => run((e) => e.chain().focus().toggleUnderline().run())}>U</button>
  <button class="s" aria-pressed={on?.strike} title={t`删除线（${k('Mod+Shift+s')}）`} onclick={() => run((e) => e.chain().focus().toggleStrike().run())}>S</button>
  <div class="anchor">
    <button class="color" aria-haspopup="true" aria-expanded={menu === 'color'} title={t('文字颜色和底色')} onclick={(e) => toggle('color', e)}>
      A<span class="swatch-bar" style:background={on?.color ?? 'currentColor'}></span>
    </button>
    {#if menu === 'color'}
      <div class="menu colors" role="menu">
        <span class="row-label">{t('文字')}</span>
        {#each COLORS as [label, c] (label)}
          <button role="menuitem" class="swatch" class:none={!c} style:color={c} title={label} aria-label={t`文字${label}`} onclick={() => setColor(c)}>A</button>
        {/each}
        <span class="row-label">{t('底色')}</span>
        {#each MARKS as [label, c] (label)}
          <button role="menuitem" class="swatch" class:none={!c} style:background={c} title={label} aria-label={t`底色${label}`} onclick={() => setMark(c)}>{c ? '' : '—'}</button>
        {/each}
      </div>
    {/if}
  </div>
  <span class="sep"></span>
  <button aria-pressed={on?.bullets} title={t`列表（${k('Mod+Shift+8')}，或行首打 - 加空格）`} aria-label={tc('format', '列表')} onclick={() => run((e) => e.chain().focus().toggleBulletList().run())}><Icon name="bullets" /></button>
  <button aria-pressed={on?.numbers} title={t`编号列表（${k('Mod+Shift+7')}，或行首打 1. 加空格）`} aria-label={t('编号列表')} onclick={() => run((e) => e.chain().focus().toggleOrderedList().run())}><Icon name="numbers" /></button>
  <button aria-pressed={on?.quote} title={t`引用（${k('Mod+Shift+b')}，或行首打 > 加空格）`} aria-label={t('引用')} onclick={() => run((e) => e.chain().focus().toggleBlockquote().run())}><Icon name="quote" /></button>
  <button aria-pressed={on?.code} title={t`代码块（${k('Mod+Alt+c')}，或行首打三个反引号）`} aria-label={t('代码块')} onclick={() => run((e) => e.chain().focus().toggleCodeBlock().run())}><Icon name="code" /></button>
  <select aria-label={t('对齐')} title={t('对齐')} value={on?.align ?? 'left'} onchange={(e) => setAlign(e.currentTarget.value)}>
    <option value="left">{t('左对齐')}</option>
    <option value="center">{t('居中')}</option>
    <option value="right">{t('右对齐')}</option>
  </select>
  <span class="sep"></span>
  <button aria-pressed={on?.link} title={t('链接')} aria-label={t('链接')} onclick={onlink}><Icon name="link" /></button>
  <button title={t('插入图片（也可以粘贴，或把图片拖到正文里）')} aria-label={t('插入图片')} onclick={onimage}><Icon name="image" /></button>
  <div class="anchor">
    <button aria-pressed={on?.table} aria-haspopup={on?.table ? 'true' : undefined} aria-expanded={menu === 'table'} title={on?.table ? t('表格：加减行列') : t('插入表格')} aria-label={t('表格')} onclick={(e) => toggle('table', e)}><Icon name="table" /></button>
    {#if menu === 'table'}
      <div class="menu list" role="menu">
        <button role="menuitem" onclick={() => table('row')}>{t('下面加一行')}</button>
        <button role="menuitem" onclick={() => table('col')}>{t('右边加一列')}</button>
        <button role="menuitem" onclick={() => table('del-row')}>{t('删除这一行')}</button>
        <button role="menuitem" onclick={() => table('del-col')}>{t('删除这一列')}</button>
        <button role="menuitem" onclick={() => table('header')}>{t('第一行是 / 不是表头')}</button>
        <button role="menuitem" class="danger" onclick={() => table('del')}>{t('删除表格')}</button>
      </div>
    {/if}
  </div>
  <button title={t('清除格式')} aria-label={t('清除格式')} onclick={() => run((e) => e.chain().focus().unsetAllMarks().clearNodes().unsetTextAlign().run())}><Icon name="clear" /></button>
</div>

<style>
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px;
    padding: 4px 14px;
    border-bottom: 1px solid var(--line);
    outline: none;
  }
  button,
  select {
    font: inherit;
    font-size: 13px;
    color: var(--fg-dim);
    background: none;
    border: 1px solid transparent;
    border-radius: 5px;
    height: 28px;
    cursor: pointer;
  }
  button {
    min-width: 28px;
    padding: 0 6px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  select {
    padding: 0 4px;
  }
  button:hover,
  select:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  button:focus-visible,
  select:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
  }
  button[aria-pressed='true'] {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
  }
  .b {
    font-weight: 700;
  }
  .i {
    font-style: italic;
    font-family: Georgia, 'Times New Roman', serif;
  }
  .u {
    text-decoration: underline;
  }
  .s {
    text-decoration: line-through;
  }
  .color {
    flex-direction: column;
    gap: 0;
    line-height: 1;
    font-weight: 600;
  }
  .swatch-bar {
    display: block;
    width: 14px;
    height: 3px;
    margin-top: 2px;
    border-radius: 1px;
  }
  .sep {
    width: 1px;
    height: 16px;
    margin: 0 5px;
    background: var(--line);
  }
  .anchor {
    position: relative;
  }
  .menu {
    position: absolute;
    top: calc(100% + 4px);
    left: 0;
    z-index: 20;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: 8px;
    box-shadow: 0 6px 24px rgba(0, 0, 0, 0.14);
    padding: 6px;
  }
  .colors {
    display: grid;
    grid-template-columns: auto repeat(7, 28px);
    gap: 4px;
    align-items: center;
  }
  .row-label {
    white-space: nowrap;
    font-size: 12px;
    color: var(--fg-dim);
    padding-right: 4px;
  }
  .swatch {
    border: 1px solid var(--line);
    background: #fff;
    font-weight: 700;
    color: #1c1b1a;
  }
  .swatch.none {
    color: var(--fg-dim);
    background: var(--bg);
  }
  .list {
    display: flex;
    flex-direction: column;
    min-width: 11em;
  }
  .list button {
    justify-content: flex-start;
    color: var(--fg);
    padding: 0 10px;
    white-space: nowrap;
  }
  .list .danger {
    color: var(--danger);
  }
</style>
