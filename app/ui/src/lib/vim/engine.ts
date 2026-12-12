// Vim key bindings for the composer body, shared by the rich-text and
// plain-text editors. The engine works only with lines and columns. An
// adapter (pm.ts for ProseMirror, textarea.ts) maps them onto the editor and
// draws the cursor. The module imports nothing but types, so the tests run
// on Node directly.
//
// Chinese words are the segments Intl.Segmenter produces for a run of Han
// characters, as in jieba.vim. y and d write the system clipboard and p
// reads it, as with unnamedplus. j and k without a count move by screen
// lines, like gj and gk.

export type Mode = 'normal' | 'insert' | 'visual' | 'vline'

export interface Pos {
  line: number
  col: number
}

/** Range of text in the buffer. A charwise span runs from `from` up to but
 *  not including `to`. A linewise span covers lines `from.line` through
 *  `to.line`. */
export interface Span {
  from: Pos
  to: Pos
  linewise: boolean
}

/** Register contents saved by y and d. `rich` belongs to the adapter, for
 *  example a ProseMirror slice including its formatting. */
export interface Register {
  text: string
  linewise: boolean
  rich?: unknown
}

export interface Shown {
  mode: Mode
  cursor: Pos
  visual: Span | null
}

export interface Buffer {
  lineCount(): number
  /** Returns line `n` without its line break. An image counts as one
   *  U+FFFC. */
  line(n: number): string
  /** Makes the next change start a new undo step. */
  mark(): void
  yank(s: Span): Register
  remove(s: Span): void
  /** Inserts `r`. Charwise text goes in at `at`. Linewise text goes in as
   *  lines before line `at.line`, where `lineCount()` means after the last
   *  line. */
  put(at: Pos, r: Register): void
  /** Inserts plain text at `at`. A `\n` breaks the line. */
  insertText(at: Pos, text: string): void
  /** Replaces the text of `s` with the result of `f`, keeping the
   *  formatting. */
  mapText(s: Span, f: (text: string) => string): void
  /** Inserts an empty line before line `n`. `lineCount()` means after the
   *  last line. */
  openLine(n: number): void
  /** Undoes one change. Returns where the change was, or `null` if there was
   *  none. */
  undo(): Pos | null
  /** Redoes one change. Returns where the change was, or `null` if there was
   *  none. */
  redo(): Pos | null
  /** Lets the user type at `at`. */
  startInsert(at: Pos): void
  /** Returns the position where the user is typing. */
  caret(): Pos
  show(v: Shown): void
  /** Returns where `p` is drawn, for j and k by screen lines. The result is
   *  only compared with other positions in the same line. */
  coords?(p: Pos): { left: number; top: number } | null
}

export interface Status {
  mode: Mode
  /** Keys of a command still being typed, such as `2d` or `ci`. */
  keys: string
  /** Text of the `:` command line while it is open. */
  cmdline: string | null
}

export interface Hooks {
  onchange?(status: Status): void
  /** Handles a write or quit command. `command` is `w` (:w), `x` (:x, :wq,
   *  ZZ), `q` (:q) or `q!` (:q!, ZQ). */
  ex?(command: string): void
  /** System clipboard. y and d write to it and p reads from it. */
  clipboard?: { write(text: string): void; read(): Promise<string | null> }
  /** Reports that a command could not be carried out. */
  message?(m: Notice): void
}

/** Reason a command did nothing. `command` holds the unknown `:` command. */
export type Notice = { kind: 'no-undo' } | { kind: 'no-redo' } | { kind: 'unknown-command'; command: string }

/** Character that stands for an image, or for any other non-text content
 *  that takes up a column. */
export const OBJECT = '￼'

// --- Characters ---

function isHigh(c: number): boolean {
  return c >= 0xd800 && c < 0xdc00
}

function isLow(c: number): boolean {
  return c >= 0xdc00 && c < 0xe000
}

/** Returns the column after the character at `i`. */
function next(s: string, i: number): number {
  return i + (isHigh(s.charCodeAt(i)) && isLow(s.charCodeAt(i + 1)) ? 2 : 1)
}

/** Returns the column of the character before `i`. */
function prev(s: string, i: number): number {
  if (i <= 0) return 0
  return i >= 2 && isLow(s.charCodeAt(i - 1)) && isHigh(s.charCodeAt(i - 2)) ? i - 2 : i - 1
}

/** Returns the column of the last character, or 0 for an empty line. */
function lastCol(s: string): number {
  return s.length ? prev(s, s.length) : 0
}

/** Returns the column `^` moves to. This is the first non-blank character,
 *  or the last character of a blank line. */
function firstNonBlank(s: string): number {
  const m = /\S/u.exec(s)
  return m ? m.index : lastCol(s)
}

function indent(s: string): number {
  return /^\s*/u.exec(s)![0].length
}

function charAt(s: string, i: number): string {
  return i < s.length ? s.slice(i, next(s, i)) : ''
}

const WIDE = /[\p{sc=Han}\p{sc=Hiragana}\p{sc=Katakana}\p{sc=Hangul}　-〿＀-￯]/u
const CJK = /[\p{sc=Han}\p{sc=Hiragana}\p{sc=Katakana}\p{sc=Hangul}]/u
const WORD = /[\p{L}\p{N}\p{M}_]/u
const BLANK = /\s/u

/** Returns the character class of `ch`. The classes are 0 for blank, 1 for
 *  punctuation, 2 for a letter or digit, 3 for CJK and 4 for an image. */
function kind(ch: string, big: boolean): number {
  if (BLANK.test(ch)) return 0
  if (big) return 1
  if (ch === OBJECT) return 4
  if (CJK.test(ch)) return 3
  if (WORD.test(ch)) return 2
  return 1
}

// --- Word tokens ---

interface Token {
  start: number
  end: number
  blank: boolean
}

let segmenter: Intl.Segmenter | null | undefined

function segment(text: string): string[] {
  if (segmenter === undefined) {
    segmenter = typeof Intl !== 'undefined' && 'Segmenter' in Intl ? new Intl.Segmenter('zh', { granularity: 'word' }) : null
  }
  if (!segmenter) return [...text]
  return [...segmenter.segment(text)].map((s) => s.segment)
}

const tokenCache = new Map<string, Token[]>()

/** Splits a line into words, or into WORDs when `big` is set. Each run of
 *  blanks between them is a token of its own. */
function tokens(s: string, big: boolean): Token[] {
  const key = (big ? 'W' : 'w') + s
  const cached = tokenCache.get(key)
  if (cached) return cached
  const out: Token[] = []
  let i = 0
  while (i < s.length) {
    let j = next(s, i)
    const k = kind(s.slice(i, j), big)
    if (k !== 4) {
      while (j < s.length) {
        const n = next(s, j)
        if (kind(s.slice(j, n), big) !== k) break
        j = n
      }
    }
    if (k === 3) {
      let at = i
      for (const w of segment(s.slice(i, j))) {
        out.push({ start: at, end: at + w.length, blank: false })
        at += w.length
      }
    } else {
      out.push({ start: i, end: j, blank: k === 0 })
    }
    i = j
  }
  if (tokenCache.size > 4000) tokenCache.clear()
  tokenCache.set(key, out)
  return out
}

// --- Punctuation and brackets ---

/** Characters that f, i( and similar commands also match for an ASCII key.
 *  These are the full-width forms used in written Chinese. */
const SAME: Record<string, string> = {
  ',': ',，、',
  '.': '.。',
  ';': ';；',
  ':': ':：',
  '?': '?？',
  '!': '!！',
  '(': '(（',
  ')': ')）',
  '[': '[【「',
  ']': ']】」',
  '<': '<《',
  '>': '>》',
  '"': '"“”',
  "'": "'‘’",
}

const BRACKETS: Record<string, [string, string][]> = {
  '(': [['(', ')'], ['（', '）']],
  '[': [['[', ']'], ['【', '】'], ['「', '」']],
  '{': [['{', '}']],
  '<': [['<', '>'], ['《', '》']],
}
const BRACKET_KEY: Record<string, string> = { '(': '(', ')': '(', b: '(', '[': '[', ']': '[', '{': '{', '}': '{', B: '{', '<': '<', '>': '<' }
const CURLY: Record<string, [string, string]> = { '"': ['“', '”'], "'": ['‘', '’'] }

function cmp(a: Pos, b: Pos): number {
  return a.line - b.line || a.col - b.col
}

function order(a: Pos, b: Pos): [Pos, Pos] {
  return cmp(a, b) <= 0 ? [a, b] : [b, a]
}

/** Returns the position where `text` ends when inserted at `at`. */
function endOf(at: Pos, text: string): Pos {
  const parts = text.split('\n')
  if (parts.length === 1) return { line: at.line, col: at.col + text.length }
  return { line: at.line + parts.length - 1, col: parts[parts.length - 1].length }
}

function toggleCase(s: string): string {
  let out = ''
  for (const c of s) {
    const up = c.toUpperCase()
    out += c === up ? c.toLowerCase() : up
  }
  return out
}

// --- Key parsing ---

type Kind = 'exclusive' | 'inclusive' | 'linewise'

interface Motion {
  key: string
  arg?: string
}

interface Target {
  pos: Pos
  kind: Kind
}

const MOTIONS = new Set([
  'h', 'j', 'k', 'l', 'w', 'W', 'b', 'B', 'e', 'E', '0', '^', '$', 'G', '{', '}', '%', ';', ',', '+', '-', '_', '|',
  ' ', 'Enter', 'Backspace', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End',
])
const G_MOTIONS = new Set(['g', 'j', 'k', 'e', 'E', '_', '0', '$'])
const OBJECTS = new Set(['w', 'W', 'p', '"', "'", '`', '(', ')', 'b', '[', ']', '{', '}', 'B', '<', '>'])
/** Ctrl keys that Vim handles. All others, such as Mod+S on Windows, pass
 *  through to the app. */
const CTRL = new Set(['Ctrl+r', 'Ctrl+['])
const NAMED = new Set(['Escape', 'Enter', 'Backspace', 'Delete', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'])

/** Returns whether `key` types a character. */
function isChar(key: string): boolean {
  return key.length === 1 || (key.length === 2 && isHigh(key.charCodeAt(0)))
}

type Read<T> = T | 'more' | null

function readCount(k: string[], i: number): { n: number | null; i: number } {
  let s = ''
  while (i < k.length && /^[0-9]$/.test(k[i]) && (s || k[i] !== '0')) s += k[i++]
  return { n: s ? Number(s) : null, i }
}

function readMotion(k: string[], i: number): Read<Motion & { n: number }> {
  const a = k[i]
  if (a === undefined) return 'more'
  if (MOTIONS.has(a)) return { key: a, n: 1 }
  if (a === 'f' || a === 't' || a === 'F' || a === 'T') {
    const c = k[i + 1]
    if (c === undefined) return 'more'
    return isChar(c) ? { key: a, arg: c, n: 2 } : null
  }
  if (a === 'g') {
    const b = k[i + 1]
    if (b === undefined) return 'more'
    return G_MOTIONS.has(b) ? { key: `g${b}`, n: 2 } : null
  }
  return null
}

function readObject(k: string[], i: number): Read<{ key: string; n: number }> {
  const a = k[i]
  if (a !== 'i' && a !== 'a') return null
  const b = k[i + 1]
  if (b === undefined) return 'more'
  return OBJECTS.has(b) ? { key: a + b, n: 2 } : null
}

interface Change {
  /** Keys of the command after the count. */
  keys: string[]
  count: number | null
  /** Text typed after the command, for commands that enter insert mode. */
  text: string | null
}

interface Session {
  start: Pos
  before: string
  lines: number
  count: number
  /** Set for o and O, which repeat the line and not just the text. */
  lineRepeat: boolean
  record: boolean
}

export class Vim {
  mode: Mode = 'normal'
  /** Text of the `:` command line while it is open. */
  cmdline: string | null = null
  private cur: Pos = { line: 0, col: 0 }
  private anchor: Pos = { line: 0, col: 0 }
  /** Column that j and k keep to, or Infinity after `$`. */
  private want = 0
  /** Same as `want` in pixels, while moving by screen lines. */
  private wantX: number | null = null
  private keys: string[] = []
  private reg: Register | null = null
  private lastFind: { key: string; ch: string } | null = null
  private last: Change | null = null
  /** Text to insert while `.` repeats a change that included typing. */
  private replaying: string | null = null
  private session: Session | null = null
  private busy: Promise<void> = Promise.resolve()
  private buf: Buffer
  private hooks: Hooks

  constructor(buf: Buffer, hooks: Hooks = {}) {
    this.buf = buf
    this.hooks = hooks
  }

  get status(): Status {
    return { mode: this.mode, keys: this.keys.map((k) => (k.length > 1 ? `<${k}>` : k)).join(''), cmdline: this.cmdline }
  }

  get cursor(): Pos {
    return { ...this.cur }
  }

  /** Returns a promise that settles once p has read the clipboard and
   *  pasted its contents. */
  idle(): Promise<void> {
    return this.busy
  }

  /** Handles a key given as `KeyboardEvent.key` or as `Ctrl+r`. Returns
   *  whether Vim consumed the key. */
  feed(key: string): boolean {
    if (this.mode === 'insert') {
      if (key !== 'Escape' && key !== 'Ctrl+[') return false
      this.leaveInsert()
      return true
    }
    if (this.cmdline != null) {
      if (key.startsWith('Ctrl+') && key !== 'Ctrl+[') return false
      this.cmdKey(key)
      return true
    }
    if (key.startsWith('Ctrl+') ? !CTRL.has(key) : !isChar(key) && !NAMED.has(key)) return false
    if (key === 'Ctrl+[') key = 'Escape'
    this.keys.push(key)
    const done = this.mode === 'normal' ? this.normal(this.keys) : this.visual(this.keys)
    if (done) this.keys = []
    this.render()
    return true
  }

  /** Switches to normal mode from any mode, as Escape does. */
  escape(): void {
    this.keys = []
    this.cmdline = null
    if (this.mode === 'insert') this.leaveInsert()
    else {
      this.mode = 'normal'
      this.render()
    }
  }

  /** Moves the cursor to `p`, where the user clicked with the mouse. */
  click(p: Pos): void {
    if (this.mode === 'insert') return
    this.keys = []
    this.mode = 'normal'
    this.setCur(p)
    this.render()
  }

  /** Enters visual mode over text the user selected with the mouse. */
  select(anchor: Pos, head: Pos): void {
    if (this.mode === 'insert') return
    this.keys = []
    this.mode = 'visual'
    this.anchor = this.clamp(anchor)
    this.setCur(head)
    this.render()
  }

  /** Redraws the cursor and selection after the text changed underneath. */
  refresh(): void {
    if (this.mode !== 'insert') this.render()
  }

  // --- Normal mode ---

  /** Runs `k` if it is a complete command. Returns true if it ran or if `k`
   *  is not a command at all, and false if more keys are needed. */
  private normal(k: string[]): boolean {
    const c1 = readCount(k, 0)
    let i = c1.i
    const a = k[i]
    if (a === undefined) return false
    const count = c1.n
    const n = count ?? 1
    const record = () => {
      if (this.replaying == null) this.last = { keys: k.slice(c1.i), count, text: null }
    }

    // An operator and the motion or text object it applies to.
    let op: string | null = null
    if (a === 'd' || a === 'c' || a === 'y') op = a
    else if (a === 'g' && (k[i + 1] === 'u' || k[i + 1] === 'U' || k[i + 1] === '~')) op = `g${k[i + 1]}`
    if (op) {
      i += op.length
      const c2 = readCount(k, i)
      i = c2.i
      if (i >= k.length) return false
      const total = count == null && c2.n == null ? null : (count ?? 1) * (c2.n ?? 1)
      const tail = op[op.length - 1]
      let span: Span | null = null
      if (k[i] === tail || (op.length === 2 && k[i] === 'g' && k[i + 1] === tail)) {
        // dd, cc, yy, guu and gUgU work on whole lines.
        const last = this.buf.lineCount() - 1
        span = { from: { line: this.cur.line, col: 0 }, to: { line: Math.min(last, this.cur.line + (total ?? 1) - 1), col: 0 }, linewise: true }
      } else if (op.length === 2 && k[i] === 'g' && k[i + 1] === undefined) {
        return false
      } else {
        const obj = readObject(k, i)
        if (obj === 'more') return false
        if (obj) span = this.object(obj.key, total ?? 1)
        else {
          const m = readMotion(k, i)
          if (m === 'more') return false
          if (!m) return true
          span = this.motionSpan(m, total, op)
        }
      }
      if (!span) return true
      if (op !== 'y') record()
      this.operate(op, span)
      return true
    }

    const line = this.buf.line(this.cur.line)
    switch (a) {
      case 'Escape':
        return true
      case 'x':
      case 'Delete':
      case 'X': {
        const back = a === 'X'
        let c = this.cur.col
        if (back ? c === 0 : !line.length) return true
        for (let j = 0; j < n && (back ? c > 0 : c < line.length); j++) c = back ? prev(line, c) : next(line, c)
        record()
        const [f, t] = back ? [c, this.cur.col] : [this.cur.col, c]
        this.operate('d', { from: { line: this.cur.line, col: f }, to: { line: this.cur.line, col: t }, linewise: false })
        return true
      }
      case 'D':
      case 'C':
      case 'Y': {
        const span = this.motionSpan({ key: '$' }, count, a === 'Y' ? 'y' : 'd')
        if (!span) return true
        if (a !== 'Y') record()
        this.operate(a === 'D' ? 'd' : a === 'C' ? 'c' : 'y', span)
        return true
      }
      case 'r': {
        const ch = k[i + 1]
        if (ch === undefined) return false
        if (!isChar(ch) && ch !== 'Enter') return true
        let c = this.cur.col
        for (let j = 0; j < n; j++) {
          if (c >= line.length) return true
          c = next(line, c)
        }
        record()
        this.buf.mark()
        const span: Span = { from: this.cur, to: { line: this.cur.line, col: c }, linewise: false }
        if (ch === 'Enter') {
          this.buf.remove(span)
          this.buf.insertText(this.cur, '\n')
          this.setCur({ line: this.cur.line + 1, col: 0 })
        } else {
          this.buf.mapText(span, (s) => [...s].map(() => ch).join(''))
          this.setCur({ line: this.cur.line, col: prev(this.buf.line(this.cur.line), c) })
        }
        return true
      }
      case '~': {
        if (!line.length) return true
        let c = this.cur.col
        for (let j = 0; j < n && c < line.length; j++) c = next(line, c)
        record()
        this.buf.mark()
        this.buf.mapText({ from: this.cur, to: { line: this.cur.line, col: c }, linewise: false }, toggleCase)
        this.setCur({ line: this.cur.line, col: c })
        return true
      }
      case 'J':
        record()
        this.join(this.cur.line, Math.max(2, n), true)
        return true
      case 'p':
      case 'P': {
        record()
        const before = a === 'P'
        const { line: l, col } = this.cur
        this.busy = this.read().then((r) => {
          if (!r) return
          this.buf.mark()
          if (r.linewise) this.putAt(r, n, { line: before ? l : l + 1, col: 0 }, true)
          else this.putAt(r, n, { line: l, col: before || !line.length ? col : next(line, col) }, false)
          this.render()
        })
        return true
      }
      case 'u':
      case 'Ctrl+r':
        for (let j = 0; j < n; j++) {
          const p = a === 'u' ? this.buf.undo() : this.buf.redo()
          if (!p) {
            if (j === 0) this.hooks.message?.({ kind: a === 'u' ? 'no-undo' : 'no-redo' })
            break
          }
          this.setCur(p)
        }
        return true
      case '.':
        this.repeat(count)
        return true
      case 'i':
      case 'a':
      case 'I':
      case 'A': {
        record()
        const col =
          a === 'i' ? this.cur.col : a === 'a' ? (line.length ? next(line, this.cur.col) : 0) : a === 'I' ? indent(line) : line.length
        this.buf.mark()
        this.insert({ line: this.cur.line, col }, n, false)
        return true
      }
      case 'o':
      case 'O': {
        record()
        this.buf.mark()
        const at = a === 'o' ? this.cur.line + 1 : this.cur.line
        this.buf.openLine(at)
        this.insert({ line: at, col: 0 }, n, true)
        return true
      }
      case 'v':
      case 'V':
        this.mode = a === 'v' ? 'visual' : 'vline'
        this.anchor = { ...this.cur }
        return true
      case ':':
        this.cmdline = ''
        return true
      case 'Z': {
        const b = k[i + 1]
        if (b === undefined) return false
        if (b === 'Z') this.hooks.ex?.('x')
        else if (b === 'Q') this.hooks.ex?.('q!')
        return true
      }
      case 'g': {
        const b = k[i + 1]
        if (b === undefined) return false
        if (b === 'J') {
          record()
          this.join(this.cur.line, Math.max(2, n), false)
          return true
        }
        break
      }
    }
    const m = readMotion(k, i)
    if (m === 'more') return false
    if (m) this.move(m, count)
    return true
  }

  // --- Visual mode ---

  private visual(k: string[]): boolean {
    const c1 = readCount(k, 0)
    const i = c1.i
    const a = k[i]
    if (a === undefined) return false
    const n = c1.n ?? 1
    const lines = (): Span => {
      const [f, t] = order(this.anchor, this.cur)
      return { from: f, to: t, linewise: true }
    }
    const done = () => {
      this.mode = 'normal'
      return true
    }
    switch (a) {
      case 'Escape':
        return done()
      case 'v':
      case 'V':
        if ((a === 'v') === (this.mode === 'visual')) return done()
        this.mode = a === 'v' ? 'visual' : 'vline'
        return true
      case 'o': {
        const c = this.cur
        this.cur = this.anchor
        this.anchor = c
        return true
      }
      case 'd':
      case 'x':
      case 'Delete':
      case 'c':
      case 's':
      case 'y': {
        const s = this.selection()
        this.mode = 'normal'
        this.operate(a === 'c' || a === 's' ? 'c' : a === 'y' ? 'y' : 'd', s)
        return true
      }
      case 'D':
      case 'X':
      case 'C':
      case 'S':
      case 'R':
      case 'Y': {
        const s = lines()
        this.mode = 'normal'
        this.operate(a === 'Y' ? 'y' : a === 'D' || a === 'X' ? 'd' : 'c', s)
        return true
      }
      case '~':
      case 'u':
      case 'U': {
        const s = this.selection()
        this.mode = 'normal'
        this.operate(a === '~' ? 'g~' : a === 'u' ? 'gu' : 'gU', s)
        return true
      }
      case 'J': {
        const s = lines()
        this.mode = 'normal'
        this.join(s.from.line, Math.max(2, s.to.line - s.from.line + 1), true)
        return true
      }
      case 'p':
      case 'P': {
        // Replace the selection with the register. p then stores the
        // replaced text in the register, while P keeps the register as is.
        const s = this.selection()
        this.mode = 'normal'
        this.busy = this.read().then((r) => {
          if (!r) return
          const gone = this.buf.yank(s)
          this.buf.mark()
          this.buf.remove(s)
          if (s.linewise || r.linewise) {
            const line = s.linewise ? s.from.line : s.from.line + 1
            this.putAt(r, n, { line: Math.min(line, this.buf.lineCount()), col: 0 }, true)
          } else this.putAt(r, n, s.from, false)
          if (a === 'p') this.store(gone)
          this.render()
        })
        return true
      }
      case 'r': {
        const ch = k[i + 1]
        if (ch === undefined) return false
        if (!isChar(ch)) return done()
        const s = this.selection()
        this.mode = 'normal'
        this.buf.mark()
        this.buf.mapText(this.charwise(s), (t) => t.replace(/[^\n]/gu, ch))
        this.setCur(s.from)
        return true
      }
      case 'g':
        if (k[i + 1] === undefined) return false
        if (k[i + 1] === 'J') {
          const s = lines()
          this.mode = 'normal'
          this.join(s.from.line, Math.max(2, s.to.line - s.from.line + 1), false)
          return true
        }
        if (k[i + 1] === 'u' || k[i + 1] === 'U' || k[i + 1] === '~') {
          const s = this.selection()
          this.mode = 'normal'
          this.operate(`g${k[i + 1]}`, s)
          return true
        }
        break
      case ':':
        // The command line is for :w and :q, so a :'<,'> range has no use.
        this.mode = 'normal'
        this.cmdline = ''
        return true
    }
    const obj = readObject(k, i)
    if (obj === 'more') return false
    if (obj) {
      const s = this.object(obj.key, n)
      if (!s) return true
      if (s.linewise) {
        if (this.mode === 'visual') this.mode = 'vline'
        this.anchor = { line: Math.min(s.from.line, this.anchor.line, this.cur.line), col: 0 }
        this.setCur({ line: s.to.line, col: 0 })
      } else {
        const fresh = cmp(this.anchor, this.cur) === 0
        const [f] = order(this.anchor, this.cur)
        this.anchor = fresh || cmp(s.from, f) < 0 ? s.from : f
        this.setCur(this.before(s.to))
      }
      return true
    }
    const m = readMotion(k, i)
    if (m === 'more') return false
    if (m) this.move(m, c1.n)
    return true
  }

  /** Returns the span selected in visual mode. */
  private selection(): Span {
    const [a, b] = order(this.anchor, this.cur)
    if (this.mode === 'vline') return { from: { line: a.line, col: 0 }, to: { line: b.line, col: 0 }, linewise: true }
    const text = this.buf.line(b.line)
    let to: Pos
    if (b.col < text.length) to = { line: b.line, col: next(text, b.col) }
    else if (b.line + 1 < this.buf.lineCount()) to = { line: b.line + 1, col: 0 }
    else to = { line: b.line, col: text.length }
    return { from: a, to, linewise: false }
  }

  // --- Editing ---

  private operate(op: string, s: Span) {
    const lines = this.buf.lineCount()
    const empty = !s.linewise && cmp(s.from, s.to) >= 0
    switch (op) {
      case 'y': {
        if (empty) return
        this.store(this.buf.yank(s))
        if (s.linewise) this.setCur({ line: s.from.line, col: this.cur.line === s.from.line ? this.cur.col : firstNonBlank(this.buf.line(s.from.line)) })
        else this.setCur(s.from)
        return
      }
      case 'd': {
        if (empty) return
        this.store(this.buf.yank(s))
        this.buf.mark()
        this.buf.remove(s)
        if (s.linewise) {
          const line = Math.min(s.from.line, this.buf.lineCount() - 1)
          this.setCur({ line, col: firstNonBlank(this.buf.line(line)) })
        } else this.setCur(s.from)
        this.want = this.cur.col
        return
      }
      case 'c': {
        if (!empty) this.store(this.buf.yank(s))
        this.buf.mark()
        if (s.linewise) {
          const last = Math.min(s.to.line, lines - 1)
          this.buf.remove({ from: { line: s.from.line, col: 0 }, to: { line: last, col: this.buf.line(last).length }, linewise: false })
          this.insert({ line: s.from.line, col: 0 }, 1, false)
        } else {
          if (!empty) this.buf.remove(s)
          this.insert(s.from, 1, false)
        }
        return
      }
      default: {
        const f = op === 'gu' ? (t: string) => t.toLowerCase() : op === 'gU' ? (t: string) => t.toUpperCase() : toggleCase
        this.buf.mark()
        this.buf.mapText(this.charwise(s), f)
        this.setCur(s.linewise ? { line: s.from.line, col: this.cur.line === s.from.line ? this.cur.col : 0 } : s.from)
      }
    }
  }

  /** Converts a linewise span to a charwise span over the text of its
   *  lines. */
  private charwise(s: Span): Span {
    if (!s.linewise) return s
    const last = Math.min(s.to.line, this.buf.lineCount() - 1)
    return { from: { line: s.from.line, col: 0 }, to: { line: last, col: this.buf.line(last).length }, linewise: false }
  }

  private store(r: Register) {
    this.reg = r
    this.hooks.clipboard?.write(clipText(r))
  }

  private join(line: number, count: number, spaces: boolean) {
    if (line + 1 >= this.buf.lineCount()) return
    this.buf.mark()
    let col = 0
    for (let j = 1; j < count && line + 1 < this.buf.lineCount(); j++) {
      const a = this.buf.line(line)
      const b = this.buf.line(line + 1)
      const lead = spaces ? indent(b) : 0
      const rest = b.slice(lead)
      this.buf.remove({ from: { line, col: a.length }, to: { line: line + 1, col: lead }, linewise: false })
      col = a.length
      if (spaces) {
        const before = a ? a.slice(prev(a, a.length)) : ''
        const after = charAt(rest, 0)
        // Add no space if there already is one, at an empty line, before
        // `)`, or next to Chinese text.
        const bare = !a || !rest || BLANK.test(before) || after === ')' || WIDE.test(before) || WIDE.test(after)
        if (!bare) this.buf.insertText({ line, col: a.length }, ' ')
        else if (col > 0 && !rest) col = prev(a, a.length)
      }
    }
    this.setCur({ line, col })
  }

  /** Returns the register for p to paste. This is the system clipboard,
   *  unless the clipboard still holds what the engine wrote to it. In that
   *  case it is the register itself, which also keeps the formatting. */
  private read(): Promise<Register | null> {
    const clip = this.hooks.clipboard
    const reg = this.reg
    if (!clip) return Promise.resolve(reg)
    return clip.read().then(
      (raw) => {
        const t = raw?.replace(/\r\n?/g, '\n')
        if (!t) return reg
        if (reg && t === clipText(reg)) return reg
        return t.endsWith('\n') ? { text: t.slice(0, -1), linewise: true } : { text: t, linewise: false }
      },
      () => reg,
    )
  }

  /** Pastes `r` `count` times. When `linewise` is set, the text goes in as
   *  lines before line `at.line`. Otherwise it goes in at `at`. */
  private putAt(r: Register, count: number, at: Pos, linewise: boolean) {
    if (linewise) {
      const reg = r.linewise ? r : { text: r.text, linewise: true }
      for (let j = 0; j < count; j++) this.buf.put({ line: at.line, col: 0 }, reg)
      const line = Math.min(at.line, this.buf.lineCount() - 1)
      this.setCur({ line, col: firstNonBlank(this.buf.line(line)) })
      return
    }
    for (let j = 0; j < count; j++) this.buf.put(at, r)
    if (r.text.includes('\n')) this.setCur(at)
    else this.setCur({ line: at.line, col: prev(this.buf.line(at.line), at.col + r.text.length * count) })
  }

  private repeat(count: number | null) {
    const last = this.last
    if (!last) return
    const keys = [...(count != null ? String(count).split('') : last.count != null ? String(last.count).split('') : []), ...last.keys]
    this.replaying = last.text ?? ''
    try {
      this.normal(keys)
    } finally {
      this.replaying = null
    }
    if (count != null) this.last = { ...last, count }
  }

  /** Enters insert mode at `at`. When `.` is repeating a change, inserts
   *  the recorded text instead. */
  private insert(at: Pos, count: number, lineRepeat: boolean) {
    if (this.replaying != null) {
      const once = this.replaying
      const text = once + (lineRepeat ? `\n${once}` : once).repeat(Math.max(0, count - 1))
      if (text) this.buf.insertText(at, text)
      const end = endOf(at, text)
      this.setCur({ line: end.line, col: end.col > 0 ? prev(this.buf.line(end.line), end.col) : 0 })
      return
    }
    this.session = { start: at, before: this.buf.line(at.line), lines: this.buf.lineCount(), count, lineRepeat, record: true }
    this.mode = 'insert'
    this.wantX = null
    this.buf.startInsert(at)
  }

  private leaveInsert() {
    const s = this.session
    this.session = null
    let q = this.buf.caret()
    const typed = s ? this.typed(s, q) : null
    if (s && typed && s.count > 1) {
      const extra = (s.lineRepeat ? `\n${typed}` : typed).repeat(s.count - 1)
      this.buf.insertText(q, extra)
      q = endOf(q, extra)
    }
    if (s?.record && this.last && this.last.text == null) this.last.text = typed ?? ''
    this.mode = 'normal'
    const text = this.buf.line(Math.min(q.line, this.buf.lineCount() - 1))
    this.setCur({ line: q.line, col: q.col > 0 ? prev(text, Math.min(q.col, text.length)) : 0 })
    this.render()
  }

  /** Returns the text typed in an insert session that started at `s.start`
   *  and ended at `q`, or `null` when it cannot be determined. */
  private typed(s: Session, q: Pos): string | null {
    if (q.line === s.start.line && this.buf.lineCount() === s.lines) {
      const now = this.buf.line(q.line)
      const added = now.length - s.before.length
      if (added >= 0 && q.col - s.start.col === added && now.slice(0, s.start.col) === s.before.slice(0, s.start.col)) {
        return now.slice(s.start.col, q.col)
      }
      return null
    }
    if (q.line > s.start.line) {
      const parts = [this.buf.line(s.start.line).slice(s.start.col)]
      for (let l = s.start.line + 1; l < q.line; l++) parts.push(this.buf.line(l))
      parts.push(this.buf.line(q.line).slice(0, q.col))
      return parts.join('\n')
    }
    return null
  }

  // --- Command line ---

  private cmdKey(key: string) {
    if (key === 'Escape' || key === 'Ctrl+[') this.cmdline = null
    else if (key === 'Enter') {
      const c = (this.cmdline ?? '').trim()
      this.cmdline = null
      this.ex(c)
    } else if (key === 'Backspace') this.cmdline = this.cmdline ? this.cmdline.slice(0, -1) : null
    else if (isChar(key)) this.cmdline += key
    this.render()
  }

  private ex(c: string) {
    if (!c) return
    if (/^\d+$/.test(c)) {
      const line = Math.min(Math.max(0, Number(c) - 1), this.buf.lineCount() - 1)
      this.setCur({ line, col: firstNonBlank(this.buf.line(line)) })
      return
    }
    const name = c.replace(/\s+/g, '')
    const known: Record<string, string> = {
      w: 'w', 'w!': 'w', up: 'w', update: 'w',
      q: 'q', qa: 'q', quit: 'q', qall: 'q',
      wq: 'x', 'wq!': 'x', x: 'x', 'x!': 'x', xit: 'x', exit: 'x', wqa: 'x', xa: 'x',
      'q!': 'q!', 'qa!': 'q!', 'quit!': 'q!',
    }
    const cmd = known[name]
    if (cmd) this.hooks.ex?.(cmd)
    else this.hooks.message?.({ kind: 'unknown-command', command: c })
  }

  // --- Motions ---

  private move(m: Motion, count: number | null) {
    const t = this.target(m, count, null)
    if (!t) return
    const vertical = /^(j|k|gj|gk|ArrowUp|ArrowDown|gg|G|Enter|\+|-|_)$/.test(m.key)
    const screen = this.lastScreen
    this.setCur(t.pos, vertical)
    if (screen != null) this.wantX = screen
    if (m.key === '$' || m.key === 'End') this.want = Infinity
  }

  /** Pixel column kept by the last screen-line move, for the next one. */
  private lastScreen: number | null = null

  private target(m: Motion, count: number | null, op: string | null): Target | null {
    const n = count ?? 1
    const { line, col } = this.cur
    const text = this.buf.line(line)
    const lines = this.buf.lineCount()
    this.lastScreen = null
    switch (m.key) {
      case 'h':
      case 'Backspace':
      case 'ArrowLeft': {
        if (col === 0) return null
        let c = col
        for (let j = 0; j < n && c > 0; j++) c = prev(text, c)
        return { pos: { line, col: c }, kind: 'exclusive' }
      }
      case 'l':
      case ' ':
      case 'ArrowRight': {
        const end = op ? text.length : lastCol(text)
        if (col >= end) return null
        let c = col
        for (let j = 0; j < n && c < end; j++) c = next(text, c)
        return { pos: { line, col: Math.min(c, end) }, kind: 'exclusive' }
      }
      case 'j':
      case 'k':
      case 'gj':
      case 'gk':
      case 'ArrowDown':
      case 'ArrowUp': {
        const down = m.key === 'j' || m.key === 'gj' || m.key === 'ArrowDown'
        const screen = (m.key[0] === 'g' || (count == null && m.key.length === 1)) && !op && this.mode !== 'vline' && !!this.buf.coords?.(this.cur)
        if (screen) {
          let p: Pos = this.cur
          let x = this.wantX
          for (let j = 0; j < n; j++) {
            const r = this.screenMove(p, down ? 1 : -1, x)
            if (!r) break
            p = r.pos
            x = r.x
          }
          if (p === this.cur) return null
          this.lastScreen = x
          return { pos: p, kind: 'exclusive' }
        }
        const to = Math.min(lines - 1, Math.max(0, line + (down ? n : -n)))
        if (to === line) return null
        return { pos: { line: to, col: this.colFor(to) }, kind: 'linewise' }
      }
      case 'Enter':
      case '+':
      case '-':
      case '_': {
        const to = m.key === '-' ? line - n : m.key === '_' ? line + n - 1 : line + n
        if (to < 0 || to >= lines) return null
        return { pos: { line: to, col: firstNonBlank(this.buf.line(to)) }, kind: 'linewise' }
      }
      case '0':
      case 'Home':
        return { pos: { line, col: 0 }, kind: 'exclusive' }
      case 'g0':
        return { pos: { line, col: 0 }, kind: 'exclusive' }
      case '^':
        return { pos: { line, col: firstNonBlank(text) }, kind: 'exclusive' }
      case '|': {
        let c = 0
        for (let j = 1; j < n && c < lastCol(text); j++) c = next(text, c)
        return { pos: { line, col: c }, kind: 'exclusive' }
      }
      case '$':
      case 'End':
      case 'g$': {
        const to = Math.min(lines - 1, line + n - 1)
        return { pos: { line: to, col: lastCol(this.buf.line(to)) }, kind: 'inclusive' }
      }
      case 'g_': {
        const to = Math.min(lines - 1, line + n - 1)
        const t = this.buf.line(to)
        const end = t.replace(/\s+$/u, '').length
        return { pos: { line: to, col: end ? prev(t, end) : 0 }, kind: 'inclusive' }
      }
      case 'gg':
      case 'G': {
        const to = count != null ? Math.min(lines - 1, n - 1) : m.key === 'gg' ? 0 : lines - 1
        return { pos: { line: to, col: this.colFor(to) }, kind: 'linewise' }
      }
      case 'w':
      case 'W': {
        const big = m.key === 'W'
        // cw on a word changes to the end of the word, not up to the next.
        if (op === 'c' && text.length && !BLANK.test(charAt(text, col))) {
          let p = this.wordEnd(this.cur, big, true)
          for (let j = 1; j < n && p; j++) p = this.wordEnd(p, big, false) ?? p
          return p ? { pos: p, kind: 'inclusive' } : null
        }
        let p = this.cur
        for (let j = 0; j < n; j++) {
          const q = this.wordStart(p, big)
          if (!q) {
            // Past the last word, move to the end of the text.
            const last = this.buf.line(lines - 1)
            p = { line: lines - 1, col: op ? last.length : lastCol(last) }
            break
          }
          // With an operator, stop at the end of the line the last word is on.
          if (op && j === n - 1 && q.line > p.line) {
            const t = this.buf.line(p.line)
            p = { line: p.line, col: t.length }
            if (cmp(p, this.cur) <= 0) p = q
            break
          }
          p = q
        }
        if (cmp(p, this.cur) === 0) return null
        return { pos: p, kind: 'exclusive' }
      }
      case 'b':
      case 'B': {
        let p: Pos | null = this.cur
        for (let j = 0; j < n && p; j++) p = this.wordBack(p, m.key === 'B') ?? (j ? p : null)
        return p ? { pos: p, kind: 'exclusive' } : null
      }
      case 'e':
      case 'E': {
        let p: Pos | null = this.cur
        for (let j = 0; j < n && p; j++) p = this.wordEnd(p, m.key === 'E', false) ?? (j ? p : null)
        return p ? { pos: p, kind: 'inclusive' } : null
      }
      case 'ge':
      case 'gE': {
        let p: Pos | null = this.cur
        for (let j = 0; j < n && p; j++) p = this.wordEndBack(p, m.key === 'gE') ?? (j ? p : null)
        return p ? { pos: p, kind: 'inclusive' } : null
      }
      case 'f':
      case 't':
      case 'F':
      case 'T': {
        this.lastFind = { key: m.key, ch: m.arg! }
        return this.find(m.key, m.arg!, n, false)
      }
      case ';':
      case ',': {
        const f = this.lastFind
        if (!f) return null
        const key = m.key === ';' ? f.key : ({ f: 'F', F: 'f', t: 'T', T: 't' } as Record<string, string>)[f.key]
        return this.find(key, f.ch, n, true)
      }
      case '}': {
        let l = line
        for (let j = 0; j < n; j++) {
          while (l < lines - 1 && this.blank(l)) l++
          while (l < lines - 1 && !this.blank(l)) l++
        }
        if (!this.blank(l)) {
          const t = this.buf.line(l)
          return { pos: { line: l, col: op ? t.length : lastCol(t) }, kind: op ? 'exclusive' : 'inclusive' }
        }
        return { pos: { line: l, col: 0 }, kind: 'exclusive' }
      }
      case '{': {
        let l = line
        for (let j = 0; j < n; j++) {
          while (l > 0 && this.blank(l)) l--
          while (l > 0 && !this.blank(l)) l--
        }
        return { pos: { line: l, col: 0 }, kind: 'exclusive' }
      }
      case '%': {
        const p = this.matchBracket()
        return p ? { pos: p, kind: 'inclusive' } : null
      }
    }
    return null
  }

  /** Returns the span that an operator covers for motion `m`. */
  private motionSpan(m: Motion, count: number | null, op: string): Span | null {
    const t = this.target(m, count, op)
    if (!t) return null
    const [a, b0] = order(this.cur, t.pos)
    if (t.kind === 'linewise') return { from: { line: a.line, col: 0 }, to: { line: b0.line, col: 0 }, linewise: true }
    let b = b0
    if (t.kind === 'inclusive') {
      const text = this.buf.line(b.line)
      b = { line: b.line, col: b.col < text.length ? next(text, b.col) : text.length }
    } else if (b.col === 0 && b.line > a.line) {
      // An exclusive motion that ends at the start of a line ends at the end
      // of the previous line instead. If it started in the indent, it covers
      // whole lines.
      const line = b.line - 1
      if (a.col <= indent(this.buf.line(a.line))) return { from: { line: a.line, col: 0 }, to: { line, col: 0 }, linewise: true }
      b = { line, col: this.buf.line(line).length }
    }
    return { from: a, to: b, linewise: false }
  }

  private setCur(p: Pos, vertical = false) {
    this.cur = this.clamp(p)
    if (!vertical) this.want = this.cur.col
    this.wantX = null
  }

  /** Returns `p` moved to a valid cursor position. A valid position is on a
   *  character, or at column 0 of an empty line. */
  private clamp(p: Pos): Pos {
    const line = Math.min(Math.max(0, p.line), Math.max(0, this.buf.lineCount() - 1))
    const text = this.buf.line(line)
    let col = Math.min(Math.max(0, p.col), lastCol(text))
    if (col > 0 && isLow(text.charCodeAt(col))) col--
    return { line, col }
  }

  /** Returns the column that j and k land on in `line`. */
  private colFor(line: number): number {
    const text = this.buf.line(line)
    if (this.want === Infinity) return lastCol(text)
    return this.clamp({ line, col: this.want }).col
  }

  private blank(line: number): boolean {
    return !/\S/u.test(this.buf.line(line))
  }

  /** Returns the position one screen line above or below `p` that is
   *  nearest to pixel column `x0`. */
  private screenMove(p: Pos, dir: 1 | -1, x0: number | null): { pos: Pos; x: number } | null {
    const at = (line: number, col: number) => this.buf.coords!({ line, col })
    const here = at(p.line, p.col)
    if (!here) return null
    const x = x0 ?? here.left
    const text = this.buf.line(p.line)
    // Finds the column nearest to x on the screen row of `line` that
    // contains column `start`.
    const nearest = (line: number, start: number, step: 1 | -1) => {
      const t = this.buf.line(line)
      const row = at(line, start)?.top ?? 0
      let best = start
      let dist = Infinity
      for (let c = start; c >= 0 && c < Math.max(1, t.length); c = step > 0 ? next(t, c) : c > 0 ? prev(t, c) : -1) {
        const k = at(line, c)
        if (!k || Math.abs(k.top - row) > 2) break
        const d = Math.abs(k.left - x)
        if (d < dist) {
          dist = d
          best = c
        }
      }
      return { pos: { line, col: best }, x }
    }
    if (dir > 0) {
      for (let c = next(text, p.col); c < text.length; c = next(text, c)) {
        const k = at(p.line, c)
        if (k && k.top > here.top + 2) return nearest(p.line, c, 1)
      }
      if (p.line + 1 >= this.buf.lineCount()) return null
      return nearest(p.line + 1, 0, 1)
    }
    for (let c = prev(text, p.col); p.col > 0; c = prev(text, c)) {
      const k = at(p.line, c)
      if (k && k.top < here.top - 2) return nearest(p.line, c, -1)
      if (c === 0) break
    }
    if (p.line === 0) return null
    const above = this.buf.line(p.line - 1)
    return nearest(p.line - 1, lastCol(above), -1)
  }

  // --- Word motions ---

  private wordStart(p: Pos, big: boolean): Pos | null {
    const t = tokens(this.buf.line(p.line), big)
    for (const tok of t) if (!tok.blank && tok.start > p.col) return { line: p.line, col: tok.start }
    for (let l = p.line + 1; l < this.buf.lineCount(); l++) {
      const text = this.buf.line(l)
      if (!text.length) return { line: l, col: 0 }
      const tok = tokens(text, big).find((x) => !x.blank)
      if (tok) return { line: l, col: tok.start }
    }
    return null
  }

  private wordBack(p: Pos, big: boolean): Pos | null {
    const t = tokens(this.buf.line(p.line), big)
    for (let j = t.length - 1; j >= 0; j--) if (!t[j].blank && t[j].start < p.col) return { line: p.line, col: t[j].start }
    for (let l = p.line - 1; l >= 0; l--) {
      const text = this.buf.line(l)
      if (!text.length) return { line: l, col: 0 }
      const ts = tokens(text, big).filter((x) => !x.blank)
      if (ts.length) return { line: l, col: ts[ts.length - 1].start }
    }
    return null
  }

  /** Returns the next word end after `p`. With `stay`, also returns `p`
   *  itself when it is the end of a word. */
  private wordEnd(p: Pos, big: boolean, stay: boolean): Pos | null {
    const text = this.buf.line(p.line)
    for (const tok of tokens(text, big)) {
      if (tok.blank) continue
      const end = prev(text, tok.end)
      if (end > p.col || (stay && end === p.col && tok.start <= p.col)) return { line: p.line, col: end }
    }
    for (let l = p.line + 1; l < this.buf.lineCount(); l++) {
      const t = this.buf.line(l)
      const tok = tokens(t, big).find((x) => !x.blank)
      if (tok) return { line: l, col: prev(t, tok.end) }
    }
    return null
  }

  private wordEndBack(p: Pos, big: boolean): Pos | null {
    const text = this.buf.line(p.line)
    const t = tokens(text, big)
    for (let j = t.length - 1; j >= 0; j--) if (!t[j].blank && prev(text, t[j].end) < p.col && t[j].end <= p.col) return { line: p.line, col: prev(text, t[j].end) }
    for (let l = p.line - 1; l >= 0; l--) {
      const s = this.buf.line(l)
      if (!s.length) return { line: l, col: 0 }
      const ts = tokens(s, big).filter((x) => !x.blank)
      if (ts.length) return { line: l, col: prev(s, ts[ts.length - 1].end) }
    }
    return null
  }

  private find(key: string, ch: string, n: number, again: boolean): Target | null {
    const { line, col } = this.cur
    const text = this.buf.line(line)
    const want = SAME[ch] ?? ch
    const hit = (c: number) => want.includes(charAt(text, c)) && charAt(text, c) !== ''
    const forward = key === 'f' || key === 't'
    const till = key === 't' || key === 'T'
    let c = col
    // A repeated t that starts just before its character moves on to the
    // next match.
    if (again && till) c = forward ? next(text, c) : prev(text, c)
    for (let j = 0; j < n; j++) {
      do {
        if (forward ? c >= text.length : c <= 0) return null
        c = forward ? next(text, c) : prev(text, c)
      } while (!hit(c))
    }
    if (till) c = forward ? prev(text, c) : next(text, c)
    if (c === col && !again) return null
    return { pos: { line, col: c }, kind: forward ? 'inclusive' : 'exclusive' }
  }

  private matchBracket(): Pos | null {
    const text = this.buf.line(this.cur.line)
    const pairs = Object.values(BRACKETS).flat()
    for (let c = this.cur.col; c < text.length; c = next(text, c)) {
      const ch = charAt(text, c)
      const pair = pairs.find(([o, cl]) => o === ch || cl === ch)
      if (!pair) continue
      const at = { line: this.cur.line, col: c }
      if (ch === pair[0]) return this.scan(at, pair[0], pair[1], 1)
      return this.scan(at, pair[1], pair[0], -1)
    }
    return null
  }

  /** Returns the bracket that closes (or opens) the bracket at `p`. */
  private scan(p: Pos, self: string, other: string, dir: 1 | -1): Pos | null {
    let depth = 0
    let { line, col } = p
    for (;;) {
      const text = this.buf.line(line)
      const ch = charAt(text, col)
      if (ch === self) depth++
      else if (ch === other && --depth === 0) return { line, col }
      if (dir > 0) {
        col = col < text.length ? next(text, col) : text.length + 1
        if (col >= text.length) {
          if (++line >= this.buf.lineCount()) return null
          col = 0
          // Skip empty lines.
          while (!this.buf.line(line).length) if (++line >= this.buf.lineCount()) return null
        }
      } else if (col > 0) col = prev(text, col)
      else {
        do if (--line < 0) return null
        while (!this.buf.line(line).length)
        col = lastCol(this.buf.line(line))
      }
    }
  }

  /** Returns the `open` bracket of the `open`/`close` pair that encloses
   *  `p`. */
  private enclosing(p: Pos, open: string, close: string): Pos | null {
    let depth = 0
    let { line, col } = p
    let first = true
    for (;;) {
      const text = this.buf.line(line)
      if (col < text.length) {
        const ch = charAt(text, col)
        if (ch === open) {
          if (depth === 0) return { line, col }
          depth--
        } else if (ch === close && !first) depth++
      }
      first = false
      if (col > 0) col = prev(text, col)
      else {
        do if (--line < 0) return null
        while (!this.buf.line(line).length)
        col = lastCol(this.buf.line(line))
      }
    }
  }

  // --- Text objects ---

  private object(key: string, n: number): Span | null {
    const inner = key[0] === 'i'
    const what = key[1]
    if (what === 'w' || what === 'W') return this.wordObject(inner, what === 'W', n)
    if (what === 'p') return this.paragraph(inner, n)
    if (what === '"' || what === "'" || what === '`') return this.quote(inner, what)
    const bk = BRACKET_KEY[what]
    if (bk) {
      for (const [open, close] of BRACKETS[bk]) {
        const s = this.bracket(inner, open, close, n)
        if (s) return s
      }
    }
    return null
  }

  private wordObject(inner: boolean, big: boolean, n: number): Span | null {
    const { line, col } = this.cur
    const text = this.buf.line(line)
    if (!text.length) return null
    const t = tokens(text, big)
    let i = t.findIndex((x) => x.start <= col && col < x.end)
    if (i < 0) return null
    const start = t[i].start
    let end = t[i].end
    let count = n
    if (!inner) {
      if (t[i].blank) {
        // On blanks, take them and the word after them.
        if (t[i + 1]) end = t[++i].end
      } else if (t[i + 1]?.blank) end = t[++i].end
      else if (i > 0 && t[i - 1].blank && n === 1) {
        // With no blank after the word, take the blank before it instead.
        return { from: { line, col: t[i - 1].start }, to: { line, col: end }, linewise: false }
      }
    }
    while (--count > 0 && t[i + 1]) {
      i++
      end = t[i].end
      if (!inner && !t[i].blank && t[i + 1]?.blank) end = t[++i].end
    }
    return { from: { line, col: start }, to: { line, col: end }, linewise: false }
  }

  private paragraph(inner: boolean, n: number): Span | null {
    const lines = this.buf.lineCount()
    const run = (l: number) => {
      const b = this.blank(l)
      let s = l
      let e = l
      while (s > 0 && this.blank(s - 1) === b) s--
      while (e < lines - 1 && this.blank(e + 1) === b) e++
      return { s, e, b }
    }
    const first = run(this.cur.line)
    let from = first.s
    let to = first.e
    const parts = (inner ? 1 : 2) * n
    for (let j = 1; j < parts && to < lines - 1; j++) to = run(to + 1).e
    if (!inner && parts === 2 && to === first.e && !first.b && from > 0) {
      // With no blank lines after the paragraph, take the ones before it
      // instead.
      from = run(from - 1).s
    }
    return { from: { line: from, col: 0 }, to: { line: to, col: 0 }, linewise: true }
  }

  private quote(inner: boolean, q: string): Span | null {
    const { line, col } = this.cur
    const text = this.buf.line(line)
    const at: number[] = []
    for (let c = 0; c < text.length; c = next(text, c)) if (text[c] === q) at.push(c)
    let pair: [number, number] | null = null
    for (let j = 0; j + 1 < at.length; j += 2) {
      if (at[j] <= col && col <= at[j + 1]) {
        pair = [at[j], at[j + 1]]
        break
      }
    }
    if (!pair) for (let j = 0; j + 1 < at.length; j += 2) if (at[j] > col) {
      pair = [at[j], at[j + 1]]
      break
    }
    if (!pair) {
      const curly = CURLY[q]
      if (!curly) return null
      const s = this.bracket(inner, curly[0], curly[1], 1)
      return s && s.from.line === line && s.to.line === line ? s : null
    }
    const [o, c] = pair
    if (inner) return { from: { line, col: o + 1 }, to: { line, col: c }, linewise: false }
    let from = o
    let to = c + 1
    const trail = /^\s*/u.exec(text.slice(to))![0].length
    if (trail) to += trail
    else from -= /\s*$/u.exec(text.slice(0, from))![0].length
    return { from: { line, col: from }, to: { line, col: to }, linewise: false }
  }

  private bracket(inner: boolean, open: string, close: string, n: number): Span | null {
    let o = this.enclosing(this.cur, open, close)
    for (let j = 1; j < n && o; j++) o = this.enclosing(this.before(o), open, close)
    if (!o) return null
    const c = this.scan(o, open, close, 1)
    if (!c) return null
    if (!inner) {
      const t = this.buf.line(c.line)
      return { from: o, to: { line: c.line, col: next(t, c.col) }, linewise: false }
    }
    const t = this.buf.line(o.line)
    let from = { line: o.line, col: next(t, o.col) }
    if (from.col >= t.length && c.line > o.line) from = { line: o.line + 1, col: 0 }
    return { from, to: c, linewise: false }
  }

  /** Returns the position just before `p`. */
  private before(p: Pos): Pos {
    if (p.col > 0) return { line: p.line, col: prev(this.buf.line(p.line), p.col) }
    if (p.line === 0) return p
    const t = this.buf.line(p.line - 1)
    return { line: p.line - 1, col: lastCol(t) }
  }

  private render() {
    this.cur = this.clamp(this.cur)
    if (this.mode !== 'insert') {
      const visual = this.mode === 'visual' || this.mode === 'vline' ? this.selection() : null
      this.buf.show({ mode: this.mode, cursor: this.cur, visual })
    }
    this.hooks.onchange?.(this.status)
  }
}

/** Returns the text written to the system clipboard for `r`. */
function clipText(r: Register): string {
  return (r.text + (r.linewise ? '\n' : '')).replaceAll(OBJECT, '')
}
