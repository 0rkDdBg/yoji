// Single entry point for key presses from both the app window and the
// reading frame.

import { tick } from 'svelte'
import { api } from './api'
import { type KeyLike, keyToken } from './keys'
import { mail } from './state.svelte'

/** Returns whether the key was handled, in which case its default action
 *  should be prevented. */
export function dispatchKey(e: KeyLike): boolean {
  const token = keyToken(e)
  if (!token) return false
  // A jump in progress consumes every key.
  if (mail.jump) {
    mail.jumpKey(token)
    return true
  }
  // So do link hints.
  if (mail.hints) {
    mail.hintKey(token)
    return true
  }
  return mail.keys.handle(token, mail.keyMode)
}

/** Returns the indices of the items that a query of letters matches as
 *  pinyin, full or initials ("sjx" matches 收件箱). Returns an empty set for
 *  any other query. */
export async function pinyinHits(query: string, items: string[]): Promise<Set<number>> {
  const q = query.trim()
  if (!/^[a-zA-Z]+$/.test(q)) return new Set()
  const hits = await api.pinyinMatch(q, items, 'names').catch(() => [] as boolean[])
  return new Set(hits.flatMap((h, i) => (h ? [i] : [])))
}

/** Score of a pinyin-only match. It ranks after direct substrings and before
 *  scattered letters. */
export const PINYIN_SCORE = 50

/** Simple fuzzy match that requires every character of the query, in order.
 *  Returns a score where lower is better, or null for no match. */
export function fuzzy(query: string, text: string): number | null {
  const q = query.trim().toLowerCase()
  if (!q) return 0
  const t = text.toLowerCase()
  const direct = t.indexOf(q)
  if (direct >= 0) return direct
  let at = 0
  let gaps = 0
  for (const c of q) {
    const found = t.indexOf(c, at)
    if (found < 0) return null
    gaps += found - at
    at = found + 1
  }
  return 100 + gaps
}

/** Scrolls a list's current row (`.at`) into view after a key moved it. Not
 *  for the mouse, which is already on the row it moves to. */
export function reveal(list: HTMLElement | undefined) {
  tick().then(() => list?.querySelector('.at')?.scrollIntoView({ block: 'nearest' }))
}
