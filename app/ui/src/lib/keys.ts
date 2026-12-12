// Key tokens ("j", "G", "Mod+k", "Shift+Tab", "Space") and the dispatcher. The
// dispatcher handles per-mode key sequences ("g g", "Space m") and count
// prefixes ("5j"), and shows what can follow after a pause on a prefix.

export const isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent)

export interface KeyLike {
  key: string
  ctrlKey: boolean
  altKey: boolean
  metaKey: boolean
  shiftKey: boolean
  isComposing?: boolean
  keyCode?: number
}

const NAMED: Record<string, string> = {
  ' ': 'Space',
  Esc: 'Escape',
  ArrowUp: 'Up',
  ArrowDown: 'Down',
  ArrowLeft: 'Left',
  ArrowRight: 'Right',
  Del: 'Delete',
}

const IGNORED = new Set(['Shift', 'Control', 'Alt', 'Meta', 'CapsLock', 'Dead', 'Unidentified', 'OS', 'AltGraph'])

/** Returns the token for a key press, or null for presses that must not
 *  trigger anything: modifier keys alone, and any key while an input method
 *  is composing, because typing pinyin must never fire shortcuts. */
export function keyToken(e: KeyLike): string | null {
  if (e.isComposing || e.key === 'Process' || e.keyCode === 229) return null
  if (IGNORED.has(e.key)) return null
  let key = NAMED[e.key] ?? e.key
  const parts: string[] = []
  // Mod is Ctrl on Windows and Cmd on macOS. Ctrl on macOS stays Ctrl.
  if (isMac ? e.metaKey : e.ctrlKey) parts.push('Mod')
  if (isMac && e.ctrlKey) parts.push('Ctrl')
  if (e.altKey) parts.push('Alt')
  if (key.length === 1) {
    // A printable character already includes Shift ("G", "*"). With other
    // modifiers, letters are written lowercase plus Shift.
    if (parts.length && /^[a-zA-Z]$/.test(key)) {
      if (e.shiftKey) parts.push('Shift')
      key = key.toLowerCase()
    }
  } else if (e.shiftKey) {
    parts.push('Shift')
  }
  return [...parts, key].join('+')
}

const MOD_ORDER = ['Mod', 'Ctrl', 'Alt', 'Shift']

/** Normalizes one token of a keymap entry to the form keyToken returns. */
export function normalizeToken(t: string): string {
  if (t.length === 1 || !t.includes('+') || t.endsWith('++')) {
    return NAMED[t] ?? t
  }
  const pieces = t.split('+')
  let key = pieces.pop()!
  const mods = pieces.map((m) => {
    const l = m.toLowerCase()
    if (l === 'cmd' || l === 'command' || l === 'mod') return 'Mod'
    if (l === 'ctrl' || l === 'control') return isMac ? 'Ctrl' : 'Mod'
    if (l === 'alt' || l === 'option' || l === 'opt') return 'Alt'
    if (l === 'shift') return 'Shift'
    return m
  })
  if (/^[a-zA-Z]$/.test(key)) {
    if (key !== key.toLowerCase() && !mods.includes('Shift')) mods.push('Shift')
    key = key.toLowerCase()
  }
  key = NAMED[key] ?? key
  const unique = [...new Set(mods)].sort((a, b) => MOD_ORDER.indexOf(a) - MOD_ORDER.indexOf(b))
  return [...unique, key].join('+')
}

export function parseSequence(s: string): string[] {
  return s.trim().split(/\s+/).filter(Boolean).map(normalizeToken)
}

/** Formats a sequence for display to the user. */
export function showSequence(s: string): string {
  return parseSequence(s)
    .map((t) => t.replace(/^Mod\+/, isMac ? '⌘' : 'Ctrl+').replace(/\bUp$/, '↑').replace(/\bDown$/, '↓'))
    .join(' ')
}

interface Node {
  command?: string
  children: Map<string, Node>
}

function newNode(): Node {
  return { children: new Map() }
}

export interface Pending {
  keys: string[]
  /** Possible next keys: key → command, or null for a further prefix. */
  next: [string, string | null][]
}

export class Dispatcher {
  private tries = new Map<string, Node>()
  private pending: string[] = []
  private count = ''
  private timer: ReturnType<typeof setTimeout> | null = null
  private hintTimer: ReturnType<typeof setTimeout> | null = null
  /** Bindings as mode → sequence → command, for the palette and help. */
  bindings: Record<string, Record<string, string>> = {}

  constructor(
    private run: (command: string, count: number) => void,
    private hint: (pending: Pending | null) => void,
    /** Modes that accept a count prefix. */
    private counted = new Set(['list', 'folders', 'reader', 'visual']),
    /** Modes that inherit another mode's keys and add or override a few. */
    private parents: Record<string, string> = { visual: 'list' },
  ) {}

  /** Merges the global bindings, each parent mode and the mode itself, in that
   *  order. Later entries take precedence. */
  private merged(mode: string): Record<string, string> {
    const chain: string[] = []
    for (let m: string | undefined = mode; m; m = this.parents[m]) chain.unshift(m)
    return Object.assign({}, this.bindings.global ?? {}, ...chain.map((m) => this.bindings[m] ?? {}))
  }

  setKeymap(modes: Record<string, Record<string, string>>) {
    this.bindings = modes
    this.tries.clear()
    this.reset()
  }

  private trie(mode: string): Node {
    let root = this.tries.get(mode)
    if (root) return root
    root = newNode()
    for (const [seq, command] of Object.entries(this.merged(mode))) {
      if (!command) continue
      let node = root
      for (const t of parseSequence(seq)) {
        if (!node.children.has(t)) node.children.set(t, newNode())
        node = node.children.get(t)!
      }
      node.command = command
    }
    this.tries.set(mode, root)
    return root
  }

  /** Returns the command bound to exactly this one key in a mode, if any. */
  single(token: string, mode: string): string | undefined {
    return this.trie(mode).children.get(token)?.command
  }

  /** Returns the keys bound to a command in a mode, for display. */
  keysFor(command: string, mode: string): string[] {
    return Object.entries(this.merged(mode))
      .filter(([, c]) => c === command)
      .map(([k]) => k)
  }

  reset() {
    this.pending = []
    this.count = ''
    if (this.timer) clearTimeout(this.timer)
    if (this.hintTimer) clearTimeout(this.hintTimer)
    this.timer = this.hintTimer = null
    this.hint(null)
  }

  get isPending(): boolean {
    return this.pending.length > 0 || this.count !== ''
  }

  private fire(command: string) {
    const count = this.count ? parseInt(this.count, 10) : 1
    this.reset()
    this.run(command, Math.max(1, Math.min(count, 9999)))
  }

  /** Handles one key and returns whether it was consumed. */
  handle(token: string, mode: string): boolean {
    const root = this.trie(mode)
    if (token === 'Escape' && this.isPending) {
      this.reset()
      return true
    }
    if (!this.pending.length && this.counted.has(mode) && /^[0-9]$/.test(token) && !root.children.has(token)) {
      if (token !== '0' || this.count) {
        this.count += token
        return true
      }
    }
    let node: Node | undefined = root
    for (const t of [...this.pending, token]) node = node?.children.get(t)
    if (!node) {
      const hadPending = this.pending.length > 0
      this.reset()
      // A wrong second key starts over from that key, as in vim.
      return hadPending ? this.handle(token, mode) || true : false
    }
    if (this.timer) clearTimeout(this.timer)
    if (this.hintTimer) clearTimeout(this.hintTimer)
    this.timer = this.hintTimer = null
    if (!node.children.size) {
      if (node.command) this.fire(node.command)
      return true
    }
    this.pending.push(token)
    const target = node
    // The node is both a command and a prefix. Run the command if no key
    // follows soon.
    if (target.command) this.timer = setTimeout(() => this.fire(target.command!), 600)
    this.hintTimer = setTimeout(() => {
      this.hint({
        keys: [...this.pending],
        next: [...target.children.entries()].map(([k, n]) => [k, n.children.size ? null : (n.command ?? null)]),
      })
    }, 400)
    return true
  }
}
