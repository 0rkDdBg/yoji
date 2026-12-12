// Tests for the Vim engine on a buffer of plain lines. In the test text, `|`
// marks the cursor, or the caret while in insert mode.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { Vim, type Buffer, type Notice, type Pos, type Register, type Shown, type Span } from '../src/lib/vim/engine.ts'

class Lines implements Buffer {
  lines: string[]
  at: Pos = { line: 0, col: 0 }
  shown: Shown | null = null
  /** Column at which lines wrap, for j and k by screen lines. 0 means no
   *  wrapping. */
  width = 0
  private undos: { lines: string[]; at: Pos }[] = []
  private redos: { lines: string[]; at: Pos }[] = []
  private marked = false

  constructor(lines: string[]) {
    this.lines = lines
  }
  lineCount() {
    return this.lines.length
  }
  line(n: number) {
    return this.lines[n] ?? ''
  }
  mark() {
    this.marked = true
  }
  private off(p: Pos) {
    let o = 0
    for (let l = 0; l < p.line; l++) o += this.lines[l].length + 1
    return o + p.col
  }
  private get flat() {
    return this.lines.join('\n')
  }
  private set flat(s: string) {
    this.lines = s.split('\n')
  }
  private change(at: Pos) {
    if (!this.marked) return
    this.undos.push({ lines: [...this.lines], at })
    this.redos = []
    this.marked = false
  }
  yank(s: Span): Register {
    if (s.linewise) return { text: this.lines.slice(s.from.line, s.to.line + 1).join('\n'), linewise: true }
    return { text: this.flat.slice(this.off(s.from), this.off(s.to)), linewise: false }
  }
  remove(s: Span) {
    this.change(s.from)
    if (s.linewise) {
      this.lines.splice(s.from.line, s.to.line - s.from.line + 1)
      if (!this.lines.length) this.lines = ['']
    } else {
      const f = this.flat
      this.flat = f.slice(0, this.off(s.from)) + f.slice(this.off(s.to))
    }
  }
  put(at: Pos, r: Register) {
    this.change(at)
    if (r.linewise) this.lines.splice(at.line, 0, ...r.text.split('\n'))
    else this.insertText(at, r.text)
  }
  insertText(at: Pos, text: string) {
    this.change(at)
    const f = this.flat
    const o = this.off(at)
    this.flat = f.slice(0, o) + text + f.slice(o)
  }
  mapText(s: Span, fn: (t: string) => string) {
    this.change(s.from)
    const f = this.flat
    const a = this.off(s.from)
    const b = this.off(s.to)
    this.flat = f.slice(0, a) + fn(f.slice(a, b)) + f.slice(b)
  }
  openLine(n: number) {
    this.change({ line: n, col: 0 })
    this.lines.splice(n, 0, '')
  }
  undo() {
    const u = this.undos.pop()
    if (!u) return null
    this.redos.push({ lines: [...this.lines], at: u.at })
    this.lines = u.lines
    return u.at
  }
  redo() {
    const r = this.redos.pop()
    if (!r) return null
    this.undos.push({ lines: [...this.lines], at: r.at })
    this.lines = r.lines
    return r.at
  }
  startInsert(at: Pos) {
    this.at = at
  }
  caret() {
    return this.at
  }
  show(v: Shown) {
    this.shown = v
  }
  coords(p: Pos) {
    if (!this.width) return null
    return { left: (p.col % this.width) * 8, top: Math.floor(p.col / this.width) * 20 }
  }
  /** Simulates the user typing `text` in insert mode. */
  type(text: string) {
    this.change(this.at)
    if (text === '\b') {
      if (!this.at.col) return
      const f = this.flat
      const o = this.off(this.at)
      this.flat = f.slice(0, o - 1) + f.slice(o)
      this.at = { line: this.at.line, col: this.at.col - 1 }
      return
    }
    this.insertText(this.at, text)
    const parts = text.split('\n')
    this.at = parts.length > 1 ? { line: this.at.line + parts.length - 1, col: parts[parts.length - 1].length } : { line: this.at.line, col: this.at.col + text.length }
  }
}

function parse(text: string): { lines: string[]; at: Pos } {
  const lines = text.split('\n')
  for (let l = 0; l < lines.length; l++) {
    const c = lines[l].indexOf('|')
    if (c >= 0) {
      lines[l] = lines[l].slice(0, c) + lines[l].slice(c + 1)
      return { lines, at: { line: l, col: c } }
    }
  }
  return { lines, at: { line: 0, col: 0 } }
}

const NAMES: Record<string, string> = { Esc: 'Escape', CR: 'Enter', BS: 'Backspace', 'C-r': 'Ctrl+r', 'C-[': 'Ctrl+[', Del: 'Delete' }

function keys(s: string): string[] {
  const out: string[] = []
  for (let i = 0; i < s.length; ) {
    const m = /^<([^>]+)>/.exec(s.slice(i))
    if (m && NAMES[m[1]]) {
      out.push(NAMES[m[1]])
      i += m[0].length
    } else {
      const ch = String.fromCodePoint(s.codePointAt(i)!)
      out.push(ch)
      i += ch.length
    }
  }
  return out
}

interface Setup {
  b: Lines
  vim: Vim
  clip: { text: string | null }
  ex: string[]
  messages: Notice[]
}

function setup(text: string, width = 0): Setup {
  const { lines, at } = parse(text)
  const b = new Lines(lines)
  b.width = width
  const clip = { text: null as string | null }
  const ex: string[] = []
  const messages: Notice[] = []
  const vim = new Vim(b, {
    clipboard: { write: (t) => void (clip.text = t), read: () => Promise.resolve(clip.text) },
    ex: (c) => ex.push(c),
    message: (m) => messages.push(m),
  })
  vim.click(at)
  return { b, vim, clip, ex, messages }
}

async function press(s: Setup, k: string) {
  for (const key of keys(k)) {
    if (!s.vim.feed(key) && s.vim.mode === 'insert') s.b.type(key === 'Enter' ? '\n' : key === 'Backspace' ? '\b' : key)
    await s.vim.idle()
  }
}

function state(s: Setup): string {
  const at = s.vim.mode === 'insert' ? s.b.caret() : s.vim.cursor
  return s.b.lines.map((l, i) => (i === at.line ? l.slice(0, at.col) + '|' + l.slice(at.col) : l)).join('\n')
}

async function check(before: string, k: string, after: string) {
  const s = setup(before)
  await press(s, k)
  assert.equal(state(s), after, `${JSON.stringify(before)} ${k}`)
  return s
}

test('moves by characters, lines and words', async () => {
  await check('a|bc', 'l', 'ab|c')
  await check('ab|c', 'll', 'ab|c')
  await check('abc|', '0', '|abc')
  await check('  a|bc', '^', '  |abc')
  await check('|abc def', '$', 'abc de|f')
  await check('|abc\nx\nlonger', 'jj', 'abc\nx\n|longer')
  await check('ab|c\nx\nlonger', 'jj', 'abc\nx\nlo|nger')
  await check('ab|c\nx\nlonger', '$jj', 'abc\nx\nlonge|r')
  await check('|foo bar.baz  qux', 'w', 'foo |bar.baz  qux')
  await check('|foo bar.baz  qux', 'ww', 'foo bar|.baz  qux')
  await check('|foo bar.baz  qux', '3w', 'foo bar.|baz  qux')
  await check('|foo bar.baz  qux', 'W', 'foo |bar.baz  qux')
  await check('|foo bar.baz  qux', 'WW', 'foo bar.baz  |qux')
  await check('foo bar|', 'b', 'foo |bar')
  await check('|foo bar', 'e', 'fo|o bar')
  await check('fo|o bar', 'e', 'foo ba|r')
  await check('foo ba|r', 'ge', 'fo|o bar')
  await check('foo\n\n|bar', 'b', 'foo\n|\nbar')
  await check('fo|o\n\nbar', 'w', 'foo\n|\nbar')
  await check('|a\nb\nc\nd', 'G', 'a\nb\nc\n|d')
  await check('a\nb\nc\n|d', 'gg', '|a\nb\nc\nd')
  await check('a\nb\nc\n|d', '2G', 'a\n|b\nc\nd')
  await check('a\nb\n|c\nd', ':1<CR>', '|a\nb\nc\nd')
  await check('|a (b [c] d) e', '%', 'a (b [c] d|) e')
  await check('|one\ntwo\n\nthree\nfour\n\nfive', '}', 'one\ntwo\n|\nthree\nfour\n\nfive')
  await check('|one\ntwo\n\nthree\nfour\n\nfive', '}}', 'one\ntwo\n\nthree\nfour\n|\nfive')
  await check('one\ntwo\n\nthree\nfo|ur', '{', 'one\ntwo\n|\nthree\nfour')
})

test('splits Chinese words with Intl.Segmenter', async () => {
  await check('|我们今天去公园散步', 'w', '我们|今天去公园散步')
  await check('|我们今天去公园散步', '3w', '我们今天去|公园散步')
  await check('我们今天去公园散|步', 'b', '我们今天去公园|散步')
  await check('|我们今天', 'e', '我|们今天')
  await check('|你好，世界', 'ww', '你好，|世界')
  await check('|用yoji写信', 'w', '用|yoji写信')
  await check('我们今|天去', 'diw', '我们|去')
  await check('|你好，世界', 'W', '你好，世|界')
})

test('f and t also match full-width forms', async () => {
  await check('|a,b,c', 'f,', 'a|,b,c')
  await check('|a,b,c', '2f,', 'a,b|,c')
  await check('|a,b,c', 'f,;', 'a,b|,c')
  await check('|a,b,c', 'f,;,', 'a|,b,c')
  await check('|a,b,c', 't,', '|a,b,c')
  await check('|ab,c,d', 't,', 'a|b,c,d')
  await check('|ab,c,d', 't,;', 'ab,|c,d')
  await check('ab,c,|d', 'F,', 'ab,c|,d')
  await check('ab,c,|d', 'T,', 'ab,c,|d')
  await check('|你好，世界。再见', 'f,', '你好|，世界。再见')
  await check('|你好，世界。再见', 'f.', '你好，世界|。再见')
  await check('|你好，世界。再见', 'dt.', '|。再见')
})

test('applies operators to motions', async () => {
  await check('foo |bar baz', 'dw', 'foo |baz')
  await check('foo |bar baz', 'd2w', 'foo| ')
  await check('foo |bar baz', '2dw', 'foo| ')
  await check('foo |bar\nbaz', 'dw', 'foo| \nbaz')
  await check('foo |bar baz', 'de', 'foo | baz')
  await check('foo |bar baz', 'db', '|bar baz')
  await check('foo |bar baz', 'd$', 'foo| ')
  await check('foo |bar baz', 'D', 'foo| ')
  await check('foo |bar baz', 'd0', '|bar baz')
  await check('a|bc', 'x', 'a|c')
  await check('a|bc', '5x', '|a')
  await check('a|bc', 'X', '|bc')
  await check('|a\nb\nc', 'dd', '|b\nc')
  await check('a\nb\n|c', 'dd', 'a\n|b')
  await check('a\n|b\nc\nd', '2dd', 'a\n|d')
  await check('a\n|b\nc', '5dd', '|a')
  await check('a\n|b\nc\nd', 'dj', 'a\n|d')
  await check('a\nb\n|c\nd', 'dk', 'a\n|d')
  await check('  a\n|b\nc', 'dG', '  |a')
  await check('a\nb\n|c', 'dgg', '|')
  await check('|one\ntwo\n\nthree', 'd}', '|\nthree')
  await check('foo |bar', 'gUiw', 'foo |BAR')
  await check('foo |Bar', 'g~~', 'FOO |bAR')
  await check('|FOO bar', 'guw', '|foo bar')
  await check('|ab', '~', 'A|b')
  await check('|ab', '3~', 'A|B')
  await check('|abc', '2rx', 'x|xc')
  await check('|abc', 'r<CR>', '\n|bc')
})

test('changes enter insert mode and repeat with `.`', async () => {
  await check('foo |bar baz', 'cwqux<Esc>', 'foo qu|x baz')
  await check('foo |bar baz', 'cwqux<Esc>w.', 'foo qux qu|x')
  await check('foo b|ar baz', 'ciwx<Esc>', 'foo |x baz')
  await check('foo |bar', 'Cx<Esc>', 'foo |x')
  await check('foo\n|bar\nbaz', 'ccx<Esc>', 'foo\n|x\nbaz')
  await check('|ab', 'ix<Esc>', '|xab')
  await check('|ab', 'ax<Esc>', 'a|xb')
  await check('  a|b', 'Ix<Esc>', '  |xab')
  await check('|ab', 'Ax<Esc>', 'ab|x')
  await check('|ab', '3ix<Esc>', 'xx|xab')
  await check('|a\nb', 'ox<Esc>', 'a\n|x\nb')
  await check('a\n|b', 'Ox<Esc>', 'a\n|x\nb')
  await check('|a', '2ox<Esc>', 'a\nx\n|x')
  await check('|a', 'ofoo<CR>bar<Esc>', 'a\nfoo\nba|r')
  await check('|a b c d', 'dw..', '|d')
  await check('|a b c d', 'dw2.', '|d')
  await check('|ab', 'x.', '|')
  await check('|a\nb\nc', 'Ax<Esc>j.', 'ax\nb|x\nc')
  await check('|a\nb', 'ox<Esc>.', 'a\nx\n|x\nb')
  await check('a |b c', 'ciwxy<Esc>w.', 'a xy x|y')
})

test('applies operators to text objects', async () => {
  await check('foo b|ar baz', 'diw', 'foo | baz')
  await check('foo b|ar baz', 'daw', 'foo |baz')
  await check('foo b|ar', 'daw', 'fo|o')
  await check('foo b|ar baz', 'd2aw', 'foo| ')
  await check('a.b|.c d', 'diW', '| d')
  await check('a.b|.c d', 'daW', '|d')
  await check('say "he|llo" now', 'di"', 'say "|" now')
  await check('say "he|llo" now', 'da"', 'say |now')
  await check('say |"hello" now', 'ci"x<Esc>', 'say "|x" now')
  await check('|say "hello" now', 'di"', 'say "|" now')
  // As in Vim, quotes pair up from the start of the line, so the apostrophe
  // pairs with the first quote.
  await check("it's 'q|uoted'", "di'", "it's 'q|uoted'")
  await check('他说“你|好”了', 'di"', '他说“|”了')
  await check('他说“你|好”了', 'da"', '他说|了')
  await check('f(a, (|b), c)', 'di(', 'f(a, (|), c)')
  await check('f(a, (|b), c)', 'd2i(', 'f(|)')
  await check('f(a, (|b), c)', 'da(', 'f(a, |, c)')
  await check('f(a, (b)|, c)', 'dib', 'f(|)')
  await check('x [a |b] y', 'di[', 'x [|] y')
  await check('x {a |b} y', 'daB', 'x | y')
  await check('（中|文）', 'di(', '（|）')
  await check('【标|题】', 'di[', '【|】')
  await check('《书|名》', 'ci<x<Esc>', '《|x》')
  await check('f(\n  a|,\n)', 'di(', 'f(\n|)')
  await check('one\nt|wo\n\nthree', 'dip', '|\nthree')
  await check('one\nt|wo\n\nthree', 'dap', '|three')
  await check('one\n\nt|wo\nthree', 'dap', '|one')
  await check('one\nt|wo\n\nthree', 'yipP', '|one\ntwo\none\ntwo\n\nthree')
})

test('yanks and pastes through clipboard', async () => {
  let s = await check('|ab', 'ylp', 'a|ab')
  assert.equal(s.clip.text, 'a')
  s = await check('|a\nb', 'yyp', 'a\n|a\nb')
  assert.equal(s.clip.text, 'a\n')
  await check('a\n|b', 'yyP', 'a\n|b\nb')
  await check('|a\nb', 'yj2p', 'a\n|a\nb\na\nb\nb')
  await check('foo |bar', 'yiw$p', 'foo barba|r')
  await check('|a b', 'dwp', 'ba| ')
  await check('|a\nb', 'ddp', 'b\n|a')
  await check('|ab\ncd', 'yy', '|ab\ncd')
  s = setup('|ab')
  s.clip.text = 'xyz'
  await press(s, 'p')
  assert.equal(state(s), 'axy|zb', 'pastes text copied by another app')
  s = setup('|ab\ncd')
  s.clip.text = 'line\r\n'
  await press(s, 'p')
  assert.equal(state(s), 'ab\n|line\ncd', 'pastes a line with Windows line ending')
  s = setup('|')
  s.clip.text = 'xy'
  await press(s, 'p')
  assert.equal(state(s), 'x|y', 'pastes into an empty line')
})

test('joins lines without space next to Chinese', async () => {
  await check('|foo\n  bar', 'J', 'foo| bar')
  await check('|foo \nbar', 'J', 'foo |bar')
  await check('|a\nb\nc', '3J', 'a b| c')
  await check('|你好\n世界', 'J', '你好|世界')
  await check('|foo\n\nbar', 'J', 'fo|o\nbar')
  await check('|foo\n  bar', 'gJ', 'foo|  bar')
  await check('|foo\nbar', 'Vjd', '|')
})

test('undoes and redoes changes', async () => {
  await check('foo |bar baz', 'dwu', 'foo |bar baz')
  await check('foo |bar baz', 'dwu<C-r>', 'foo |baz')
  await check('|a b c', 'dwdwuu', '|a b c')
  await check('|ab', 'ixy<Esc>u', '|ab')
  await check('foo |bar', 'cwqux<Esc>u', 'foo |bar')
  const s = await check('|ab', 'u', '|ab')
  assert.deepEqual(s.messages, [{ kind: 'no-undo' }])
})

test('selects and edits in visual mode', async () => {
  await check('|abc def', 'vld', '|c def')
  await check('|abc def', 'vey', '|abc def')
  await check('|abc def', 'veyP', 'ab|cabc def')
  await check('a|bc\ndef', 'vjd', 'a|f')
  await check('a|bc\ndef\nghi', 'Vjd', '|ghi')
  await check('abc\nd|ef\nghi', 'Vkd', '|ghi')
  await check('foo b|ar baz', 'viwd', 'foo | baz')
  await check('foo b|ar baz', 'vawd', 'foo |baz')
  await check('foo b|ar baz', 'vlohd', 'foo | baz')
  await check('foo b|ar baz', 'viwU', 'foo |BAR baz')
  await check('foo b|ar baz', 'viwrx', 'foo |xxx baz')
  await check('foo b|ar baz', 'viwcx<Esc>', 'foo |x baz')
  await check('|a\nb\nc', 'VjJ', 'a| b\nc')
  await check('one\nt|wo\n\nthree', 'vipd', '|\nthree')
  await check('|ab', 'v<Esc>', '|ab')
  await check('|ab', 'vVv<Esc>', '|ab')
  const s = await check('foo |bar baz', 'yiwwviwp', 'foo bar ba|r')
  assert.equal(s.clip.text, 'baz', 'visual p stores the replaced text')
  const t = await check('foo |bar baz qux', 'yiwwviwPwviwp', 'foo bar bar ba|r')
  assert.equal(t.clip.text, 'qux', 'visual P keeps the register')
})

test('j and k move by screen lines', async () => {
  // Each screen line is 10 columns wide.
  const s = setup('|0123456789abcdefghij\nxy', 10)
  await press(s, 'j')
  assert.equal(state(s), '0123456789|abcdefghij\nxy')
  await press(s, 'j')
  assert.equal(state(s), '0123456789abcdefghij\n|xy')
  await press(s, 'k')
  assert.equal(state(s), '0123456789|abcdefghij\nxy')
  await press(s, 'llk')
  assert.equal(state(s), '01|23456789abcdefghij\nxy')
  await press(s, '1j')
  assert.equal(state(s), '0123456789abcdefghij\nx|y', 'with a count, j moves by lines')
  await press(s, 'dk')
  assert.equal(state(s), '|', 'with an operator, k moves by lines')
})

test('passes :w, :q and ZZ to composer', async () => {
  let s = await check('|ab', ':w<CR>', '|ab')
  assert.deepEqual(s.ex, ['w'])
  s = await check('|ab', ':wq<CR>ZZ:q!<CR>ZQ:x<CR>', '|ab')
  assert.deepEqual(s.ex, ['x', 'x', 'q!', 'q!', 'x'])
  s = await check('|ab', ':wx<BS><CR>', '|ab')
  assert.deepEqual(s.ex, ['w'])
  s = await check('|ab', ':foo<CR>', '|ab')
  assert.deepEqual(s.messages, [{ kind: 'unknown-command', command: 'foo' }])
  s = await check('|ab', ':w<Esc>', '|ab')
  assert.deepEqual(s.ex, [])
  s = setup('|ab')
  await press(s, 'd')
  assert.equal(s.vim.status.keys, 'd')
  await press(s, '<Esc>')
  assert.equal(s.vim.status.keys, '')
  assert.equal(s.vim.feed('Ctrl+s'), false, 'Mod+S on Windows passes to the app')
  assert.equal(s.vim.feed('Tab'), false)
  assert.equal(s.vim.feed('j'), true)
})

test('insert mode takes only Escape', async () => {
  const s = setup('|ab')
  await press(s, 'i')
  assert.equal(s.vim.mode, 'insert')
  assert.equal(s.vim.feed('j'), false)
  assert.equal(s.vim.feed('Ctrl+r'), false)
  assert.equal(s.vim.feed('Ctrl+['), true)
  assert.equal(s.vim.mode, 'normal')
})

test('treats surrogate pairs as one character', async () => {
  await check('|😀b', 'l', '😀|b')
  await check('a|😀b', 'x', 'a|b')
  await check('a😀|b', 'h', 'a|😀b')
})
