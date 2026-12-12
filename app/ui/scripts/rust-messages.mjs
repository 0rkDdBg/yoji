// Collects the Chinese text the Rust side can show (errors, notes, statuses).
// Every string literal containing Chinese outside tests becomes the key the
// window translates it by, so the Rust code itself stays untranslated. A
// format string's arguments become {0}, {1}… in the order they first appear,
// as in `t`.
//
//   node scripts/rust-messages.mjs [path-part]   list them, by file
//
// Literals that already have English on the Rust side (`pick("…", "…")`, or
// `pick!` for formatted text) and text that only goes to the terminal
// (`eprintln!`, `println!`) are left out.

import { readFileSync, readdirSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'

const repo = new URL('../../..', import.meta.url).pathname
const CJK = /[㐀-鿿＀-￯　-〿]/
const FORMAT = new Set(['format', 'format_args', 'panic', 'write', 'writeln', 'bail', 'anyhow'])
const TERMINAL = new Set(['eprintln', 'println', 'eprint', 'print', 'debug_assert', 'assert', 'assert_eq', 'unreachable', 'todo'])

function walk(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name)
    if (statSync(path).isDirectory()) return name === 'target' ? [] : walk(path)
    return name.endsWith('.rs') && name !== 'tests.rs' ? [path] : []
  })
}

export function sources() {
  const crates = join(repo, 'crates')
  return [
    ...walk(join(repo, 'app/src-tauri/src')),
    ...readdirSync(crates).flatMap((c) => {
      const src = join(crates, c, 'src')
      try {
        return statSync(src).isDirectory() ? walk(src) : []
      } catch {
        return []
      }
    }),
  ]
}

/** Resolves Rust escapes, and a trailing `\` that joins a line to the next. */
function unescape(body) {
  return body.replace(/\\(\n\s*|u\{([0-9a-fA-F]+)\}|x([0-9a-fA-F]{2})|.)/g, (all, e, u, x) => {
    if (e[0] === '\n') return ''
    if (u) return String.fromCodePoint(parseInt(u, 16))
    if (x) return String.fromCharCode(parseInt(x, 16))
    return { n: '\n', r: '\r', t: '\t', 0: '\0', '\\': '\\', "'": "'", '"': '"' }[e] ?? e
  })
}

/** Splits source into strings, words and punctuation, skipping comments. */
function tokens(text) {
  const out = []
  let i = 0
  const n = text.length
  while (i < n) {
    const c = text[i]
    if (c === '/' && text[i + 1] === '/') {
      while (i < n && text[i] !== '\n') i++
    } else if (c === '/' && text[i + 1] === '*') {
      let depth = 0
      do {
        if (text.startsWith('/*', i)) (depth++, (i += 2))
        else if (text.startsWith('*/', i)) (depth--, (i += 2))
        else i++
      } while (depth > 0 && i < n)
    } else if (/[rb]/.test(c) && /^(b?r#*"|b")/.test(text.slice(i, i + 12))) {
      const m = /^(b?)(r?)(#*)"/.exec(text.slice(i))
      const start = i
      i += m[0].length
      if (m[2]) {
        const end = text.indexOf(`"${m[3]}`, i)
        out.push({ type: 'str', value: text.slice(i, end), start })
        i = end + 1 + m[3].length
      } else {
        let j = i
        while (text[j] !== '"') j += text[j] === '\\' ? 2 : 1
        out.push({ type: 'str', value: unescape(text.slice(i, j)), start, byte: true })
        i = j + 1
      }
    } else if (c === '"') {
      let j = i + 1
      while (text[j] !== '"') j += text[j] === '\\' ? 2 : 1
      out.push({ type: 'str', value: unescape(text.slice(i + 1, j)), start: i })
      i = j + 1
    } else if (c === "'") {
      // A char literal, or a lifetime.
      if (text[i + 1] === '\\') {
        i = text.indexOf("'", i + 2) + 1
      } else {
        const cp = text.codePointAt(i + 1)
        const len = cp > 0xffff ? 2 : 1
        i += text[i + 1 + len] === "'" ? 2 + len : 1
      }
    } else if (/[A-Za-z_]/.test(c)) {
      let j = i
      while (j < n && /\w/.test(text[j])) j++
      out.push({ type: 'word', value: text.slice(i, j), start: i })
      i = j
    } else if (/\s/.test(c)) {
      i++
    } else {
      out.push({ type: 'punct', value: c, start: i })
      i++
    }
  }
  return out
}

/** Leaves out `#[cfg(test)]` items. */
function withoutTests(ts) {
  const out = []
  for (let i = 0; i < ts.length; i++) {
    const v = (k) => ts[i + k]?.value
    if (v(0) === '#' && v(1) === '[' && v(2) === 'cfg' && v(3) === '(' && v(4) === 'test' && v(5) === ')' && v(6) === ']') {
      let j = i + 7
      while (j < ts.length && ts[j].value !== '{' && ts[j].value !== ';') j++
      if (ts[j]?.value === '{') {
        let depth = 0
        for (; j < ts.length; j++) {
          if (ts[j].type !== 'punct') continue
          if (ts[j].value === '{') depth++
          else if (ts[j].value === '}' && --depth === 0) break
        }
      }
      i = j
      continue
    }
    out.push(ts[i])
  }
  return out
}

/** Returns the call or macro a literal is an argument of, and whether it is
 *  the first argument. */
function callOf(ts, at) {
  let depth = 0
  let first = true
  for (let j = at - 1; j >= 0; j--) {
    const t = ts[j]
    if (t.type !== 'punct') continue
    if (t.value === ')' || t.value === ']' || t.value === '}') depth++
    else if (t.value === '(' || t.value === '[' || t.value === '{') {
      if (depth-- > 0) continue
      const bang = ts[j - 1]?.value === '!'
      const name = bang ? ts[j - 2]?.value : ts[j - 1]?.value
      return { name, macro: bang, first }
    } else if (t.value === ',' && depth === 0) first = false
    else if (t.value === ';' && depth === 0) return null
  }
  return null
}

/** Turns a format string into a key: `{}`/`{name}`/`{0:?}` → {0}, {1}… */
function formatKey(s) {
  const ids = new Map()
  let next = 0
  return s.replace(/\{\{|\}\}|\{([^{}]*)\}/g, (all, spec) => {
    if (all === '{{') return '{'
    if (all === '}}') return '}'
    let id = spec.split(':')[0].trim()
    if (id === '') id = `#${next++}`
    else if (/^\d+$/.test(id)) id = `#${id}`
    if (!ids.has(id)) ids.set(id, ids.size)
    return `{${ids.get(id)}}`
  })
}

/** Returns every message as { key, at, format }. */
export function rustMessages(only = '') {
  const found = []
  for (const path of sources()) {
    const rel = relative(repo, path)
    if (only && !rel.includes(only)) continue
    const text = readFileSync(path, 'utf8')
    const line = (at) => text.slice(0, at).split('\n').length
    const ts = withoutTests(tokens(text))
    ts.forEach((t, i) => {
      if (t.type !== 'str' || !CJK.test(t.value)) return
      const call = callOf(ts, i)
      if (call?.name === 'pick') return
      if (call?.macro && TERMINAL.has(call.name)) return
      const written = call?.macro && FORMAT.has(call.name) && (call.first || call.name === 'write' || call.name === 'writeln')
      found.push({ key: written ? formatKey(t.value) : t.value, at: `${rel}:${line(t.start)}`, format: !!written })
    })
  }
  return found
}

if (import.meta.url === `file://${process.argv[1]}`) {
  let file = ''
  for (const m of rustMessages(process.argv[2] ?? '')) {
    const [f, l] = m.at.split(':')
    if (f !== file) console.log(`\n${(file = f)}`)
    console.log(`  ${l}  ${JSON.stringify(m.key)}`)
  }
}
