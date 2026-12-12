// Vim keys for the rich-text editor (TipTap on ProseMirror). Each textblock
// (paragraph, heading, list item paragraph, table cell paragraph) is a line,
// and a column is an offset into the block's content. Inline nodes that are
// not text, such as images and line breaks, take one column each and read
// as U+FFFC.
//
// The edits of one Vim command go into one transaction, so the editor's
// history undoes them in one step. `mark()` closes the history group, which
// makes a Vim change, and the text typed in one insert session, one undo
// step each. The editor's newGroupDelay must be long for that (see
// Editor.svelte).
import { Extension } from '@tiptap/core'
import { closeHistory, redo, undo } from '@tiptap/pm/history'
import { Fragment, type Node as PMNode, Slice } from '@tiptap/pm/model'
import { Plugin, PluginKey, TextSelection, type EditorState, type Transaction } from '@tiptap/pm/state'
import { Decoration, DecorationSet, type EditorView } from '@tiptap/pm/view'
import { feedKey, type VimControl, type VimHost } from './control'
import { OBJECT, Vim, type Buffer, type Mode, type Pos, type Register, type Shown, type Span } from './engine'

/** What the plugin draws: the block cursor and, in visual line mode, the
 *  selected lines. */
interface Drawn {
  mode: Mode
  cursor: number | null
  lines: [number, number][]
  /** Whether the last selection change came from Vim. */
  ours: boolean
}

const key = new PluginKey<Drawn>('vim')

/** The rich content of a register: a slice for charwise text, whole
 *  textblocks for lines. */
type Rich = { slice: Slice } | { lines: Fragment }

const END = Number.MAX_SAFE_INTEGER

class PmBuffer implements Buffer {
  /** Edits of the current command, not yet dispatched. */
  private tr: Transaction | null = null
  private cache: { doc: PMNode; starts: number[] } | null = null
  /** The line the cursor was last drawn on. `openLine()` uses it to tell
   *  `O` (a line above the cursor) from `o` (a line below). */
  private cursorLine = 0

  constructor(private view: EditorView) {}

  private get doc(): PMNode {
    return this.tr ? this.tr.doc : this.view.state.doc
  }

  /** Positions where each textblock's content starts. */
  private starts(): number[] {
    const doc = this.doc
    if (this.cache?.doc !== doc) {
      const starts: number[] = []
      doc.descendants((node, pos) => {
        if (!node.isTextblock) return true
        starts.push(pos + 1)
        return false
      })
      this.cache = { doc, starts }
    }
    return this.cache.starts
  }

  private block(n: number): PMNode {
    return this.doc.nodeAt(this.starts()[n] - 1)!
  }

  lineCount(): number {
    return Math.max(1, this.starts().length)
  }

  line(n: number): string {
    if (n < 0 || n >= this.starts().length) return ''
    let out = ''
    this.block(n).forEach((child) => {
      // A code block keeps its line breaks as text. Each becomes a space,
      // which keeps the columns, so the block reads as one line.
      out += child.isText ? child.text!.replace(/\n/g, ' ') : OBJECT.repeat(child.nodeSize)
    })
    return out
  }

  pos(p: Pos): number {
    const starts = this.starts()
    if (!starts.length) return 0
    const line = Math.min(Math.max(0, p.line), starts.length - 1)
    return starts[line] + Math.min(Math.max(0, p.col), this.block(line).content.size)
  }

  toPos(at: number): Pos {
    const starts = this.starts()
    if (!starts.length) return { line: 0, col: 0 }
    let lo = 0
    let hi = starts.length - 1
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1
      if (starts[mid] <= at) lo = mid
      else hi = mid - 1
    }
    return { line: lo, col: Math.min(Math.max(0, at - starts[lo]), this.block(lo).content.size) }
  }

  /** Position before line `n`'s block, or after the last block. */
  private before(n: number): number {
    const starts = this.starts()
    if (n < starts.length) return starts[n] - 1
    const last = starts.length - 1
    return starts[last] + this.block(last).content.size + 1
  }

  private edit(): Transaction {
    if (!this.tr) {
      this.tr = this.view.state.tr
      queueMicrotask(() => this.flush())
    }
    return this.tr
  }

  /** Dispatches the pending edits. */
  flush(): void {
    const tr = this.tr
    this.tr = null
    if (!tr || this.view.isDestroyed) return
    this.view.dispatch(tr.setMeta(key, 'edit'))
  }

  mark(): void {
    this.flush()
    if (this.view.isDestroyed) return
    this.view.dispatch(closeHistory(this.view.state.tr).setMeta(key, 'edit'))
  }

  yank(s: Span): Register {
    const count = this.starts().length
    if (s.linewise) {
      const nodes: PMNode[] = []
      const text: string[] = []
      for (let l = s.from.line; l <= Math.min(s.to.line, count - 1); l++) {
        nodes.push(this.block(l))
        text.push(this.line(l))
      }
      const rich: Rich = { lines: Fragment.fromArray(nodes) }
      return { text: text.join('\n'), linewise: true, rich }
    }
    const parts: string[] = []
    for (let l = s.from.line; l <= s.to.line; l++) {
      const t = this.line(l)
      parts.push(t.slice(l === s.from.line ? s.from.col : 0, l === s.to.line ? s.to.col : t.length))
    }
    const rich: Rich = { slice: this.doc.slice(this.pos(s.from), this.pos(s.to)) }
    return { text: parts.join('\n'), linewise: false, rich }
  }

  remove(s: Span): void {
    const tr = this.edit()
    if (!s.linewise) {
      tr.delete(this.pos(s.from), this.pos(s.to))
      return
    }
    const last = Math.min(s.to.line, this.starts().length - 1)
    // deleteRange also removes list items and quotes left empty.
    tr.deleteRange(this.before(s.from.line), this.before(last) + this.block(last).nodeSize)
    if (!this.starts().length) tr.insert(tr.doc.content.size, this.paragraph())
  }

  put(at: Pos, r: Register): void {
    const tr = this.edit()
    const rich = r.rich as Rich | undefined
    if (r.linewise) {
      const where = this.before(at.line)
      const nodes = rich && 'lines' in rich ? rich.lines : this.paragraphs(r.text)
      try {
        tr.insert(where, nodes)
      } catch {
        tr.insert(where, this.paragraphs(r.text))
      }
      return
    }
    if (rich && 'slice' in rich) {
      const p = this.pos(at)
      try {
        tr.replace(p, p, rich.slice)
        return
      } catch {
        // Fall back to plain text below.
      }
    }
    this.insertText(at, r.text)
  }

  insertText(at: Pos, text: string): void {
    if (!text) return
    const tr = this.edit()
    let p = this.pos(at)
    text.split('\n').forEach((part, i) => {
      if (i > 0) {
        tr.split(p)
        p += 2
      }
      if (part) {
        tr.insertText(part.replaceAll(OBJECT, ''), p)
        p += part.replaceAll(OBJECT, '').length
      }
    })
  }

  mapText(s: Span, f: (text: string) => string): void {
    const tr = this.edit()
    const a = this.pos(s.from)
    const b = this.pos(s.to)
    const pieces: { from: number; to: number; text: string; node: PMNode }[] = []
    tr.doc.nodesBetween(a, b, (node, pos) => {
      if (!node.isText) return true
      const from = Math.max(a, pos)
      const to = Math.min(b, pos + node.nodeSize)
      if (from < to) pieces.push({ from, to, text: node.text!.slice(from - pos, to - pos), node })
      return false
    })
    // From the end, so that earlier positions stay valid.
    for (const piece of pieces.reverse()) {
      const text = f(piece.text)
      if (text === piece.text) continue
      if (text) tr.replaceWith(piece.from, piece.to, this.view.state.schema.text(text, piece.node.marks))
      else tr.delete(piece.from, piece.to)
    }
  }

  openLine(n: number): void {
    const tr = this.edit()
    const count = this.starts().length
    if (!count) {
      tr.insert(tr.doc.content.size, this.paragraph())
      return
    }
    const above = n === 0 || (n < count && this.cursorLine === n)
    if (above) {
      const $start = tr.doc.resolve(this.pos({ line: n, col: 0 }))
      // A new list item above the first paragraph of an item.
      if (inItem($start) && $start.index(-1) === 0 && $start.parent.type.name === 'paragraph') tr.split($start.pos, 2)
      else tr.insert($start.before(), this.paragraph())
      return
    }
    const $end = tr.doc.resolve(this.pos({ line: n - 1, col: END }))
    // A new list item below the last paragraph of an item.
    if (inItem($end) && $end.indexAfter(-1) === $end.node(-1).childCount) {
      tr.split($end.pos, 2, [null, { type: this.view.state.schema.nodes.paragraph }])
    } else tr.insert($end.after(), this.paragraph())
  }

  undo(): Pos | null {
    return this.history(undo)
  }

  redo(): Pos | null {
    return this.history(redo)
  }

  private history(command: typeof undo): Pos | null {
    this.flush()
    if (!command(this.view.state, (tr) => this.view.dispatch(tr.setMeta(key, 'edit')))) return null
    return this.toPos(this.view.state.selection.from)
  }

  startInsert(at: Pos): void {
    this.flush()
    const p = this.pos(at)
    const tr = this.view.state.tr.setSelection(TextSelection.create(this.view.state.doc, p))
    this.view.dispatch(tr.setMeta(key, { mode: 'insert', cursor: null, lines: [] }).scrollIntoView())
    this.view.focus()
  }

  caret(): Pos {
    this.flush()
    return this.toPos(this.view.state.selection.head)
  }

  show(v: Shown): void {
    this.flush()
    if (this.view.isDestroyed) return
    this.cursorLine = v.cursor.line
    const doc = this.view.state.doc
    const cur = this.pos(v.cursor)
    let selection: TextSelection
    const lines: [number, number][] = []
    if (v.visual) {
      // The browser's selection shows the visual range, and the format
      // bar's commands (Mod+B) apply to it.
      const s = v.visual
      const a = s.linewise ? this.pos({ line: s.from.line, col: 0 }) : this.pos(s.from)
      const b = s.linewise ? this.pos({ line: s.to.line, col: END }) : this.pos(s.to)
      selection = cur <= a && a !== b ? TextSelection.create(doc, b, a) : TextSelection.create(doc, a, b)
      if (s.linewise) for (let l = s.from.line; l <= s.to.line; l++) lines.push([this.before(l), this.before(l) + this.block(l).nodeSize])
    } else selection = TextSelection.create(doc, cur)
    const drawn: Drawn = { mode: v.mode, cursor: v.visual ? null : cur, lines, ours: true }
    this.view.dispatch(this.view.state.tr.setSelection(selection).setMeta(key, drawn).scrollIntoView())
  }

  coords(p: Pos): { left: number; top: number } | null {
    this.flush()
    try {
      const c = this.view.coordsAtPos(this.pos(p))
      return { left: c.left, top: c.top }
    } catch {
      return null
    }
  }

  private paragraph(): PMNode {
    return this.view.state.schema.nodes.paragraph.create()
  }

  private paragraphs(text: string): Fragment {
    const schema = this.view.state.schema
    return Fragment.fromArray(
      text.split('\n').map((l) => schema.nodes.paragraph.create(null, l.replaceAll(OBJECT, '') ? schema.text(l.replaceAll(OBJECT, '')) : null)),
    )
  }
}

function inItem($p: ReturnType<PMNode['resolve']>): boolean {
  return $p.depth >= 2 && $p.node(-1).type.name === 'listItem'
}

/** Returns the decorations for the block cursor and the selected lines. */
function decorations(state: EditorState): DecorationSet | null {
  const d = key.getState(state)
  if (!d || d.mode === 'insert') return null
  const decos: Decoration[] = []
  for (const [from, to] of d.lines) {
    const node = state.doc.nodeAt(from)
    if (node && from + node.nodeSize === to) decos.push(Decoration.node(from, to, { class: 'vim-line' }))
  }
  if (d.cursor != null && d.cursor <= state.doc.content.size) {
    const $at = state.doc.resolve(d.cursor)
    const child = $at.parent.isTextblock ? $at.parent.childAfter($at.parentOffset).node : null
    // A line break draws nothing to color, so it gets the empty cursor.
    if (child && child.type.name !== 'hardBreak') {
      let width = 1
      if (child.isText) {
        const c = state.doc.textBetween(d.cursor, d.cursor + 1).charCodeAt(0)
        if (c >= 0xd800 && c < 0xdc00 && d.cursor + 2 <= $at.end()) width = 2
      }
      decos.push(Decoration.inline(d.cursor, d.cursor + width, { class: 'vim-cursor' }))
    } else {
      decos.push(
        Decoration.widget(
          d.cursor,
          () => {
            const el = document.createElement('span')
            el.className = 'vim-cursor vim-cursor-empty'
            return el
          },
          { side: 1, key: 'vim-cursor' },
        ),
      )
    }
  }
  return DecorationSet.create(state.doc, decos)
}

/** Returns the TipTap extension that drives the editor with Vim keys. */
export function vimExtension(host: VimHost): Extension {
  let vim: Vim | null = null
  /** Set while a mouse button is down in the editor. */
  let onMouseDown: (() => void) | null = null
  return Extension.create({
    name: 'vim',
    addProseMirrorPlugins() {
      return [
        new Plugin<Drawn>({
          key,
          state: {
            init: () => ({ mode: 'normal', cursor: null, lines: [], ours: false }),
            apply(tr, d) {
              const meta = tr.getMeta(key) as Drawn | 'edit' | undefined
              if (meta && meta !== 'edit') return { ...meta, ours: true }
              // Lines may be gone after an edit. The next show() draws them
              // again.
              const mapped = tr.docChanged ? { ...d, cursor: d.cursor == null ? null : tr.mapping.map(d.cursor), lines: [] } : d
              if (meta === 'edit') return { ...mapped, ours: true }
              return tr.selectionSet || tr.docChanged ? { ...mapped, ours: false } : mapped
            },
          },
          props: {
            decorations,
            attributes: (state): Record<string, string> => {
              const mode = key.getState(state)?.mode ?? 'normal'
              return { class: `vim vim-${mode}` }
            },
            // Typing reaches the text only in insert mode.
            handleTextInput: () => vim != null && vim.mode !== 'insert',
            handleDOMEvents: {
              mousedown: () => {
                onMouseDown?.()
                return false
              },
            },
          },
          view(view) {
            const buf = new PmBuffer(view)
            vim = new Vim(buf, host)
            const v = vim
            const control: VimControl = {
              key: (e) => feedKey(v, e),
              owns: (t) => t instanceof Node && view.dom.contains(t),
              status: () => v.status,
            }
            host.attach(control)
            queueMicrotask(() => !view.isDestroyed && v.click(buf.toPos(view.state.selection.head)))
            let dragging = false
            /** Takes the cursor or the selection the user made. */
            const follow = () => {
              if (view.isDestroyed || v.mode === 'insert' || dragging) return
              const s = view.state.selection
              if (s.empty) v.click(buf.toPos(s.head))
              else {
                // Visual mode includes the character under the cursor.
                const head = s.head > s.anchor ? s.head - 1 : s.head
                const anchor = s.head > s.anchor ? s.anchor : s.anchor - 1
                v.select(buf.toPos(anchor), buf.toPos(head))
              }
            }
            // Redrawing the cursor while the button is down would undo the
            // selection being dragged, so wait for the button to come up.
            const onMouseUp = () => {
              dragging = false
              setTimeout(follow, 0)
            }
            onMouseDown = () => {
              if (v.mode === 'insert') return
              dragging = true
              window.addEventListener('mouseup', onMouseUp, { once: true })
            }
            return {
              update(view, prev) {
                const d = key.getState(view.state)
                if (!d || d.ours || v.mode === 'insert' || dragging) return
                const moved = !view.state.selection.eq(prev.selection)
                const edited = view.state.doc !== prev.doc
                if (!moved && !edited) return
                // The user clicked or selected text, or another command
                // (the format bar, a template) changed the text.
                queueMicrotask(() => {
                  if (moved) follow()
                  else if (!view.isDestroyed && v.mode !== 'insert') v.refresh()
                })
              },
              destroy() {
                vim = null
                onMouseDown = null
                window.removeEventListener('mouseup', onMouseUp)
                host.detach(control)
              },
            }
          },
        }),
      ]
    },
  })
}
