// Mock of the Rust side for when the UI runs in a plain browser: a 163 and a
// Gmail account with sample mail, actions that change it, and undo.

import defaultKeymap from '../../../src-tauri/default-keymap.toml?raw'
import { DEMO, DEMO_ACCOUNTS, demoMessages } from './demo'
import { DEFAULT_SORT, compareRows, type Sort } from './sort'
import type {
  AccountView,
  Addr,
  Contact,
  CryptoKey,
  DavServer,
  Draft,
  DraftEdit,
  DraftView,
  Invite,
  Keymap,
  ListRow,
  MailboxView,
  MessageView,
  OutboxRow,
  Person,
  Provider,
  SearchView,
  SecurityNote,
  Template,
  Undone,
} from './api'

type Handler = (payload: unknown) => void

const handlers = new Map<string, Set<Handler>>()

let mockProxy: string | null = null
let mockAutostart = false
/** The sample view.toml and rules.toml, as written by the settings window. */
const mockView = {
  // Simulates view.toml with the value the page last read, which is
  // remembered in localStorage.
  ui: { lang: localStorage.getItem('yoji.lang') ?? 'auto', pinyin: 'full' },
  accounts: { bar: true, tag: 'right', colors: {} as Record<string, string> },
  compose: { undo_send: 10, vim: false },
  window: { background: true },
  update: { check: true, url: '' },
}
const mockViewDefaults = JSON.parse(JSON.stringify(mockView))
mockViewDefaults.ui.lang = 'auto'
const mockNotify = { enabled: true, max_cards: 3 }
const mockNotifyDefaults = { ...mockNotify }
function mockRules() {
  return {
    path: '（示例模式）/rules.toml',
    error: null,
    filters: [
      { when: ['from:notifications@github.com subject:ci'], account: null, does: '移到「GitHub」，标为已读' },
      { when: ['from:@taobao.com', 'from:@jd.com'], account: 'lilei@163.com', does: '归档' },
    ],
    never_junk: 1,
    notify: { ...mockNotify },
  }
}
/** Sets `keys` of `root` to `value`, or back to the value in `defaults` when
 *  `value` is null. */
function mockSet(root: Record<string, unknown>, defaults: Record<string, unknown>, keys: string[], value: unknown) {
  let t = root
  let d: Record<string, unknown> | undefined = defaults
  for (const k of keys.slice(0, -1)) {
    t = t[k] as Record<string, unknown>
    d = d?.[k] as Record<string, unknown> | undefined
    if (!t) throw new Error(`没有 ${keys.join('.')} 这一项`)
  }
  const last = keys[keys.length - 1]
  if (keys[0] === 'ui' && value != null && !['auto', 'zh', 'en'].includes(String(value)))
    throw new Error(`这样改 view.toml 就不对了：unknown variant \`${value}\``)
  if (keys[0] === 'accounts' && keys[1] === 'colors') {
    if (value != null && !/^(orange|teal|purple|magenta|green|brown|#[0-9a-f]{3}|#[0-9a-f]{6})$/i.test(String(value)))
      throw new Error(`这样改 view.toml 就不对了：“${value}” 不是颜色`)
    if (value == null) delete t[last]
    else t[last] = String(value).toLowerCase()
    return
  }
  if (!(last in t)) throw new Error(`这样改 view.toml 就不对了：unknown field \`${last}\``)
  t[last] = value == null ? JSON.parse(JSON.stringify(d?.[last])) : value
}
const mockCharsets = new Map<number, string>()
let mockServerQuery: string | null = null
const MOCK_PNG =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='

function emit(event: string, payload: unknown) {
  for (const h of handlers.get(event) ?? []) setTimeout(() => h(payload), 0)
}

/** Parses just enough TOML for the keymap file: [tables] and "key" = "value"
 *  lines. */
export function parseKeymap(text: string): Record<string, Record<string, string>> {
  const modes: Record<string, Record<string, string>> = {}
  let current: Record<string, string> | null = null
  for (const raw of text.split('\n')) {
    const line = raw.trim()
    if (!line || line.startsWith('#')) continue
    const table = line.match(/^\[([^\]]+)\]$/)
    if (table) {
      current = modes[table[1]] ??= {}
      continue
    }
    const kv = line.match(/^"((?:[^"\\]|\\.)*)"\s*=\s*"((?:[^"\\]|\\.)*)"/)
    if (kv && current) current[kv[1].replace(/\\(.)/g, '$1')] = kv[2].replace(/\\(.)/g, '$1')
  }
  return modes
}

const now = Math.floor(Date.now() / 1000)

const mailboxes: MailboxView[] = [
  { id: 1, account_id: 1, name: '收件箱', role: 'inbox', total: 0, unread: 0 },
  { id: 2, account_id: 1, name: '草稿箱', role: 'drafts', total: 0, unread: 0 },
  { id: 3, account_id: 1, name: '已发送', role: 'sent', total: 0, unread: 0 },
  { id: 7, account_id: 1, name: 'Archives', role: 'archive', total: 0, unread: 0 },
  { id: 4, account_id: 1, name: '已删除', role: 'trash', total: 0, unread: 0 },
  { id: 5, account_id: 1, name: '垃圾邮件', role: 'junk', total: 0, unread: 0 },
  { id: 6, account_id: 1, name: '广告邮件', role: null, total: 0, unread: 0 },
  { id: 8, account_id: 1, name: '订阅邮件', role: null, total: 0, unread: 0 },
  { id: 11, account_id: 2, name: '收件箱', role: 'inbox', total: 0, unread: 0 },
  { id: 12, account_id: 2, name: '草稿箱', role: 'drafts', total: 0, unread: 0 },
  { id: 13, account_id: 2, name: '已发送', role: 'sent', total: 0, unread: 0 },
  { id: 14, account_id: 2, name: '所有邮件', role: 'all', total: 0, unread: 0 },
  { id: 15, account_id: 2, name: '已删除', role: 'trash', total: 0, unread: 0 },
  { id: 16, account_id: 2, name: '垃圾邮件', role: 'junk', total: 0, unread: 0 },
  { id: 17, account_id: 2, name: 'Receipts', role: null, total: 0, unread: 0 },
]

const senders = [
  ['张伟', 'zhangwei@example.com'],
  ['GitHub', 'notifications@github.com'],
  ['信用卡中心', 'service@bank.example.cn'],
  ['李娜', 'lina@example.com'],
  ['Apple', 'no_reply@email.apple.com'],
  ['王芳', 'wangfang@example.org'],
  ['CI', 'ci@example.com'],
  ['陈静', 'chenjing@example.com'],
]
const subjects = [
  '活动通知：周六下午三点分享会',
  '[octo-org/octo-repo] Fix idle timeout after reconnect (#42)',
  '您的信用卡电子账单（2026年10月）',
  '周末一起吃个饭？',
  '您的 Apple 收据',
  'Re: 关于下个季度的预算安排',
  'Weekly build summary: 12 passed, 1 failed',
  '发票已开具，请查收附件',
]

interface MockMessage {
  row: ListRow
  html: string
  text: boolean
}

let nextLocation = 1000
const messages: MockMessage[] = []
for (let i = 0; i < 64; i++) {
  const [name, addr] = senders[i % senders.length]
  const subject = subjects[i % subjects.length] + (i >= subjects.length ? ` (${Math.floor(i / subjects.length)})` : '')
  const mailbox = i < 48 ? 1 : i < 52 ? 3 : i < 56 ? 5 : i < 60 ? 6 : 7
  // The budget mails in the inbox are one conversation.
  const budget = i % 8 === 5 && i < 48
  messages.push({
    row: {
      location_id: nextLocation++,
      message_id: i + 1,
      thread_id: budget ? 9005 : i + 1,
      mailbox_id: mailbox,
      date: now - i * 3600 * 5,
      from_name: name,
      from_addr: addr,
      subject,
      snippet: `这是第 ${i + 1} 封示例邮件的开头，用来看列表里摘要的样子。`,
      flags: (i % 3 === 0 ? 1 : 0) | (i % 7 === 2 ? 4 : 0),
      has_attachments: i % 8 === 7 || i % 8 === 2,
      pending: false,
      from_inbox: false,
      size: 2000 + ((i * 7919) % 97) * 1500 + (i % 8 === 7 || i % 8 === 2 ? 800_000 : 0),
    },
    html: budget
      ? `<div dir="ltr">${name}：第 ${i + 1} 封里的新话，引用的旧邮件折起来了。</div><br><div class="gmail_quote"><div dir="ltr" class="gmail_attr">陈静 &lt;chenjing@example.com&gt; 于2026年10月17日周六 20:30写道：<br></div><blockquote class="gmail_quote" style="margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex">${'<p>上一封邮件里说过的话。</p>'.repeat(8)}</blockquote></div>`
      : i % 5 === 3
        ? `<div class="yoji-text">${name} 你好，\n\n这是一封纯文本邮件，链接 https://example.com/x 应该能点。\n\n<span class="yoji-quote">&gt; 引用的上一封邮件</span>\n</div>`
        : `<div style="font-family: sans-serif"><h2 style="color: #1a73e8">${subject}</h2><p>${name}：</p><p><img src="yoji-img:0" width="120" height="40" alt="商标"><img src="yoji-img:1" width="1" height="1"></p><p>这是 HTML 邮件的正文。<a href="https://github.com/octo-org/octo-repo/pull/42">一个链接</a>，<a href="mailto:${addr}">回信地址</a>。<a href="https://docs.github.com/en/account">github.com/settings</a>，<a href="https://click.tracker.example/c?u=1">https://www.github.com/notifications</a>。</p><table style="border-collapse: collapse"><tr><td style="border: 1px solid #ccc; padding: 4px 8px">项目</td><td style="border: 1px solid #ccc; padding: 4px 8px">金额</td></tr><tr><td style="border: 1px solid #ccc; padding: 4px 8px">十月</td><td style="border: 1px solid #ccc; padding: 4px 8px">¥ 1,234.00</td></tr></table>${'<p>正文段落，用来测试滚动。</p>'.repeat(30)}</div>`,
    text: i % 5 === 3,
  })
}

messages.push({
  row: {
    location_id: nextLocation++,
    message_id: 400,
    thread_id: 9005,
    mailbox_id: 3,
    date: now - 13 * 3600 * 5 - 1800,
    from_name: '我',
    from_addr: 'me@163.com',
    subject: 'Re: 关于下个季度的预算安排',
    snippet: '我在已发送里的回信，也是这个会话的一封。',
    flags: 1,
    has_attachments: false,
    pending: false,
    from_inbox: false,
  },
  html: '<div class="yoji-text">好的，按这个来。\n\n<span class="yoji-quote">&gt; 2026年10月17日，王芳 写道：</span>\n<span class="yoji-quote">&gt; 预算表在附件里。</span>\n</div>',
  text: true,
})

// An .eml file opened from disk. It is in no folder and has a negative id.
messages.push({
  row: {
    location_id: -1,
    message_id: -1,
    thread_id: 0,
    mailbox_id: 0,
    date: now - 40 * 86400,
    from_name: '赵敏',
    from_addr: 'zhaomin@example.org',
    subject: '去年的合同（存档）',
    snippet: null,
    flags: 1,
    has_attachments: false,
    pending: false,
    from_inbox: false,
    size: 18_000,
  },
  html: '<div class="yoji-text">这是一封从 .eml 文件打开的邮件，不在任何文件夹里。\n</div>',
  text: true,
})

/** Messages whose bodies are not fetched yet. Opening one first waits for
 *  "the server". */
const notHere = new Set(messages.filter((m) => m.row.message_id % 9 === 8).map((m) => m.row.message_id))

// The Gmail account's inbox, interleaved with the 163 mail.
const gmailSenders = [
  ['Google', 'no-reply@accounts.google.com'],
  ['Steam', 'noreply@steampowered.com'],
  ['刘洋', 'liuyang@example.com'],
]
for (let i = 0; i < 12; i++) {
  const [name, addr] = gmailSenders[i % gmailSenders.length]
  messages.push({
    row: {
      location_id: nextLocation++,
      message_id: 500 + i,
      thread_id: 500 + i,
      mailbox_id: 11,
      date: now - i * 3600 * 7 - 1800,
      from_name: name,
      from_addr: addr,
      subject: ['Security alert', 'Steam 愿望单中的游戏正在特惠', '下周聚餐地点'][i % 3] + (i >= 3 ? ` (${Math.floor(i / 3)})` : ''),
      snippet: `Gmail 账号里的第 ${i + 1} 封示例邮件。`,
      flags: i % 2 ? 1 : 0,
      has_attachments: false,
      pending: false,
      from_inbox: false,
    },
    html: `<p>${name} 发到 Gmail 的示例邮件 ${i + 1}。</p>`,
    text: false,
  })
}

/** Meeting invitations by message. The first mail is an invitation, and
 *  another cancels one. */
const mockInvites = new Map<number, Invite>([
  [
    1,
    {
      method: 'REQUEST',
      summary: '分享会',
      location: '3 号活动室',
      description: '讲讲离线同步，带上电脑。',
      start: { at: Math.floor(new Date(2026, 11, 5, 15, 0).getTime() / 1000), kind: 'at' },
      end: { at: Math.floor(new Date(2026, 11, 5, 16, 30).getTime() / 1000), kind: 'at' },
      repeats: false,
      cancelled: false,
      organizer: { addr: 'zhangwei@example.com', name: '张伟', partstat: null },
      attendees: [
        { addr: 'me@163.com', name: '李雷', partstat: 'NEEDS-ACTION' },
        { addr: 'hmm@example.com', name: '韩梅梅', partstat: 'ACCEPTED' },
        { addr: 'wangfang@example.org', name: '王芳', partstat: 'TENTATIVE' },
        { addr: 'liuyang@example.com', name: '刘洋', partstat: 'NEEDS-ACTION' },
      ],
      me: 'me@163.com',
      answered: null,
      can_answer: true,
      calendar: '工作日历',
      in_calendar: false,
    },
  ],
  [
    9,
    {
      method: 'CANCEL',
      summary: '每周分享会',
      location: null,
      description: null,
      start: { at: Date.UTC(2026, 10, 29) / 1000, kind: 'day' },
      end: { at: Date.UTC(2026, 10, 30) / 1000, kind: 'day' },
      repeats: true,
      cancelled: true,
      organizer: { addr: 'zhangwei@example.com', name: '张伟', partstat: null },
      attendees: [{ addr: 'me@163.com', name: '李雷', partstat: 'NEEDS-ACTION' }],
      me: 'me@163.com',
      answered: null,
      can_answer: false,
      calendar: '工作日历',
      in_calendar: true,
    },
  ],
])

/** Mailing lists by sender. GitHub supports one-click unsubscribe, Steam only
 *  its web page. */
const mockUnsubscribe: Record<string, MessageView['unsubscribe']> = {
  'notifications@github.com': {
    one_click: 'https://github.com/notifications/unsubscribe-one-click/abc',
    web: 'https://github.com/notifications/unsubscribe-one-click/abc',
    mailto: 'mailto:unsub+abc@reply.github.com?subject=Unsubscribe',
  },
  'noreply@steampowered.com': { one_click: null, web: 'https://store.steampowered.com/account/emailoptout', mailto: null },
}

/** The bank's mail is forged. The server could not verify it, and replies go
 *  to a mailbox elsewhere. */
const FORGED = 'service@bank.example.cn'
const forgedReplyTo = { name: '信用卡中心客服', addr: 'bank-help@qq.example' }
const mockImageSenders = new Set<string>()
let mockEncrypted = false

/** Keys: the user's own, and 张伟's. 张伟 signs his mail, and 王芳 sends hers
 *  encrypted. */
const mockKeys: CryptoKey[] = [
  { fingerprint: 'A1B2C3D4E5F60718293A4B5C6D7E8F9011223344', kind: 'pgp', label: '李雷 <me@163.com>', addrs: ['me@163.com'], secret: true, created: 1788000000, expires: null, source: 'generated' },
  { fingerprint: '0F1E2D3C4B5A69788796A5B4C3D2E1F055667788', kind: 'pgp', label: '张伟 <zhangwei@example.com>', addrs: ['zhangwei@example.com'], secret: false, created: 1780000000, expires: 1829800000, source: 'autocrypt' },
]
function mockSecurity(addr: string | null): SecurityNote | null {
  const key = mockKeys.find((k) => k.addrs.includes(addr ?? ''))
  if (addr === 'zhangwei@example.com')
    return {
      scheme: 'pgp',
      encrypted: false,
      locked: null,
      signature: key
        ? { state: 'good', signer: '张伟', addrs: key.addrs, key: key.fingerprint, note: null }
        : { state: 'unknown', signer: null, addrs: [], key: '87 96A5B4C3D2E1F0', note: null },
      subject: null,
      partial: false,
      other_signer: false,
    }
  if (addr === 'wangfang@example.org')
    return {
      scheme: 'pgp',
      encrypted: true,
      locked: null,
      signature: { state: 'unknown', signer: null, addrs: [], key: 'C0FFEE00DEADBEEF', note: null },
      subject: null,
      partial: false,
      other_signer: false,
    }
  return null
}
function imagesAllowed(addr: string | null): string | null {
  const a = (addr ?? '').toLowerCase()
  if (mockImageSenders.has(a)) return a
  let domain = a.split('@')[1] ?? ''
  while (domain.includes('.')) {
    if (mockImageSenders.has(`@${domain}`)) return `@${domain}`
    domain = domain.slice(domain.indexOf('.') + 1)
  }
  return null
}

const accountOf = (mailbox: number) => mailboxes.find((m) => m.id === mailbox)?.account_id ?? 1

interface Done {
  label: string
  undo: () => void
}
const history: Done[] = []

/** Junk that 163 first filed in the inbox and then moved, after its new-mail
 *  card. */
const tookFromInbox = new Set([53, 54])

function counts() {
  for (const m of mailboxes) {
    m.junk_like = m.role === 'junk' || ['广告邮件', '订阅邮件'].includes(m.name)
    const rows = messages.filter((x) => x.row.mailbox_id === m.id)
    for (const x of rows) x.row.from_inbox = m.role !== 'inbox' && !(x.row.flags & 1) && tookFromInbox.has(x.row.message_id)
    m.total = rows.length
    m.unread = rows.filter((x) => !(x.row.flags & 1)).length
    m.from_inbox = rows.filter((x) => x.row.from_inbox).length
  }
}
counts()

function changed(...ids: number[]) {
  counts()
  for (const mailbox of new Set(ids)) emit('yoji://sync', { kind: 'changed', account: accountOf(mailbox), mailbox })
}

const roleBox = (role: string, account = 1) => {
  const box =
    mailboxes.find((m) => m.role === role && m.account_id === account) ??
    (role === 'archive' ? mailboxes.find((m) => m.role === 'all' && m.account_id === account) : undefined)
  if (!box) throw new Error(`这个账号没有这个文件夹：${role}`)
  return box.id
}

function act(action: string, locations: number[], dest: number | null, quiet = false): number | null {
  const targets = messages.filter((m) => locations.includes(m.row.location_id))
  if (!targets.length) return null
  const before = targets.map((m) => ({ m, flags: m.row.flags, mailbox: m.row.mailbox_id }))
  const flag = (set: number, clear: number) => targets.forEach((m) => (m.row.flags = (m.row.flags | set) & ~clear))
  // Move each message to its own account's folder.
  const move = (role: string) => targets.forEach((m) => (m.row.mailbox_id = roleBox(role, accountOf(m.row.mailbox_id))))
  let label = action
  switch (action) {
    case 'read': flag(1, 0); label = '标为已读'; break
    case 'unread': flag(0, 1); label = '标为未读'; break
    case 'flag': flag(4, 0); label = '加星标'; break
    case 'unflag': flag(0, 4); label = '去掉星标'; break
    case 'delete':
      if (mailboxes.find((b) => b.id === targets[0].row.mailbox_id)?.role === 'trash') {
        targets.forEach((t) => messages.splice(messages.indexOf(t), 1))
        label = '彻底删除'
      } else {
        move('trash')
        label = '删除'
      }
      break
    case 'archive': move('archive'); label = '归档'; break
    case 'junk': move('junk'); label = '移到垃圾邮件'; break
    case 'not_junk': move('inbox'); label = '移回收件箱'; break
    case 'move': {
      const to = mailboxes.find((m) => m.id === dest)
      if (targets.some((t) => accountOf(t.row.mailbox_id) !== to?.account_id)) throw new Error('邮件不能移到另一个账号的文件夹')
      targets.forEach((m) => (m.row.mailbox_id = dest!))
      label = `移动到「${to?.name}」`
      break
    }
    case 'copy': {
      const to = mailboxes.find((m) => m.id === dest)
      const copies = targets.map((m) => ({ ...m, row: { ...m.row, mailbox_id: dest!, location_id: nextLocation++ } }))
      messages.push(...copies)
      history.push({ label: `复制到「${to?.name}」`, undo: () => {} })
      changed(dest!)
      return history.length
    }
  }
  if (targets.length > 1) label += `（${targets.length} 封）`
  if (quiet) {
    changed(...before.map((b) => b.mailbox))
    return null
  }
  history.push({
    label,
    undo: () =>
      before.forEach(({ m, flags, mailbox }) => {
        m.row.flags = flags
        m.row.mailbox_id = mailbox
        if (!messages.includes(m)) messages.push(m)
      }),
  })
  changed(...before.map((b) => b.mailbox), ...targets.map((t) => t.row.mailbox_id))
  return history.length
}

/** Readings of a few characters, enough to try pinyin matching in the
 *  browser. The real matching uses ib-matcher on the Rust side. */
const READINGS: Record<string, [string, string]> = {
  张: ['zhang', 'vh'],
  伟: ['wei', 'ww'],
  李: ['li', 'li'],
  娜: ['na', 'na'],
  王: ['wang', 'wh'],
  芳: ['fang', 'fh'],
  陈: ['chen', 'if'],
  静: ['jing', 'jk'],
  收: ['shou', 'uz'],
  件: ['jian', 'jm'],
  箱: ['xiang', 'xl'],
  会: ['hui', 'hv'],
  议: ['yi', 'yi'],
}

function mockPinyin(pattern: string, item: string, mode: string): boolean {
  const p = pattern.toLowerCase()
  if (item.toLowerCase().includes(p)) return true
  const chars = [...item]
  // The sample readings know only 小鹤双拼 codes, which stand in for every
  // double pinyin scheme.
  if (mode !== 'names') return chars.some((c) => READINGS[c]?.[1] === p)
  const initials = chars.map((c) => READINGS[c]?.[0][0] ?? c.toLowerCase()).join('')
  const full = chars.map((c) => READINGS[c]?.[0] ?? c.toLowerCase()).join('')
  return initials.includes(p) || full.includes(p)
}

const accounts: AccountView[] = [
  { id: 1, email: 'me@163.com', display_name: 'me', auth: 'password', state: 'idle', error: null },
  { id: 2, email: 'me@gmail.com', display_name: 'me', auth: 'google', state: 'idle', error: null },
]

if (DEMO) {
  messages.splice(0, messages.length, ...demoMessages(now))
  Object.assign(accounts[0], { email: DEMO_ACCOUNTS[0], auth: 'microsoft' })
  accounts[1].email = DEMO_ACCOUNTS[1]
  counts()
}

// Browser sign-in: the registered clients, and the pending sign-in, which
// finishes after a moment unless cancelled.
const mockClients = { google: false, microsoft: false }
let mockCancelSignIn: (() => void) | null = null
let mockDefaultMail = false
// The sample address book: what yoji keeps in its contact table.
const people: Person[] = [
  { id: 1, uid: 'p1', name: '张伟', emails: ['zhangwei@example.com', 'zw@work.example.com'], phones: ['138 0000 0000'], org: '示例科技', note: '', groups: ['同事'], book: 1 },
  { id: 2, uid: 'p2', name: '李雷', emails: ['lilei@example.com'], phones: [], org: '', note: '大学同学', groups: ['同学', '邻居'], book: null },
  { id: 3, uid: 'p3', name: '韩梅梅', emails: ['hanmeimei@example.com'], phones: [], org: '', note: '', groups: ['同学'], book: null },
  { id: 4, uid: 'p4', name: 'Alice Chen', emails: ['alice@example.org'], phones: ['+1 555 0100'], org: 'Example Org', note: '', groups: ['同事'], book: 1 },
]

// Address books and calendars on servers: the 163 account's address book, and
// a calendar.
const mockDav: DavServer[] = [
  {
    id: 1,
    kind: 'card',
    account: 1,
    own_secret: false,
    url: 'https://contacts.163.com/',
    username: 'me@163.com',
    synced_at: Math.floor(Date.now() / 1000) - 600,
    error: null,
    books: [{ id: 1, server: 1, url: 'https://contacts.163.com/ab/default/', name: '通讯录', color: null, main: true, count: 2 }],
    email: 'me@163.com',
  },
  {
    id: 2,
    kind: 'cal',
    account: 2,
    own_secret: true,
    url: 'https://dav.example.com/',
    username: 'me',
    synced_at: Math.floor(Date.now() / 1000) - 7200,
    error: null,
    books: [
      { id: 2, server: 2, url: 'https://dav.example.com/cal/work/', name: '工作日历', color: '#3a7bd5', main: true, count: 0 },
      { id: 3, server: 2, url: 'https://dav.example.com/cal/home/', name: '家里', color: '#e0565b', main: false, count: 0 },
    ],
    email: 'me@gmail.com',
  },
]
const mockKnown: Record<string, Partial<Record<'card' | 'cal', string>>> = {
  '163.com': { card: 'https://contacts.163.com/' },
  'gmail.com': {
    card: 'https://www.googleapis.com/carddav/v1/principals/me@gmail.com/lists/default/',
    cal: 'https://apidata.googleusercontent.com/caldav/v2/me@gmail.com/events/',
  },
}
const byName = (a: Person, b: Person) => (!a.name ? 1 : 0) - (!b.name ? 1 : 0) || a.name.localeCompare(b.name, 'zh')
const tidy = (list: string[]) =>
  list.map((x) => x.trim()).filter((x, i, all) => x && all.findIndex((y) => y.toLowerCase() === x.toLowerCase()) === i)
const keepPerson = (p: Person): Person => {
  const emails = tidy(p.emails)
  const bad = emails.find((e) => !/^[^@\s]+@[^@\s]+$/.test(e))
  if (bad) throw new Error(`「${bad}」不是邮箱地址`)
  if (!p.name.trim() && !emails.length) throw new Error('名字和邮箱至少写一个')
  return { ...p, name: p.name.trim(), emails, phones: tidy(p.phones), groups: tidy(p.groups), org: p.org.trim(), note: p.note.trim() }
}

// Composing. Drafts are kept in memory, and sending to an address containing
// "fail" fails.
const drafts = new Map<number, Draft>()
let nextDraft = 1
const allSettings: Record<number, { display_name: string; signature: string; plain: boolean; identities: string }> = {
  1: { display_name: '李雷', signature: '<p>—— 李雷</p>', plain: false, identities: '' },
  2: { display_name: 'Li Lei', signature: '<p>-- Li Lei</p>', plain: false, identities: '' },
}
const settingsOf = (account: number) => (allSettings[account] ??= { display_name: '', signature: '', plain: false, identities: '' })

function draftView(d: Draft): DraftView {
  const email = d.from_addr ?? accounts.find((a) => a.id === d.account_id)?.email ?? ''
  d.crypto ??= null
  d.sign ??= false
  d.encrypt ??= false
  const src = messages.find((m) => m.row.message_id === d.source_id)
  const elsewhere = (d.kind === 'reply' || d.kind === 'reply_all') && src?.row.from_addr === FORGED
  const to = elsewhere ? [...d.to, ...d.cc].filter((t) => t.addr === forgedReplyTo.addr).map((t) => t.addr) : []
  return {
    draft: d,
    quote_preview: d.quote_html,
    from: `${d.from_name || settingsOf(d.account_id).display_name} <${email}>`,
    from_addr: email,
    reply_note: to.length ? { sender: FORGED, to } : null,
  }
}

const PROVIDERS: Record<string, Provider> = {
  '163.com': {
    name: '网易邮箱',
    secret_name: '授权码',
    help: '在网页版 设置 → POP3/SMTP/IMAP 里开启 IMAP 服务，再新增一个授权码。不是登录密码。',
    settings: { imap_host: 'imap.163.com', imap_port: 993, imap_security: 'tls', smtp_host: 'smtp.163.com', smtp_port: 465, smtp_security: 'tls', username: '' },
    oauth: null,
    password: true,
  },
  'gmail.com': {
    name: 'Gmail',
    secret_name: '应用专用密码',
    help: 'Google 账号要先开两步验证，再到 Google 账号 → 安全性 → 应用专用密码 生成一个（16 个字母）。',
    settings: { imap_host: 'imap.gmail.com', imap_port: 993, imap_security: 'tls', smtp_host: 'smtp.gmail.com', smtp_port: 465, smtp_security: 'tls', username: '' },
    oauth: 'google',
    password: true,
  },
  'outlook.com': {
    name: 'Outlook',
    secret_name: '密码',
    help: '微软不让个人 Outlook 邮箱用密码登录 IMAP，要在浏览器里登录。',
    settings: { imap_host: 'outlook.office365.com', imap_port: 993, imap_security: 'tls', smtp_host: 'smtp-mail.outlook.com', smtp_port: 587, smtp_security: 'starttls', username: '' },
    oauth: 'microsoft',
    password: false,
  },
  'proton.me': {
    name: 'Proton（经 Bridge）',
    secret_name: 'Bridge 密码',
    help: 'Proton 邮箱经 Proton Mail Bridge 收发（付费套餐才有）。这里填 Bridge 给的密码。',
    settings: { imap_host: '127.0.0.1', imap_port: 1143, imap_security: 'starttls', smtp_host: '127.0.0.1', smtp_port: 1025, smtp_security: 'starttls', username: '' },
    oauth: null,
    password: true,
  },
}

/** Server settings as the Rust side finds them, for a few sample domains. */
function mockAutoconfig(email: string): unknown {
  const domain = email.split('@')[1]?.trim().toLowerCase() ?? ''
  const at = (name: string, source: string, imap: string, smtp: string, hosted: string | null = null) => ({
    name,
    source,
    settings: { imap_host: imap, imap_port: 993, imap_security: 'tls', smtp_host: smtp, smtp_port: 465, smtp_security: 'tls', username: email.trim() },
    hosted,
  })
  if (domain === 'corp.com') return at('Google Workspace', 'mx', 'imap.gmail.com', 'smtp.gmail.com', 'google')
  if (domain === 'contoso.com') return at('Microsoft 365', 'mx', 'outlook.office365.com', 'smtp.office365.com', 'microsoft')
  if (domain === 'acme.cn') return at('腾讯企业邮', 'mx', 'imap.exmail.qq.com', 'smtp.exmail.qq.com')
  if (domain === 'fastmail.com') return at('Fastmail', 'ispdb', 'imap.fastmail.com', 'smtp.fastmail.com')
  return null
}

function newDraft(kind: Draft['kind'], message: number | null, mailto: string | null, account = 1, selection: string | null = null): Draft {
  const src = messages.find((m) => m.row.message_id === message)
  if (src) account = accountOf(src.row.mailbox_id)
  const settings = settingsOf(account)
  const subject = src?.row.subject ?? ''
  const from: Addr[] = !src ? [] : src.row.from_addr === FORGED ? [forgedReplyTo] : [{ name: src.row.from_name, addr: src.row.from_addr ?? '' }]
  const mailtoTo = mailto ? decodeURIComponent(mailto.replace(/^mailto:/i, '').split('?')[0]) : ''
  const only = kind !== 'forward' && selection?.trim() ? selection.trim() : null
  const quoted = only ? only.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/\n/g, '<br>') : src?.html
  const quote = src
    ? kind === 'forward'
      ? `<p>---------- 转发的邮件 ----------<br>发件人：${src.row.from_name} &lt;${src.row.from_addr}&gt;<br>主题：${subject}</p>${src.html}`
      : `<p>2026年10月18日 15:30，${src.row.from_name} &lt;${src.row.from_addr}&gt; 写道：</p><blockquote type="cite" style="border-left:2px solid #ccc;padding-left:1ex;margin:0">${quoted}</blockquote>`
    : null
  const d: Draft = {
    id: nextDraft++,
    account_id: account,
    msgid: `mock${nextDraft}@163.com`,
    kind,
    source_id: message,
    to: kind === 'reply' || kind === 'reply_all' ? from : mailtoTo ? mailtoTo.split(',').map((addr) => ({ name: null, addr: addr.trim() })) : [],
    cc: kind === 'reply_all' ? [{ name: '王芳', addr: 'wangfang@example.org' }] : [],
    bcc: [],
    subject: kind === 'forward' ? `Fw: ${subject}` : kind === 'new' ? '' : `Re: ${subject.replace(/^(re|回复)[:：]\s*/i, '')}`,
    body: settings.plain ? `\n\n-- \n${settings.signature.replace(/<[^>]*>/g, '')}` : `<p></p><p></p>${settings.signature}`,
    plain: settings.plain,
    quote_html: quote,
    quote_text: src ? `${src.row.from_name} 写道：\n> ${only ? only.replace(/\n/g, '\n> ') : src.row.snippet}` : null,
    include_quote: true,
    state: 'editing',
    error: null,
    unsure: false,
    rev: 1,
    server_copy: null,
    attachments:
      kind === 'forward' && src?.row.has_attachments ? [{ id: 1, name: '发票.pdf', content_type: 'application/pdf', size: 52344 }] : [],
    send_at: null,
    receipt: false,
    priority: false,
    from_name: null,
    from_addr: null,
    // A reply to encrypted mail is encrypted too.
    crypto: src?.row.from_addr === 'wangfang@example.org' && kind !== 'new' ? 'pgp' : null,
    sign: src?.row.from_addr === 'wangfang@example.org' && kind !== 'new',
    encrypt: src?.row.from_addr === 'wangfang@example.org' && kind !== 'new',
  }
  drafts.set(d.id, d)
  return d
}

const templates: Template[] = [
  { name: '周报', subject: '周报 {日期}', to: [{ name: '张伟', addr: 'zhangwei@example.com' }], cc: [], bcc: [], body: '<p>本周：</p><ul><li><p></p></li></ul><p>下周：</p>', plain: false },
  { name: '收到', subject: '', to: [], cc: [], bcc: [], body: '收到，谢谢！', plain: true },
]

function draftOf(id: number): Draft {
  const d = drafts.get(id)
  if (!d) throw new Error('没有这封草稿')
  return d
}

let nextAttachment = 100
/** Messages whose read receipt request was answered. */
const mockReceipts = new Set<number>()

function send(id: number, edit: DraftEdit) {
  const d = draftOf(id)
  Object.assign(d, edit)
  d.state = 'sending'
  setTimeout(() => {
    const failing = [...d.to, ...d.cc, ...d.bcc].find((a) => a.addr.includes('fail'))
    if (failing) {
      d.state = 'failed'
      d.error = `收件人 ${failing.addr} 被拒收，没发出去：550 User not found`
      emit('yoji://sent', { draft: id, subject: d.subject, ok: false, error: d.error, unsure: false, retry_at: null })
      return
    }
    drafts.delete(id)
    const sent = roleBox('sent', d.account_id)
    const settings = settingsOf(d.account_id)
    messages.push({
      row: {
        location_id: nextLocation++,
        message_id: 10_000 + id,
        thread_id: 10_000 + id,
        mailbox_id: sent,
        date: Math.floor(Date.now() / 1000),
        from_name: settings.display_name,
        from_addr: accounts.find((x) => x.id === d.account_id)?.email ?? '',
        subject: d.subject,
        snippet: d.body.replace(/<[^>]*>/g, ' ').trim().slice(0, 80),
        flags: 1,
        has_attachments: d.attachments.length > 0,
        pending: false,
        from_inbox: false,
      },
      html: d.body,
      text: d.plain,
    })
    changed(sent)
    emit('yoji://sent', { draft: id, subject: d.subject, ok: true, error: null, unsure: false, retry_at: null })
  }, 300)
}

const mockUpdate = {
  version: '0.2.0',
  current: '0.1.0',
  notes: '- 通讯录和日历同步（CardDAV、CalDAV）\n- OpenPGP 和 S/MIME 签名、加密\n- 修了几处列表滚动的问题',
  date: '2026-12-05T13:00:00Z',
}
let mockUpdateFound: typeof mockUpdate | null = null
let mockInstalled: string | null = null

export const mock = {
  /** Lets a test emit the Rust side's events, such as `yoji://open`. */
  emit,

  async invoke<T>(cmd: string, args: Record<string, unknown>): Promise<T> {
    await new Promise((r) => setTimeout(r, 15))
    if (cmd === 'message') {
      const fromServer = notHere.has(args.message as number) && args.fetch
      await new Promise((r) => setTimeout(r, fromServer ? 600 : 60))
    }
    if (cmd === 'autoconfig') await new Promise((r) => setTimeout(r, 700))
    if (cmd === 'check_update') await new Promise((r) => setTimeout(r, 500))
    if (cmd === 'install_update') {
      const total = 31_457_280
      for (let got = 0; got <= total; got += total / 8) {
        emit('yoji://update-progress', { got, total })
        await new Promise((r) => setTimeout(r, 200))
      }
    }
    if (cmd === 'restart_app') await new Promise((r) => setTimeout(r, 600))
    if (cmd === 'add_oauth_account' || cmd === 'sign_in_again') {
      const account = accounts.find((x) => x.id === args.account)
      const auth = (account ? account.auth : args.auth) as 'google' | 'microsoft'
      if (!mockClients[auth]) throw new Error(`先填 ${auth === 'google' ? 'Google' : 'Microsoft'} 的 client ID`)
      const signedIn = await new Promise<boolean>((resolve) => {
        const t = setTimeout(() => resolve(true), 1500)
        mockCancelSignIn = () => {
          clearTimeout(t)
          resolve(false)
        }
      })
      mockCancelSignIn = null
      if (!signedIn) throw new Error('已取消登录')
    }
    // Like Tauri, pass arguments as JSON, not as live (proxied) state.
    const a = JSON.parse(JSON.stringify(args)) as Record<string, never>
    const result: unknown = (() => {
      switch (cmd) {
        case 'accounts': return accounts
        case 'mailboxes': return mailboxes.filter((m) => m.account_id === a.account).map((m) => ({ ...m }))
        case 'unified_counts': {
          const inboxes = messages.filter((m) => mailboxes.find((b) => b.id === m.row.mailbox_id)?.role === 'inbox')
          return { mailbox_id: -1, total: inboxes.length, unread: inboxes.filter((m) => !(m.row.flags & 1)).length, from_inbox: 0 }
        }
        case 'list':
        case 'list_threads': {
          const listed = (m: MockMessage) =>
            a.mailbox === -1 || a.mailbox === -2
              ? mailboxes.find((b) => b.id === m.row.mailbox_id)?.role === 'inbox' && (a.mailbox === -1 || !(m.row.flags & 1))
              : a.mailbox === -3
                ? mailboxes.find((b) => b.id === m.row.mailbox_id)?.role === 'sent'
                : m.row.mailbox_id === a.mailbox
          const rows = messages
            .filter(listed)
            .sort((x, y) => (y.row.date ?? 0) - (x.row.date ?? 0))
            .map((m) => ({ ...m.row }))
          const order = compareRows((a.sort as Sort | undefined) ?? DEFAULT_SORT)
          if (cmd === 'list') return rows.sort(order).slice(a.offset, (a.offset as number) + (a.limit as number))
          // One row per thread, at its newest message. The row is unread or
          // flagged if any message in the thread is.
          const threads = new Map<number, ListRow & { count: number; members: number[] }>()
          for (const r of rows) {
            const t = threads.get(r.thread_id)
            if (!t) threads.set(r.thread_id, { ...r, count: 1, members: [r.location_id] })
            else {
              t.count++
              t.members.push(r.location_id)
              t.flags = (t.flags & ~1 & ~4) | (t.flags & r.flags & 1) | ((t.flags | r.flags) & 4)
              t.has_attachments ||= r.has_attachments
            }
          }
          return [...threads.values()].sort(order).slice(a.offset, (a.offset as number) + (a.limit as number))
        }
        case 'message': {
          const m = messages.find((x) => x.row.message_id === a.message)
          if (!m) throw new Error('没有这封邮件')
          const here = !notHere.has(m.row.message_id)
          if (!here && a.fetch) notHere.delete(m.row.message_id)
          const view: MessageView = {
            detail: {
              message_id: m.row.message_id,
              account_id: accountOf(m.row.mailbox_id),
              thread_id: m.row.thread_id,
              msgid: `m${m.row.message_id}@example.com`,
              date: m.row.date,
              from_name: m.row.from_name,
              from_addr: m.row.from_addr,
              to: [{ name: null, addr: accounts.find((x) => x.id === accountOf(m.row.mailbox_id))?.email ?? '' }],
              cc: [],
              subject: m.row.subject,
              has_attachments: m.row.has_attachments,
              body_state: 1,
              charset_override: mockCharsets.get(m.row.message_id) ?? null,
              locations: [[m.row.location_id, m.row.mailbox_id, m.row.flags]],
            },
            rendered: !here && !a.fetch ? null : {
              html: m.html,
              from_text: m.text,
              remote: m.html.includes('yoji-img:') ? ['https://cdn.example.com/logo.png', 'https://cdn.example.com/p.gif'] : [],
              trackers: m.html.includes('yoji-img:') ? 1 : 0,
              attachments: m.row.has_attachments
                ? [
                    { index: 0, name: '发票.pdf', content_type: 'application/pdf', size: 52344, inline: false },
                    { index: 1, name: '截图.png', content_type: 'image/png', size: 183020, inline: false },
                    { index: 2, name: '明细.csv', content_type: 'text/csv', size: 96, inline: false },
                    { index: 3, name: '资料.zip', content_type: 'application/zip', size: 2048000, inline: false },
                  ]
                : [],
            },
            error: null,
            unsubscribe: mockUnsubscribe[m.row.from_addr ?? ''] ?? null,
            invite: !here && !a.fetch ? null : (mockInvites.get(m.row.message_id) ?? null),
            receipt:
              m.row.from_addr === 'zhangwei@example.com' && !mockReceipts.has(m.row.message_id)
                ? { name: '张伟', addr: 'zhangwei@example.com' }
                : null,
            sender: {
              unverified: m.row.from_addr === FORGED,
              reply_elsewhere: m.row.from_addr === FORGED ? [forgedReplyTo] : [],
              images: imagesAllowed(m.row.from_addr),
            },
            security: !here && !a.fetch ? null : mockSecurity(m.row.from_addr),
          }
          return view
        }
        case 'answer_invite': {
          const m = messages.find((x) => x.row.message_id === a.message)
          const inv = mockInvites.get(a.message as number)
          if (!m || !inv?.organizer) throw new Error('这封邮件里没有会议邀请')
          const verb = { accept: '已接受', tentative: '暂定', decline: '已拒绝' }[a.answer as string] ?? '?'
          const d = newDraft('new', null, null, accountOf(m.row.mailbox_id))
          d.to = [{ name: inv.organizer.name, addr: inv.organizer.addr }]
          d.subject = `${verb}：${inv.summary}`
          d.body = `<p>李雷 ${verb}：${inv.summary}</p>`
          d.attachments = [{ id: nextAttachment++, name: 'invite.ics', content_type: 'text/calendar; method=REPLY', size: 420 }]
          const at = Math.floor(Date.now() / 1000) + 10
          d.state = 'waiting'
          d.send_at = at
          setTimeout(() => {
            if (d.state === 'waiting') send(d.id, { ...d } as DraftEdit)
          }, at * 1000 - Date.now())
          inv.answered = { partstat: { accept: 'ACCEPTED', tentative: 'TENTATIVE', decline: 'DECLINED' }[a.answer as string] ?? '', sequence: 0, at: Math.floor(Date.now() / 1000) }
          return { draft: d.id, at, subject: d.subject }
        }
        case 'open_invite':
          return null
        case 'calendar_invite': {
          const inv = mockInvites.get(a.message as number)
          if (!inv) throw new Error('这封邮件里没有日历')
          const cal = mockDav.flatMap((x) => (x.kind === 'cal' ? x.books : [])).find((b) => b.main)
          if (a.remove || inv.cancelled) {
            const was = inv.in_calendar
            inv.in_calendar = false
            return was ? '从日历里去掉了' : '日历里本来就没有它'
          }
          if (!cal) throw new Error('还没有设置 CalDAV 日历')
          inv.in_calendar = true
          return `加到了「${cal.name}」`
        }
        case 'dav_servers':
          for (const x of mockDav)
            for (const b of x.books) if (x.kind === 'card') b.count = people.filter((p) => p.book === b.id).length
          return mockDav.map((x) => ({ ...x, books: x.books.map((b) => ({ ...b })) }))
        case 'dav_known': {
          const acc = accounts.find((x) => x.id === a.account)
          if (!acc) throw new Error('没有这个邮箱账号')
          const k = mockKnown[acc.email.split('@')[1]] ?? {}
          return { card: k.card ?? null, cal: k.cal ?? null, username: acc.email, oauth: acc.auth !== 'password' }
        }
        case 'add_dav': {
          if (!a.password && a.account == null) throw new Error('要填密码')
          if (a.password === 'wrong')
            throw new Error('登录不上（401）：用户名或密码不对，或者这个服务器要单独的密码（应用专用密码、授权码），或者没开通讯录/日历同步')
          const id = Math.max(0, ...mockDav.map((x) => x.id)) + 1
          const bookId = Math.max(0, ...mockDav.flatMap((x) => x.books.map((b) => b.id))) + 1
          const kind = a.kind as 'card' | 'cal'
          const hasMain = mockDav.some((x) => x.kind === kind && x.books.some((b) => b.main))
          const server: DavServer = {
            id,
            kind,
            account: (a.account as number | null) ?? null,
            own_secret: !!a.password,
            url: String(a.url),
            username: String(a.username),
            synced_at: Math.floor(Date.now() / 1000),
            error: null,
            books: [{ id: bookId, server: id, url: `${a.url}${kind}/`, name: kind === 'card' ? '联系人' : '日历', color: kind === 'cal' ? '#2e9d5b' : null, main: !hasMain, count: 0 }],
            email: accounts.find((x) => x.id === a.account)?.email ?? null,
          }
          mockDav.push(server)
          return server
        }
        case 'remove_dav': {
          const i = mockDav.findIndex((x) => x.id === a.id)
          if (i >= 0) {
            const ids = mockDav[i].books.map((b) => b.id)
            for (let j = people.length - 1; j >= 0; j--) if (people[j].book != null && ids.includes(people[j].book!)) people.splice(j, 1)
            mockDav.splice(i, 1)
          }
          emit('yoji://contacts', null)
          return null
        }
        case 'main_book': {
          const kind = mockDav.find((x) => x.books.some((b) => b.id === a.book))?.kind
          for (const x of mockDav) if (x.kind === kind) for (const b of x.books) b.main = b.id === a.book
          return null
        }
        case 'update_status':
          return {
            current: '0.1.0',
            platform: 'darwin-aarch64',
            url: 'https://example.com/yoji/latest.json',
            off: null,
            auto: true,
            found: mockUpdateFound,
            installed: mockInstalled,
            place: '/Applications/yoji.app',
            stuck: null,
          }
        case 'check_update':
          mockUpdateFound = mockUpdate
          return mockUpdate
        case 'install_update':
          mockInstalled = '/Applications/yoji.app.before-update'
          return mockInstalled
        case 'set_lang':
          return null
        case 'restart_app':
          emit('yoji://notice', '示例模式：真的 yoji 这时会重启成新版本')
          return null
        case 'sync_dav':
          for (const x of mockDav) x.synced_at = Math.floor(Date.now() / 1000)
          return { added: 0, updated: 1, removed: 0, sent: 0, deleted: 0, overwritten: [], errors: [] }
        case 'unsubscribe':
          if (!mockUnsubscribe[messages.find((x) => x.row.message_id === a.message)?.row.from_addr ?? '']?.one_click)
            throw new Error('这封邮件不支持一键退订')
          return 200
        case 'set_charset':
          if (a.charset) mockCharsets.set(a.message as number, a.charset as string)
          else mockCharsets.delete(a.message as number)
          return null
        case 'thread': {
          const m = messages.find((x) => x.row.message_id === a.message)
          if (!m) throw new Error('没有这封邮件')
          const away = (x: MockMessage) => ['trash', 'junk', 'drafts'].includes(mailboxes.find((b) => b.id === x.row.mailbox_id)?.role ?? '')
          return messages
            .filter((x) => x === m || (x.row.thread_id === m.row.thread_id && accountOf(x.row.mailbox_id) === accountOf(m.row.mailbox_id) && !away(x)))
            .sort((x, y) => (x.row.date ?? 0) - (y.row.date ?? 0))
            .map((x) => ({ ...x.row }))
        }
        case 'copy_message': {
          const m = messages.find((x) => x.row.message_id === a.message)
          if (!m) throw new Error('没有这封邮件')
          if (a.what === 'link') return `yoji://mid/${encodeURIComponent(`m${m.row.message_id}@example.com`)}`.length
          const r = m.row
          const from = r.from_name ? `${r.from_name} <${r.from_addr}>` : (r.from_addr ?? '')
          const body = m.html.replace(/<\/(p|div|li|h\d)>|<br>/g, '\n').replace(/<[^>]+>/g, '').replace(/&gt;/g, '>').replace(/&lt;/g, '<').replace(/&amp;/g, '&').trim()
          const text =
            a.what === 'source'
              ? `From: ${from}\r\nTo: me@163.com\r\nSubject: ${r.subject ?? ''}\r\nMessage-ID: <m${r.message_id}@example.com>\r\n\r\n${body}\r\n`
              : `发件人：${from}\n收件人：me@163.com\n主题：${r.subject ?? ''}\n\n${body}\n${r.has_attachments ? '\n附件：发票.pdf\n' : ''}`
          // Expose what the Rust side would put on the clipboard, for tests.
          ;(window as unknown as { mockClipboard: string }).mockClipboard = text
          return new TextEncoder().encode(text).length
        }
        case 'clipboard_text': return (window as unknown as { mockClipboard?: string }).mockClipboard ?? null
        case 'set_clipboard_text':
          ;(window as unknown as { mockClipboard: string }).mockClipboard = a.text as string
          return
        case 'act': return act(a.action, a.locations, a.dest, a.quiet)
        case 'print_message': {
          // The browser has no yoji window to print, so use its own print
          // dialog on this page.
          setTimeout(() => window.print(), 0)
          return null
        }
        case 'mark_all_read': {
          const inboxes = mailboxes.filter((b) => b.role === 'inbox').map((b) => b.id)
          const unread = messages.filter((m) => !(m.row.flags & 1) && (a.mailbox < 0 ? inboxes.includes(m.row.mailbox_id) : m.row.mailbox_id === a.mailbox))
          if (unread.length) act('read', unread.map((m) => m.row.location_id), null)
          return unread.length
        }
        case 'run_filters': {
          // The sample rules.toml marks GitHub's notifications as read.
          const inboxes = mailboxes.filter((b) => b.role === 'inbox').map((b) => b.id)
          const hit = messages.filter(
            (m) =>
              !(m.row.flags & 1) &&
              /github/i.test(m.row.from_addr ?? '') &&
              (a.mailbox < 0 ? inboxes.includes(m.row.mailbox_id) : m.row.mailbox_id === a.mailbox),
          )
          if (hit.length) act('read', hit.map((m) => m.row.location_id), null)
          return [hit.length, a.mailbox < 0 ? ['me@example.com 没有叫「GitHub」的文件夹'] : []]
        }
        case 'folder': {
          const c = a.change
          const box = mailboxes.find((b) => b.id === c.mailbox)
          const listed = (account: number) => emit('yoji://sync', { kind: 'mailboxes', account })
          if (c.kind === 'create') {
            const parent = mailboxes.find((b) => b.id === c.parent)
            const name = parent ? `${parent.name}/${c.name.trim()}` : c.name.trim()
            if (mailboxes.some((b) => b.account_id === c.account && b.name === name)) throw new Error(`已经有「${c.name.trim()}」了`)
            const id = Math.max(...mailboxes.map((b) => b.id)) + 1
            mailboxes.push({ id, account_id: c.account, name, leaf: c.name.trim(), role: null, total: 0, unread: 0 })
            counts()
            listed(c.account)
            return id
          }
          if (!box) throw new Error('这个文件夹已经不在了')
          if (c.kind === 'rename') {
            const old = box.name
            const within = old.slice(0, old.length - (box.leaf ?? old).length)
            for (const b of mailboxes) if (b.account_id === box.account_id && b.name.startsWith(`${old}/`)) b.name = `${within}${c.name.trim()}${b.name.slice(old.length)}`
            box.name = within + c.name.trim()
            box.leaf = c.name.trim()
            listed(box.account_id)
            return box.id
          }
          if (c.kind === 'delete') {
            if (mailboxes.some((b) => b.account_id === box.account_id && b.name.startsWith(`${box.name}/`))) throw new Error('里面还有文件夹，先删掉或移走它们')
            for (const m of messages.filter((m) => m.row.mailbox_id === box.id)) messages.splice(messages.indexOf(m), 1)
            mailboxes.splice(mailboxes.indexOf(box), 1)
            listed(box.account_id)
            return null
          }
          for (const m of messages.filter((m) => m.row.mailbox_id === box.id)) messages.splice(messages.indexOf(m), 1)
          changed(box.id)
          return box.id
        }
        case 'undo': {
          const last = history.pop()
          if (!last) return null
          last.undo()
          changed(...mailboxes.map((m) => m.id))
          const undone: Undone = { label: last.label, cancelled: 1, reversed: 0, irreversible: 0 }
          return undone
        }
        case 'sync_now': return null
        case 'image_proxy': return mockProxy
        case 'set_image_proxy': {
          const p = String(a.proxy).trim()
          if (p && !/^(socks5h?|https?):\/\/[^/]+:\d+$/.test(p)) throw new Error('看不懂这个代理地址')
          mockProxy = p ? p.replace(/^socks5:/, 'socks5h:') : null
          // Port 7890 stands for a proxy in rule mode, any other port for one
          // that is not.
          const rules = !!mockProxy && mockProxy.endsWith(':7890')
          return {
            proxy: mockProxy,
            check: !mockProxy
              ? ''
              : rules
                ? '经这个代理访问国内网站，出口还是你自己的地址（*.*.*.36），和直连一样：它多半按规则分流，国内图床的图片会直连，发件人能看到你的 IP。换成全局模式，或者在代理里开一个固定走节点的端口再填'
                : '经这个代理访问国内网站，出口是 *.*.*.118，和直连不同：国内的图片也经代理',
            warn: rules,
          }
        }
        case 'allow_images': {
          const p = String(a.pattern).trim().toLowerCase()
          if (!/^[^@\s]*@[^@\s.]+(\.[^@\s.]+)+$/.test(p)) throw new Error(`not an address or @domain: ${a.pattern}`)
          if (a.allow) mockImageSenders.add(p)
          else mockImageSenders.delete(p)
          return null
        }
        case 'image_senders':
          return [...mockImageSenders].reverse()
        case 'crypto_keys':
          return { keys: [...mockKeys].sort((x, y) => Number(y.secret) - Number(x.secret)), smime: true }
        case 'import_keys': {
          // The file holds a secret key locked with "pass".
          const paths = (a.paths as string[] | null) ?? ['/Users/me/Downloads/lilei-work.asc']
          if (a.passphrase === null || a.passphrase === undefined)
            return { added: [], locked: ['李雷（工作）<lilei@work.example.com>'], paths, problems: [] }
          if (a.passphrase !== 'pass') throw new Error('李雷（工作）<lilei@work.example.com>：口令不对')
          const k: CryptoKey = { fingerprint: 'B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0', kind: 'pgp', label: '李雷（工作）<lilei@work.example.com>', addrs: ['lilei@work.example.com'], secret: true, created: 1700000000, expires: null, source: 'import' }
          if (!mockKeys.some((x) => x.fingerprint === k.fingerprint)) mockKeys.push(k)
          return { added: [k], locked: [], paths, problems: [] }
        }
        case 'generate_key': {
          const acct = accounts.find((x) => x.id === a.account)
          if (!acct) throw new Error('没有这个账号')
          const k: CryptoKey = { fingerprint: `${'C'.repeat(32)}${String(Date.now()).slice(-8)}`, kind: 'pgp', label: `<${acct.email}>`, addrs: [acct.email], secret: true, created: Math.floor(Date.now() / 1000), expires: null, source: 'generated' }
          mockKeys.push(k)
          return k
        }
        case 'export_key':
          return `/Users/me/Documents/${mockKeys.find((k) => k.fingerprint === a.fingerprint)?.addrs[0] ?? 'key'}.asc`
        case 'delete_key': {
          const i = mockKeys.findIndex((k) => k.fingerprint === a.fingerprint)
          if (i >= 0) mockKeys.splice(i, 1)
          return i >= 0
        }
        case 'crypto_readiness': {
          const from = String(a.from).toLowerCase()
          const scheme = (a.scheme as 'pgp' | 'smime' | null) ?? (mockKeys.some((k) => k.secret && k.addrs.includes(from)) ? 'pgp' : null)
          const own = scheme === 'pgp' && mockKeys.some((k) => k.secret && k.addrs.includes(from))
          const to = (a.to as string[]).map((t) => t.toLowerCase())
          const missing = scheme === 'pgp' ? to.filter((t) => !mockKeys.some((k) => k.addrs.includes(t))) : to
          return { scheme, can_sign: own, missing, smime: true }
        }
        case 'encryption':
          return { available: true, on: mockEncrypted, converting: false }
        case 'set_encryption':
          mockEncrypted = !!a.on
          setTimeout(() => emit('yoji://vault', { on: mockEncrypted, changed: 2, failed: 0 }), 500)
          return { available: true, on: mockEncrypted, converting: true }
        case 'fetch_images': {
          if (!mockProxy && !a.asked) throw new Error('没设图片代理，不自动加载图片')
          // With `__imagesDown`, every image fails, as when the proxy is not
          // running.
          const w = window as unknown as { __fetched?: unknown[]; __imagesDown?: boolean }
          w.__fetched = [...(w.__fetched ?? []), { message: a.message, wanted: a.wanted, asked: a.asked }]
          const down = !!w.__imagesDown
          for (const [index] of a.wanted as [number, string][]) {
            const got = down
              ? { data: null, error: '网络不通：连不上代理' }
              : { data: MOCK_PNG, error: null }
            setTimeout(() => emit('yoji://image', { message: a.message, index, density: 1, ...got }), 300)
          }
          return null
        }
        case 'open_link': {
          const href = String(a.href)
          if (href.startsWith('mailto:')) throw new Error('写信功能还没做好')
          if (!/^https?:/.test(href)) throw new Error('不允许打开这种链接')
          console.log('open', href)
          ;(window as unknown as { __opened?: string[] }).__opened = [
            ...((window as unknown as { __opened?: string[] }).__opened ?? []),
            href,
          ]
          return null
        }
        case 'keymap': {
          const k: Keymap = { modes: parseKeymap(defaultKeymap), path: '（示例模式）', error: null }
          return k
        }
        case 'startup_open': return null
        case 'find_message': {
          const n = /^m(\d+)@example\.com$/.exec(String(a.msgid).replace(/^<|>$/g, ''))
          return n && messages.some((m) => m.row.message_id === Number(n[1])) ? Number(n[1]) : null
        }
        case 'default_mail_app': return mockDefaultMail
        case 'set_default_mail_app':
          mockDefaultMail = true
          return 'yoji 现在是默认邮件程序了：点 mailto: 链接会在 yoji 里写信'
        case 'rules': return mockRules()
        case 'view': return { view: JSON.parse(JSON.stringify(mockView)), path: '（示例模式）/view.toml', error: null }
        case 'set_view': {
          mockSet(mockView, mockViewDefaults, a.keys as string[], a.value)
          const loaded = { view: JSON.parse(JSON.stringify(mockView)), path: '（示例模式）/view.toml', error: null }
          // Emit the reload a moment later, as the file watcher would.
          setTimeout(() => emit('yoji://view', loaded), 1000)
          return loaded
        }
        case 'set_rules': {
          const keys = a.keys as string[]
          if (keys[0] !== 'notify') throw new Error('示例模式只能改 [notify]')
          mockSet(mockNotify as unknown as Record<string, unknown>, mockNotifyDefaults, keys.slice(1), a.value)
          setTimeout(() => emit('yoji://rules', mockRules()), 1000)
          return mockRules()
        }
        case 'open_config':
          return a.defaults ? `（示例模式）/defaults/${a.name}.toml` : `（示例模式）/${a.name}.toml`
        case 'test_card': return null
        case 'pinyin_match':
          return (a.items as string[]).map((i) => mockPinyin(a.pattern as string, i, a.mode as string))
        case 'search': {
          // Whether the "server" was asked this query. It knows the bodies too.
          const asked = mockServerQuery === String(a.query).trim()
          const all = String(a.query).toLowerCase().split(/\s+/).filter(Boolean)
          const unread = all.includes('is:unread')
          let fromServer = 0
          const words = all.filter((w) => w !== 'is:unread')
          const rows = messages
            .filter((m) => mailboxes.find((b) => b.id === m.row.mailbox_id)?.role !== 'trash')
            .filter((m) => !unread || !(m.row.flags & 1))
            .filter((m) => {
              const text = `${m.row.from_name} ${m.row.from_addr} ${m.row.subject}`.toLowerCase()
              const here = words.every((w) => text.includes(w) || mockPinyin(w, text, 'names'))
              const there = asked && words.every((w) => `${text} ${m.html.toLowerCase()}`.includes(w))
              if (!here && there) fromServer++
              return (unread || words.length > 0) && (here || there)
            })
            .sort((x, y) => (y.row.date ?? 0) - (x.row.date ?? 0))
            .map((m) => ({ ...m.row }))
          const view: SearchView = { rows, problems: [], from_server: fromServer }
          return view
        }
        case 'search_server': {
          mockServerQuery = String(a.query).trim()
          const words = mockServerQuery.toLowerCase().split(/\s+/).filter((w) => w && !w.includes(':'))
          const found = messages.filter((m) => words.length && words.every((w) => m.html.toLowerCase().includes(w))).length
          return { asked: words.length > 0, found, problems: [] }
        }
        case 'provider': {
          const domain = String(a.email).split('@')[1]?.trim().toLowerCase() ?? ''
          const p = PROVIDERS[domain]
          return { provider: p ? { ...p, settings: { ...p.settings, username: String(a.email).trim() } } : null }
        }
        case 'autoconfig':
          return mockAutoconfig(String(a.email))
        case 'oauth_clients':
          return { ...mockClients }
        case 'set_oauth_client':
          if (!String(a.id).trim()) throw new Error('请填写 client ID')
          mockClients[a.auth as 'google' | 'microsoft'] = true
          return null
        case 'add_oauth_account':
        case 'sign_in_again': {
          const auth = (cmd === 'sign_in_again' ? accounts.find((x) => x.id === a.account)?.auth : a.auth) as 'google' | 'microsoft'
          if (cmd === 'sign_in_again') {
            Object.assign(accounts.find((x) => x.id === a.account)!, { state: 'idle', error: null })
            return null
          }
          const id = Math.max(...accounts.map((x) => x.id), 0) + 1
          accounts.push({ id, email: String(a.email), display_name: 'me', auth, state: 'idle', error: null })
          mailboxes.push({ id: id * 100, account_id: id, name: '收件箱', role: 'inbox', total: 0, unread: 0 })
          return id
        }
        case 'cancel_sign_in':
          mockCancelSignIn?.()
          return null
        case 'add_account': {
          if (String(a.password).includes('wrong')) throw new Error('登录被拒绝：LOGIN Login error password error。请确认填的是授权码，并且已经开启了 IMAP')
          const id = Math.max(...accounts.map((x) => x.id), 0) + 1
          accounts.push({ id, email: String(a.email), display_name: 'me', auth: 'password', state: 'idle', error: null })
          mailboxes.push({ id: id * 100, account_id: id, name: '收件箱', role: 'inbox', total: 0, unread: 0 })
          return id
        }
        case 'remove_account': {
          const gone = new Set(mailboxes.filter((m) => m.account_id === a.account).map((m) => m.id))
          accounts.splice(accounts.findIndex((x) => x.id === a.account), 1)
          for (let i = mailboxes.length - 1; i >= 0; i--) if (gone.has(mailboxes[i].id)) mailboxes.splice(i, 1)
          for (let i = messages.length - 1; i >= 0; i--) if (gone.has(messages[i].row.mailbox_id)) messages.splice(i, 1)
          counts()
          return null
        }
        case 'set_password':
          return null
        case 'compose': {
          if (a.kind !== 'again')
            return draftView(newDraft(a.kind, a.message ?? null, a.mailto ?? null, (a.account as number | null) ?? 1, (a.selection as string | null) ?? null))
          const src = messages.find((m) => m.row.message_id === a.message)
          const d = newDraft('new', a.message, null)
          Object.assign(d, { to: [{ name: null, addr: 'me@163.com' }], subject: src?.row.subject ?? '', body: src?.html ?? '', quote_html: null, quote_text: null, source_id: null })
          return draftView(d)
        }
        case 'forward_attached': {
          const ids = a.messages as number[]
          const d = newDraft('forward', ids[0], null)
          const subjects = ids.map((id) => messages.find((m) => m.row.message_id === id)?.row.subject ?? '邮件')
          Object.assign(d, {
            subject: ids.length > 1 ? `Fw: ${subjects[0]}（共 ${ids.length} 封）` : `Fw: ${subjects[0]}`,
            quote_html: null,
            quote_text: null,
            attachments: subjects.map((t) => ({ id: nextAttachment++, name: `${t}.eml`, content_type: 'message/rfc822', size: 4096 })),
          })
          return draftView(d)
        }
        case 'redirect_message':
          return (a.to as string).split(/[,，;；]/).filter((x) => x.trim()).length
        case 'answer_receipt':
          mockReceipts.add(a.message as number)
          return null
        case 'set_draft_from': {
          const d = draftOf(a.id)
          Object.assign(d, a.edit as DraftEdit)
          const old = settingsOf(d.account_id).signature
          const sig = settingsOf(a.account).signature
          if (old && d.body.includes(old)) d.body = d.body.replace(old, sig)
          d.account_id = a.account
          const line = settingsOf(a.account).identities.split('\n').find((l) => a.identity && l.includes(a.identity as string))
          d.from_addr = line ? (a.identity as string) : null
          d.from_name = line ? line.replace(/<.*>/, '').trim() || null : null
          return draftView(d)
        }
        case 'senders': {
          const out = []
          for (const acc of accounts) {
            const name = settingsOf(acc.id).display_name
            out.push({ account: acc.id, identity: null, label: `${name} <${acc.email}>` })
            for (const l of settingsOf(acc.id).identities.split('\n').filter((x) => x.trim())) {
              const addr = /<(.*)>/.exec(l)?.[1] ?? l.trim()
              out.push({ account: acc.id, identity: addr, label: l.includes('<') ? l.trim() : `${name} <${addr}>` })
            }
          }
          return out
        }
        case 'open_draft': {
          const src = messages.find((m) => m.row.message_id === a.message)
          const d = newDraft('new', null, null)
          d.subject = src?.row.subject ?? ''
          d.body = src?.html ?? ''
          return draftView(d)
        }
        case 'draft':
          return draftView(draftOf(a.id))
        case 'save_draft': {
          const d = draftOf(a.id)
          Object.assign(d, a.edit as DraftEdit)
          d.state = 'editing'
          d.error = null
          return ++d.rev
        }
        case 'discard_draft':
          drafts.delete(a.id)
          return null
        case 'composer_closed':
          return null
        case 'send_draft': {
          const d = draftOf(a.id)
          Object.assign(d, a.edit as DraftEdit)
          const at = (a.at as number | null) ?? Math.floor(Date.now() / 1000) + 10
          d.state = a.at ? 'scheduled' : 'waiting'
          d.send_at = at
          setTimeout(() => {
            if (d.state === 'waiting' || d.state === 'scheduled') send(a.id, a.edit as DraftEdit)
          }, at * 1000 - Date.now())
          return { at }
        }
        case 'unsend': {
          const d = drafts.get(a.id)
          if (!d) throw new Error('已经发出去了，撤不回来')
          if (d.state !== 'waiting' && d.state !== 'scheduled') throw new Error('已经在发了，撤不回来')
          d.state = 'editing'
          d.send_at = null
          return draftView(d)
        }
        case 'outbox': {
          const rows: OutboxRow[] = [...drafts.values()]
            .filter((d) => ['failed', 'sending', 'waiting', 'scheduled'].includes(d.state))
            .map((d) => ({ id: d.id, account_id: d.account_id, to: d.to, subject: d.subject, state: d.state, error: d.error, unsure: d.unsure, updated_at: now, send_at: d.send_at }))
          return rows
        }
        case 'attach_files':
        case 'attach_paths': {
          const d = draftOf(a.id)
          const names = cmd === 'attach_files' ? ['示例附件.pdf'] : (a.paths as string[]).map((p) => p.split(/[\\/]/).pop()!)
          for (const name of names) d.attachments.push({ id: nextAttachment++, name, content_type: 'application/pdf', size: 123456 })
          return d.attachments
        }
        case 'send_test': {
          const email = accounts.find((x) => x.id === a.account)?.email ?? ''
          const d = newDraft('new', null, null, a.account as number)
          const edit = { to: [{ name: null, addr: email }], cc: [], bcc: [], subject: 'yoji 测试信', body: '<p>测试</p>', plain: false, include_quote: true, receipt: false, priority: false }
          send(d.id, edit)
          return email
        }
        case 'templates':
          return { list: templates, dir: '（示例模式）/templates' }
        case 'save_template': {
          const t = a.template as Template
          const i = templates.findIndex((x) => x.name === t.name)
          if (i >= 0) templates.splice(i, 1)
          templates.push({ ...t, bcc: [] })
          templates.sort((x, y) => x.name.localeCompare(y.name))
          return null
        }
        case 'delete_template': {
          const i = templates.findIndex((x) => x.name === a.name)
          if (i < 0) throw new Error('没有这个模板')
          templates.splice(i, 1)
          return null
        }
        case 'pick_images':
        case 'image_paths': {
          // A 2×1 red PNG for each file.
          const png = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAEUlEQVR4nGP4z8DwH4QZYAwAR8oH+Rq28akAAAAASUVORK5CYII='
          const n = cmd === 'pick_images' ? 1 : (a.paths as string[]).length
          return { urls: Array.from({ length: n }, () => png), too_big: [] }
        }
        case 'remove_attachment': {
          const d = draftOf(a.id)
          d.attachments = d.attachments.filter((x) => x.id !== a.attachment)
          return d.attachments
        }
        case 'contacts': {
          const q = String(a.query).trim().toLowerCase()
          const nameHit = (n: string) => !!n && (n.toLowerCase().includes(q) || mockPinyin(q, n, 'names'))
          const hit = (name: string, addr: string) => !q || addr.toLowerCase().includes(q) || nameHit(name)
          const out: Contact[] = []
          const seen = new Set<string>()
          for (const p of [...people].sort(byName))
            for (const e of p.emails)
              if (hit(p.name, e) && !seen.has(e.toLowerCase())) {
                seen.add(e.toLowerCase())
                out.push({ name: p.name || null, addr: e, saved: true })
              }
          if (q)
            for (const g of [...new Set(people.flatMap((p) => p.groups))].sort())
              if (nameHit(g)) {
                const members = people.filter((p) => p.groups.includes(g) && p.emails.length).map((p) => ({ name: p.name || null, addr: p.emails[0] }))
                if (members.length) out.push({ name: g, addr: '', members, saved: true })
              }
          for (const [name, addr] of senders)
            if (hit(name, addr) && !seen.has(addr.toLowerCase())) {
              seen.add(addr.toLowerCase())
              out.push({ name, addr, saved: false })
            }
          return out.slice(0, a.limit as number)
        }
        case 'address_book':
          return [...people].sort(byName).map((p) => ({ ...p }))
        case 'contact_for':
          return people.find((p) => p.emails.some((e) => e.toLowerCase() === String(a.addr).toLowerCase())) ?? null
        case 'save_contact': {
          const p = keepPerson(a.person as Person)
          if (!p.id) {
            const saved = { ...p, id: Math.max(0, ...people.map((x) => x.id)) + 1, uid: p.uid || `mock-${Date.now()}` }
            people.push(saved)
            return saved
          }
          const i = people.findIndex((x) => x.id === p.id)
          if (i < 0) throw new Error('contact not found')
          people[i] = { ...p, uid: p.uid || people[i].uid }
          return people[i]
        }
        case 'delete_contacts': {
          const ids = a.ids as number[]
          const before = people.length
          for (const id of ids) {
            const i = people.findIndex((x) => x.id === id)
            if (i >= 0) people.splice(i, 1)
          }
          return before - people.length
        }
        case 'change_group': {
          const name = String(a.name).toLowerCase()
          const to = a.new == null ? null : String(a.new).trim()
          if (to === '') throw new Error('分组的名字是空的')
          let n = 0
          for (const p of people) {
            const i = p.groups.findIndex((g) => g.toLowerCase() === name)
            if (i < 0) continue
            p.groups = tidy(to == null ? p.groups.filter((_, k) => k !== i) : p.groups.map((g, k) => (k === i ? to : g)))
            n++
          }
          return n
        }
        case 'import_contacts': {
          // The browser has no file to pick, so import a sample card.
          const there = people.find((p) => p.emails.includes('lilei@example.com'))
          if (there && !there.phones.includes('139 1111 2222')) there.phones.push('139 1111 2222')
          if (!people.some((p) => p.uid === 'imported-1'))
            people.push({ id: Math.max(0, ...people.map((x) => x.id)) + 1, uid: 'imported-1', name: '王芳', emails: ['wangfang@example.com'], phones: [], org: '', note: '', groups: ['邻居'] })
          return { added: 1, updated: 1 }
        }
        case 'export_contacts': {
          const ids = a.ids as number[] | null
          const n = ids ? people.filter((p) => ids.includes(p.id)).length : people.length
          if (!n) throw new Error('通讯录里还没有人')
          return [n, 'C:\\Users\\me\\Documents\\通讯录.vcf']
        }
        case 'save_attachment':
          return 'C:\\Users\\me\\Downloads\\发票.pdf'
        case 'save_attachments':
          return [(a.indices as number[]).length, 'C:\\Users\\me\\Downloads']
        case 'preview_attachment': {
          const name = ['发票.pdf', '截图.png', '明细.csv'][a.index as number]
          if (!name) throw new Error('「资料.zip」（application/zip）没法在这里看，可以打开或另存为')
          if (a.index === 0) return { name, kind: 'pdf', src: 'about:blank', cut: false }
          if (a.index === 2) return { name, kind: 'text', src: '名称,数量\n苹果,3\n梨,5\n', cut: false }
          const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="480" height="300"><rect width="480" height="300" fill="#e6eefc"/><text x="240" y="160" font-size="32" text-anchor="middle" fill="#345">截图</text></svg>'
          return { name, kind: 'image', src: `data:image/svg+xml;base64,${btoa(String.fromCharCode(...new TextEncoder().encode(svg)))}`, cut: false }
        }
        case 'drag_attachment': {
          const w = window as unknown as { __dragged?: number[] }
          w.__dragged = [...(w.__dragged ?? []), a.index as number]
          return null
        }
        case 'open_attachment': {
          const w = window as unknown as { __openedFiles?: number[] }
          w.__openedFiles = [...(w.__openedFiles ?? []), a.index]
          return null
        }
        case 'account_settings':
          return { email: accounts.find((x) => x.id === a.account)?.email ?? '', ...settingsOf(a.account) }
        case 'set_account_settings': {
          const settings = settingsOf(a.account)
          settings.display_name = a.displayName
          settings.signature = a.signature
          settings.plain = a.plain
          settings.identities = a.identities
          return null
        }
        case 'autostart': return mockAutostart
        case 'set_autostart': mockAutostart = !!a.on; return null
        case 'quit': return null
        case 'open_window': {
          // A separate tab stands in for the window.
          const w = window as unknown as { __opened?: number[] }
          ;(w.__opened ??= []).push(a.location as number)
          window.open(`${location.pathname}?message=${a.location}`, '_blank')
          return null
        }
        case 'open_eml':
          window.open(`${location.pathname}?message=-1`, '_blank')
          return true
        case 'export_messages':
          ;(window as unknown as { __exported?: unknown }).__exported = a.locations
          return [(a.locations as number[]).length, '/Users/me/Downloads']
        case 'export_mailbox': {
          const n = messages.filter((m) => m.row.mailbox_id === a.mailbox).length
          return [n, 0, `/Users/me/Downloads/${mailboxes.find((b) => b.id === a.mailbox)?.name ?? '邮件'}.mbox`]
        }
        case 'import_messages': {
          const got = a.file != null ? 1 : 2
          for (let i = 0; i < got; i++) {
            messages.push({
              row: {
                location_id: nextLocation++,
                message_id: 5000 + messages.length,
                thread_id: 5000 + messages.length,
                mailbox_id: a.mailbox as number,
                date: now - 400 * 86400 - i * 3600,
                from_name: '旧邮箱',
                from_addr: 'old@example.net',
                subject: `导入的旧邮件 ${i + 1}`,
                snippet: '从 mbox 文件导入的。',
                flags: 1,
                has_attachments: false,
                pending: true,
                from_inbox: false,
                size: 3000,
              },
              html: '<div class="yoji-text">从 mbox 文件导入的。\n</div>',
              text: true,
            })
          }
          return got
        }
        case 'list_row': {
          const m = messages.find((x) => x.row.location_id === a.location)
          return m ? { ...m.row } : null
        }
        case 'close_window': {
          ;(window as unknown as { __closed?: boolean }).__closed = true
          window.close()
          return null
        }
        case 'ui_note':
          console.log(...(a.lines as string[]))
          return null
        case 'html_to_text':
          return String(a.html)
            .replace(/<\/p>/g, '\n')
            .replace(/<br>/g, '\n')
            .replace(/<[^>]*>/g, '')
            .trim()
      }
      throw new Error(`mock: no ${cmd}`)
    })()
    return structuredClone(result) as T
  },

  listen(event: string, handler: Handler): () => void {
    if (!handlers.has(event)) handlers.set(event, new Set())
    handlers.get(event)!.add(handler)
    return () => handlers.get(event)?.delete(handler)
  },
}
