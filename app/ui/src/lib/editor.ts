// Composer edits to the rich-text editor besides typing. Images are inserted
// at a size suitable for mail, at the cursor or at the drop point.
import type { Editor } from '@tiptap/core'

/** Maximum width of an inserted image. Wider images are scaled down to it,
 *  because a full-size phone screenshot fills several screens and Outlook
 *  does not scale it down. */
const MAX_WIDTH = 640

export function readImage(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(String(reader.result))
    reader.onerror = () => reject(reader.error)
    reader.readAsDataURL(file)
  })
}

/** Returns the image's attributes, with a width and height if it is too
 *  wide. */
function sized(src: string): Promise<{ src: string; width?: number; height?: number }> {
  return new Promise((resolve) => {
    const img = new Image()
    img.onload = () => {
      const w = img.naturalWidth
      const h = img.naturalHeight
      if (w > MAX_WIDTH && h > 0) resolve({ src, width: MAX_WIDTH, height: Math.round((h * MAX_WIDTH) / w) })
      else resolve({ src })
    }
    img.onerror = () => resolve({ src })
    img.src = src
  })
}

/** Inserts images at the cursor, or at window point (`x`, `y`) when they
 *  were dropped there. */
export async function insertImages(editor: Editor, srcs: string[], at?: { x: number; y: number }) {
  const images = await Promise.all(srcs.map(sized))
  const content = images.map((attrs) => ({ type: 'image', attrs }))
  const pos = at ? editor.view.posAtCoords({ left: at.x, top: at.y })?.pos : undefined
  const chain = editor.chain().focus()
  if (pos != null) chain.insertContentAt(pos, content).run()
  else chain.insertContent(content).run()
}

/** Returns whether window point (`x`, `y`) is over the editor's text. */
export function overEditor(editor: Editor, x: number, y: number): boolean {
  const r = (editor.view.dom.closest('.editor') ?? editor.view.dom).getBoundingClientRect()
  return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

const IMAGE = /\.(png|jpe?g|gif|webp|bmp)$/i

export function isImagePath(path: string): boolean {
  return IMAGE.test(path)
}
