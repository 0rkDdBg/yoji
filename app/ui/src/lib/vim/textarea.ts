// Vim keys for a plain-text <textarea>. Edits are applied to the value and
// announced with an `input` event, so bindings and change handlers see them.
// Undo uses snapshots of the whole text, one per Vim change, because setting
// the value clears the browser's own undo stack.
import { feedKey, type VimControl, type VimHost } from './control'
import { Vim, type Buffer, type Pos, type Register, type Shown, type Span } from './engine'

interface Snapshot {
  text: string
  at: Pos
}

class AreaBuffer implements Buffer {
  /** Text changed by Vim and not yet written to the element. */
  private pending: string | null = null
  private cache: { text: string; starts: number[] } | null = null
  private undos: Snapshot[] = []
  private redos: Snapshot[] = []
  private marked = false
  /** The selection last set by `show()`, to tell it from the user's. */
  shown: [number, number] | null = null

  constructor(private el: HTMLTextAreaElement) {}

  get text(): string {
    return this.pending ?? this.el.value
  }

  /** Offsets where each line starts. */
  private starts(): number[] {
    const t = this.text
    if (this.cache?.text !== t) {
      const starts = [0]
      for (let i = 0; i < t.length; i++) if (t.charCodeAt(i) === 10) starts.push(i + 1)
      this.cache = { text: t, starts }
    }
    return this.cache.starts
  }

  lineCount(): number {
    return this.starts().length
  }

  line(n: number): string {
    const s = this.starts()
    if (n < 0 || n >= s.length) return ''
    return this.text.slice(s[n], n + 1 < s.length ? s[n + 1] - 1 : this.text.length)
  }

  off(p: Pos): number {
    const s = this.starts()
    const line = Math.min(Math.max(0, p.line), s.length - 1)
    return s[line] + Math.min(Math.max(0, p.col), this.line(line).length)
  }

  pos(o: number): Pos {
    const s = this.starts()
    let lo = 0
    let hi = s.length - 1
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1
      if (s[mid] <= o) lo = mid
      else hi = mid - 1
    }
    return { line: lo, col: Math.min(Math.max(0, o - s[lo]), this.line(lo).length) }
  }

  mark(): void {
    this.marked = true
  }

  /** Records the text before the first change after `mark()`. */
  change(at: Pos): void {
    if (!this.marked) return
    this.undos.push({ text: this.text, at })
    this.redos = []
    this.marked = false
  }

  private splice(from: number, to: number, text: string): void {
    const t = this.text
    this.pending = t.slice(0, from) + text + t.slice(to)
    queueMicrotask(() => this.flush())
  }

  /** Writes pending text to the element and announces it. */
  flush(): void {
    if (this.pending == null) return
    const t = this.pending
    this.pending = null
    if (t === this.el.value) return
    this.el.value = t
    this.el.dispatchEvent(new Event('input', { bubbles: true }))
  }

  yank(s: Span): Register {
    if (s.linewise) {
      const lines: string[] = []
      for (let l = s.from.line; l <= Math.min(s.to.line, this.lineCount() - 1); l++) lines.push(this.line(l))
      return { text: lines.join('\n'), linewise: true }
    }
    return { text: this.text.slice(this.off(s.from), this.off(s.to)), linewise: false }
  }

  remove(s: Span): void {
    this.change(s.from)
    if (!s.linewise) {
      this.splice(this.off(s.from), this.off(s.to), '')
      return
    }
    const starts = this.starts()
    const last = Math.min(s.to.line, starts.length - 1)
    let from = starts[s.from.line]
    let to = last + 1 < starts.length ? starts[last + 1] : this.text.length
    // Removing the last lines also removes the line break before them.
    if (last + 1 >= starts.length && from > 0) from--
    this.splice(from, to, '')
  }

  put(at: Pos, r: Register): void {
    this.change(at)
    if (!r.linewise) {
      const o = this.off(at)
      this.splice(o, o, r.text)
      return
    }
    const starts = this.starts()
    if (at.line < starts.length) this.splice(starts[at.line], starts[at.line], `${r.text}\n`)
    else this.splice(this.text.length, this.text.length, `\n${r.text}`)
  }

  insertText(at: Pos, text: string): void {
    this.change(at)
    const o = this.off(at)
    this.splice(o, o, text)
  }

  mapText(s: Span, f: (text: string) => string): void {
    this.change(s.from)
    const a = this.off(s.from)
    const b = this.off(s.to)
    this.splice(a, b, f(this.text.slice(a, b)))
  }

  openLine(n: number): void {
    this.change({ line: n, col: 0 })
    const starts = this.starts()
    if (n < starts.length) this.splice(starts[n], starts[n], '\n')
    else this.splice(this.text.length, this.text.length, '\n')
  }

  undo(): Pos | null {
    return this.step(this.undos, this.redos)
  }

  redo(): Pos | null {
    return this.step(this.redos, this.undos)
  }

  private step(from: Snapshot[], to: Snapshot[]): Pos | null {
    const s = from.pop()
    if (!s) return null
    to.push({ text: this.text, at: s.at })
    this.marked = false
    this.pending = s.text
    this.flush()
    return s.at
  }

  startInsert(at: Pos): void {
    this.flush()
    const o = this.off(at)
    this.el.classList.remove('vim-block')
    this.el.focus()
    this.select(o, o)
  }

  caret(): Pos {
    this.flush()
    const el = this.el
    return this.pos(el.selectionDirection === 'backward' ? el.selectionStart : el.selectionEnd)
  }

  show(v: Shown): void {
    this.flush()
    const cur = this.off(v.cursor)
    // The class draws the selection as a block cursor.
    this.el.classList.toggle('vim-block', !v.visual)
    if (!v.visual) {
      // A block cursor: the character under it, selected.
      const c = this.text.charCodeAt(cur)
      const width = cur >= this.text.length || c === 10 ? 0 : c >= 0xd800 && c < 0xdc00 ? 2 : 1
      this.select(cur, cur + width)
      return
    }
    const s = v.visual
    const a = s.linewise ? this.off({ line: s.from.line, col: 0 }) : this.off(s.from)
    const b = s.linewise ? this.off({ line: s.to.line, col: Infinity }) : this.off(s.to)
    this.select(a, b, cur < b && cur <= a && a !== b ? 'backward' : 'forward')
  }

  private select(a: number, b: number, dir: 'forward' | 'backward' = 'forward'): void {
    this.shown = [a, b]
    this.el.setSelectionRange(a, b, dir)
    scrollToCaret(this.el, dir === 'backward' ? a : b)
  }
}

/** Scrolls the textarea so that offset `o` is in view. Browsers do this
 *  for typing but not always for `setSelectionRange()`. */
function scrollToCaret(el: HTMLTextAreaElement, o: number): void {
  const style = getComputedStyle(el)
  const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.4
  // Counts logical lines only. Wrapped lines make this an estimate, which
  // is enough to keep the cursor near the view.
  const line = el.value.slice(0, o).split('\n').length - 1
  const top = line * lineHeight + parseFloat(style.paddingTop || '0')
  if (top < el.scrollTop) el.scrollTop = top
  else if (top + lineHeight > el.scrollTop + el.clientHeight) el.scrollTop = top + lineHeight - el.clientHeight
}

/** Svelte action: Vim keys on a textarea while `host` is set. */
export function vimTextarea(el: HTMLTextAreaElement, host: VimHost | null) {
  let off: (() => void) | null = null

  function start(o: VimHost) {
    const buf = new AreaBuffer(el)
    const vim = new Vim(buf, o)
    const onBeforeInput = (e: InputEvent) => {
      if (e.inputType === 'historyUndo' || e.inputType === 'historyRedo') {
        e.preventDefault()
        const p = e.inputType === 'historyUndo' ? buf.undo() : buf.redo()
        if (p && vim.mode === 'insert') buf.startInsert(p)
        else if (p) vim.click(p)
        return
      }
      if (vim.mode !== 'insert') e.preventDefault()
      else buf.change(buf.caret())
    }
    // The mouse moves the cursor, and selecting text starts visual mode.
    const onPointer = () => {
      if (vim.mode === 'insert') return
      const { selectionStart: a, selectionEnd: b, selectionDirection: dir } = el
      if (buf.shown && buf.shown[0] === a && buf.shown[1] === b) return
      if (a === b) vim.click(buf.pos(a))
      else if (dir === 'backward') vim.select(buf.pos(b - 1), buf.pos(a))
      else vim.select(buf.pos(a), buf.pos(Math.max(a, b - 1)))
    }
    el.addEventListener('beforeinput', onBeforeInput)
    el.addEventListener('mouseup', onPointer)
    el.addEventListener('select', onPointer)
    const control: VimControl = {
      key: (e) => feedKey(vim, e),
      owns: (t) => t === el,
      status: () => vim.status,
    }
    o.attach(control)
    vim.click(buf.pos(el.selectionStart))
    off = () => {
      el.removeEventListener('beforeinput', onBeforeInput)
      el.removeEventListener('mouseup', onPointer)
      el.removeEventListener('select', onPointer)
      buf.flush()
      el.classList.remove('vim-block')
      o.detach(control)
    }
  }

  if (host) start(host)
  return {
    update(next: VimHost | null) {
      if (!!next === !!off) return
      off?.()
      off = null
      if (next) start(next)
    },
    destroy() {
      off?.()
      off = null
    },
  }
}
