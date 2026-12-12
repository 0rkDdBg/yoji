<script lang="ts">
  // Rich-text editor built on TipTap (ProseMirror), with the usual shortcuts
  // (Mod+B, Mod+I, Mod+U) and Markdown-style input (`**bold**`, `- `, `> `,
  // `# `). Pasted or dropped images are inserted as data: URLs, which the
  // message builder turns into cid: parts. Colors, sizes, alignment and
  // table borders are inline styles, because the recipient's mail client has
  // none of yoji's CSS.
  import { onMount } from 'svelte'
  import { Editor } from '@tiptap/core'
  import StarterKit from '@tiptap/starter-kit'
  import Image from '@tiptap/extension-image'
  import { TextStyle, Color, BackgroundColor, FontSize } from '@tiptap/extension-text-style'
  import TextAlign from '@tiptap/extension-text-align'
  import { Table, TableRow, TableHeader, TableCell } from '@tiptap/extension-table'
  import { Placeholder } from '@tiptap/extensions'
  import { insertImages, readImage } from '../lib/editor'
  import { vimExtension } from '../lib/vim/pm'
  import type { VimHost } from '../lib/vim/control'

  interface Props {
    content: string
    placeholder?: string
    onchange: (html: string) => void
    /** Receives the editor once it is created, for the composer's commands. */
    onready?: (editor: Editor) => void
    /** Called when the selection or the marks under it change, so the
     *  format bar can show what is active. */
    onstate?: () => void
    autofocus?: boolean
    /** Vim keys in the editor, when set. Read once, when the editor is
     *  created. */
    vim?: VimHost | null
  }

  let { content, placeholder = '', onchange, onready, onstate, autofocus = false, vim = null }: Props = $props()
  let el: HTMLDivElement

  const CELL = 'border: 1px solid #c9c6c1; padding: 4px 8px; vertical-align: top; min-width: 4em'

  function images(list: FileList | undefined | null): File[] {
    return [...(list ?? [])].filter((f) => f.type.startsWith('image/'))
  }

  onMount(() => {
    const editor: Editor = new Editor({
      element: el,
      extensions: [
        StarterKit.configure({
          heading: { levels: [1, 2, 3] },
          // Shown as a quote by the recipient's mail client too.
          blockquote: { HTMLAttributes: { type: 'cite', style: 'margin: 0 0 0 .8ex; border-left: 2px solid #ccc; padding-left: 1ex' } },
          link: { openOnClick: false, autolink: true, defaultProtocol: 'https' },
          // With Vim keys, each change and each insert session is one undo
          // step however long it takes, as in Vim. The Vim plugin closes the
          // groups.
          ...(vim ? { undoRedo: { newGroupDelay: 1e9 } } : {}),
        }),
        Image.configure({
          allowBase64: true,
          inline: true,
          resize: { enabled: true, directions: ['bottom-right', 'bottom-left'], minWidth: 32, minHeight: 16, alwaysPreserveAspectRatio: true },
        }),
        TextStyle,
        Color,
        BackgroundColor,
        FontSize,
        TextAlign.configure({ types: ['heading', 'paragraph'] }),
        Table.configure({ resizable: false, HTMLAttributes: { style: 'border-collapse: collapse' } }),
        TableRow,
        TableHeader.configure({ HTMLAttributes: { style: `${CELL}; background: #f3f2f0; text-align: left` } }),
        TableCell.configure({ HTMLAttributes: { style: CELL } }),
        Placeholder.configure({ placeholder }),
        ...(vim ? [vimExtension(vim)] : []),
      ],
      content,
      autofocus: autofocus ? 'start' : false,
      onUpdate: ({ editor }) => onchange(editor.getHTML()),
      // Deferred, because a transaction can arrive while Svelte is updating
      // the view (as the editor is destroyed), when state must not change.
      onTransaction: () => onstate && queueMicrotask(onstate),
      editorProps: {
        handlePaste(_view, event) {
          const files = images(event.clipboardData?.files)
          if (!files.length) return false
          Promise.all(files.map(readImage)).then((srcs) => insertImages(editor, srcs))
          return true
        },
        // Only used in a browser. In the app the window handles dropped
        // files (see the composer's dropped()).
        handleDrop(_view, event) {
          const files = images(event.dataTransfer?.files)
          if (!files.length) return false
          const at = { x: event.clientX, y: event.clientY }
          Promise.all(files.map(readImage)).then((srcs) => insertImages(editor, srcs, at))
          return true
        },
      },
    })
    onready?.(editor)
    return () => editor.destroy()
  })
</script>

<div class="editor" bind:this={el}></div>

<style>
  .editor {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 14px 18px;
  }
  .editor :global(.ProseMirror) {
    outline: none;
    min-height: 100%;
    font-size: 14px;
    line-height: 1.6;
    overflow-wrap: anywhere;
  }
  .editor :global(.ProseMirror > * + *) {
    margin-top: 0.5em;
  }
  .editor :global(p) {
    margin: 0;
  }
  .editor :global(p.is-editor-empty:first-child::before) {
    content: attr(data-placeholder);
    color: var(--fg-faint);
    float: left;
    height: 0;
    pointer-events: none;
  }
  .editor :global(blockquote) {
    margin: 0;
    padding-left: 1ex;
    border-left: 2px solid var(--line);
    color: var(--fg-dim);
  }
  .editor :global(img) {
    max-width: 100%;
  }
  /* Highlighted text stays dark on its light background in the dark theme
     too. An inline text color set on it takes precedence. */
  .editor :global(span[style*='background-color']) {
    color: #1c1b1a;
  }
  .editor :global(table) {
    margin: 0;
  }
  .editor :global(td p),
  .editor :global(th p) {
    margin: 0;
  }
  .editor :global(.selectedCell) {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .editor :global([data-resize-container]:not(:hover) [data-resize-handle]) {
    opacity: 0;
  }
  .editor :global([data-resize-handle]) {
    width: 10px;
    height: 10px;
    background: var(--accent);
    border: 1px solid var(--bg);
    border-radius: 2px;
  }
  .editor :global(img.ProseMirror-selectednode) {
    outline: 2px solid var(--accent);
  }
  .editor :global(a) {
    color: var(--accent);
  }
  /* Vim keys. Outside insert mode the block cursor replaces the caret. */
  .editor :global(.vim:not(.vim-insert)) {
    caret-color: transparent;
  }
  .editor :global(.vim-cursor) {
    background: var(--fg);
    color: var(--bg);
    border-radius: 1px;
  }
  .editor :global(.vim-cursor-empty) {
    display: inline-block;
    width: 0.6em;
    height: 1.2em;
    vertical-align: text-bottom;
  }
  .editor :global(.ProseMirror:not(:focus) .vim-cursor) {
    background: none;
    color: inherit;
    outline: 1px solid var(--fg-dim);
  }
  .editor :global(.vim-line) {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .editor :global(pre) {
    background: var(--bg-side);
    padding: 8px 10px;
    border-radius: 4px;
    white-space: pre-wrap;
  }
  .editor :global(code) {
    font-family: ui-monospace, 'Cascadia Mono', Consolas, monospace;
    font-size: 13px;
  }
  .editor :global(ul),
  .editor :global(ol) {
    padding-left: 1.6em;
    margin: 0;
  }
  .editor :global(h1),
  .editor :global(h2),
  .editor :global(h3) {
    margin: 0.4em 0 0.2em;
    line-height: 1.3;
  }
</style>
