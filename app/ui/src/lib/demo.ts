// Demo mailbox for screenshots. The mock uses it instead of its test data
// when the page is opened with `?demo`. See scripts/screenshot.mjs.

import type { ListRow } from './api'

/** Whether the page was opened with `?demo`. */
export const DEMO = new URLSearchParams(location.search).has('demo')

/** Addresses of the two mock accounts in the demo. */
export const DEMO_ACCOUNTS = ['me@outlook.com', 'me@gmail.com']

const OUTLOOK = 1
const GMAIL = 11

interface Mail {
  /** Minutes before the demo's current time. */
  ago: number
  inbox: number
  name: string
  addr: string
  subject: string
  snippet: string
  read?: boolean
  flagged?: boolean
  attachments?: boolean
  /** Plain-text body. Lines starting with `>` are shown as a quote. */
  body?: string
}

const GITHUB = ['GitHub', 'notifications@github.com']

const MAILS: Mail[] = [
  {
    ago: 18,
    inbox: GMAIL,
    name: 'Jonas Weber',
    addr: 'jonas.weber@example.org',
    subject: 'Re: Offline sending and the outbox',
    snippet: 'I tried the latest build. Going offline in the middle of a send works now.',
    read: true,
    body: `Hi,

I tried the latest build. Going offline in the middle of a send works now: the message waits in the outbox and goes out as soon as the connection is back. Drafts survive a restart too.

One thing I noticed: after the laptop wakes from sleep, it takes a few seconds before new mail shows up again. Is that the reconnect backoff?

Jonas

> On Dec 4, 2026, at 22:10, me@gmail.com wrote:
> Sending now goes through a local outbox, so nothing is lost when the
> connection drops. Could you give it a try?
`,
  },
  {
    ago: 63,
    inbox: GMAIL,
    name: GITHUB[0],
    addr: GITHUB[1],
    subject: '[octo-org/octo-repo] Handle UIDVALIDITY changes during sync (#57)',
    snippet: '2 new commits pushed. View it on GitHub.',
  },
  {
    ago: 155,
    inbox: OUTLOOK,
    name: 'Priya Raman',
    addr: 'priya@example.net',
    subject: 'French translation of the settings page',
    snippet: 'Here is a first pass at the French strings. A few labels are longer than the English ones.',
    attachments: true,
  },
  {
    ago: 288,
    inbox: GMAIL,
    name: 'Google',
    addr: 'no-reply@accounts.google.com',
    subject: 'Security alert',
    snippet: 'yoji was granted access to your Google Account.',
    read: true,
  },
  {
    ago: 370,
    inbox: GMAIL,
    name: GITHUB[0],
    addr: GITHUB[1],
    subject: '[octo-org/octo-repo] Release v0.9.0',
    snippet: 'Search across all accounts, faster startup, and a new keymap file.',
    read: true,
  },
  {
    ago: 630,
    inbox: OUTLOOK,
    name: 'Sam Ortiz',
    addr: 'sam.ortiz@example.com',
    subject: 'Re: Keyboard shortcuts for moving mail',
    snippet: 'Single-key shortcuts would be great, as long as they can be remapped.',
    read: true,
    flagged: true,
  },
  {
    ago: 1365,
    inbox: GMAIL,
    name: GITHUB[0],
    addr: GITHUB[1],
    subject: '[octo-org/octo-repo] Attachments with RFC 2231 names show as "noname" (#55)',
    snippet: 'The file name is split over several parameters with a charset.',
    read: true,
  },
  {
    ago: 1570,
    inbox: OUTLOOK,
    name: 'Lena Novak',
    addr: 'lena@example.org',
    subject: 'Notes from the IMAP server testing',
    snippet: 'Here are my notes from testing against the different servers. Most of it works.',
    read: true,
    attachments: true,
  },
  {
    ago: 2920,
    inbox: OUTLOOK,
    name: 'Tom Becker',
    addr: 'tom.becker@example.com',
    subject: 'Re: Threading for mailing lists',
    snippet: 'Grouping by References works for most lists. Some of them rewrite the subject.',
    read: true,
  },
  {
    ago: 3010,
    inbox: GMAIL,
    name: GITHUB[0],
    addr: GITHUB[1],
    subject: '[octo-org/octo-repo] Run CI on Windows (#53)',
    snippet: 'Merged into main.',
    read: true,
  },
  {
    ago: 4400,
    inbox: OUTLOOK,
    name: 'Priya Raman',
    addr: 'priya@example.net',
    subject: 'Re: Address book sync with CardDAV',
    snippet: 'The contacts from the server show up now, including the groups.',
    read: true,
  },
  {
    ago: 5800,
    inbox: OUTLOOK,
    name: 'Microsoft account team',
    addr: 'account-security-noreply@accountprotection.microsoft.com',
    subject: 'New app(s) connected to your Microsoft account',
    snippet: 'yoji connected to the Microsoft account me@outlook.com.',
    read: true,
  },
  {
    ago: 7300,
    inbox: OUTLOOK,
    name: 'Tom Becker',
    addr: 'tom.becker@example.com',
    subject: 'Threading for mailing lists',
    snippet: 'Long threads on mailing lists split into several conversations.',
    read: true,
  },
]

const escape = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')

/** Renders a plain-text body the way the reader receives it. */
function plain(body: string): string {
  const lines = body.split('\n').map((l) => (l.startsWith('>') ? `<span class="yoji-quote">${escape(l)}</span>` : escape(l)))
  return `<div class="yoji-text">${lines.join('\n')}</div>`
}

/** Returns the demo mail as of `now` (Unix seconds). */
export function demoMessages(now: number): { row: ListRow; html: string; text: boolean }[] {
  return MAILS.map((m, i) => ({
    row: {
      location_id: 3001 + i,
      message_id: 3001 + i,
      thread_id: 3001 + i,
      mailbox_id: m.inbox,
      date: now - m.ago * 60,
      from_name: m.name,
      from_addr: m.addr,
      subject: m.subject,
      snippet: m.snippet,
      flags: (m.read ? 1 : 0) | (m.flagged ? 4 : 0),
      has_attachments: !!m.attachments,
      pending: false,
      from_inbox: false,
      size: 4000 + m.snippet.length * 50 + (m.attachments ? 120_000 : 0),
    },
    html: plain(m.body ?? m.snippet),
    text: true,
  }))
}
