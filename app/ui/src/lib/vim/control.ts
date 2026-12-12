// Shared glue between the Vim engine and the composer: how key events are
// named for the engine, and what an adapter hands back to its host.
import type { Hooks, Status } from './engine'

/** The engine's hooks, plus where an adapter reports its control. */
export interface VimHost extends Hooks {
  /** Receives the control once the editor exists. */
  attach(c: VimControl): void
  /** Called when the editor that `c` drives goes away. */
  detach(c: VimControl): void
}

/** What an adapter (pm.ts, textarea.ts) gives the composer. */
export interface VimControl {
  /** Feeds a key press to Vim. Returns whether Vim took it, in which case
   *  the caller prevents the default and stops the event. */
  key(e: KeyboardEvent): boolean
  /** Whether `target` is the element Vim drives. */
  owns(target: EventTarget | null): boolean
  status(): Status
}

/** Feeds `e` to `vim`. Returns whether Vim took it. When the engine fails,
 *  the key is still taken outside insert mode, so that a command key never
 *  ends up typed into the text. */
export function feedKey(vim: { feed(key: string): boolean; mode: string }, e: KeyboardEvent): boolean {
  const k = keyName(e)
  if (k == null) return false
  try {
    return vim.feed(k)
  } catch (err) {
    console.error(err)
    return vim.mode !== 'insert'
  }
}

/** Returns the engine's name for a key press (`j`, `Escape`, `Ctrl+r`), or
 *  `null` for keys that stay with the app: Cmd and Alt combinations, and
 *  keys typed while an input method is composing. */
export function keyName(e: KeyboardEvent): string | null {
  if (e.isComposing || e.keyCode === 229) return null
  // AltGr reports Ctrl and Alt on Windows. It types characters such as `[`
  // and `{` on many layouts.
  if (e.getModifierState?.('AltGraph') && e.key.length === 1) return e.key
  if (e.metaKey || e.altKey) return null
  if (e.ctrlKey) return e.key.length === 1 ? `Ctrl+${e.key}` : null
  return e.key
}
