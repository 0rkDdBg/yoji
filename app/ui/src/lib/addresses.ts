// Parsing of addresses typed or pasted into a recipient field. The rules match
// yoji-compose's parse_addresses. Commas, semicolons, newlines, their
// full-width forms and 、 separate addresses, except inside quotes or <…>.

import type { Addr } from './api'

const SEPARATORS = new Set([',', ';', '，', '；', '、', '\n', '\r'])

export function splitList(input: string): string[] {
  const out: string[] = []
  let cur = ''
  let quoted = false
  let angle = false
  for (const c of input) {
    if (c === '"') quoted = !quoted
    else if (c === '<' && !quoted) angle = true
    else if (c === '>' && !quoted) angle = false
    else if (SEPARATORS.has(c) && !quoted && !angle) {
      if (cur.trim()) out.push(cur.trim())
      cur = ''
      continue
    }
    cur += c
  }
  if (cur.trim()) out.push(cur.trim())
  return out
}

function validAddr(addr: string): boolean {
  const at = addr.lastIndexOf('@')
  if (at <= 0 || at === addr.length - 1) return false
  const domain = addr.slice(at + 1)
  if (!domain.includes('.') || domain.startsWith('.') || domain.endsWith('.')) return false
  if (addr.slice(0, at).includes('@')) return false
  return /^[\x21-\x7e]+$/.test(addr) && !/[<>()[\]\\,;:"]/.test(addr)
}

/** Parses `addr`, `<addr>`, `Name <addr>` or `"Name" <addr>`. Returns null
 *  for anything else. */
export function parseAddress(input: string): Addr | null {
  const s = input.trim()
  const m = /^(.*)<([^<>]*)>$/.exec(s)
  let name: string | null = null
  let addr = s
  if (m) {
    name = m[1].trim().replace(/^"(.*)"$/, '$1').trim() || null
    addr = m[2].trim()
  }
  addr = addr.replace(/^mailto:/i, '')
  return validAddr(addr) ? { name, addr } : null
}

export function showAddr(a: Addr): string {
  return a.name ? `${a.name} <${a.addr}>` : a.addr
}
