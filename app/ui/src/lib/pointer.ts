// Pointer-based dragging. HTML drag and drop is not used because the window
// handles it for files dropped from outside, and on Windows the webview then
// receives none of it. The pointer is captured so that a drag continues over
// the reading frame, which would otherwise swallow the events.

/** Makes a divider draggable sideways. `move` receives the pointer's x during
 *  the drag, `end` runs on release, and `reset` runs on a double click. */
export function slide(node: HTMLElement, on: { move: (x: number) => void; end: () => void; reset: () => void }) {
  function down(e: PointerEvent) {
    if (e.button !== 0) return
    node.setPointerCapture(e.pointerId)
    node.classList.add('sliding')
    e.preventDefault()
  }
  function move(e: PointerEvent) {
    if (node.hasPointerCapture(e.pointerId)) on.move(e.clientX)
  }
  function up(e: PointerEvent) {
    if (!node.hasPointerCapture(e.pointerId)) return
    node.releasePointerCapture(e.pointerId)
    node.classList.remove('sliding')
    on.end()
  }
  const reset = () => on.reset()
  node.addEventListener('pointerdown', down)
  node.addEventListener('pointermove', move)
  node.addEventListener('pointerup', up)
  node.addEventListener('pointercancel', up)
  node.addEventListener('dblclick', reset)
  return {
    destroy() {
      node.removeEventListener('pointerdown', down)
      node.removeEventListener('pointermove', move)
      node.removeEventListener('pointerup', up)
      node.removeEventListener('pointercancel', up)
      node.removeEventListener('dblclick', reset)
    },
  }
}

/** Distance the pointer must move before a press on a row becomes a drag. */
const SLACK = 6

export interface Carry {
  /** Called when the press becomes a drag. */
  start: (x: number, y: number) => void
  /** Called with the pointer position and the element under it. */
  move: (x: number, y: number, under: Element | null) => void
  /** Called on release (`drop`), or on cancel by Escape or a lost pointer. */
  end: (drop: boolean) => void
}

/** Handles a press on a node that may become a drag of the item it
 *  represents. Returns the handler for the node's `pointerdown`. The click
 *  that ends a drag is swallowed. */
export function carry(on: Carry): (e: PointerEvent) => void {
  return (e) => {
    if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey) return
    const node = e.currentTarget as HTMLElement
    if ((e.target as HTMLElement).closest('button')) return
    const [x0, y0, id] = [e.clientX, e.clientY, e.pointerId]
    let dragging = false

    const move = (m: PointerEvent) => {
      if (m.pointerId !== id) return
      if (!dragging) {
        if (Math.hypot(m.clientX - x0, m.clientY - y0) < SLACK) return
        dragging = true
        node.setPointerCapture(id)
        on.start(m.clientX, m.clientY)
      }
      on.move(m.clientX, m.clientY, document.elementFromPoint(m.clientX, m.clientY))
    }
    const stop = (drop: boolean) => {
      removeEventListener('pointermove', move, true)
      removeEventListener('pointerup', up, true)
      removeEventListener('pointercancel', cancel, true)
      removeEventListener('keydown', key, true)
      node.removeEventListener('lostpointercapture', cancel)
      if (!dragging) return
      dragging = false
      if (node.hasPointerCapture(id)) node.releasePointerCapture(id)
      // Swallow the click that follows a release on the row the drag began on.
      const swallow = (c: MouseEvent) => c.stopPropagation()
      addEventListener('click', swallow, { capture: true, once: true })
      setTimeout(() => removeEventListener('click', swallow, true), 0)
      on.end(drop)
    }
    const up = () => stop(true)
    const cancel = () => stop(false)
    const key = (k: KeyboardEvent) => {
      if (k.key !== 'Escape' || !dragging) return
      k.preventDefault()
      k.stopPropagation()
      stop(false)
    }
    // Listen on the window until the drag begins, because a quick pull leaves
    // the row before it has moved far enough to count.
    addEventListener('pointermove', move, true)
    addEventListener('pointerup', up, true)
    addEventListener('pointercancel', cancel, true)
    addEventListener('keydown', key, true)
    node.addEventListener('lostpointercapture', cancel)
  }
}
