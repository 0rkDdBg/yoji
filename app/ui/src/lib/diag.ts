// Key diagnostics. While enabled, every key and IME composition event is
// written to sync.log to show what WebView2 and the input method actually
// deliver. Printable characters are logged as 「字符」, never as the typed text.

import { api } from './api'

let on = false
let queue: string[] = []
let timer: ReturnType<typeof setTimeout> | null = null
let state: () => string = () => ''

function where(t: EventTarget | null): string {
  const el = t as HTMLElement | null
  if (!el?.tagName) return '-'
  const label = el.getAttribute?.('aria-label')
  const cls = typeof el.className === 'string' ? el.className.split(' ')[0] : ''
  return `${el.tagName.toLowerCase()}${label ? `[${label}]` : cls ? `.${cls}` : ''}`
}

function flush() {
  timer = null
  const lines = queue
  queue = []
  if (lines.length) api.uiNote(lines).catch(() => {})
}

function record(e: Event) {
  let text: string
  if (e instanceof KeyboardEvent) {
    const key = e.key.length === 1 ? (e.key === ' ' ? 'Space' : '字符') : e.key
    const mods = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Meta'].filter(Boolean).join('+')
    text = `${e.type} key=${key}${mods ? ` mods=${mods}` : ''} code=${e.code} keyCode=${e.keyCode} composing=${e.isComposing}`
  } else {
    text = e.type
  }
  queue.push(`按键诊断 ${text} 目标=${where(e.target)} 已拦=${e.defaultPrevented} ${state()}`)
  if (!timer) timer = setTimeout(flush, 500)
}

/** Logs a step alongside the key events while recording, such as a command
 *  run or the composer closing. */
export function diagNote(text: string) {
  if (!on) return
  queue.push(`按键诊断 ${text} ${state()}`)
  if (!timer) timer = setTimeout(flush, 500)
}

const EVENTS = ['keydown', 'keyup', 'compositionstart', 'compositionend']

/** Toggles recording and returns whether it is now on. `describe` adds the
 *  app's state (mode, overlay) to each line. */
export function toggleKeyDiag(describe: () => string): boolean {
  on = !on
  state = describe
  for (const type of EVENTS) {
    // Listen in the capture phase, before anything in the page can stop the
    // event. The bubble-phase listener shows whether something did.
    if (on) {
      window.addEventListener(type, record, true)
      window.addEventListener(type, bubbled)
    } else {
      window.removeEventListener(type, record, true)
      window.removeEventListener(type, bubbled)
    }
  }
  if (!on) flush()
  return on
}

function bubbled(e: Event) {
  if (e instanceof KeyboardEvent && e.type === 'keydown' && e.key.length > 1) {
    queue.push(`按键诊断 ↑冒泡到窗口 key=${e.key} 已拦=${e.defaultPrevented} ${state()}`)
    if (!timer) timer = setTimeout(flush, 500)
  }
}
