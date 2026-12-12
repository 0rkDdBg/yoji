<script lang="ts">
  import { onMount } from 'svelte'
  import { t } from './lib/i18n'
  import { errorText, mail } from './lib/state.svelte'
  import { dispatchKey } from './lib/input'
  import { keyToken } from './lib/keys'
  import Sidebar from './components/Sidebar.svelte'
  import MessageList from './components/MessageList.svelte'
  import Reader from './components/Reader.svelte'
  import Palette from './components/Palette.svelte'
  import Picker from './components/Picker.svelte'
  import Help from './components/Help.svelte'
  import Setup from './components/Setup.svelte'
  import WhichKey from './components/WhichKey.svelte'
  import Toasts from './components/Toasts.svelte'
  import Composer from './components/Composer.svelte'
  import Chooser from './components/Chooser.svelte'
  import Settings from './components/Settings.svelte'
  import ProxySettings from './components/ProxySettings.svelte'
  import Keys from './components/Keys.svelte'
  import Dav from './components/Dav.svelte'
  import Update from './components/Update.svelte'
  import Preferences from './components/Preferences.svelte'
  import Contacts from './components/Contacts.svelte'
  import AttachmentPreview from './components/AttachmentPreview.svelte'
  import Menu from './components/Menu.svelte'
  import { slide } from './lib/pointer'

  onMount(() => {
    mail.start().catch((e) => mail.toast(errorText(e), true))
  })

  const MODIFIERS = ['Shift', 'Control', 'Alt', 'Meta']

  function onKeydown(e: KeyboardEvent) {
    // Overlays, the menu and text fields handle their own keys.
    if (mail.overlay || mail.menu || e.defaultPrevented) return
    if (mail.mode === 'compose') {
      // While composing, only Escape, function keys and Mod/Alt combinations
      // are commands. Everything else is typing.
      const token = keyToken(e)
      if (!token || !(token === 'Escape' || /^F\d+$/.test(token) || /^(Mod|Ctrl|Alt)\+/.test(token))) return
      if (mail.keys.handle(token, 'compose')) e.preventDefault()
      return
    }
    const el = e.target as HTMLElement | null
    if (el?.closest?.('input, textarea, select, [contenteditable]')) return
    // Let Enter and Space press a button focused with Tab.
    if ((e.key === 'Enter' || e.key === ' ') && el?.closest?.('button')) return
    if (dispatchKey(e)) e.preventDefault()
  }

  // Using the mouse reveals what can be clicked (the buttons on the row under
  // the pointer). A key press hides them again, so moving through the list
  // with j / k does not keep showing whatever the pointer was left on. A page
  // scrolled under a still pointer also gets a move event, so only real
  // movement counts.
  let seen = [-1, -1]
  function onPointerMove(e: PointerEvent) {
    if (e.screenX === seen[0] && e.screenY === seen[1]) return
    seen = [e.screenX, e.screenY]
    mail.pointing = true
  }

  function onKeyCapture(e: KeyboardEvent) {
    if (!MODIFIERS.includes(e.key)) mail.pointing = false
  }

  /** Keeps a clicked button from taking focus, since the next Space (the
   *  leader key) or Enter would press it again. A focused text field loses
   *  focus, unless the button belongs to the message being written. */
  function onMouseDown(e: MouseEvent) {
    mail.pointing = true
    const t = e.target as HTMLElement | null
    if (!t?.closest?.('button') || t.closest('select')) return
    e.preventDefault()
    const active = document.activeElement
    if (active instanceof HTMLElement && active.matches('input, textarea') && !t.closest('[data-writing]')) active.blur()
  }

  /** Replaces the webview's own context menu (reload, inspect). Editable
   *  text keeps the system menu (paste, spelling). Text selected elsewhere
   *  gets a Copy item. */
  function onContextMenu(e: MouseEvent) {
    const el = e.target as HTMLElement | null
    if (el?.closest?.('input, textarea, [contenteditable]')) return
    if (e.defaultPrevented) return
    e.preventDefault()
    const text = getSelection()?.toString() ?? ''
    if (text.trim()) mail.openMenu({ x: e.clientX, y: e.clientY }, [{ label: t('复制'), run: () => mail.copy(text, t('已复制')) }])
  }

  /** Handles the mouse back button. */
  function onMouseUp(e: MouseEvent) {
    if (e.button !== 3) return
    e.preventDefault()
    mail.back()
  }

  const dropName = $derived(mail.boxes.find((b) => b.id === mail.drag?.over)?.name)

  const showReader = $derived(mail.mode === 'reader' || mail.preview)
</script>

<svelte:window
  onkeydown={onKeydown}
  onkeydowncapture={onKeyCapture}
  onpointermove={onPointerMove}
  onmousedowncapture={onMouseDown}
  onmouseup={onMouseUp}
  oncontextmenu={onContextMenu}
/>

<div
  class="app"
  class:sized={mail.listWidth != null}
  class:dragging={!!mail.drag}
  style:--side="{mail.side}px"
  style:--list="{mail.listWidth ?? 0}px"
  class:with-reader={showReader && !mail.composing}
  class:reading={mail.mode === 'reader'}
  class:composing={!!mail.composing}
  class:solo={!!mail.solo}
>
  {#if !mail.solo}<Sidebar />{/if}
  {#if mail.composing}
    {#key mail.composing.draft.id}
      <Composer view={mail.composing} />
    {/key}
  {:else}
    {#if !mail.solo}<MessageList />{/if}
    {#if showReader}
      <Reader />
    {/if}
  {/if}
  {#if !mail.solo}
    <div
      class="resizer"
      title={t('拖动改变宽度，双击还原')}
      use:slide={{ move: (x) => (mail.side = Math.max(160, Math.min(x, 360))), end: () => mail.setLayout(mail.side), reset: () => mail.setLayout(null) }}
    ></div>
  {/if}
</div>
{#if mail.drag}
  <div class="carried" class:ok={mail.drag.over != null} style:left="{mail.drag.x + 14}px" style:top="{mail.drag.y + 10}px">
    {dropName ? `${t`${mail.drag.rows.length} 封`} → ${dropName}` : mail.drag.account == null ? t`${mail.drag.rows.length} 封：不同账号的邮件不能一起移动` : t`${mail.drag.rows.length} 封`}
  </div>
{/if}
<Menu />

{#if mail.overlay === 'palette'}
  <Palette />
{:else if mail.overlay === 'picker'}
  <Picker />
{:else if mail.overlay === 'help'}
  <Help />
{:else if mail.overlay === 'setup'}
  <Setup />
{:else if mail.overlay === 'choose' && mail.choice}
  <Chooser choice={mail.choice} />
{:else if mail.overlay === 'settings' && mail.settingsFor != null}
  <Settings account={mail.settingsFor} />
{:else if mail.overlay === 'proxy'}
  <ProxySettings />
{:else if mail.overlay === 'keys'}
  <Keys />
{:else if mail.overlay === 'dav'}
  <Dav />
{:else if mail.overlay === 'update'}
  <Update />
{:else if mail.overlay === 'prefs'}
  <Preferences />
{:else if mail.overlay === 'contacts'}
  {#key mail.contactsFor}
    <Contacts who={mail.contactsFor} />
  {/key}
{:else if mail.overlay === 'preview' && mail.previewing}
  {#key mail.previewing}
    <AttachmentPreview message={mail.previewing.message} files={mail.previewing.files} start={mail.previewing.at} />
  {/key}
{/if}
<WhichKey />
<Toasts />

<style>
  :global(:root) {
    --bg: #ffffff;
    --bg-side: #f5f5f4;
    --bg-hover: #f0efed;
    --bg-cursor: #e6eefc;
    --bg-selected: #fff4d6;
    --fg: #1c1b1a;
    --fg-dim: #75716c;
    --fg-faint: #a8a39d;
    --line: #e7e5e2;
    --accent: #2f6fe4;
    --danger: #c9372c;
    --overlay: rgba(20, 18, 16, 0.32);
    --panel: #ffffff;
    --shadow: 0 12px 40px rgba(0, 0, 0, 0.18);
    /* Account colors. The base color is for bars and dots, -ink for text
       (4.5:1 contrast on the list and on the cursor row). */
    --acct-orange: #f76707;
    --acct-orange-ink: #b4470a;
    --acct-teal: #0b8fa3;
    --acct-teal-ink: #0b6e7d;
    --acct-purple: #8b5cf6;
    --acct-purple-ink: #6d3fd6;
    --acct-magenta: #e0457b;
    --acct-magenta-ink: #b8235a;
    --acct-green: #2f9e44;
    --acct-green-ink: #237a35;
    --acct-brown: #a8703a;
    --acct-brown-ink: #83552a;
    color-scheme: light;
  }
  @media (prefers-color-scheme: dark) {
    :global(:root) {
      --bg: #1c1b1a;
      --bg-side: #232220;
      --bg-hover: #2b2a28;
      --bg-cursor: #253552;
      --bg-selected: #4a3e1c;
      --fg: #ebe9e6;
      --fg-dim: #a29d97;
      --fg-faint: #6e6a65;
      --line: #34322f;
      --accent: #6b9cff;
      --danger: #ff7a6e;
      --overlay: rgba(0, 0, 0, 0.5);
      --panel: #282725;
      --shadow: 0 12px 40px rgba(0, 0, 0, 0.5);
      --acct-orange: #f59e4c;
      --acct-orange-ink: #f59e4c;
      --acct-teal: #38c6d4;
      --acct-teal-ink: #38c6d4;
      --acct-purple: #b79cf7;
      --acct-purple-ink: #b79cf7;
      --acct-magenta: #f472b6;
      --acct-magenta-ink: #f472b6;
      --acct-green: #5ec76b;
      --acct-green-ink: #5ec76b;
      --acct-brown: #d6a676;
      --acct-brown-ink: #d6a676;
      color-scheme: dark;
    }
  }
  :global(html, body) {
    margin: 0;
    height: 100%;
    background: var(--bg);
    color: var(--fg);
    font: 14px/1.45 'Segoe UI', 'Microsoft YaHei UI', 'PingFang SC', system-ui, sans-serif;
    overflow: hidden;
  }
  :global(#app) {
    height: 100%;
  }
  :global(kbd) {
    font: 12px ui-monospace, 'Cascadia Mono', Consolas, monospace;
    padding: 1px 5px;
    border: 1px solid var(--line);
    border-bottom-width: 2px;
    border-radius: 4px;
    background: var(--bg-side);
    color: var(--fg);
  }
  :global(button:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
  }
  .app {
    position: relative;
    display: grid;
    grid-template-columns: var(--side) minmax(320px, 1fr);
    /* A single row as tall as the window. Without it the row grows to the
       list's full height and nothing scrolls. */
    grid-template-rows: minmax(0, 1fr);
    height: 100%;
  }
  .app > :global(*) {
    min-height: 0;
  }
  .app.with-reader {
    grid-template-columns: var(--side) minmax(320px, 0.9fr) minmax(360px, 1.3fr);
  }
  /* Keep the list at its dragged width as long as the message beside it
     still has room. */
  .app.with-reader.sized {
    grid-template-columns: var(--side) max(280px, min(var(--list), 100% - var(--side) - 360px)) minmax(0, 1fr);
  }
  /* An open message takes the list's place. The list is only hidden, so
     it keeps its scroll position and comes back as it was. */
  .app.reading {
    grid-template-columns: var(--side) minmax(0, 1fr);
  }
  .app.reading > :global(.messages) {
    position: absolute;
    top: 0;
    bottom: 0;
    left: var(--side);
    width: 480px;
    visibility: hidden;
  }
  .app.composing {
    grid-template-columns: var(--side) minmax(420px, 1fr);
  }
  /* Standalone message window: only the message or the draft. */
  .app.solo,
  .app.solo.reading,
  .app.solo.composing,
  .app.solo.with-reader.sized {
    grid-template-columns: minmax(0, 1fr);
  }
  /* Pane dividers, invisible until the pointer is over one. */
  .resizer,
  :global(.pane-resizer) {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 7px;
    z-index: 3;
    cursor: col-resize;
    touch-action: none;
  }
  .resizer {
    left: calc(var(--side) - 4px);
  }
  .resizer:hover,
  :global(.pane-resizer:hover),
  :global(.sliding) {
    background: linear-gradient(to right, transparent 2px, var(--accent) 2px, var(--accent) 5px, transparent 5px);
  }
  .app.dragging {
    cursor: grabbing;
  }
  .carried {
    position: fixed;
    z-index: 50;
    pointer-events: none;
    padding: 3px 10px;
    border-radius: 6px;
    background: var(--fg);
    color: var(--bg);
    font-size: 12px;
    white-space: nowrap;
    box-shadow: var(--shadow);
    opacity: 0.85;
  }
  .carried.ok {
    background: var(--accent);
    color: var(--bg);
    opacity: 1;
  }
</style>
