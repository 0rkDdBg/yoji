// yoji's helper script inside the message frame. It is the only script that
// runs there.
//
// The frame is sandboxed with allow-scripts only, so it has an opaque origin
// and cannot reach the app. This script reports link clicks and key presses
// to the parent, which decides what to do, and scrolls when the parent asks.
'use strict'

const post = (msg) => parent.postMessage(msg, '*')

function linkOf(node) {
  const a = node && node.closest ? node.closest('a[href]') : null
  return a ? a.getAttribute('href') || '' : null
}

// Returns the link text, so the app can detect a link whose text names one
// site while it leads to another.
function textOf(node) {
  const a = node && node.closest ? node.closest('a[href]') : null
  return a ? a.textContent.trim().slice(0, 300) : ''
}

// Send every click and middle click on a link to the app. The frame itself
// never navigates.
for (const type of ['click', 'auxclick']) {
  document.addEventListener(
    type,
    (e) => {
      const href = linkOf(e.target)
      if (href !== null) {
        e.preventDefault()
        e.stopPropagation()
        // Of the other buttons only the middle one opens the link. The
        // right one is for the context menu.
        if (type === 'auxclick' && e.button !== 1) return
        post({ type: 'yoji:link', href, text: textOf(e.target) })
      }
    },
    true,
  )
}

// Report the link under the pointer so the app can show its target, as a
// browser's status bar does.
let over = null
function hover(href, node) {
  if (href === over) return
  over = href
  post({ type: 'yoji:hover', href, text: href === null ? '' : textOf(node) })
}
document.addEventListener('mouseover', (e) => hover(linkOf(e.target), e.target), true)
document.documentElement.addEventListener('mouseleave', () => hover(null, null))

// On right click the app shows its own context menu (open or copy the link,
// copy the selection) instead of the webview's.
document.addEventListener(
  'contextmenu',
  (e) => {
    e.preventDefault()
    post({
      type: 'yoji:menu',
      x: e.clientX,
      y: e.clientY,
      href: linkOf(e.target),
      text: textOf(e.target),
      selection: String(getSelection() || '').slice(0, 200000),
    })
  },
  true,
)

// The mouse back button leaves the message.
document.addEventListener(
  'mouseup',
  (e) => {
    if (e.button !== 3) return
    e.preventDefault()
    post({ type: 'yoji:back' })
  },
  true,
)

// Report signs that the message is being read, not only glanced at in the
// preview: a click in it, or scrolling down it. The app decides what counts
// as reading.
let engagedAt = 0
function engaged() {
  const now = Date.now()
  if (now - engagedAt < 1000) return
  engagedAt = now
  post({ type: 'yoji:engaged' })
}
document.addEventListener('pointerdown', engaged, true)
addEventListener('scroll', () => scrollY > 100 && engaged(), { passive: true })

// Forward keys to the app so shortcuts work while the frame has focus.
// Plain keys have their default action prevented, because the app drives
// scrolling. Keys with Ctrl or Cmd keep it, so copying a selection still
// works.
document.addEventListener(
  'keydown',
  (e) => {
    if (e.isComposing || e.key === 'Process') return
    if (['Shift', 'Control', 'Alt', 'Meta'].includes(e.key)) return
    if (!e.ctrlKey && !e.metaKey) e.preventDefault()
    const focused = linkOf(document.activeElement)
    if (e.key === 'Enter' && focused !== null) {
      post({ type: 'yoji:link', href: focused, text: textOf(document.activeElement) })
      return
    }
    const message = { type: 'yoji:key', key: e.key, ctrl: e.ctrlKey, alt: e.altKey, meta: e.metaKey, shift: e.shiftKey }
    const selection = selected()
    post(selection ? { ...message, selection } : message)
  },
  true,
)

/** Returns the selected text, which a reply started from the keyboard
 *  quotes on its own. A find match that was selected because highlights are
 *  unavailable does not count. */
function selected() {
  const s = getSelection()
  if (!s || s.isCollapsed || !s.rangeCount) return ''
  const r = s.getRangeAt(0)
  const f = foundSelected
  if (f && r.startContainer === f.startContainer && r.startOffset === f.startOffset && r.endContainer === f.endContainer && r.endOffset === f.endOffset) return ''
  const text = String(s)
  return text.trim() ? text.slice(0, 100000) : ''
}

// Fold away the earlier mail that a reply quotes at its end, since it is
// already in the conversation. Only a quote at the very end of the message
// is folded, after the reply's "… wrote:" / "…写道：" line. A forwarded
// message is the subject of the mail and stays expanded.
const REPLY = /(wrote|写道)\s*[:：]?\s*$/i
const FORWARD = /forwarded message|转发/i
const folds = []

function shows(node) {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent.trim() !== ''
  if (node.nodeType !== Node.ELEMENT_NODE) return false
  return node.matches('img, hr, table') || node.textContent.trim() !== '' || !!node.querySelector('img, hr, table')
}

/** Returns the length of the text after `node`, or Infinity if an image or
 *  table follows. */
function after(node) {
  let length = 0
  for (let n = node; n && n !== document.body; n = n.parentNode) {
    for (let next = n.nextSibling; next; next = next.nextSibling) {
      if (!shows(next)) continue
      if (next.nodeType === Node.ELEMENT_NODE && (next.matches('img, table') || next.querySelector('img, table'))) {
        return Infinity
      }
      length += next.textContent.trim().length
    }
  }
  return length
}

const isLast = (node) => after(node) === 0

function isReply(text) {
  const t = (text || '').trim()
  return REPLY.test(t) && !FORWARD.test(t)
}

/** Hides `nodes` (siblings, in order) behind a toggle button. */
function fold(nodes) {
  const box = document.createElement('div')
  box.className = 'yoji-fold'
  const button = document.createElement('button')
  button.type = 'button'
  const inner = document.createElement('div')
  inner.className = 'yoji-folded'
  nodes[0].parentNode.insertBefore(box, nodes[0])
  for (const n of nodes) inner.appendChild(n)
  box.append(button, inner)
  const label = () => (button.textContent = box.classList.contains('yoji-open') ? '收起引用的旧邮件' : '··· 引用的旧邮件')
  label()
  button.addEventListener('click', () => {
    box.classList.toggle('yoji-open')
    label()
  })
  folds.push({ box, label })
}

/** Returns the nodes from the quote's attribution line through `quote`. */
function withAttribution(quote) {
  let prev = quote.previousSibling
  const between = []
  while (prev && !shows(prev)) {
    between.unshift(prev)
    prev = prev.previousSibling
  }
  if (!prev) return null
  if (prev.nodeType === Node.TEXT_NODE) {
    // For "hello\nOn … wrote:\n", take only the last line.
    const text = prev.textContent.replace(/\s+$/, '')
    const start = text.lastIndexOf('\n') + 1
    if (!isReply(text.slice(start))) return null
    if (start > 0) prev = prev.splitText(start)
  } else if (!isReply(prev.textContent.slice(-300))) {
    return null
  }
  return [prev, ...between, quote]
}

function foldQuotes() {
  const body = document.body
  if (!body) return
  // Replies in Gmail's markup, which yoji also writes, mark the whole quote.
  // A signature may follow it, but a reply written below the quote may not.
  for (const box of body.querySelectorAll('div.gmail_quote')) {
    if (box.parentElement.closest('.gmail_quote, blockquote')) continue
    const who = box.querySelector('.gmail_attr')
    if (who && isReply(who.textContent) && after(box) <= 200) {
      fold([box])
      return
    }
  }
  // Other HTML mail: a blockquote at the end, after its attribution line.
  const quotes = [...body.querySelectorAll('blockquote')].filter((q) => !q.parentElement.closest('blockquote'))
  const quote = quotes[quotes.length - 1]
  if (quote && isLast(quote)) {
    const nodes = withAttribution(quote)
    if (nodes) {
      fold(nodes)
      return
    }
  }
  // Plain text: the quoted lines at the end.
  const text = body.querySelector('.yoji-text')
  if (text) {
    const run = []
    let n = text.lastChild
    while (n && (!shows(n) || (n.nodeType === Node.ELEMENT_NODE && n.matches('span.yoji-quote')))) {
      run.unshift(n)
      n = n.previousSibling
    }
    const first = run.findIndex((x) => x.nodeType === Node.ELEMENT_NODE)
    if (first >= 0) {
      const nodes = withAttribution(run[first])
      if (nodes) fold([...nodes, ...run.slice(first + 1)])
    }
  }
}

// Remote images start as yoji-img:N placeholders, since the frame never
// fetches anything itself. Those shaped like tracking pixels are removed
// here. The app is told which ones are worth fetching and sends them back as
// data: URLs. This runs before quote folding, which hides some images.
function tiny(v) {
  const n = parseFloat(v)
  return !Number.isNaN(n) && n <= 2
}

function pixel(img) {
  if (tiny(img.getAttribute('width')) || tiny(img.getAttribute('height'))) return true
  if (tiny(img.style.width) || tiny(img.style.height)) return true
  const st = getComputedStyle(img)
  if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) return true
  return img.getClientRects().length === 0
}

function remoteImages() {
  const want = new Set()
  let pixels = 0
  for (const img of document.querySelectorAll('img[src^="yoji-img:"]')) {
    const n = Number(img.getAttribute('src').slice('yoji-img:'.length))
    if (!Number.isInteger(n) || n < 0) continue
    if (pixel(img)) {
      img.remove()
      pixels++
    } else {
      want.add(n)
    }
  }
  post({ type: 'yoji:remote', want: [...want], pixels })
}

const IMAGE = /^data:image\/(png|jpeg|gif|webp|avif|bmp|x-icon);base64,[A-Za-z0-9+/=]+$/

// A URL or a hash has no break opportunity and would push its table past
// the frame, so only these may break anywhere (see FRAME_CSS in
// Reader.svelte).
const LONG = /[!-~]{30,}/

function breakLongWords() {
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    if (n.parentElement && LONG.test(n.data)) n.parentElement.classList.add('yoji-long')
  }
}

document.addEventListener('DOMContentLoaded', () => {
  breakLongWords()
  remoteImages()
  foldQuotes()
  // The app can now send its requests for this message, such as a find in
  // progress.
  post({ type: 'yoji:ready' })
})

// Find in message. The app owns the search field. The frame highlights the
// matches and reports how many there are.
const MOST_FOUND = 2000
let found = []
let foundAt = -1
let foundFor = ''
/** The match that was selected to show it when highlights are unavailable. */
let foundSelected = null

function matches(query) {
  const out = []
  const q = query.toLowerCase()
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
  for (let n = walk.nextNode(); n && out.length < MOST_FOUND; n = walk.nextNode()) {
    const lower = n.data.toLowerCase()
    // A letter whose lowercase form is longer would shift every later offset.
    const text = lower.length === n.data.length ? lower : n.data
    let at = text.indexOf(q)
    if (at < 0) continue
    // Skip folded content and yoji's own labels.
    const el = n.parentElement
    if (!el || !el.getClientRects().length || el.closest('.yoji-hints, .yoji-fold > button')) continue
    for (; at >= 0 && out.length < MOST_FOUND; at = text.indexOf(q, at + q.length)) {
      const r = document.createRange()
      r.setStart(n, at)
      r.setEnd(n, at + q.length)
      out.push(r)
    }
  }
  return out
}

function markFound() {
  const marks = typeof Highlight === 'function' && typeof CSS !== 'undefined' && CSS.highlights
  const at = found[foundAt]
  if (marks) {
    marks.delete('yoji-find')
    marks.delete('yoji-find-at')
    if (found.length) marks.set('yoji-find', new Highlight(...found))
    if (at) {
      const one = new Highlight(at)
      one.priority = 1
      marks.set('yoji-find-at', one)
    }
  } else {
    // Without highlights, select the current match instead.
    const selection = getSelection()
    if (selection) {
      selection.removeAllRanges()
      if (at) selection.addRange(at)
      foundSelected = at ?? null
    }
  }
  if (at) {
    const box = at.getBoundingClientRect()
    if (box.top < 40 || box.bottom > innerHeight - 40) scrollBy({ top: box.top - innerHeight / 3, behavior: 'instant' })
  }
}

function find(query, step) {
  if (!query) {
    found = []
    foundAt = -1
    foundFor = ''
    markFound()
    return
  }
  if (query !== foundFor || !step) {
    found = matches(query)
    foundFor = query
    // Start at the first match that is not above the viewport.
    foundAt = found.findIndex((r) => r.getBoundingClientRect().bottom > 0)
    if (foundAt < 0 && found.length) foundAt = 0
  } else if (found.length) {
    foundAt = (foundAt + step + found.length) % found.length
  }
  markFound()
  post({ type: 'yoji:found', count: found.length, at: foundAt, most: found.length >= MOST_FOUND })
}

const LINE = 40

// Link hints for `o`: letter labels on the links in view. The app reads the
// keys, says which labels still match what was typed, and opens the link
// itself.
let hinted = []
let hintBox = null

function linksInView() {
  const out = []
  for (const a of document.querySelectorAll('a[href]')) {
    const href = a.getAttribute('href') || ''
    if (!href || href.startsWith('#')) continue
    const r = [...a.getClientRects()].find(
      (r) => r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth,
    )
    if (r) out.push({ href, text: a.textContent.trim().slice(0, 300), left: r.left + scrollX, top: r.top + scrollY })
  }
  return out
}

function showHints(labels, typed) {
  if (hintBox) hintBox.remove()
  hintBox = document.createElement('div')
  hintBox.className = 'yoji-hints'
  hinted.forEach((link, i) => {
    const label = labels[i]
    if (typeof label !== 'string' || !label.startsWith(typed)) return
    const tag = document.createElement('span')
    tag.className = 'yoji-hint'
    tag.style.left = `${link.left}px`
    tag.style.top = `${link.top}px`
    if (typed) {
      const done = document.createElement('i')
      done.textContent = typed
      tag.append(done)
    }
    tag.append(label.slice(typed.length))
    hintBox.append(tag)
  })
  document.documentElement.append(hintBox)
}

function clearHints() {
  if (hintBox) hintBox.remove()
  hintBox = null
  hinted = []
}

window.addEventListener('message', (e) => {
  if (e.source !== parent) return
  const m = e.data
  if (m && m.type === 'yoji:image' && Number.isInteger(m.index) && typeof m.data === 'string') {
    if (!IMAGE.test(m.data)) return
    // An image denser than CSS pixels (an SVG rendered as a PNG) is shown at
    // its CSS size.
    const dense = typeof m.density === 'number' && m.density > 0 && m.density !== 1
    for (const img of document.querySelectorAll(`img[src="yoji-img:${m.index}"]`)) {
      if (dense) {
        img.removeAttribute('src')
        img.srcset = `${m.data} ${m.density}x`
      } else img.src = m.data
    }
    return
  }
  if (m && m.type === 'yoji:hints') {
    hinted = linksInView()
    post({ type: 'yoji:hints', links: hinted.map(({ href, text }) => ({ href, text })) })
    return
  }
  if (m && m.type === 'yoji:hints-show' && Array.isArray(m.labels) && typeof m.typed === 'string') {
    showHints(m.labels, m.typed)
    return
  }
  if (m && m.type === 'yoji:hints-clear') {
    clearHints()
    return
  }
  if (m && m.type === 'yoji:find' && typeof m.query === 'string') {
    find(m.query.slice(0, 200), m.step === 1 || m.step === -1 ? m.step : 0)
    return
  }
  if (m && m.type === 'yoji:zoom' && typeof m.factor === 'number' && m.factor >= 0.3 && m.factor <= 5) {
    document.documentElement.style.zoom = String(m.factor)
    return
  }
  if (m && m.type === 'yoji:quotes') {
    const open = !folds.some((f) => f.box.classList.contains('yoji-open'))
    for (const f of folds) {
      f.box.classList.toggle('yoji-open', open)
      f.label()
    }
    post({ type: 'yoji:quotes', folds: folds.length })
    return
  }
  if (!m || m.type !== 'yoji:scroll') return
  const el = document.scrollingElement || document.documentElement
  if (typeof m.lines === 'number') el.scrollBy({ top: m.lines * LINE, behavior: 'instant' })
  else if (typeof m.pages === 'number') el.scrollBy({ top: m.pages * window.innerHeight, behavior: 'instant' })
  else if (m.to === 'top') el.scrollTo({ top: 0, behavior: 'instant' })
  else if (m.to === 'bottom') el.scrollTo({ top: el.scrollHeight, behavior: 'instant' })
})
