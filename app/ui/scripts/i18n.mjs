// Reports what the English dictionaries still lack.
//
//   node scripts/i18n.mjs                 every source file
//   node scripts/i18n.mjs src/lib/x.ts …  only these files
//   node scripts/i18n.mjs --rust [part]   only the Rust side's messages
//                                         (in files whose path contains part)
//
// For each file it lists Chinese text not wrapped in t, and t keys with no
// English. Unwrapped Chinese shows in Chinese whatever the language. That is
// fine for data such as search terms, but not for UI text. Across all files
// it also lists English entries no code uses, and keys that two dictionaries
// translate differently (only one of them wins, so use tc). Then it lists
// the Rust side's messages (scripts/rust-messages.mjs) that have no English
// in ./i18n/rust-*.ts and are not in their `skip` list (messages the window
// never shows), and English for messages the Rust side no longer has. Exits
// with status 1 when it finds anything.

import { readFileSync, readdirSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'
import { parse } from 'svelte/compiler'
import { rustMessages } from './rust-messages.mjs'

const root = new URL('..', import.meta.url).pathname
const src = join(root, 'src')
const CJK = /[㐀-鿿＀-￯　-〿]/
const OPEN = '<script lang="ts">'

function walk(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name)
    if (statSync(path).isDirectory()) return name === 'i18n' ? [] : walk(path)
    return /\.(ts|svelte)$/.test(name) && !/\.d\.ts$|mock\.ts$|i18n\.ts$/.test(name) ? [path] : []
  })
}

function ast(path) {
  const text = readFileSync(path, 'utf8')
  const svelte = path.endsWith('.svelte')
  const code = svelte ? text : `${OPEN}${text}</script>`
  const shift = svelte ? 0 : OPEN.length
  const line = (at) => text.slice(0, Math.max(0, at - shift)).split('\n').length
  return { tree: parse(code, { modern: true }), line, code }
}

/** Yields every node with its parent. */
function* nodes(node, parent = null, key = null) {
  if (!node || typeof node !== 'object') return
  if (Array.isArray(node)) {
    for (const n of node) yield* nodes(n, parent, key)
    return
  }
  if (typeof node.type === 'string') yield { node, parent, key }
  for (const [k, v] of Object.entries(node)) {
    if (k === 'parent' || k === 'metadata' || k === 'loc') continue
    if (v && typeof v === 'object') yield* nodes(v, typeof node.type === 'string' ? node : parent, k)
  }
}

const isT = (n) => n?.type === 'Identifier' && n.name === 't'
const isTc = (n) => n?.type === 'Identifier' && n.name === 'tc'
const templateKey = (quasi) => quasi.quasis.map((q, i) => (i ? `{${i - 1}}` : '') + q.value.cooked).join('')

function scan(path) {
  const { tree, line } = ast(path)
  const keys = []
  const left = []
  for (const { node, parent, key } of nodes(tree)) {
    if (node.type === 'CallExpression' && isT(node.callee) && typeof node.arguments[0]?.value === 'string') {
      keys.push({ key: node.arguments[0].value, line: line(node.start) })
    } else if (node.type === 'CallExpression' && isTc(node.callee) && typeof node.arguments[1]?.value === 'string') {
      keys.push({ key: `${node.arguments[0].value}|${node.arguments[1].value}`, line: line(node.start) })
    } else if (node.type === 'TaggedTemplateExpression' && isT(node.tag)) {
      keys.push({ key: templateKey(node.quasi), line: line(node.start) })
    } else if (node.type === 'Literal' && typeof node.value === 'string' && CJK.test(node.value)) {
      const wrapped =
        parent?.type === 'CallExpression' &&
        ((isT(parent.callee) && parent.arguments[0] === node) || (isTc(parent.callee) && parent.arguments[1] === node))
      if (!wrapped) left.push({ line: line(node.start), text: node.value })
    } else if (node.type === 'TemplateLiteral' && node.quasis.some((q) => CJK.test(q.value.cooked))) {
      const wrapped = parent?.type === 'TaggedTemplateExpression' && isT(parent.tag) && key === 'quasi'
      if (!wrapped) left.push({ line: line(node.start), text: templateKey(node) })
    } else if (node.type === 'Text' && CJK.test(node.data)) {
      left.push({ line: line(node.start), text: node.data.trim() })
    }
  }
  left.sort((a, b) => a.line - b.line)
  return { keys, left }
}

function dictionary() {
  const dir = join(src, 'lib', 'i18n')
  const entries = new Map()
  const twice = []
  for (const name of readdirSync(dir).filter((n) => /^en-.*\.ts$/.test(n))) {
    const path = join(dir, name)
    const { tree, line, code } = ast(path)
    for (const { node, parent } of nodes(tree)) {
      if (node.type !== 'Property' || parent?.type !== 'ObjectExpression') continue
      const k = node.key.type === 'Literal' ? node.key.value : node.key.type === 'Identifier' ? node.key.name : null
      if (typeof k !== 'string' || !CJK.test(k)) continue
      const at = `${relative(root, path)}:${line(node.start)}`
      const value = node.value.type === 'Literal' ? node.value.value : code.slice(node.value.start, node.value.end)
      const before = entries.get(k)
      if (before && before.value !== value) twice.push(`  ${k}\n    ${before.at}  ${JSON.stringify(before.value)}\n    ${at}  ${JSON.stringify(value)}`)
      entries.set(k, { at, value })
    }
  }
  return { entries, twice }
}

/** Returns the Rust side's English, and the messages that need none. */
function rustDictionary() {
  const dir = join(src, 'lib', 'i18n')
  const entries = new Map()
  const skip = new Set()
  for (const name of readdirSync(dir).filter((n) => /^rust-.*\.ts$/.test(n))) {
    const path = join(dir, name)
    const { tree, line } = ast(path)
    for (const { node, parent } of nodes(tree)) {
      if (node.type === 'VariableDeclarator' && node.id.name === 'skip' && node.init?.type === 'ArrayExpression') {
        for (const e of node.init.elements) if (typeof e?.value === 'string') skip.add(e.value)
      }
      if (node.type !== 'Property' || parent?.type !== 'ObjectExpression') continue
      const k = node.key.type === 'Literal' ? node.key.value : node.key.type === 'Identifier' ? node.key.name : null
      if (typeof k === 'string' && CJK.test(k)) entries.set(k, `${relative(root, path)}:${line(node.start)}`)
    }
  }
  return { entries, skip }
}

function checkRust(part) {
  const { entries, skip } = rustDictionary()
  const messages = rustMessages()
  let found = 0
  let file = ''
  for (const m of messages) {
    if (part && !m.at.includes(part)) continue
    if (entries.has(m.key) || skip.has(m.key)) continue
    const [f, l] = m.at.split(':')
    if (f !== file) console.log(`\n${(file = f)}`)
    console.log(`  ${l}  no English: ${JSON.stringify(m.key)}`)
    found++
  }
  if (!part) {
    const keys = new Set(messages.map((m) => m.key))
    const gone = [...entries].filter(([k]) => !keys.has(k)).concat([...skip].filter((k) => !keys.has(k)).map((k) => [k, 'skip']))
    if (gone.length) console.log('\nEnglish for a message the Rust side no longer has:')
    for (const [k, at] of gone) console.log(`  ${at}  ${JSON.stringify(k)}`)
    found += gone.length
  }
  return found
}

if (process.argv[2] === '--rust') {
  const found = checkRust(process.argv[3] ?? '')
  console.log(found ? `\n${found} found` : 'nothing left')
  process.exit(found ? 1 : 0)
}

const asked = process.argv.slice(2).map((p) => join(process.cwd(), p))
const files = asked.length ? asked : walk(src)
const { entries: english, twice } = dictionary()
const used = new Set()
let found = 0
for (const path of files) {
  const { keys, left } = scan(path)
  const lack = keys.filter((k) => !english.has(k.key))
  for (const k of keys) used.add(k.key)
  if (!left.length && !lack.length) continue
  console.log(`\n${relative(root, path)}`)
  for (const l of left) console.log(`  ${l.line}  not in t: ${JSON.stringify(l.text)}`)
  for (const k of lack) console.log(`  ${k.line}  no English: ${JSON.stringify(k.key)}`)
  found += left.length + lack.length
}
if (!asked.length) {
  const unused = [...english].filter(([k]) => !used.has(k))
  if (unused.length) console.log('\nEnglish no code uses:')
  for (const [k, { at }] of unused) console.log(`  ${at}  ${JSON.stringify(k)}`)
  if (twice.length) console.log(`\nDifferent English for one key:\n${twice.join('\n')}`)
  found += unused.length + twice.length + checkRust('')
}
console.log(found ? `\n${found} found` : 'nothing left')
process.exit(found ? 1 : 0)
