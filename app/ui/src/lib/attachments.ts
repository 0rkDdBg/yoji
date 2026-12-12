// Attachment features beyond opening and saving, and the composer's check for
// a forgotten attachment.

import type { Attachment } from './api'

const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/jpg', 'image/gif', 'image/webp', 'image/bmp', 'image/svg+xml', 'image/x-icon', 'image/avif']
const IMAGE_EXTS = ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg', 'ico', 'avif']
const TEXT_TYPES = ['application/json', 'application/xml', 'application/x-yaml', 'application/yaml']
const TEXT_EXTS = [
  'txt', 'text', 'log', 'csv', 'tsv', 'md', 'markdown', 'json', 'xml', 'yaml', 'yml', 'toml', 'ini', 'cfg', 'conf',
  'diff', 'patch', 'html', 'htm', 'css', 'js', 'ts', 'py', 'rs', 'go', 'java', 'kt', 'swift', 'c', 'h', 'cpp', 'hpp',
  'cs', 'rb', 'php', 'sh', 'sql', 'vcf', 'ics', 'srt',
]

/** Returns whether the attachment can be previewed in yoji. Matches `kind` in
 *  src-tauri/src/attachments.rs. */
export function previewable(a: Pick<Attachment, 'content_type' | 'name'>): boolean {
  const ct = a.content_type.trim().toLowerCase()
  const ext = a.name?.toLowerCase().split('.').pop() ?? ''
  if (IMAGE_TYPES.includes(ct) || ct === 'application/pdf' || ct.startsWith('text/') || TEXT_TYPES.includes(ct)) return true
  if (!ct || ct === 'application/octet-stream' || ct === 'application/x-download') {
    return IMAGE_EXTS.includes(ext) || ext === 'pdf' || TEXT_EXTS.includes(ext)
  }
  return false
}

/** Words that indicate a file is attached to the mail. */
const ATTACHED = /附件|附上|附带|随信附|见附|附图|附表|附档|添付|\battach(?:ed|es|ment|ments|ing)?\b|\benclosed?\b/i

/** Returns the text the user wrote, without the quoted part. In an HTML body
 *  the quote is a blockquote, and in plain text its lines start with ">".
 *  HTML is returned as plain text. */
export function ownText(body: string, plain: boolean): string {
  if (plain) return body.split('\n').filter((l) => !l.trimStart().startsWith('>')).join('\n')
  const doc = new DOMParser().parseFromString(body, 'text/html')
  doc.querySelectorAll('blockquote').forEach((q) => q.remove())
  return doc.body.textContent ?? ''
}

/** Returns whether the mail mentions an attachment, either in the text the
 *  user wrote or in the subject of a new message. A reply's subject comes
 *  from the original mail. */
export function mentionsAttachment(subject: string | null, text: string): boolean {
  return ATTACHED.test(text) || (subject !== null && ATTACHED.test(subject))
}
