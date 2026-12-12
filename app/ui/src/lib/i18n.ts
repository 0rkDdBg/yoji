// Interface language. Chinese text is written in the code, wrapped in `t`.
// It is the key into the English dictionaries in ./i18n/en-*.ts, so text
// without an English entry is shown in Chinese.
//
//   t('归档')                      plain text
//   t`移到「${name}」`             with values: the key is '移到「{0}」',
//                                  and the English may put {0} anywhere
//   t('共 {0} 封', n)              the same, written out
//   tc('compose', '签名')          one Chinese text with two meanings in
//                                  English: the key is 'compose|签名'
//
// An English entry is a text with {0}, {1}…, or a function of the values
// (for plurals). The language is fixed for the page because changing it
// reloads the window, so text computed once when a module loads is fine.
//
// Messages from the Rust side (errors, notes) arrive as Chinese text with the
// values already filled in. `tr` identifies the message (by the keys of
// ./i18n/rust-*.ts, as listed by scripts/rust-messages.mjs) and returns the
// English, with the values extracted from the text.

export type Lang = 'zh' | 'en'
export type LangSetting = 'auto' | Lang
type Entry = string | ((...values: any[]) => string)
export type Dict = Record<string, Entry>

const files = import.meta.glob<{ default: Dict }>('./i18n/en-*.ts', { eager: true })
const EN: Dict = Object.assign({}, ...Object.values(files).map((m) => m.default))

const STORED = 'yoji.lang'

/** Resolves a language setting. `auto` means Chinese when the system prefers
 *  Chinese, and English otherwise. */
export function resolve(setting: string | null | undefined): Lang {
  if (setting === 'zh' || setting === 'en') return setting
  const first = (navigator.languages?.[0] ?? navigator.language ?? 'zh').toLowerCase()
  return first.startsWith('zh') ? 'zh' : 'en'
}

function stored(): string | null {
  try {
    return localStorage.getItem(STORED)
  } catch {
    return null
  }
}

/** Language of this page. It is view.toml's setting as stored the last time
 *  the file was read, because view.toml is read only after the page has
 *  started. */
export const lang: Lang = resolve(stored())
/** Locale for `toLocaleString` and `Intl`. */
export const locale = lang === 'zh' ? 'zh-CN' : 'en'
document.documentElement.lang = locale

/** Applies view.toml's `ui.lang` once it is read. Stores it for the next
 *  start and reloads the page if the language differs from this page's.
 *  Returns true if the page will reload. */
export function follow(setting: string): boolean {
  try {
    localStorage.setItem(STORED, setting)
  } catch {}
  if (resolve(setting) === lang) return false
  location.reload()
  return true
}

/** Keys missing from the English dictionaries, collected as they are looked
 *  up (for `window.yojiMissing()` in the developer tools). */
const missing = new Set<string>()
;(globalThis as { yojiMissing?: () => string[] }).yojiMissing = () => [...missing]

function fill(text: string, values: unknown[]): string {
  return values.length ? text.replace(/\{(\d+)\}/g, (all, i) => (+i < values.length ? String(values[+i]) : all)) : text
}

export function t(text: string | TemplateStringsArray, ...values: unknown[]): string {
  const key = typeof text === 'string' ? text : text.reduce((k, part, i) => `${k}{${i - 1}}${part}`)
  if (lang === 'en') {
    const entry = EN[key]
    if (typeof entry === 'function') return entry(...values)
    if (entry !== undefined) return fill(entry, values)
    missing.add(key)
  }
  if (typeof text === 'string') return fill(text, values)
  return text.reduce((out, part, i) => `${out}${String(values[i - 1])}${part}`)
}

/** `t` for a Chinese text that needs a different English translation here
 *  than elsewhere. The key is `context|text`. */
export function tc(context: string, text: string, ...values: unknown[]): string {
  if (lang === 'en') {
    const key = `${context}|${text}`
    const entry = EN[key]
    if (typeof entry === 'function') return entry(...values)
    if (entry !== undefined) return fill(entry, values)
    missing.add(key)
  }
  return fill(text, values)
}

const rustFiles = import.meta.glob<{ default: Dict }>('./i18n/rust-*.ts', { eager: true })
const RUST: Dict = Object.assign({}, ...Object.values(rustFiles).map((m) => m.default))
const CJK = /[㐀-鿿＀-￯　-〿]/
/** Patterns for the messages with values, those with the most literal text
 *  first so that the most specific one wins. Built on first use. */
let patterns: { re: RegExp; entry: Entry }[] | null = null

function compile(): { re: RegExp; entry: Entry }[] {
  const out: { re: RegExp; entry: Entry; weight: number }[] = []
  for (const [key, entry] of Object.entries(RUST)) {
    if (!/\{\d+\}/.test(key)) continue
    const seen = new Map<string, number>()
    let source = '^'
    for (const part of key.split(/(\{\d+\})/)) {
      const n = /^\{(\d+)\}$/.exec(part)?.[1]
      if (n === undefined) source += part.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
      else if (seen.has(n)) source += `\\${seen.get(n)}`
      else {
        seen.set(n, seen.size + 1)
        source += `(?<v${n}>[\\s\\S]*?)`
      }
    }
    const weight = key.replace(/\{\d+\}/g, '').length
    out.push({ re: new RegExp(`${source}$`), entry, weight })
  }
  return out.sort((a, b) => b.weight - a.weight)
}

function translate(text: string, depth: number): string | null {
  const exact = RUST[text]
  if (exact !== undefined) return typeof exact === 'function' ? exact() : exact
  patterns ??= compile()
  for (const p of patterns) {
    const m = p.re.exec(text)
    if (!m?.groups) continue
    const values: string[] = []
    for (const [name, value] of Object.entries(m.groups)) {
      // Also translate a value that is itself a message, such as a cause
      // after the colon.
      values[+name.slice(1)] = depth < 4 && CJK.test(value) ? (translate(value, depth + 1) ?? value) : value
    }
    return typeof p.entry === 'function' ? p.entry(...values) : fill(p.entry, values)
  }
  return null
}

/** Translates a message from the Rust side into this page's language. Text
 *  without an English entry, or without Chinese, is returned unchanged. */
export function tr(text: string): string {
  if (lang === 'zh' || !CJK.test(text)) return text
  const out = pieces(text, 0)
  // Replace the Rust side's full-width colon where it joins English parts.
  return CJK.test(out) ? out : out.replace(/：/g, ': ')
}

/** Translates text as one message. Failing that, it splits the text into
 *  several messages, one per line or separated by ；, or else into a message,
 *  a colon and its cause (or a path and what is wrong with it). */
function pieces(text: string, depth: number): string {
  const whole = translate(text, depth)
  if (whole !== null) return whole
  if (depth < 4) {
    const more = (part: string) => (CJK.test(part) ? pieces(part, depth + 1) : part)
    for (const [sep, joined] of [['\n', '\n'], ['；', '; ']] as const) {
      if (text.includes(sep)) return text.split(sep).map(more).join(joined)
    }
    const at = text.indexOf('：')
    if (at > 0) return `${more(text.slice(0, at))}: ${more(text.slice(at + 1))}`
  }
  missing.add(`rust: ${text}`)
  return text
}

/** Returns `n` followed by the English noun in singular or plural:
 *  `plural(n, 'message')` gives '1 message' or '3 messages'. */
export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`
}
