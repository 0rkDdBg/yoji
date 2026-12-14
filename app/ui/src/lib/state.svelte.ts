// App state and the implementation of every command.

import { tick } from 'svelte'
import { SvelteSet } from 'svelte/reactivity'
import {
  type AccountView,
  type Action,
  type Addr,
  type Attachment,
  type DraftKind,
  type DraftView,
  type Encryption,
  type ImageEvent,
  type InviteAnswer,
  type ListRow,
  type MailboxView,
  type MessageView,
  type OutboxRow,
  type Template,
  type UpdateInfo,
  type RulesLoaded,
  type SentEvent,
  type SyncEvent,
  type View,
  type ViewLoaded,
  FLAGGED,
  SEEN,
  ALL_SENT,
  UNIFIED,
  UNREAD,
  api,
  listen,
} from './api'
import { title } from './commands'
import { follow, lang, t, tr } from './i18n'
import { parseWhen, presets, whenText } from './when'
import { diagNote, toggleKeyDiag } from './diag'
import { Dispatcher, type Pending, showSequence } from './keys'
import { hintLabels, misleading } from './links'
import { previewable } from './attachments'
import { splitList, parseAddress, showAddr } from './addresses'
import { DEFAULT_SORT, ORDERS, compareRows, isDefault, orderOf, parseSort, sortLabel, type Sort } from './sort'

const PAGE = 300
/** The most rows the list commands return in one call. */
const MAX_PAGE = 1000

/** Returns an error as the user should read it, in this page's language.
 *  Tauri rejects with the Rust message, and the mock with an Error. */
export function errorText(e: unknown): string {
  return tr(e instanceof Error ? e.message : String(e))
}

const ROLE_NAMES: Record<string, string> = {
  inbox: '收件箱 inbox',
  sent: '已发送 sent',
  drafts: '草稿箱 drafts',
  trash: '已删除 垃圾桶 trash',
  junk: '垃圾邮件 junk spam',
  archive: '归档 archive',
  flagged: '星标 flagged',
  all: '所有邮件 all',
  unread: '未读 unread',
}

/** Returns the text a folder can be searched by: its name, and its role in
 *  both languages. */
export function boxSearchText(b: MailboxView): string {
  return `${b.name} ${b.role ? (ROLE_NAMES[b.role] ?? '') : ''}`
}

/** Built-in account colors, in the order accounts are assigned them. Each is
 *  tuned for both themes in App.svelte, and none is the accent blue. */
export const PALETTE = ['orange', 'teal', 'purple', 'magenta', 'green', 'brown']

/** Returns an account's color: `mark` for bars and dots, and `ink` for text
 *  and for blocks with text on them, darker in the light theme. It is the
 *  color view.toml sets for the account's address, or else the next palette
 *  color that view.toml does not assign to any account. */
export function accountColor(id: number): { mark: string; ink: string } {
  const set = Object.entries(mail.viewConfig.accounts.colors)
  const chosen = (email: string) => set.find(([e]) => e.toLowerCase() === email.toLowerCase())?.[1]
  const taken = new Set(mail.accounts.map((a) => chosen(a.email)))
  const free = PALETTE.filter((p) => !taken.has(p))
  const pool = free.length ? free : PALETTE
  let next = 0
  let color = PALETTE[0]
  for (const a of mail.accounts) {
    const c = chosen(a.email) ?? pool[next++ % pool.length]
    if (a.id === id) {
      color = c
      break
    }
  }
  return color.startsWith('#') ? { mark: color, ink: color } : { mark: `var(--acct-${color})`, ink: `var(--acct-${color}-ink)` }
}

/** Returns a short name for an account in lists: the first part of its
 *  domain (163, gmail), or the part before the @ when two accounts share a
 *  domain. */
export function accountTag(id: number): string {
  const a = mail.accounts.find((x) => x.id === id)
  if (!a) return ''
  const [local, domain = ''] = a.email.split('@')
  const same = mail.accounts.filter((x) => x.email.split('@')[1] === domain).length > 1
  return same ? local : domain.split('.')[0]
}

export type Overlay =
  | null
  | 'palette'
  | 'picker'
  | 'help'
  | 'setup'
  | 'choose'
  | 'settings'
  | 'proxy'
  | 'contacts'
  | 'preview'
  | 'keys'
  | 'dav'
  | 'update'
  | 'prefs'

/** Returns whether a message's remote images load automatically: its sender
 *  is on the allowlist, and the server did not find the message forged. */
export function imagesTrusted(v: MessageView | null | undefined): boolean {
  return !!v?.sender?.images && !v.sender.unverified
}

/** State of a message's remote images, as reported by its frame and the
 *  fetches. */
export interface ImageState {
  /** Placeholders worth fetching. Those shaped like pixels are left out. */
  want: number[]
  pixels: number
  /** Incremented by each frame that reports, because a new frame needs the
   *  images again. */
  frame: number
  /** The frame the images were requested for, if any. */
  asked: number
  loading: number
  loaded: number
  /** Placeholders whose image failed to load. They are requested again on
   *  demand. */
  failed: number[]
  error: string | null
}

/** Composer handlers called when its commands run. */
export interface ComposerApi {
  send(): void
  /** Resolves to false, with the composer still open, when the draft could
   *  not be saved. */
  close(): Promise<boolean>
  save(): void
  attach(): void
  attachPaths(paths: string[]): void
  sendLater(): void
  chooseTemplate(): void
  saveTemplate(): void
  /** Called with files dropped at window point (`x`, `y`). */
  dropped(paths: string[], x: number, y: number): void
  togglePlain(): void
  toggleQuote(): void
  editQuote(): void
  toggleCc(): void
  toggleReceipt(): void
  togglePriority(): void
  toggleSign(): void
  toggleEncrypt(): void
  switchFrom(): void
  link(): void
  discard(): void
}

/** A list to pick from, such as the outbox or a message's attachments. */
export interface Choice {
  title: string
  /** Key help shown under the list. */
  hint: string
  items: { label: string; detail?: string; warn?: boolean }[]
  /** `alt` is Mod+Enter (or Mod+s). */
  pick(index: number, alt: boolean): void
  /** One-word label for what `alt` does. A button on each line does it too. */
  alt?: string
  /** A text field above the list. Enter submits what is typed. */
  input?: {
    placeholder: string
    /** Initial value of the field, selected. */
    value?: string
    /** Shown under the field while typing. `bad` marks invalid input. */
    preview(text: string): { text: string; bad: boolean } | null
    submit(text: string): void
  }
}

/** Keys that label jump targets, home row first. */
const LABELS = 'asdfghjklqwertyuiopzxcvbnm'

/** Visual mode (V): the rows from the anchor to the cursor are selected as
 *  the cursor moves. */
export interface Visual {
  /** The row visual mode started on (location id). */
  anchor: number
  /** The previous selection, which Escape restores. */
  before: number[]
}

/** Commands that move the cursor or only view, which keep visual mode on.
 *  Any other command ends it and leaves the range selected. */
const IN_VISUAL = new Set([
  'list.next', 'list.prev', 'list.first', 'list.last', 'list.page_down', 'list.page_up',
  'list.next_unread', 'list.prev_unread', 'jump.forward', 'jump.backward',
  'visual.swap', 'visual.end', 'visual.cancel', 'reader.toggle_preview', 'reader.toggle_text',
  'help.keys', 'palette.open',
])

export interface Jump {
  dir: 1 | -1
  /** The two keys typed so far. */
  keys: string
  /** Label → row index, once there are several matches. */
  labels: [string, number][] | null
}

export interface Toast {
  id: number
  text: string
  error: boolean
  undo: boolean
  /** The toast closes at a fixed time (a send that can still be undone), so
   *  hovering over it does not keep it open. */
  timed: boolean
  /** A button for the action the toast is about. */
  action?: { label: string; run: () => void }
}

/** An item of a menu at the pointer. */
export interface MenuItem {
  label: string
  /** The equivalent keys, shown beside the item. */
  keys?: string
  danger?: boolean
  disabled?: boolean
  /** For one of a set of options: a check mark beside the selected one. */
  checked?: boolean
  run?: () => void
}

/** A menu at the pointer. A `null` item is a divider. */
export interface Menu {
  x: number
  y: number
  /** For a menu opened from a button: where it goes when there is no room
   *  below the button. */
  above?: number
  items: (MenuItem | null)[]
}

/** Where a menu opens: at the pointer, or below the button that opens it. */
export type MenuAt = { x: number; y: number } | Element

/** Messages being dragged to a folder. */
export interface Drag {
  rows: ListRow[]
  /** The account all of them are in. They can only go to its folders. */
  account: number | null
  x: number
  y: number
  /** The folder under the pointer, if they can go there. */
  over: number | null
}

const LAYOUT = 'yoji.layout'
const ZOOM = 'yoji.zoom'
const THREADS = 'yoji.threads'
/** The settings section to reopen after the language changes. */
const REOPEN = 'yoji.reopen'

/** Returns, for a message window, the location it was opened on, as given by
 *  the window (or `?message=` on the dev server). */
function soloAt(): number | null {
  const given = (window as unknown as { __YOJI_SOLO?: { location?: unknown } }).__YOJI_SOLO?.location
  const n = Number(given ?? new URLSearchParams(window.location.search).get('message'))
  // A negative value is an .eml file opened from disk (`files.rs`).
  return Number.isInteger(n) && n !== 0 ? n : null
}

/** Commands that cannot apply to a message read from a file, which is in no
 *  folder. It must be imported first. */
const NOT_FROM_FILE = /^(message\.(?!(print|copy_text|copy_source|charset|import|export)$)|compose\.|thread\.)/

/** Commands a message window has no use for, since it has no list or
 *  sidebar. */
const NOT_SOLO = /^(folder\.|list\.|search\.|select\.|visual\.|jump\.|sidebar\.|reader\.toggle_preview$|reader\.(next|prev)_message$|message\.open$|message\.open_window$)/
const SORT = 'yoji.sort'
const SIDE = 210

/** Requests sent to the reading frame. */
export type FrameMessage =
  | { type: 'yoji:scroll'; lines: number }
  | { type: 'yoji:scroll'; pages: number }
  | { type: 'yoji:scroll'; to: 'top' | 'bottom' }
  | { type: 'yoji:quotes' }
  | { type: 'yoji:find'; query: string; step: 0 | 1 | -1 }
  | { type: 'yoji:zoom'; factor: number }
  | { type: 'yoji:hints' }
  | { type: 'yoji:hints-show'; labels: string[]; typed: string }
  | { type: 'yoji:hints-clear' }
  | { type: 'yoji:image'; index: number; data: string; density: number }

/** Link hints (`o`): the links visible in the message, each with its label. */
export interface Hints {
  /** Null until the frame reports which links are in view. */
  links: { href: string; text: string; label: string }[] | null
  typed: string
}

class Mail {
  accounts = $state<AccountView[]>([])
  boxes = $state<MailboxView[]>([])
  mailboxId = $state<number | null>(null)
  rows = $state<ListRow[]>([])
  cursor = $state(0)
  selected = new SvelteSet<number>()
  /** Where keys go: the list, the folders beside it (`h`), the reader, or a
   *  draft. */
  mode = $state<'list' | 'folders' | 'reader' | 'compose'>('list')
  overlay = $state<Overlay>(null)
  /** What the picker is open for. */
  picking = $state<'move' | 'copy' | 'goto' | 'import'>('goto')
  preview = $state(true)
  /** The message the reader shows: the one under the cursor, or, in the
   *  reader, one from its conversation. Its header is shown immediately. */
  shown = $state.raw<ListRow | null>(null)
  /** `shown` with its body, once the body has arrived. */
  view = $state.raw<MessageView | null>(null)
  /** Messages near the cursor, with their bodies, which the reader keeps
   *  rendered off-screen so that moving to one shows it immediately. */
  warm = $state.raw<MessageView[]>([])
  /** In the reader, the conversation of the opened message, oldest first, if
   *  it has more than that one message. */
  thread = $state.raw<ListRow[] | null>(null)
  preferText = $state(false)
  toasts = $state<Toast[]>([])
  pending = $state<Pending | null>(null)
  keymapPath = $state('')
  rulesPath = $state('')
  /** The rules in effect, as the settings window shows them. */
  rulesLoaded = $state<RulesLoaded | null>(null)
  /** The settings window's current section, kept for next time. */
  prefsAt = $state('list')
  viewConfig = $state<View>({ ui: { lang: 'auto', pinyin: 'full' }, accounts: { bar: true, tag: 'right', colors: {} }, compose: { undo_send: 10, vim: false }, window: { background: true }, update: { check: true, url: '' } })
  viewPath = $state('')
  /** The account the setup overlay asks a password for. */
  passwordFor = $state<number | null>(null)
  /** Search results replace the folder's list while this is set. */
  search = $state<{
    query: string
    problems: string[]
    searching: boolean
    /** State of the server search for mail whose body is not stored
     *  locally: not started, running, or done. */
    server: 'no' | 'asking' | 'done'
    /** Number of rows found only by a server. */
    fromServer: number
    /** Why a server did not respond. */
    serverProblems: string[]
  } | null>(null)
  /** Whether the search box has keyboard focus. */
  searchFocus = $state(false)
  jump = $state<Jump | null>(null)
  visual = $state<Visual | null>(null)
  hints = $state<Hints | null>(null)
  /** Rows on screen, set by the list: [first, last). */
  viewport = $state<[number, number]>([0, 0])
  /** The draft being written. The composer replaces the list. */
  composing = $state<DraftView | null>(null)
  /** The message just sent, while it can still be undone. */
  pendingSend: { id: number; until: number; toast: number } | null = null
  /** Messages waiting, scheduled, being sent or failed. */
  outbox = $state<OutboxRow[]>([])
  choice = $state<Choice | null>(null)
  /** The account whose settings are open. */
  settingsFor = $state<number | null>(null)
  /** The person the address book opens on: an existing entry, or one to be
   *  added. */
  contactsFor = $state<Addr | null>(null)
  /** The attachments being previewed, and the current one. */
  previewing = $state.raw<{ message: number; files: Attachment[]; at: number } | null>(null)

  /** Whether the mouse is in use, so that what it can click is highlighted
   *  under it. A key press turns this off again. */
  pointing = $state(false)
  menu = $state.raw<Menu | null>(null)
  /** Key handler for the open menu, wherever the keyboard focus is. */
  menuKey: ((key: string) => void) | null = null
  drag = $state<Drag | null>(null)
  /** The link under the mouse in the shown message. `odd` is set when its
   *  text names another site. */
  linkHover = $state.raw<{ href: string; odd: boolean } | null>(null)
  /** Find in the shown message: the query, the number of matches the frame
   *  found (`most` means it stopped counting), and the current match. */
  find = $state<{ query: string; count: number; at: number; most: boolean } | null>(null)
  /** Incremented when the find field is requested, so that it takes focus. */
  findAsked = $state(0)
  /** Zoom level for messages. 1 is their original size. */
  zoom = $state(1)
  /** Whether lists are grouped by conversation, with one row per thread.
   *  Drafts and search results are still listed message by message. */
  byThread = $state(false)
  /** Set when this window shows a single message: its current location and
   *  the window's label. */
  solo = $state<{ location: number; label: string } | null>(
    ((at) => (at ? { location: at, label: `message-${at}` } : null))(soloAt()),
  )
  /** Sort order of folder lists. Search results are still sorted by date. */
  sort = $state<Sort>({ ...DEFAULT_SORT })
  /** What the picker moves. `keep` means a single row a button was on, and
   *  the selection stays. */
  moving: { rows: ListRow[]; keep: boolean } = { rows: [], keep: false }
  /** Width of the sidebar, and of the list beside the preview once it has
   *  been dragged (until then it takes its share of the window). */
  side = $state(SIDE)
  listWidth = $state<number | null>(null)
  /** Incremented when the keymap is loaded, so the keys shown on buttons
   *  update. */
  private keymapRev = $state(0)
  /** The single row a button acts on, regardless of the selection. */
  private sole: ListRow | null = null

  composer: ComposerApi | null = null
  private modeBefore: 'list' | 'folders' | 'reader' = 'list'

  frame: ((m: FrameMessage) => void) | null = null
  /** While a key from the reading frame is handled, the text selected in the
   *  shown message, so that a reply quotes only that. */
  keySelection = ''
  /** Sends to the frames that show a message. */
  frameFor: ((message: number, m: FrameMessage) => void) | null = null
  /** The proxy remote images go through. With a proxy they load
   *  automatically. */
  imageProxy = $state<string | null>(null)
  images = $state<Record<number, ImageState>>({})
  /** Messages whose images the user asked for, without a proxy. */
  private imagesAsked = new Set<number>()
  /** Sends to every frame, including off-screen ones. */
  frameAll: ((m: FrameMessage) => void) | null = null
  private loadedAll = false
  /** Bumped by every reload and local change. A list response that started
   *  under an older value is stale and dropped. */
  private listGen = 0
  /** List requests on their way. */
  private listInFlight = 0
  /** The page being loaded, shared by everyone who asks for more. */
  private moreLoading: Promise<void> | null = null
  private viewToken = 0
  private threadToken = 0
  private prefetchToken = 0
  private prefetchTimer: ReturnType<typeof setTimeout> | null = null
  /** Bodies already rendered, the most recently used last. */
  private views = new Map<string, MessageView>()
  /** The shown message whose read state is settled while it stays open:
   *  already marked read, or marked by hand. Nothing marks it again. */
  private settled: number | null = null
  /** The row yoji marked read as the user read it (see `keepRead`). */
  private readHere: number | null = null
  /** Direction the cursor last moved, so messages in that direction are
   *  prepared first. */
  private step = 1
  private toastId = 0
  private toastTimers = new Map<number, ReturnType<typeof setTimeout>>()
  private reloadTimer: ReturnType<typeof setTimeout> | null = null
  private countsTimer: ReturnType<typeof setTimeout> | null = null
  private previewTimer: ReturnType<typeof setTimeout> | null = null
  private searchTimer: ReturnType<typeof setTimeout> | null = null
  private searchToken = 0
  private serverTimer: ReturnType<typeof setTimeout> | null = null

  keys = new Dispatcher(
    (command, count) => this.run(command, count),
    (pending) => (this.pending = pending),
  )

  get mailbox(): MailboxView | null {
    return this.boxes.find((b) => b.id === this.mailboxId) ?? null
  }

  /** The account whose folders the sidebar lists: the open folder's, or the
   *  only one. The others are collapsed to one line. */
  get unfoldedAccount(): number | null {
    const a = this.mailbox?.account_id
    if (a && a > 0) return a
    return this.accounts.length === 1 ? this.accounts[0].id : null
  }

  /** Whether the list combines several accounts: all inboxes (all mail or
   *  unread only) or all sent folders. */
  get unified(): boolean {
    return this.mailboxId === UNIFIED || this.mailboxId === UNREAD || this.mailboxId === ALL_SENT
  }

  /** The account a row is in. */
  accountOf(row: ListRow): number | null {
    return this.boxes.find((b) => b.id === row.mailbox_id)?.account_id ?? null
  }

  /** The current account: the open folder's, or, in the unified inbox and
   *  search results, that of the message under the cursor. */
  get account(): number | null {
    const a = this.mailbox?.account_id
    if (a && a > 0) return a
    const row = this.current
    return (row && this.accountOf(row)) ?? this.accounts[0]?.id ?? null
  }

  get current(): ListRow | null {
    return this.rows[this.cursor] ?? null
  }

  /** The rows an action applies to: the selected rows, or the one under the
   *  cursor. In the reader, only the message being read, because the
   *  selection belongs to the list. */
  get targets(): ListRow[] {
    if (this.sole) return [this.sole]
    if (this.selected.size && this.mode !== 'reader') return this.rows.filter((r) => this.selected.has(r.location_id))
    return this.current ? [this.current] : []
  }

  /** The active keymap mode. Visual mode uses the list's with a few
   *  changes. */
  get keyMode(): string {
    return this.visual && this.mode === 'list' ? 'visual' : this.mode
  }

  /** Applies view.toml's language once read. A language other than this
   *  page's reloads the window, with the settings reopened where they were.
   *  Returns true if it reloads. */
  followLang(setting: string): boolean {
    if (this.overlay === 'prefs') sessionStorage.setItem(REOPEN, this.prefsAt)
    if (follow(setting)) return true
    sessionStorage.removeItem(REOPEN)
    return false
  }

  async start() {
    this.loadLayout()
    // Before the folders are loaded, because server-side folder names use
    // the language.
    await api.setLang(lang).catch(() => {})
    await listen<SyncEvent>('yoji://sync', (e) => this.onSync(e))
    await listen<{ modes: Record<string, Record<string, string>>; error: string | null; path: string }>(
      'yoji://keymap',
      (k) => {
        this.keys.setKeymap(k.modes)
        this.keymapRev++
        this.keymapPath = k.path
        this.toast(k.error ? t`键位文件有错，暂用默认：${tr(k.error)}` : t('键位已重新加载'), !!k.error)
      },
    )
    // A clicked notification or an opened link goes to the main window.
    await listen<string>('yoji://open', (target) => !this.solo && this.openTarget(target))
    await listen<string>('yoji://notify-trouble', (text) => this.troubleOnce(tr(text)))
    await listen<string>('yoji://notice', (text) => this.toast(tr(text)))
    // A newer yoji, found by the daily check.
    await listen<UpdateInfo>('yoji://update', (u) => {
      if (this.solo || this.overlay === 'update') return
      this.toastAction(t`yoji ${u.version} 出来了`, t('看看'), () => (this.overlay = 'update'))
    })
    await listen<{ on: boolean; changed: number; failed: number }>('yoji://vault', (d) => {
      if (d.failed)
        this.toast(
          d.on
            ? t`${d.failed} 个本地邮件文件没能加密（密钥对不上或文件坏了）；其余的加密好了`
            : t`${d.failed} 个本地邮件文件没能解密（密钥对不上或文件坏了）；其余的解密好了`,
          true,
        )
      else if (d.changed) this.toast(d.on ? t`本地邮件文件都加密好了（${d.changed} 个）` : t`本地邮件文件都解密好了（${d.changed} 个）`)
    })
    await listen<SentEvent>('yoji://sent', (e) => this.onSent(e))
    await listen<ImageEvent>('yoji://image', (e) => this.onImage(e))
    this.imageProxy = await api.imageProxy().catch(() => null)
    await listen<{ paths: string[]; x: number; y: number; window?: string }>('yoji://drop', async (d) => {
      if ((d.window ?? 'main') !== (this.solo?.label ?? 'main')) return
      if (this.composer) return this.composer.dropped(d.paths, d.x, d.y)
      // Files dropped while no message is being written start a new one.
      if (this.overlay || this.solo) return
      await this.compose('new')
      await tick()
      const composer = this.composer as ComposerApi | null
      composer?.attachPaths(d.paths)
    })
    await listen<RulesLoaded>('yoji://rules', (r) => {
      this.rulesPath = r.path
      this.rulesLoaded = r
      // The settings window shows the change itself.
      if (r.error || this.overlay !== 'prefs')
        this.toast(r.error ? t`规则文件有错，暂用默认：${tr(r.error)}` : t('规则已重新加载'), !!r.error)
    })
    const rules = await api.rules()
    this.rulesPath = rules.path
    this.rulesLoaded = rules
    if (rules.error) this.toast(t`规则文件有错，暂用默认：${tr(rules.error)}`, true)
    await listen<ViewLoaded>('yoji://view', (v) => {
      if (!v.error && this.followLang(v.view.ui.lang)) return
      this.viewConfig = v.view
      this.viewPath = v.path
      if (v.error || this.overlay !== 'prefs')
        this.toast(v.error ? t`界面设置文件有错，暂用默认：${tr(v.error)}` : t('界面设置已重新加载'), !!v.error)
    })
    const view = await api.view()
    if (!view.error && follow(view.view.ui.lang)) return
    this.viewConfig = view.view
    this.viewPath = view.path
    if (view.error) this.toast(t`界面设置文件有错，暂用默认：${tr(view.error)}`, true)
    const keymap = await api.keymap()
    this.keys.setKeymap(keymap.modes)
    this.keymapRev++
    this.keymapPath = keymap.path
    if (keymap.error) this.toast(t`键位文件有错，暂用默认：${tr(keymap.error)}`, true)
    await this.loadAccounts()
    this.loadOutbox()
    if (this.solo) return this.reloadSolo()
    if (!this.accounts.length) this.overlay = 'setup'
    const reopen = sessionStorage.getItem(REOPEN)
    if (reopen) {
      sessionStorage.removeItem(REOPEN)
      this.prefsAt = reopen
      this.overlay = 'prefs'
    }
    const target = await api.startupOpen()
    if (target) {
      await this.openTarget(target)
      return
    }
    await this.openHome()
  }

  /** Opens the unified inbox when there are several accounts, else the
   *  inbox. */
  async openHome() {
    const home = this.boxes.find((b) => b.id === UNIFIED) ?? this.boxes.find((b) => b.role === 'inbox') ?? this.boxes[0]
    if (home) await this.openMailbox(home.id)
    else {
      this.mailboxId = null
      this.rows = []
      this.view = null
    }
  }

  private troubled = false

  /** Reports a new-mail card problem once per run, not on every new mail. */
  private troubleOnce(text: string) {
    if (this.troubled) return
    this.troubled = true
    this.toast(text, true)
  }

  /** Opens the target of a card click (`yoji://msg/<id>` or
   *  `yoji://inbox/<account>`), or a `mailto:` link yoji was opened with. */
  async openTarget(target: string) {
    if (/^mailto:/i.test(target)) return this.compose('new', null, target)
    // A draft yoji-cli wrote. With `?confirm` it waits for the user to send it.
    const draft = /^yoji:\/\/draft\/(\d+)(\?confirm)?$/.exec(target)
    if (draft) {
      const id = Number(draft[1])
      await this.resume(() => api.draft(id))
      if (draft[2] && this.composing?.draft.id === id) {
        this.toast(t('agent 写好了这封信：看过之后按发送，不想发就关掉，会留作草稿'))
      }
      return
    }
    // A link copied from yoji, naming the message by its Message-ID.
    const mid = /^yoji:\/\/mid\/(.+)$/.exec(target)
    if (mid) {
      let msgid = mid[1]
      try {
        msgid = decodeURIComponent(msgid)
      } catch {
        // Not encoded after all.
      }
      const id = await api.findMessage(msgid).catch(() => null)
      if (id == null) {
        this.toast(t('没找到这封邮件：可能删掉了，或者在别的电脑上的账号里'), true)
        return
      }
      return this.openTarget(`yoji://msg/${id}`)
    }
    // Open the message the card is about. The draft is kept.
    if (this.composer && !(await this.composer.close())) return
    const msg = /^yoji:\/\/msg\/(\d+)$/.exec(target)
    const inbox = /^yoji:\/\/inbox\/(\d+)$/.exec(target)
    this.overlay = this.overlay === 'setup' ? this.overlay : null
    if (inbox) {
      const box = this.boxes.find((b) => b.role === 'inbox' && b.account_id === Number(inbox[1]))
      if (box) await this.openMailbox(box.id)
      return
    }
    if (!msg) return
    let view: MessageView
    try {
      view = await api.message(Number(msg[1]), this.preferText)
    } catch (e) {
      this.toast(t`这封邮件打不开了：${errorText(e)}`, true)
      return
    }
    // Use its location in the inbox if it is there, else the first folder it
    // is in.
    const role = (id: number) => this.boxes.find((b) => b.id === id)?.role
    const at = view.detail.locations.find((l) => role(l[1]) === 'inbox') ?? view.detail.locations[0]
    if (!at) {
      this.toast(t('这封邮件已经不在任何文件夹里了'), true)
      return
    }
    const [location, mailbox] = at
    if (this.mailboxId !== mailbox) await this.openMailbox(mailbox)
    else await this.reload()
    let index = this.rows.findIndex((r) => r.location_id === location)
    while (index < 0 && !this.loadedAll && this.rows.length < 5000) {
      await this.more()
      index = this.rows.findIndex((r) => r.location_id === location)
    }
    if (index < 0) {
      this.toast(t('在列表里没找到这封邮件'), true)
      return
    }
    this.cursor = index
    this.mode = 'reader'
    this.open(this.current)
  }

  async loadAccounts() {
    this.views.clear()
    this.accounts = await api.accounts()
    await this.loadCounts()
  }

  async loadCounts() {
    const all: MailboxView[] = []
    if (this.accounts.length > 1) {
      const c = await api.unifiedCounts()
      all.push({ id: UNIFIED, account_id: 0, name: t('所有收件箱'), role: 'unified', total: c.total, unread: c.unread })
    }
    const boxes: MailboxView[] = []
    for (const a of this.accounts) boxes.push(...(await api.mailboxes(a.id)))
    if (this.accounts.length) {
      const unread = boxes.reduce((n, b) => n + (b.role === 'inbox' ? b.unread : 0), 0)
      all.push({ id: UNREAD, account_id: 0, name: t('所有未读'), role: 'unread', total: unread, unread })
    }
    if (this.accounts.length > 1) {
      const total = boxes.reduce((n, b) => n + (b.role === 'sent' ? b.total : 0), 0)
      all.push({ id: ALL_SENT, account_id: 0, name: t('所有已发送'), role: 'all_sent', total, unread: 0 })
    }
    this.boxes = [...all, ...boxes]
  }

  /** Whether a change in `mailbox` changes what the list shows. */
  private shows(mailbox: number): boolean {
    if (mailbox === this.mailboxId) return true
    if (!this.unified) return false
    return this.boxes.find((b) => b.id === mailbox)?.role === (this.mailboxId === ALL_SENT ? 'sent' : 'inbox')
  }

  private onSync(e: SyncEvent) {
    switch (e.kind) {
      case 'state': {
        const a = this.accounts.find((x) => x.id === e.account)
        if (a) {
          a.state = e.state.state
          a.error = e.state.error
        }
        break
      }
      case 'mailboxes':
        this.scheduleCounts()
        break
      case 'changed':
        this.scheduleCounts()
        if (this.shows(e.mailbox)) this.scheduleReload()
        break
      case 'rescued': {
        const from = this.boxes.find((b) => b.id === e.from)?.name ?? t('垃圾邮件')
        this.toast(t`${e.messages.length} 封邮件从「${from}」移回了收件箱（发件人在永不进垃圾箱的名单里）`)
        this.scheduleCounts()
        this.scheduleReload()
        break
      }
      case 'new_mail':
      case 'flags':
        this.scheduleCounts()
        if (e.kind === 'new_mail' && this.shows(e.mailbox)) this.scheduleReload()
        break
      case 'op_failed':
        this.toast(t`「${tr(e.label)}」没能同步到服务器：${tr(e.error)}`, true)
        this.scheduleReload()
        break
      case 'body':
        this.forgetView(e.message)
        if (this.shown?.message_id === e.message && !this.view?.rendered) this.show(this.shown, this.mode === 'reader')
        break
    }
  }

  private scheduleReload() {
    if (this.reloadTimer) clearTimeout(this.reloadTimer)
    this.reloadTimer = setTimeout(() => this.reload(), 250)
  }

  private scheduleCounts() {
    if (this.countsTimer) clearTimeout(this.countsTimer)
    this.countsTimer = setTimeout(() => this.loadCounts(), 400)
  }

  async openMailbox(id: number) {
    if (this.solo) return
    this.search = null
    this.searchFocus = false
    this.mailboxId = id
    this.rows = []
    this.cursor = 0
    this.selected.clear()
    this.visual = null
    this.loadedAll = false
    // Moving through the folders with j / k keeps the keys there.
    if (this.mode !== 'folders') this.mode = 'list'
    this.shown = null
    this.view = null
    this.thread = null
    this.warm = []
    await this.reload()
  }

  /** Reloads what is shown, keeping the cursor on the same message. */
  async reload() {
    if (this.solo) return this.reloadSolo()
    if (this.search) return this.runSearch(true)
    const id = this.mailboxId
    if (id == null) return
    const want = Math.max(PAGE, this.rows.length)
    const gen = ++this.listGen
    const rows = await this.pages(id, want)
    // A newer reload, a change made here or another folder made it stale.
    if (gen !== this.listGen || id !== this.mailboxId) return
    const [before, from, keep] = [this.rows, this.cursor, this.current?.location_id]
    this.loadedAll = rows.length < want
    this.keepRead(rows, this.current, compareRows(this.sort))
    this.rows = rows
    this.cursor = this.cursorIn(rows, before, from)
    // A conversation's row moves to its newest message, and the selection
    // follows it.
    for (const s of [...this.selected]) {
      const row = rows.find((r) => r.location_id === s) ?? rows.find((r) => r.members?.includes(s))
      this.selected.delete(s)
      if (row) this.selected.add(row.location_id)
    }
    this.spanVisual()
    // If it is the same message, or a reply arrived in the conversation being
    // read, the reader keeps showing it.
    const now = this.current
    if (now?.location_id === keep || (keep != null && now?.members?.includes(keep))) return
    // Mail that arrives in an empty list is shown, not opened, because the
    // reader would mark it read with no one looking.
    if (keep == null && this.mode === 'reader') this.show(this.current, false)
    else this.onCursor()
  }

  /** Drops read mail from a list of unread mail, except the message the user
   *  is on that yoji marked read while they read it. Otherwise it would
   *  vanish from under them, and the reader would move on to the next one and
   *  mark that read too. It is dropped once they move on. */
  private keepRead(rows: ListRow[], was: ListRow | null, order = compareRows(DEFAULT_SORT)) {
    if (!was || was.location_id !== this.readHere) return
    if (rows.some((r) => r.location_id === was.location_id || r.members?.includes(was.location_id))) return
    const at = rows.findIndex((r) => order(was, r) < 0)
    rows.splice(at < 0 ? rows.length : at, 0, { ...was })
  }

  /** Returns the cursor position in a reloaded list: on its message, or, if
   *  that is gone, on the first following message still there (rows above
   *  may have gone with it). */
  private cursorIn(rows: ListRow[], before: ListRow[], from: number): number {
    if (!before[from]) return Math.max(0, Math.min(from, rows.length - 1))
    const at = new Map<number, number>()
    rows.forEach((r, i) => {
      for (const id of r.members ?? []) at.set(id, i)
      at.set(r.location_id, i)
    })
    for (const r of before.slice(from)) {
      const i = at.get(r.location_id)
      if (i != null) return i
    }
    return Math.max(0, rows.length - 1)
  }

  /** Reloads a message window's single row, wherever its message is now. If
   *  the message moved elsewhere, the window follows it. */
  private async reloadSolo() {
    const s = this.solo
    if (!s) return
    const row = await api.listRow(s.location).catch(() => null)
    this.loadedAll = true
    if (!row) {
      this.rows = []
      if (this.shown) this.show(null, false)
      return
    }
    const moved = row.location_id !== s.location || this.shown?.location_id !== row.location_id
    s.location = row.location_id
    this.mailboxId = row.mailbox_id
    this.rows = [row]
    this.cursor = 0
    this.mode = this.composing ? this.mode : 'reader'
    if (moved && !this.composing) this.open(row)
  }

  /** Loads the next page of the folder. Calls made while a page is loading
   *  share it, so the same page is never appended twice. */
  private more(): Promise<void> {
    this.moreLoading ??= this.loadMore().finally(() => (this.moreLoading = null))
    return this.moreLoading
  }

  private async loadMore() {
    const id = this.mailboxId
    if (id == null || this.loadedAll || this.search) return
    const [gen, offset] = [this.listGen, this.rows.length]
    const page = await this.tracked(this.page(id, offset, PAGE))
    // A reload or a change made here since then has its own rows.
    if (gen !== this.listGen || id !== this.mailboxId || offset !== this.rows.length) return
    this.loadedAll = page.length < PAGE
    this.rows = [...this.rows, ...page]
  }

  /** Loads more rows when row `index` is near the end of those loaded. */
  loadNear(index: number) {
    if (this.rows.length && index > this.rows.length - 60) this.more()
  }

  /** Moves to the last message, loading the rest of the folder first. */
  private async toLast() {
    while (!this.loadedAll && !this.search) {
      const had = this.rows.length
      await this.more()
      if (this.rows.length === had) break
    }
    this.moveCursor(this.rows.length - 1)
  }

  /** Returns the first `want` rows of a folder, in as many calls as the
   *  list commands' limit needs. */
  private async pages(id: number, want: number): Promise<ListRow[]> {
    const rows: ListRow[] = []
    while (rows.length < want) {
      const n = Math.min(MAX_PAGE, want - rows.length)
      const page = await this.tracked(this.page(id, rows.length, n))
      rows.push(...page)
      if (page.length < n) break
    }
    return rows
  }

  /** Counts a list request as on its way until it settles. */
  private async tracked<T>(request: Promise<T>): Promise<T> {
    this.listInFlight++
    try {
      return await request
    } finally {
      this.listInFlight--
    }
  }

  /** Returns a page of a folder's list, by message or by conversation, in
   *  the chosen order. */
  private page(id: number, offset: number, limit: number): Promise<ListRow[]> {
    const folded = this.byThread && this.boxes.find((b) => b.id === id)?.role !== 'drafts'
    const sort = isDefault(this.sort) ? undefined : { ...this.sort }
    return folded ? api.listThreads(id, offset, limit, sort) : api.list(id, offset, limit, sort)
  }

  /** Changes the sort order of folder lists and stores it. */
  setSort(sort: Sort) {
    this.sort = { ...sort }
    try {
      localStorage.setItem(SORT, JSON.stringify(sort))
    } catch {
      // Kept for this run only.
    }
    this.toast(t`列表${sortLabel(sort)}`, false, false, 1500)
    if (this.search) return
    this.visual = null
    this.loadedAll = false
    // The cursor stays on its message, wherever that went (`cursorIn`).
    this.reload()
  }

  /** Imports mail from files into `box`: the opened `file`, or picked files. */
  async importInto(box: MailboxView, file: number | null = null) {
    try {
      const n = await api.importMessages(box.id, file)
      if (n == null) return
      this.toast(n ? t`导入了 ${n} 封到「${box.name}」，正在放到服务器上` : t`导入了 ${n} 封到「${box.name}」`)
      this.scheduleCounts()
      if (this.shows(box.id)) this.scheduleReload()
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Saves messages as .eml files. */
  async exportRows(rows: ListRow[]) {
    const ids = [...new Set(rows.flatMap((r) => (r.members?.length ? r.members : [r.location_id])))]
    if (!ids.length) return
    try {
      const done = await api.exportMessages(ids)
      if (done) this.toast(t`存了 ${done[0]} 封：${done[1]}`)
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Saves a folder as one mbox file. */
  async exportFolder(box: MailboxView) {
    try {
      const done = await api.exportMailbox(box.id)
      if (!done) return
      const [n, failed, where] = done
      this.toast(failed ? t`「${box.name}」的 ${n} 封存进了 ${where}；${failed} 封的正文取不到，没存` : t`「${box.name}」的 ${n} 封存进了 ${where}`, failed > 0)
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Shows the sort orders below the list's button. Choosing the current one
   *  reverses it. */
  sortMenu(at: MenuAt) {
    const now = this.sort
    const flip = (o: (typeof ORDERS)[number]) =>
      o.by === now.by ? { by: o.by, ascending: !now.ascending } : { by: o.by, ascending: o.ascending }
    this.openMenu(at, [
      { label: t('列表排序'), disabled: true },
      ...ORDERS.map((o) => ({
        label: o.by === now.by ? t`${o.label}：${o.ways[now.ascending ? 1 : 0]}` : o.label,
        checked: o.by === now.by,
        run: () => this.setSort(flip(o)),
      })),
      null,
      {
        label: t`倒过来（${orderOf(now.by).ways[now.ascending ? 0 : 1]}）`,
        keys: this.keyOf('list.sort_reverse', 'list'),
        run: () => this.run('list.sort_reverse'),
      },
      !isDefault(now) && { label: t('回到按日期，新的在前'), run: () => this.run('list.sort_default') },
    ])
  }

  /** Picks the list's sort order. Picking the current one again reverses
   *  it. */
  chooseSort() {
    const now = this.sort
    this.choice = {
      title: t('列表按什么排？'),
      hint: t`现在${sortLabel(now)}；再选一次同一种就倒过来。搜索结果总是新的在前`,
      items: ORDERS.map((o) => ({
        label: o.by === now.by ? t`${o.label}（${o.ways[now.ascending ? 1 : 0]}，现在）` : o.label,
        detail: o.by === now.by ? t`回车换成${o.ways[now.ascending ? 0 : 1]}` : [o.ways[o.ascending ? 1 : 0], o.detail].filter(Boolean).join(t('；')),
      })),
      pick: (i) => {
        this.overlay = null
        const o = ORDERS[i]
        if (!o) return
        this.setSort(o.by === now.by ? { by: o.by, ascending: !now.ascending } : { by: o.by, ascending: o.ascending })
      },
    }
    this.overlay = 'choose'
  }

  /** Lists by conversation or message by message, and stores the choice. */
  setThreads(on: boolean) {
    this.byThread = on
    try {
      localStorage.setItem(THREADS, on ? '1' : '0')
    } catch {
      // Kept for this run only.
    }
    this.toast(on ? t('列表按会话折叠：一个会话一行') : t('列表逐封列出'), false, false, 1500)
    if (this.search) return
    this.visual = null
    this.loadedAll = false
    this.reload()
  }

  moveCursor(to: number) {
    if (!this.rows.length) return
    const next = Math.max(0, Math.min(to, this.rows.length - 1))
    if (next === this.cursor) return
    this.step = next > this.cursor ? 1 : -1
    this.cursor = next
    this.loadNear(this.cursor)
    this.spanVisual()
    this.onCursor()
  }

  /** Starts visual mode (V): selects from here to wherever the cursor goes. */
  startVisual() {
    const row = this.current
    if (!row) return
    this.visual = { anchor: row.location_id, before: [...this.selected] }
    this.spanVisual()
  }

  /** Updates the selection: the previous selection, plus the rows between the
   *  anchor and the cursor. */
  private spanVisual() {
    const v = this.visual
    if (!v) return
    const a = this.rows.findIndex((r) => r.location_id === v.anchor)
    if (a < 0) {
      this.visual = null
      return
    }
    const [from, to] = a < this.cursor ? [a, this.cursor] : [this.cursor, a]
    const here = new Set(this.rows.map((r) => r.location_id))
    const want = new Set(v.before.filter((id) => here.has(id)))
    for (let i = from; i <= to; i++) want.add(this.rows[i].location_id)
    for (const id of [...this.selected]) if (!want.has(id)) this.selected.delete(id)
    for (const id of want) this.selected.add(id)
  }

  /** Handles a click. The cursor moves there and the selection is cleared, as
   *  in a file manager. In visual mode the range follows the cursor. */
  clickRow(index: number) {
    if (!this.rows[index]) return
    if (this.mode === 'folders') this.mode = 'list'
    if (!this.visual) this.selected.clear()
    this.moveCursor(index)
  }

  /** Handles Ctrl/Cmd + click, which toggles that row's selection. The first
   *  row selected this way is added to the row under the cursor, because to
   *  a mouse user that row already looks selected. */
  tickOne(index: number) {
    const row = this.rows[index]
    if (!row) return
    const at = this.current
    if (!this.selected.size && at && at !== row) this.selected.add(at.location_id)
    if (this.selected.has(row.location_id)) this.selected.delete(row.location_id)
    else this.selected.add(row.location_id)
    this.moveCursor(index)
  }

  /** Toggles a row's checkbox. Only that row changes, and the cursor stays. */
  toggleTick(index: number) {
    const row = this.rows[index]
    if (!row) return
    if (this.selected.has(row.location_id)) this.selected.delete(row.location_id)
    else this.selected.add(row.location_id)
  }

  /** Handles Shift + click, which selects every row from the cursor to that
   *  one. */
  tickTo(index: number) {
    if (!this.rows[index]) return
    const [from, to] = index < this.cursor ? [index, this.cursor] : [this.cursor, index]
    for (let i = from; i <= to; i++) this.selected.add(this.rows[i].location_id)
    this.moveCursor(index)
  }

  /** Runs an action on the rows the keys point at. The selection is cleared,
   *  as an operator ends visual mode in vim. The reader leaves it alone. */
  private operate(action: Action, rows: ListRow[], dest?: number) {
    const done = this.act(action, rows, false, dest)
    if (this.mode !== 'reader' && !this.sole) this.selected.clear()
    return done
  }

  /** Runs a command on a single row, regardless of the selection and the
   *  cursor. Used by a button on that row or on the shown message. */
  runOn(row: ListRow, command: string) {
    this.sole = row
    try {
      this.run(command)
    } finally {
      this.sole = null
    }
  }

  /** Makes the reader follow the cursor. */
  private onCursor() {
    if (this.mode === 'reader') this.open(this.current)
    else if (this.preview) this.show(this.current, false)
    else this.prefetchSoon()
  }

  /** Opens a list row in the reader: the row's message, with its
   *  conversation. */
  private open(row: ListRow | null) {
    this.show(row, true)
    const token = ++this.threadToken
    if (!row) {
      this.thread = null
      return
    }
    // Moving within the same conversation keeps the thread.
    if (this.thread?.some((r) => r.message_id === row.message_id)) return
    this.thread = null
    const from = this.search || this.mailboxId == null ? row.mailbox_id : this.mailboxId
    api.thread(row.message_id, from).then(
      (rows) => {
        if (token !== this.threadToken) return
        this.thread = rows.length > 1 ? rows : null
        if (this.thread) this.prefetchSoon()
      },
      () => {},
    )
  }

  /** Shows a message, immediately if its body is ready, else once the cursor
   *  rests for a moment. `open` means the reader opened it, so it is read. */
  private show(row: ListRow | null, open: boolean) {
    if (this.previewTimer) clearTimeout(this.previewTimer)
    if (this.hints) this.endHints()
    this.linkHover = null
    if (row?.message_id !== this.shown?.message_id) this.settled = null
    const token = ++this.viewToken
    this.shown = row
    if (!row) {
      this.view = null
      return
    }
    const ready = this.ready(row.message_id)
    if (ready) {
      this.view = ready
      this.shownReady(row, ready, open)
      return
    }
    this.view = null
    this.previewTimer = setTimeout(() => this.fetchView(row, open, token), open ? 0 : 50)
  }

  private async fetchView(row: ListRow, open: boolean, token: number) {
    let view: MessageView
    try {
      view = await api.message(row.message_id, this.preferText)
    } catch (e) {
      if (token === this.viewToken) this.toast(errorText(e), true)
      return
    }
    this.remember(view)
    if (token !== this.viewToken) return
    this.view = view
    this.shownReady(row, view, open)
  }

  /** Called when the shown message has its body. It is marked read if it was
   *  opened (unless it could not be shown), and the next messages are
   *  prepared. */
  private shownReady(row: ListRow, view: MessageView, open: boolean) {
    if (open && view.rendered) this.readNow(row)
    this.loadImages(false)
    this.prefetchSoon()
  }

  /** Records which of its message's remote images a frame reports as worth
   *  fetching. */
  noteRemote(message: number, want: number[], pixels: number) {
    const was = this.images[message]
    this.images[message] = {
      want,
      pixels,
      frame: (was?.frame ?? 0) + 1,
      asked: 0,
      loading: 0,
      loaded: 0,
      failed: [],
      error: null,
    }
    if (message === this.shown?.message_id) this.loadImages(false)
  }

  /** Loads the shown message's remote images: automatically through the
   *  proxy, or without one when `asked` (Space i). Images fetched before come
   *  from disk. With `again` (Space i, or a newly set proxy), the ones that
   *  failed are requested once more. */
  loadImages(asked: boolean, again = asked) {
    const v = this.view
    const s = this.shown
    const remote = v?.rendered?.remote ?? []
    if (!v || !s || v.detail.message_id !== s.message_id || !remote.length) {
      if (asked) this.toast(t('这封邮件没有远程图片'))
      return
    }
    const id = s.message_id
    if (asked) this.imagesAsked.add(id)
    if (!this.imageProxy && !this.imagesAsked.has(id) && !imagesTrusted(v)) return
    const st = this.images[id]
    if (!st || st.loading) return
    const fresh = st.asked !== st.frame
    if (!fresh && !(again && st.failed.length)) return
    const wanted = (fresh ? st.want : st.failed).filter((i) => remote[i]).map((i): [number, string] => [i, remote[i]])
    if (!wanted.length) return
    st.asked = st.frame
    st.loading = wanted.length
    if (fresh) st.loaded = 0
    st.failed = []
    st.error = null
    api.fetchImages(id, wanted, !this.imageProxy).catch((e) => {
      st.loading = 0
      st.failed = wanted.map(([i]) => i)
      st.error = errorText(e)
      this.toast(st.error, true)
    })
  }

  /** Lets the remote images of the shown message's sender, or of everyone at
   *  its domain, load automatically from now on. */
  alwaysImages() {
    const v = this.view
    const addr = v?.detail.from_addr?.trim().toLowerCase() ?? ''
    if (!v || v.detail.message_id !== this.shown?.message_id || !addr.includes('@')) {
      this.toast(t('这封邮件没有发件人地址'))
      return
    }
    if (v.sender?.unverified) {
      this.toast(t('服务器没能确认这封信真是这个发件人发的，不能凭它把图片设成自动加载'), true)
      return
    }
    const domain = addr.slice(addr.lastIndexOf('@') + 1)
    const patterns = [addr, `@${domain}`]
    this.choice = {
      title: t('以后谁的远程图片自动加载？'),
      hint: this.imageProxy
        ? t('设了图片代理，图片本来就经代理自动加载；名单留着，代理去掉以后用')
        : t('直连加载，发件人能看到你的 IP 和打开的时间。服务器认证对不上的信照旧不加载'),
      items: [
        { label: addr, detail: t('只是这个地址') },
        { label: t`@${domain} 的所有人`, detail: t('这个域名和它下面的子域名') },
      ],
      pick: (i) => {
        this.overlay = null
        if (patterns[i]) void this.allowImages(patterns[i], true)
      },
    }
    this.overlay = 'choose'
  }

  /** Stops the images of the shown message's sender from loading
   *  automatically. */
  neverImages() {
    const p = this.view?.sender?.images
    if (!p) this.toast(t('这个发件人的图片本来就不自动加载'))
    else void this.allowImages(p, false)
  }

  /** Lists the senders whose images load automatically. Picking one removes
   *  it. */
  async imageSenders() {
    let list: string[]
    try {
      list = await api.imageSenders()
    } catch (e) {
      this.toast(errorText(e), true)
      return
    }
    if (!list.length) {
      this.toast(t('还没有设成自动加载图片的发件人：看信时点“总是加载这个发件人的图片”'))
      return
    }
    this.choice = {
      title: t('这些发件人的远程图片自动加载'),
      hint: t('选一个，把它从名单上去掉'),
      items: list.map((p) => ({ label: p, detail: p.startsWith('@') ? t('这个域名的所有人') : '' })),
      pick: (i) => {
        this.overlay = null
        if (list[i]) void this.allowImages(list[i], false)
      },
    }
    this.overlay = 'choose'
  }

  /** Shows the local data encryption state and turns it on or off. */
  async encryptionMenu() {
    let st: Encryption
    try {
      st = await api.encryption()
    } catch (e) {
      this.toast(errorText(e), true)
      return
    }
    if (!st.available) {
      this.toast(t('这个版本的 yoji 不能加密本地数据（目前只有 macOS 版能）'))
      return
    }
    this.choice = st.on
      ? {
          title: t('本地数据加密着'),
          hint: st.converting
            ? t('数据库（邮件列表、摘要、通讯录、草稿、搜索索引）和下载下来的邮件文件用钥匙串里的密钥加密；邮件文件还在后台处理')
            : t('数据库（邮件列表、摘要、通讯录、草稿、搜索索引）和下载下来的邮件文件用钥匙串里的密钥加密'),
          items: [{ label: t('保持加密') }, { label: t('解密，回到不加密'), detail: t('数据库马上解密，邮件文件在后台解密'), warn: true }],
          pick: (i) => {
            this.overlay = null
            if (i === 1) void this.setEncryption(false)
          },
        }
      : {
          title: t('加密本地数据？'),
          hint: t('数据库（邮件列表、摘要、通讯录、草稿、搜索索引）和下载下来的邮件文件都加密，密钥存在钥匙串里。防的是这个文件夹被拿走（备份、拷贝、别的账户）；防不了你登录着时在这台电脑上跑的程序。钥匙串里的密钥丢了，本地数据就读不了，只能从服务器重新同步'),
          items: [
            { label: t('加密'), detail: t('数据库马上加密（期间 yoji 停几秒），邮件文件在后台加密') },
            { label: t('先不') },
          ],
          pick: (i) => {
            this.overlay = null
            if (i === 0) void this.setEncryption(true)
          },
        }
    this.overlay = 'choose'
  }

  private async setEncryption(on: boolean) {
    const busy = this.toast(on ? t('正在加密本地数据…') : t('正在解密本地数据…'), false, false, 120_000)
    try {
      await api.setEncryption(on)
    } catch (e) {
      this.dismiss(busy)
      this.toast(errorText(e), true)
      return
    }
    this.dismiss(busy)
    this.toast(on ? t('数据库加密好了；邮件文件在后台加密') : t('数据库不再加密；邮件文件在后台解密'))
  }

  async allowImages(pattern: string, allow: boolean) {
    try {
      await api.allowImages(pattern, allow)
    } catch (e) {
      this.toast(errorText(e), true)
      return
    }
    const who = pattern.startsWith('@') ? t`${pattern} 的所有人` : pattern
    this.toast(allow ? t`以后 ${who} 的远程图片自动加载` : t`${who} 的远程图片以后不自动加载了`)
    // Update the cached views to the new state.
    const covers = (addr: string | null | undefined) => {
      const a = (addr ?? '').trim().toLowerCase()
      return pattern.startsWith('@') ? a.endsWith(pattern) || a.endsWith(`.${pattern.slice(1)}`) : a === pattern
    }
    const update = (v: MessageView): MessageView => {
      if (!v.sender || !covers(v.detail.from_addr)) return v
      const images = allow ? (v.sender.images ?? pattern) : v.sender.images === pattern ? null : v.sender.images
      return images === v.sender.images ? v : { ...v, sender: { ...v.sender, images } }
    }
    for (const [k, v] of this.views) this.views.set(k, update(v))
    this.warm = this.warm.map(update)
    if (this.view) this.view = update(this.view)
    if (allow) this.loadImages(false)
  }

  private onImage(e: ImageEvent) {
    const st = this.images[e.message]
    if (st) {
      st.loading = Math.max(0, st.loading - 1)
      if (e.data) st.loaded++
      else {
        st.failed.push(e.index)
        st.error = e.error
      }
    }
    if (e.data) this.frameFor?.(e.message, { type: 'yoji:image', index: e.index, data: e.data, density: e.density })
  }

  /** Marks a message read on yoji's own initiative: quietly, and without an
   *  undo entry. */
  private readNow(row: ListRow) {
    if (row.flags & SEEN || this.settled === row.message_id) return
    if (row.message_id === this.shown?.message_id) this.settled = row.message_id
    if (row.location_id === this.current?.location_id) this.readHere = row.location_id
    this.act('read', [row], true)
  }

  /** Marks the previewed message read when the user engages with it. The
   *  preview only glances at a message, but reading it there counts:
   *  clicking or scrolling in it, or opening one of its links or attachments.
   *  (Opening or replying to it counts anywhere.) */
  engaged() {
    const s = this.shown
    if (s && this.view?.rendered && this.view.detail.message_id === s.message_id) this.readNow(s)
  }

  private viewKey(message: number): string {
    return `${message}:${this.preferText ? 't' : 'h'}`
  }

  private ready(message: number): MessageView | null {
    const key = this.viewKey(message)
    const view = this.views.get(key)
    if (!view) return null
    this.views.delete(key)
    this.views.set(key, view)
    return view
  }

  /** Updates an invitation that was answered or added to a calendar, both in
   *  the current view and in the cached one. */
  private patchInvite(message: number, change: Partial<NonNullable<MessageView['invite']>>) {
    const update = (v: MessageView) => (v.detail.message_id === message && v.invite ? { ...v, invite: { ...v.invite, ...change } } : v)
    for (const [k, v] of this.views) this.views.set(k, update(v))
    this.warm = this.warm.map(update)
    if (this.view) this.view = update(this.view)
  }

  /** Called when CalDAV calendars are added, removed or picked, so that
   *  invitations already viewed show again where they can go. */
  calendarsChanged() {
    this.views.clear()
    this.warm = []
    if (this.shown) this.show(this.shown, false)
  }

  /** Drops a message's cached view so that it is shown afresh, because its
   *  body arrived or it is decoded differently. */
  private forgetView(message: number) {
    this.views.delete(`${message}:h`)
    this.views.delete(`${message}:t`)
  }

  private remember(view: MessageView) {
    if (!view.rendered) return
    this.views.set(this.viewKey(view.detail.message_id), view)
    for (const key of this.views.keys()) {
      if (this.views.size <= 40) break
      this.views.delete(key)
    }
  }

  private prefetchSoon() {
    if (this.prefetchTimer) clearTimeout(this.prefetchTimer)
    const token = ++this.prefetchToken
    this.prefetchTimer = setTimeout(() => this.prefetch(token), 30)
  }

  /** Prepares the messages around the cursor, in the direction it is moving
   *  first: those whose bodies are already stored (nothing is fetched for
   *  them). */
  private async prefetch(token: number) {
    const near: ListRow[] = []
    const add = (r: ListRow | undefined | null) => {
      if (r && r.message_id !== this.shown?.message_id && !near.some((n) => n.message_id === r.message_id)) near.push(r)
    }
    if (this.mode === 'reader' && this.thread) {
      const at = this.thread.findIndex((r) => r.message_id === this.shown?.message_id)
      add(this.thread[at + 1])
      add(this.thread[at - 1])
    }
    if (this.mode !== 'reader' && !this.preview) add(this.current)
    for (const d of [this.step, 2 * this.step, -this.step]) add(this.rows[this.cursor + d])
    const warm: MessageView[] = []
    for (const row of near.slice(0, 4)) {
      let view = this.ready(row.message_id)
      if (!view) {
        try {
          view = await api.message(row.message_id, this.preferText, false)
        } catch {
          continue
        }
        if (token !== this.prefetchToken) return
        if (!view.rendered) continue
        this.remember(view)
      }
      warm.push(view)
      this.warm = [...warm]
    }
    if (token === this.prefetchToken && !warm.length) this.warm = []
  }

  /** n / p in the reader: moves to another message in the conversation. */
  threadStep(delta: number) {
    const thread = this.thread
    if (!thread) {
      this.toast(t('这封邮件没有别的往来'))
      return
    }
    const at = thread.findIndex((r) => r.message_id === this.shown?.message_id)
    const next = thread[Math.max(0, Math.min(thread.length - 1, at + delta))]
    if (!next || next.message_id === this.shown?.message_id) {
      this.toast(delta > 0 ? t('已经是会话里最新的一封') : t('已经是会话里最早的一封'))
      return
    }
    this.step = delta > 0 ? 1 : -1
    this.show(next, true)
  }

  /** Handles a click on a message in the conversation. */
  threadShow(index: number) {
    const row = this.thread?.[index]
    if (row && row.message_id !== this.shown?.message_id) this.show(row, true)
  }

  /** Opens the search box, or moves focus back to it. */
  openSearch() {
    this.visual = null
    this.search ??= { query: '', problems: [], searching: false, server: 'no', fromServer: 0, serverProblems: [] }
    this.searchFocus = true
    this.mode = 'list'
  }

  /** Returns to the folder that was open before searching. */
  closeSearch() {
    if (!this.search) return
    this.search = null
    this.searchFocus = false
    if (this.searchTimer) clearTimeout(this.searchTimer)
    if (this.serverTimer) clearTimeout(this.serverTimer)
    if (this.mailboxId != null) this.openMailbox(this.mailboxId)
  }

  /** Searches as the user types, a moment after they stop. */
  setQuery(query: string) {
    if (!this.search) return
    this.search.query = query
    if (this.searchTimer) clearTimeout(this.searchTimer)
    if (this.serverTimer) clearTimeout(this.serverTimer)
    this.search.server = 'no'
    this.search.serverProblems = []
    this.searchTimer = setTimeout(() => this.runSearch(), 150)
    // Ask the servers only once typing has stopped for good, or on Enter,
    // because each query is a search in every folder of every account.
    this.serverTimer = setTimeout(() => this.searchServer(), 1200)
  }

  /** Asks the servers for mail whose body is not stored locally (older than
   *  what is prefetched, and never opened), then searches again so that what
   *  they found is included in the results. */
  async searchServer() {
    const s = this.search
    if (this.serverTimer) clearTimeout(this.serverTimer)
    const query = s?.query.trim() ?? ''
    if (!s || s.server !== 'no' || query.length < 2) return
    s.server = 'asking'
    try {
      const res = await api.searchServer(query)
      if (this.search !== s || s.query.trim() !== query) return
      s.server = 'done'
      s.serverProblems = res.problems.map((p) => tr(p))
      if (res.found) await this.runSearch(true)
    } catch (e) {
      if (this.search === s && s.query.trim() === query) {
        s.server = 'done'
        s.serverProblems = [errorText(e)]
      }
    }
  }

  private async runSearch(keepCursor = false) {
    const s = this.search
    if (!s) return
    const token = ++this.searchToken
    s.searching = true
    try {
      const res = await api.search(s.query, 500)
      if (token !== this.searchToken || this.search !== s) return
      const [before, from, keep] = [this.rows, this.cursor, keepCursor ? this.current?.location_id : undefined]
      s.problems = res.problems.map((p) => tr(p))
      s.fromServer = res.from_server
      if (keepCursor) this.keepRead(res.rows, this.current)
      this.rows = res.rows
      this.loadedAll = true
      for (const id of [...this.selected]) if (!res.rows.some((r) => r.location_id === id)) this.selected.delete(id)
      this.cursor = keepCursor ? this.cursorIn(res.rows, before, from) : 0
      // When a message drops out of the results (read, with is:unread), the
      // cursor moves to the next one, and the preview with it.
      if (!keepCursor || this.current?.location_id !== keep) this.onCursor()
    } catch (e) {
      if (token === this.searchToken) s.problems = [errorText(e)]
    } finally {
      if (token === this.searchToken) s.searching = false
    }
  }

  /** Returns the view of the shown message, once it has arrived. */
  private shownView(): MessageView | null {
    const row = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
    return row && this.view?.detail.message_id === row.message_id ? this.view : null
  }

  /** Sends a response to the organizer of the invitation in the shown
   *  message. It goes out like any mail, after a moment to undo it. */
  async answerInvite(answer: InviteAnswer) {
    const view = this.shownView()
    const invite = view?.invite
    if (!view || !invite) {
      this.toast(t('这封邮件不是会议邀请'))
      return
    }
    if (!invite.can_answer) {
      this.toast(invite.cancelled ? t('会议已经取消了') : t('这封不用回复'))
      return
    }
    try {
      const r = await api.answerInvite(view.detail.message_id, answer)
      const partstat = { accept: 'ACCEPTED', tentative: 'TENTATIVE', decline: 'DECLINED' }[answer]
      // An accepted invitation goes into the configured CalDAV calendar, and
      // a declined one is removed from it.
      const kept = answer === 'decline' ? false : invite.calendar ? true : invite.in_calendar
      this.patchInvite(view.detail.message_id, { answered: { partstat, sequence: 0, at: Math.floor(Date.now() / 1000) }, in_calendar: kept })
      this.onSending(r.draft, r.subject, r.at, false)
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Unsubscribes from the mailing list of the shown message. Lists each
   *  method it offers, best first: one click (yoji posts the request to the
   *  list), its page in the browser, or a mail the user reviews and sends.
   *  Nothing is sent before the user picks one. */
  unsubscribe() {
    const row = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
    const view = this.view
    if (!row || view?.detail.message_id !== row.message_id) {
      if (row) this.toast(t('这封邮件还没打开'))
      return
    }
    const u = view.unsubscribe
    if (!u) {
      this.toast(t('这封邮件没写怎么退订'))
      return
    }
    const host = (url: string) => {
      try {
        return new URL(url).host
      } catch {
        return url
      }
    }
    const who = view.detail.from_name || view.detail.from_addr || t('这个发件人')
    const message = view.detail.message_id
    const account = view.detail.account_id
    const ways: { label: string; detail: string; go(): void; oneClick?: boolean }[] = []
    if (u.one_click) {
      const at = host(u.one_click)
      ways.push({
        label: t('一键退订'),
        oneClick: true,
        detail: t`yoji 向 ${at} 发一个退订请求，不打开网页，也不发邮件`,
        go: () =>
          api.unsubscribe(message).then(
            () => this.toast(t`已退订：${at} 收下了请求（有的列表要过几天才停）`),
            (e) => this.toast(u.web ? t`${errorText(e)}，可以再试试「打开退订网页」` : errorText(e), true),
          ),
      })
    }
    if (u.web) {
      const web = u.web
      ways.push({
        label: t('打开退订网页'),
        detail: t`在浏览器里打开 ${host(web)}，可能还要在网页上点一下确认`,
        go: () => api.openLink(web).catch((e) => this.toast(errorText(e), true)),
      })
    }
    if (u.mailto) {
      const mailto = u.mailto
      const to = decodeURIComponent(mailto.replace(/^mailto:/i, '').split('?')[0])
      ways.push({
        label: t('写退订邮件'),
        detail: t`写好一封给 ${to} 的信，你看过再发`,
        go: () => this.compose('new', null, mailto, account),
      })
    }
    const junk = view.detail.locations.some(([, box]) => this.boxes.find((b) => b.id === box)?.role === 'junk')
    this.choice = {
      title: t`退订「${who}」？`,
      hint: junk
        ? t('这封在垃圾邮件里：给真正的垃圾邮件退订，等于告诉对方这个地址有人看，直接删掉更好')
        : t('回车用第一种；退订以后已经收到的邮件不动'),
      items: ways.map((w) => ({ label: w.label, detail: w.detail, warn: junk && !!w.oneClick })),
      pick: (i) => {
        this.overlay = null
        ways[i]?.go()
      },
    }
    this.overlay = 'choose'
  }

  /** Offers the encodings that mail often gets wrong, for a message that
   *  shows as garbage. Its text, subject and names are decoded again with
   *  the one picked, and stay so. */
  chooseCharset(row: ListRow) {
    const now = this.view?.detail.message_id === row.message_id ? this.view.detail.charset_override : null
    const list: [string | null, string, string][] = [
      [null, t('按邮件自己写的'), t('不指定：邮件写了什么编码就用什么，没写就猜')],
      ['gb18030', t('简体中文 GBK / GB18030'), t('大陆的旧邮件系统，标成别的或者没标')],
      ['utf-8', 'UTF-8', ''],
      ['big5', t('繁体中文 Big5'), t('港台')],
      ['shift_jis', t('日文 Shift_JIS'), ''],
      ['euc-jp', t('日文 EUC-JP'), ''],
      ['iso-2022-jp', t('日文 ISO-2022-JP'), ''],
      ['euc-kr', t('韩文 EUC-KR'), ''],
      ['windows-1252', t('西欧 Windows-1252'), ''],
      ['windows-1251', t('西里尔 Windows-1251'), ''],
      ['koi8-r', t('西里尔 KOI8-R'), ''],
    ]
    this.choice = {
      title: t('用哪种编码读这封邮件？'),
      hint: t('回车换成它：正文、标题、发件人和以后回复时引用的原文都跟着变'),
      items: list.map(([value, label, detail]) => ({ label: (value ?? null) === (now ?? null) ? t`${label}（现在）` : label, detail })),
      pick: (i) => {
        this.overlay = null
        const picked = list[i]
        if (!picked) return
        api.setCharset(row.message_id, picked[0]).then(
          () => {
            // Render again from the bytes, and show the list with the new
            // subject.
            this.warm = []
            this.forgetView(row.message_id)
            if (this.shown?.message_id === row.message_id) this.show(this.shown, false)
            this.reload()
            this.toast(picked[0] ? t`按 ${picked[1]} 重新显示了` : t('按邮件自己写的编码显示'))
          },
          (e) => this.toast(errorText(e), true),
        )
      },
    }
    this.overlay = 'choose'
  }

  /** s / S: two keys name a character, and labels pick among the visible
   *  rows that contain it. The keys are read as full pinyin and initials, or
   *  in the double pinyin scheme set in the settings. Letters also match
   *  themselves. */
  startJump(dir: 1 | -1) {
    if (!this.rows.length) return
    this.jump = { dir, keys: '', labels: null }
  }

  /** Handles a key while jumping. Escape, or any key that is not a label once
   *  labels are shown, ends the jump. */
  jumpKey(token: string) {
    const j = this.jump
    if (!j) return
    if (token === 'Escape') {
      this.jump = null
    } else if (j.labels) {
      const hit = j.labels.find(([label]) => label === token)
      this.jump = null
      if (hit) this.moveCursor(hit[1])
    } else if (token === 'Backspace') {
      j.keys = j.keys.slice(0, -1)
    } else if ([...token].length === 1) {
      j.keys += token.toLowerCase()
      if (j.keys.length === 2) this.findJump(j)
    } else {
      this.jump = null
    }
  }

  private async findJump(j: Jump) {
    const [first, last] = this.viewport
    const order: number[] = []
    if (j.dir === 1) for (let i = this.cursor + 1; i < Math.min(last, this.rows.length); i++) order.push(i)
    else for (let i = this.cursor - 1; i >= first; i--) order.push(i)
    const text = (r: ListRow) => `${r.from_name ?? r.from_addr ?? ''} ${r.subject ?? ''}`
    let hits: boolean[]
    try {
      const scheme = this.viewConfig.ui.pinyin
      hits = await api.pinyinMatch(j.keys, order.map((i) => text(this.rows[i])), scheme === 'full' ? 'names' : scheme)
    } catch (e) {
      this.jump = null
      this.toast(errorText(e), true)
      return
    }
    if (this.jump !== j) return
    const found = order.filter((_, k) => hits[k])
    if (!found.length) {
      this.jump = null
      this.toast(j.dir === 1 ? t`下面屏幕上没有「${j.keys}」` : t`上面屏幕上没有「${j.keys}」`)
    } else if (found.length === 1) {
      this.jump = null
      this.moveCursor(found[0])
    } else {
      j.labels = found.slice(0, LABELS.length).map((index, k) => [LABELS[k], index])
    }
  }

  /** o: shows hint labels on the links of the shown message, in its frame. */
  startHints() {
    if (!this.shown || !this.view?.rendered || !this.frame) {
      this.toast(t('没有打开的邮件'))
      return
    }
    this.hints = { links: null, typed: '' }
    this.frame({ type: 'yoji:hints' })
  }

  /** Receives the frame's reply: the links in view, in reading order. */
  gotLinks(links: { href: string; text: string }[]) {
    const h = this.hints
    if (!h || h.links) return
    if (!links.length) {
      this.hints = null
      this.toast(t('这一屏没有链接'))
      return
    }
    const labels = hintLabels(links.length)
    h.links = links.slice(0, labels.length).map((l, i) => ({ ...l, label: labels[i] }))
    this.frame?.({ type: 'yoji:hints-show', labels, typed: '' })
  }

  /** Handles a key while hint labels are shown. Escape, or a key that no
   *  label continues with, ends hint mode. */
  hintKey(token: string) {
    const h = this.hints
    if (!h) return
    if (token === 'Escape') return this.endHints()
    if (!h.links) return
    if (token === 'Backspace') {
      h.typed = h.typed.slice(0, -1)
    } else {
      const typed = h.typed + token
      const hit = h.links.find((l) => l.label === typed)
      if (hit || !h.links.some((l) => l.label.startsWith(typed))) {
        this.endHints()
        if (hit) this.followLink(hit.href, hit.text)
        return
      }
      h.typed = typed
    }
    this.frame?.({ type: 'yoji:hints-show', labels: h.links.map((l) => l.label), typed: h.typed })
  }

  endHints() {
    this.hints = null
    this.frameAll?.({ type: 'yoji:hints-clear' })
  }

  /** Opens a link in a message, clicked or picked with o. A link whose text
   *  names another site opens only after the user confirms. */
  followLink(href: string, text: string) {
    this.engaged()
    if (/^mailto:/i.test(href.trim())) {
      this.compose('new', null, href)
      return
    }
    const open = () => api.openLink(href).catch((e) => this.toast(errorText(e), true))
    const odd = misleading(href, text)
    if (!odd) {
      open()
      return
    }
    this.choice = {
      title: t('这个链接去的不是它写的网站'),
      hint: t`链接上写的是 ${odd.named}，点了实际打开 ${odd.real}`,
      // Enter alone does not open it.
      items: [{ label: t('不打开') }, { label: t`仍然打开 ${odd.real}`, detail: href.length > 120 ? `${href.slice(0, 120)}…` : href, warn: true }],
      pick: (i) => {
        this.overlay = null
        if (i === 1) open()
      },
    }
    this.overlay = 'choose'
  }

  async loadOutbox() {
    this.outbox = await api.outbox().catch(() => [])
  }

  /** Called when a message leaves the composer. `at` is when it is sent (in
   *  seconds), or `null` for now. `scheduled` is set when the user picked
   *  the time. */
  onSending(id: number, subject: string, at: number | null, scheduled: boolean) {
    const s = subject.trim() || t('（没有主题）')
    if (at == null) {
      this.toast(t`正在发送「${s}」…`)
    } else if (scheduled) {
      this.toast(t`「${s}」定在 ${whenText(new Date(at * 1000), new Date())} 发出。到时 yoji 要开着；在发件箱里（g o）可以改或取消`)
    } else {
      const ms = at * 1000 - Date.now()
      const toast = this.toast(t`「${s}」${Math.ceil(ms / 1000)} 秒后发出`, false, true, ms)
      this.pendingSend = { id, until: at * 1000, toast }
    }
    this.loadOutbox()
  }

  /** Returns a waiting or scheduled message to the composer. */
  async unsend(id: number) {
    const p = this.pendingSend
    if (p?.id === id) {
      this.pendingSend = null
      this.toasts = this.toasts.filter((t) => t.id !== p.toast)
    }
    await this.resume(() => api.unsend(id))
    if (this.composing?.draft.id === id) this.toast(t('撤回来了，改好再发'))
    this.loadOutbox()
  }

  /** Uses the only account, or lets the user pick one when there are
   *  several. */
  private pickAccount(title: string, go: (account: number) => void) {
    const list = [...this.accounts]
    if (list.length < 2) {
      if (list[0]) go(list[0].id)
      return
    }
    this.choice = {
      title,
      hint: t('回车选'),
      items: list.map((a) => ({ label: a.email })),
      pick: (i) => {
        this.overlay = null
        if (list[i]) go(list[i].id)
      },
    }
    this.overlay = 'choose'
  }

  /** Copies a message to the clipboard as text or raw source. */
  async copyMessage(message: number, what: 'text' | 'source' | 'link') {
    try {
      const bytes = await api.copyMessage(message, what)
      this.toast(
        what === 'text'
          ? t('已复制这封邮件（信头和正文）')
          : what === 'link'
            ? t('已复制邮件链接，在别处点开会回到这封邮件')
            : t`已复制这封邮件的源码（${fileSize(bytes)}）`,
      )
    } catch (e) {
      this.toast(t`复制失败：${errorText(e)}`, true)
    }
  }

  /** Sends a test message to the account itself, then reports how sent mail
   *  is saved, once the account has learned it. */
  async sendTest(account: number) {
    try {
      const email = await api.sendTest(account)
      this.toast(t`正在给 ${email} 发测试信…`)
      this.loadOutbox()
      setTimeout(async () => {
        const s = await api.accountSettings(account).catch(() => null)
        if (s?.sent_copy === 'server') this.toast(t`${email}：发信服务器自己把信存进了已发送，yoji 以后不再另存`)
        else if (s?.sent_copy === 'client') this.toast(t`${email}：服务器不存已发送，由 yoji 存一份`)
      }, 15_000)
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Picks a template to use. Mod+Enter deletes one after confirmation. */
  chooseTemplate(list: Template[], use: (t: Template) => void, remove: (t: Template) => Promise<void>) {
    const brief = (tpl: Template) =>
      [tpl.subject && t`主题：${tpl.subject}`, tpl.plain ? t('纯文本') : '', tpl.body.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 40)]
        .filter(Boolean)
        .join(t('　'))
    this.choice = {
      title: t('用哪个模板？'),
      hint: t('回车用 · Mod+回车 删除'),
      alt: t('删除'),
      items: list.map((t) => ({ label: t.name, detail: brief(t) })),
      pick: (i, alt) => {
        const tpl = list[i]
        if (!tpl) return
        if (!alt) {
          this.overlay = null
          use(tpl)
          return
        }
        this.choice = {
          title: t`删除模板「${tpl.name}」？`,
          hint: t('回车确认'),
          items: [{ label: t`删除「${tpl.name}」`, warn: true }, { label: t('取消') }],
          pick: (j) => {
            this.overlay = null
            if (j === 0) remove(tpl)
          },
        }
      },
    }
    this.overlay = 'choose'
  }

  /** Asks for a template's name. Picking an existing one overwrites it. */
  nameTemplate(list: Template[], save: (name: string) => void) {
    const taken = (text: string) => list.some((t) => t.name === text.trim())
    this.choice = {
      title: t('存为模板'),
      hint: list.length ? t('写名字回车，或者选一个覆盖') : t('写名字回车'),
      items: list.map((tpl) => ({ label: t`覆盖「${tpl.name}」`, detail: tpl.subject || undefined })),
      pick: (i) => {
        this.overlay = null
        const t = list[i]
        if (t) save(t.name)
      },
      input: {
        placeholder: t('模板的名字，比如：周报'),
        preview: (text) => ({ text: taken(text) ? t`覆盖已有的「${text.trim()}」（回车）` : t`存为「${text.trim()}」（回车）`, bad: false }),
        submit: (text) => {
          this.overlay = null
          save(text.trim())
        },
      },
    }
    this.overlay = 'choose'
  }

  /** Picks when to send: a preset time, or a typed one. */
  chooseSendTime(go: (when: Date) => void) {
    const now = new Date()
    const list = presets(now)
    this.choice = {
      title: t('定时发送'),
      hint: t('回车定时 · 到时 yoji 要开着，关着的话下次打开时补发'),
      items: list.map((p) => ({ label: p.label, detail: whenText(p.when, now) })),
      pick: (i) => {
        this.overlay = null
        const p = list[i]
        if (p) go(p.when)
      },
      input: {
        placeholder: t('或者写时间：20:00、明天 9:30、周五下午3点、11-05 14:00、2h'),
        preview: (text) => {
          const when = parseWhen(text, new Date())
          return when ? { text: t`${whenText(when, new Date())} 发出（回车）`, bad: false } : { text: t('看不懂这个时间'), bad: true }
        },
        submit: (text) => {
          const when = parseWhen(text, new Date())
          if (!when) return
          this.overlay = null
          go(when)
        },
      },
    }
    this.overlay = 'choose'
  }

  private onSent(e: SentEvent) {
    const subject = e.subject.trim() || t('（没有主题）')
    if (e.ok) this.toast(t`已发送「${subject}」`)
    else if (e.retry_at != null)
      this.toast(t`「${subject}」暂时没发出去（${tr(e.error ?? '')}），${whenText(new Date(e.retry_at * 1000), new Date())} 自动再试`, true)
    else if (e.error != null) this.toast(t`「${subject}」${tr(e.error)}。在发件箱里（g o），可以改了再发`, true)
    else this.toast(t`「${subject}」没发出去。在发件箱里（g o），可以改了再发`, true)
    this.loadOutbox()
    this.scheduleCounts()
  }

  /** Opens the composer for a new message, a reply or a forward.
   *
   *  `from` is the account to write from, instead of the open folder's.
   *  `selection` is the text selected in the message. A reply quotes only
   *  this. */
  async compose(
    kind: DraftKind | 'again',
    message: number | null = null,
    mailto: string | null = null,
    from: number | null = null,
    selection: string | null = null,
  ) {
    if (this.composer && !(await this.composer.close())) return
    // New mail is from the open folder's account. In the unified inbox it is
    // from the first account (the composer can switch).
    const open = this.mailbox?.account_id
    const account = from ?? (kind === 'new' && !(open && open > 0) ? (this.accounts[0]?.id ?? null) : this.account)
    try {
      this.openComposer(await api.compose(kind, message, account, mailto, selection))
      if (selection) this.toast(t('只引用了选中的文字'))
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Redirects a message to others unchanged. From, subject and text stay
   *  the sender's, so replies go to the sender. */
  redirect(row: ListRow) {
    const parsed = (text: string) => splitList(text).map(parseAddress)
    this.choice = {
      title: t`重定向「${row.subject ?? t('（无主题）')}」`,
      hint: t('原样转给别人：发件人、主题、正文都不变，对方回复会回给原发件人。立即发出，不进已发送。'),
      items: [],
      pick: () => {},
      input: {
        placeholder: t('转给谁：地址，几个用逗号隔开'),
        preview: (text) => {
          const list = parsed(text)
          if (!list.length) return null
          if (list.some((a) => !a)) return { text: t('有地址看不懂'), bad: true }
          return { text: t`原样发给 ${list.map((a) => showAddr(a!)).join(t('、'))}（回车发出）`, bad: false }
        },
        submit: async (text) => {
          const list = parsed(text)
          if (!list.length || list.some((a) => !a)) return
          this.overlay = null
          try {
            const n = await api.redirectMessage(row.message_id, text)
            this.toast(t`已原样转给 ${n} 人`)
          } catch (e) {
            this.toast(errorText(e), true)
          }
        },
      },
    }
    this.overlay = 'choose'
  }

  /** Sends or declines the read receipt the shown message requests. */
  async answerReceipt(send: boolean) {
    const v = this.shownView()
    if (!v?.receipt) {
      this.toast(t('这封邮件没有要回执'))
      return
    }
    const message = v.detail.message_id
    const who = v.receipt
    try {
      await api.answerReceipt(message, send)
      if (this.view?.detail.message_id === message) this.view = { ...this.view, receipt: null }
      this.toast(send ? t`已给 ${showAddr(who)} 发了已读回执` : t('这封邮件不发回执了'))
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Resumes a draft from the drafts folder, or a failed send. */
  async resume(load: () => Promise<DraftView>) {
    if (this.composer && !(await this.composer.close())) return
    try {
      this.openComposer(await load())
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  private openComposer(view: DraftView) {
    if (this.mode !== 'compose') this.modeBefore = this.mode
    this.overlay = null
    this.keys.reset()
    this.composing = view
    this.mode = 'compose'
  }

  closeComposer() {
    const id = this.composing?.draft.id
    if (id != null) api.composerClosed(id).catch(() => {})
    this.composing = null
    this.composer = null
    this.mode = this.modeBefore
    this.loadOutbox()
  }

  openOutbox() {
    const rows = this.outbox
    if (!rows.length) {
      this.toast(t('发件箱是空的'))
      return
    }
    const now = new Date()
    const state = (r: OutboxRow) =>
      r.state === 'sending'
        ? t('正在发送…')
        : r.state === 'waiting'
          ? t('马上发出（还能撤回）')
          : r.state === 'scheduled' && r.send_at
            ? t`定时 ${whenText(new Date(r.send_at * 1000), now)}`
            : r.state === 'retry' && r.send_at
              ? t`暂时没发出去，${whenText(new Date(r.send_at * 1000), now)} 自动再试：${tr(r.error ?? '')}`
              : tr(r.error ?? '')
    this.choice = {
      title: t('发件箱：等着发的和没发出去的邮件'),
      hint: t('回车打开，改了再发（定时的会先取消定时）'),
      items: rows.map((r) => ({
        label: r.subject.trim() || t('（没有主题）'),
        detail: t`给 ${r.to.map((a) => a.name || a.addr).join(t('、')) || t('（没有收件人）')}　${state(r)}`,
        warn: r.unsure || r.state === 'failed' || r.state === 'retry',
      })),
      pick: (i) => {
        this.overlay = null
        const r = rows[i]
        if (!r || r.state === 'sending') return
        if (r.state === 'waiting' || r.state === 'scheduled' || r.state === 'retry') this.unsend(r.id)
        else this.resume(() => api.draft(r.id))
      },
    }
    this.overlay = 'choose'
  }

  /** Returns a message's files as listed among its attachments, excluding
   *  the images its HTML shows inline and an invitation's calendar, which
   *  the invitation card handles. */
  filesOf(v: MessageView | null): Attachment[] {
    const r = v?.rendered
    if (!r) return []
    const calendar = (a: Attachment) =>
      a.content_type === 'text/calendar' || a.content_type === 'application/ics' || !!a.name?.toLowerCase().endsWith('.ics')
    return r.attachments.filter((a) => (!a.inline || r.from_text) && !(v.invite && calendar(a)))
  }

  /** Handles a click on an attachment: previews it if possible, else opens
   *  it. */
  clickAttachment(message: number, a: Attachment) {
    if (previewable(a)) this.previewAttachment(message, a.index)
    else this.attachment(message, a.index, false)
  }

  /** Previews the shown message's files in place, starting at `index`. */
  previewAttachment(message: number, index: number) {
    if (message !== this.view?.detail.message_id) return
    const files = this.filesOf(this.view)
    this.engaged()
    this.previewing = { message, files, at: Math.max(0, files.findIndex((a) => a.index === index)) }
    this.overlay = 'preview'
  }

  /** Saves all of a message's files into a picked folder. */
  async saveAttachments(message: number) {
    const files = message === this.view?.detail.message_id ? this.filesOf(this.view) : []
    if (!files.length) {
      this.toast(t('这封邮件没有附件'))
      return
    }
    try {
      const r = await api.saveAttachments(message, files.map((a) => a.index))
      if (r) this.toast(t`${r[0]} 个附件已存到 ${r[1]}`)
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Lists the shown message's attachments to open or save as. */
  pickAttachment() {
    const v = this.view
    const list = this.filesOf(v)
    if (!v || !list.length) {
      this.toast(t('这封邮件没有附件'))
      return
    }
    const message = v.detail.message_id
    this.choice = {
      title: t('附件'),
      hint: t('回车打开 · Mod+回车 另存为'),
      alt: t('另存为'),
      items: list.map((a) => ({ label: a.name ?? t('（没有名字）'), detail: t`${a.content_type}　${fileSize(a.size)}` })),
      pick: (i, alt) => {
        this.overlay = null
        const a = list[i]
        if (a) this.attachment(message, a.index, alt)
      },
    }
    this.overlay = 'choose'
  }

  async attachment(message: number, index: number, save: boolean) {
    if (message === this.shown?.message_id) this.engaged()
    try {
      if (save) {
        const path = await api.saveAttachment(message, index)
        if (path) this.toast(t`已存到 ${path}`)
      } else {
        await api.openAttachment(message, index)
      }
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  toast(text: string, error = false, undo = false, ms?: number): number {
    const id = ++this.toastId
    // `u` and the toast's button undo the last action, so only its toast
    // offers undo. A send keeps its own undo.
    const earlier = this.toasts
      .slice(-3)
      .map((t) => (undo && t.undo && t.id !== this.pendingSend?.toast ? { ...t, undo: false } : t))
    this.toasts = [...earlier, { id, text, error, undo, timed: ms != null }]
    this.toastTimers.set(id, setTimeout(() => this.dismiss(id), ms ?? (error ? 8000 : 4000)))
    return id
  }

  /** Shows a toast with a button, which stays up longer than most. */
  toastAction(text: string, label: string, run: () => void, ms = 20000): number {
    const id = ++this.toastId
    this.toasts = [...this.toasts.slice(-3), { id, text, error: false, undo: false, timed: false, action: { label, run } }]
    this.toastTimers.set(id, setTimeout(() => this.dismiss(id), ms))
    return id
  }

  dismiss(id: number) {
    clearTimeout(this.toastTimers.get(id))
    this.toastTimers.delete(id)
    this.toasts = this.toasts.filter((t) => t.id !== id)
  }

  /** Keeps a toast up while the mouse is over it. It closes a moment after
   *  the mouse leaves. */
  holdToast(id: number, hold: boolean) {
    const t = this.toasts.find((x) => x.id === id)
    if (!t || t.timed) return
    clearTimeout(this.toastTimers.get(id))
    if (hold) this.toastTimers.delete(id)
    else this.toastTimers.set(id, setTimeout(() => this.dismiss(id), 1500))
  }

  /** Handles a toast's button: undoes what that toast is about. */
  undoFrom(id: number) {
    const p = this.pendingSend
    this.dismiss(id)
    if (p?.toast === id) this.unsend(p.id)
    else this.undoLast()
  }

  /** Runs an action, shown immediately and queued for the server. `quiet`
   *  marks an action yoji took (marking an opened message read). It shows no
   *  toast, and undo skips it. */
  async act(action: Action, rows: ListRow[], quiet = false, dest?: number) {
    if (!rows.length) return
    // A list response already on its way would undo the change on screen.
    // It is dropped, and the list reloads once the change is made.
    const superseded = this.listInFlight > 0
    this.listGen++
    // A conversation's row stands for its messages. A star is added to the
    // newest one only, and removed from all of them.
    const ids = rows.flatMap((r) => (action === 'flag' || !r.members ? [r.location_id] : r.members))
    // Once marked by hand, the message can leave a list of unread mail.
    if (!quiet && this.readHere != null && ids.includes(this.readHere)) this.readHere = null
    const leaves = ['delete', 'archive', 'junk', 'not_junk', 'move'].includes(action)
    if (leaves) {
      // The cursor stays on its message when that message is not among those
      // leaving: a row dragged away, a button on another row, or a selection
      // elsewhere.
      const at = this.current?.location_id
      const keep = at != null && !ids.includes(at) ? at : null
      const first = this.rows.findIndex((r) => ids.includes(r.location_id))
      this.rows = this.rows.filter((r) => !ids.includes(r.location_id))
      for (const id of ids) this.selected.delete(id)
      if (keep != null) this.cursor = Math.max(0, this.rows.findIndex((r) => r.location_id === keep))
      else if (first >= 0) this.cursor = Math.max(0, Math.min(first, this.rows.length - 1))
      if (keep == null) this.onCursor()
    } else {
      const flag = { read: [SEEN, 0], unread: [0, SEEN], flag: [FLAGGED, 0], unflag: [0, FLAGGED] }[action as string]
      if (flag) {
        const set = (r: ListRow) => (r.flags | flag[0]) & ~flag[1]
        for (const r of this.rows) if (ids.includes(r.location_id)) r.flags = set(r)
        const of = (r: ListRow) => (ids.includes(r.location_id) ? { ...r, flags: set(r) } : r)
        if (this.thread) this.thread = this.thread.map(of)
        const s = this.shown
        if (s && ids.includes(s.location_id)) {
          this.shown = this.thread?.find((r) => r.location_id === s.location_id) ?? this.rows.find((r) => r.location_id === s.location_id) ?? of(s)
        }
      }
    }
    try {
      await api.act(action, ids, dest, quiet)
      // Close a message window whose message is gone. Undo is in the main
      // window (u).
      if (leaves && this.solo) return void api.closeWindow()
      if (!quiet) {
        const n = ids.length
        const label = {
          read: n > 1 ? t`已标为已读 ${n} 封` : t('已标为已读'),
          unread: n > 1 ? t`已标为未读 ${n} 封` : t('已标为未读'),
          flag: n > 1 ? t`已加星标 ${n} 封` : t('已加星标'),
          unflag: n > 1 ? t`已去掉星标 ${n} 封` : t('已去掉星标'),
          delete: n > 1 ? t`已删除 ${n} 封` : t('已删除'),
          archive: n > 1 ? t`已归档 ${n} 封` : t('已归档'),
          junk: n > 1 ? t`已移到垃圾邮件 ${n} 封` : t('已移到垃圾邮件'),
          not_junk: n > 1 ? t`已移回收件箱 ${n} 封` : t('已移回收件箱'),
          move: n > 1 ? t`已移动 ${n} 封` : t('已移动'),
          copy: n > 1 ? t`已复制 ${n} 封` : t('已复制'),
        }[action]
        // A copy stays, so there is nothing to undo.
        this.toast(label, false, action !== 'copy')
      }
    } catch (e) {
      this.toast(errorText(e), true)
    }
    if (!quiet || superseded) this.scheduleReload()
    this.scheduleCounts()
  }

  async undo() {
    // A send that just happened comes first, because it cannot wait. If it
    // is just too late, say so rather than undo something else.
    const p = this.pendingSend
    if (p && Date.now() < p.until + 2000) {
      await this.unsend(p.id)
      return
    }
    await this.undoLast()
  }

  /** Undoes the last action on mail. */
  private async undoLast() {
    try {
      const undone = await api.undo()
      if (!undone) this.toast(t('没有可以撤销的操作'))
      else if (undone.irreversible) this.toast(t`「${tr(undone.label)}」已经无法撤销`, true)
      else this.toast(t`已撤销：${tr(undone.label)}`)
    } catch (e) {
      this.toast(errorText(e), true)
    }
    this.scheduleReload()
    this.scheduleCounts()
  }

  private folderBy(role: string) {
    const account = this.account
    const box = this.boxes.find((b) => b.role === role && b.account_id === account) ?? this.boxes.find((b) => b.role === role)
    if (box) this.openMailbox(box.id)
    else this.toast(t('这个账号没有这个文件夹'))
  }

  /** Picks an account to remove, then asks for confirmation. */
  private removeAccount() {
    const list = [...this.accounts]
    if (!list.length) return
    this.choice = {
      title: t('删除哪个账号？'),
      hint: t('只删除这台电脑上的邮件、草稿和授权码，服务器上的邮件不受影响'),
      items: list.map((a) => ({ label: a.email })),
      pick: (i) => list[i] && this.confirmRemove(list[i]),
    }
    this.overlay = 'choose'
  }

  /** Asks for confirmation, then removes the account. */
  private confirmRemove(a: AccountView) {
    this.choice = {
      title: t`确定删除 ${a.email}？`,
      hint: t('只删除这台电脑上的邮件、草稿和授权码，服务器上的邮件不受影响'),
      items: [{ label: t`删除 ${a.email} 在本机的全部数据`, warn: true }, { label: t('取消') }],
      pick: async (j) => {
        this.overlay = null
        if (j !== 0) return
        try {
          await api.removeAccount(a.id)
          await this.loadAccounts()
          this.loadOutbox()
          if (!this.boxes.some((b) => b.id === this.mailboxId)) await this.openHome()
          this.toast(t`已删除账号 ${a.email}`)
          if (!this.accounts.length) this.overlay = 'setup'
        } catch (e) {
          this.toast(errorText(e), true)
        }
      },
    }
    this.overlay = 'choose'
  }

  private moveFolder(delta: number) {
    const i = this.boxes.findIndex((b) => b.id === this.mailboxId)
    const next = this.boxes[(i + delta + this.boxes.length) % this.boxes.length]
    if (next) this.openMailbox(next.id)
  }

  private folderAt(index: number) {
    const box = this.boxes.at(index)
    if (box && box.id !== this.mailboxId) this.openMailbox(box.id)
  }

  private unread(from: number, step: number): number | null {
    for (let i = from + step; i >= 0 && i < this.rows.length; i += step) if (!(this.rows[i].flags & SEEN)) return i
    return null
  }

  run(command: string, count = 1) {
    diagNote(`命令 ${command}`)
    if (this.solo && NOT_SOLO.test(command)) return
    if (this.solo && this.solo.location < 0 && NOT_FROM_FILE.test(command)) {
      this.toast(t('这封邮件是从文件打开的，不在哪个文件夹里：先点上面的「导入到文件夹…」，才能回复、标记或移动'), true)
      return
    }
    const page = Math.max(1, Math.floor((window.innerHeight - 120) / 58))
    const targets = this.targets
    // Read, unread and star apply to the message being read. Delete, archive
    // and move remove the list's row (the whole conversation). An opened
    // conversation row stands for its newest message alone.
    const reading = this.shown
    const one = this.mode === 'reader' && reading ? [reading.members ? { ...reading, members: undefined } : reading] : targets
    if (this.visual && !IN_VISUAL.has(command)) this.visual = null
    switch (command) {
      case 'visual.start':
        if (this.visual) this.visual = null
        else this.startVisual()
        break
      case 'visual.end':
        this.visual = null
        break
      case 'visual.cancel': {
        const v = this.visual
        if (!v) break
        this.visual = null
        this.selected.clear()
        for (const id of v.before) this.selected.add(id)
        break
      }
      case 'visual.swap': {
        const v = this.visual
        const a = v ? this.rows.findIndex((r) => r.location_id === v.anchor) : -1
        if (!v || a < 0 || !this.current) break
        v.anchor = this.current.location_id
        this.moveCursor(a)
        break
      }
      case 'palette.open':
        this.overlay = 'palette'
        break
      case 'action.undo':
        this.undo()
        break
      case 'folder.prev':
        this.moveFolder(-count)
        break
      case 'folder.next':
        this.moveFolder(count)
        break
      case 'folder.first':
        this.folderAt(0)
        break
      case 'folder.last':
        this.folderAt(-1)
        break
      case 'sidebar.focus':
        if (this.mode === 'reader') this.run('reader.close')
        this.searchFocus = false
        this.mode = 'folders'
        break
      case 'sidebar.leave':
        this.mode = 'list'
        break
      case 'folder.new':
        this.newFolder(this.account, null)
        break
      case 'folder.rename':
        this.renameFolder(this.mailbox)
        break
      case 'folder.delete':
        this.deleteFolder(this.mailbox)
        break
      case 'folder.empty':
        this.emptyFolder(this.mailbox)
        break
      case 'folder.mark_read':
        this.markAllRead(this.mailbox)
        break
      case 'rules.run':
        this.runFilters(this.mailbox)
        break
      case 'contacts.open':
        this.openContacts()
        break
      case 'contact.add_sender':
        if (this.current?.from_addr) this.openContacts({ name: this.current.from_name, addr: this.current.from_addr })
        break
      case 'folder.pick':
        this.picking = 'goto'
        this.overlay = 'picker'
        break
      case 'folder.inbox':
        if (this.boxes.some((b) => b.id === UNIFIED)) this.openMailbox(UNIFIED)
        else this.folderBy('inbox')
        break
      case 'folder.account_inbox':
        this.folderBy('inbox')
        break
      case 'folder.unread':
        if (this.boxes.some((b) => b.id === UNREAD)) this.openMailbox(UNREAD)
        break
      case 'folder.sent':
        if (this.unified && this.boxes.some((b) => b.id === ALL_SENT)) this.openMailbox(ALL_SENT)
        else this.folderBy('sent')
        break
      case 'folder.account_sent':
        this.folderBy('sent')
        break
      case 'folder.drafts':
        this.folderBy('drafts')
        break
      case 'folder.trash':
        this.folderBy('trash')
        break
      case 'folder.junk':
        this.folderBy('junk')
        break
      case 'sync.now':
        api.syncNow().then(
          () => this.toast(t('正在同步…')),
          (e) => this.toast(errorText(e)),
        )
        break
      case 'help.keys':
        this.overlay = 'help'
        break
      case 'account.add':
        this.passwordFor = null
        this.overlay = 'setup'
        break
      case 'account.remove':
        this.removeAccount()
        break
      case 'account.password': {
        const a = this.accounts.find((x) => x.state === 'auth_failed' || x.state === 'no_password') ?? this.accounts[0]
        if (a) {
          this.passwordFor = a.id
          this.overlay = 'setup'
        }
        break
      }
      case 'search.open':
        this.openSearch()
        break
      case 'search.close':
        this.closeSearch()
        break
      case 'link.hints':
        this.startHints()
        break
      case 'images.load':
        this.loadImages(true)
        break
      case 'images.proxy':
        this.overlay = 'proxy'
        break
      case 'images.always':
        this.alwaysImages()
        break
      case 'images.never':
        this.neverImages()
        break
      case 'images.senders':
        void this.imageSenders()
        break
      case 'app.encryption':
        void this.encryptionMenu()
        break
      case 'app.keys':
        this.overlay = 'keys'
        break
      case 'app.dav':
        this.overlay = 'dav'
        break
      case 'app.update':
        this.overlay = 'update'
        break
      case 'app.settings':
        this.overlay = 'prefs'
        break
      case 'jump.forward':
        this.startJump(1)
        break
      case 'jump.backward':
        this.startJump(-1)
        break
      case 'keymap.where':
        this.toast(t`键位文件：${this.keymapPath}`)
        break
      case 'rules.where':
        this.toast(t`规则文件：${this.rulesPath}`)
        break
      case 'view.where':
        this.toast(t`界面设置文件：${this.viewPath}`)
        break
      case 'notify.test':
        if (this.current) {
          api.testCard(this.current.message_id).then(
            () => this.toast(t('通知已发出；点它会回到这封邮件，读了它通知会收起')),
            (e) => this.toast(t`通知没发出去：${errorText(e)}`, true),
          )
        }
        break

      case 'list.next':
        this.moveCursor(this.cursor + count)
        break
      case 'list.prev':
        this.moveCursor(this.cursor - count)
        break
      case 'list.first':
        this.moveCursor(count > 1 ? count - 1 : 0)
        break
      case 'list.last':
        void this.toLast()
        break
      case 'list.page_down':
        this.moveCursor(this.cursor + page * count)
        break
      case 'list.page_up':
        this.moveCursor(this.cursor - page * count)
        break
      case 'list.next_unread': {
        let at: number | null = this.cursor
        for (let i = 0; i < count && at != null; i++) at = this.unread(at, 1)
        if (at != null) this.moveCursor(at)
        else this.toast(t('下面没有未读邮件了'))
        break
      }
      case 'list.prev_unread': {
        let at: number | null = this.cursor
        for (let i = 0; i < count && at != null; i++) at = this.unread(at, -1)
        if (at != null) this.moveCursor(at)
        else this.toast(t('上面没有未读邮件了'))
        break
      }
      case 'message.open':
        if (this.current && this.mailbox?.role === 'drafts') {
          const id = this.current.message_id
          this.resume(() => api.openDraft(id))
        } else if (this.current) {
          this.mode = 'reader'
          this.open(this.current)
        }
        break
      case 'compose.new':
        this.compose('new')
        break
      case 'compose.reply':
      case 'compose.reply_all':
      case 'compose.forward': {
        // In the reader, use the message being read, which can be any message
        // of the conversation.
        const of = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
        if (!of) break
        this.readNow(of)
        const kind = command.slice('compose.'.length) as DraftKind
        const only = kind !== 'forward' && of.message_id === this.shown?.message_id ? this.keySelection : ''
        this.compose(kind, of.message_id, null, null, only || null)
        break
      }
      case 'compose.forward_attached': {
        const rows = this.mode === 'reader' ? [this.shown ?? this.current].filter((r) => !!r) : this.targets
        if (rows.length) this.resume(() => api.forwardAttached(rows.map((r) => r.message_id)))
        break
      }
      case 'compose.again': {
        const of = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
        if (of) this.compose('again', of.message_id)
        break
      }
      case 'message.redirect': {
        const of = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
        if (of) this.redirect(of)
        break
      }
      case 'receipt.send':
      case 'receipt.refuse':
        this.answerReceipt(command === 'receipt.send')
        break
      case 'compose.send':
        this.composer?.send()
        break
      case 'compose.send_later':
        this.composer?.sendLater()
        break
      case 'account.test_send':
        this.pickAccount(t('给哪个账号发测试信？'), (a) => this.sendTest(a))
        break
      case 'compose.receipt':
        this.composer?.toggleReceipt()
        break
      case 'compose.priority':
        this.composer?.togglePriority()
        break
      case 'compose.sign':
        this.composer?.toggleSign()
        break
      case 'compose.encrypt':
        this.composer?.toggleEncrypt()
        break
      case 'compose.template':
        if (this.composer) this.composer.chooseTemplate()
        else this.toast(t('先按 c 写信，再用模板'))
        break
      case 'compose.save_template':
        if (this.composer) this.composer.saveTemplate()
        else this.toast(t('在写信窗口里才能存为模板'))
        break
      case 'compose.close':
        this.composer?.close()
        break
      case 'compose.save':
        this.composer?.save()
        break
      case 'compose.attach':
        this.composer?.attach()
        break
      case 'compose.toggle_plain':
        this.composer?.togglePlain()
        break
      case 'compose.edit_quote':
        this.composer?.editQuote()
        break
      case 'compose.toggle_quote':
        this.composer?.toggleQuote()
        break
      case 'compose.toggle_cc':
        this.composer?.toggleCc()
        break
      case 'compose.from':
        this.composer?.switchFrom()
        break
      case 'compose.link':
        this.composer?.link()
        break
      case 'compose.discard':
        this.composer?.discard()
        break
      case 'outbox.open':
        this.openOutbox()
        break
      case 'attachment.pick':
        this.pickAttachment()
        break
      case 'attachment.preview': {
        const files = this.filesOf(this.view)
        if (this.view && files.length) this.previewAttachment(this.view.detail.message_id, files[0].index)
        else this.toast(t('这封邮件没有附件'))
        break
      }
      case 'attachment.save_all':
        if (this.view) this.saveAttachments(this.view.detail.message_id)
        break
      case 'app.autostart':
        api
          .autostart()
          .then(async (on) => {
            await api.setAutostart(!on)
            this.toast(on ? t('开机不再自动启动 yoji') : t('开机会自动启动 yoji，不弹窗口，留在后台收信'))
          })
          .catch((e) => this.toast(errorText(e), true))
        break
      case 'app.default_mail':
        api
          .defaultMailApp()
          .then((already) => (already ? t('yoji 已经是默认邮件程序') : api.setDefaultMailApp()))
          .then((said) => this.toast(tr(said)))
          .catch((e) => this.toast(errorText(e), true))
        break
      case 'app.quit':
        api.quit()
        break
      case 'diag.keys': {
        const on = toggleKeyDiag(
          () => `模式=${this.mode}${this.overlay ? ` 浮层=${this.overlay}` : ''}${this.composer ? ' 写信中' : ''}`,
        )
        this.toast(on ? t('开始记录按键（写进 sync.log，不记打的字）；F1 再执行一次停止') : t('按键记录已停止'))
        break
      }
      case 'account.settings': {
        const open = (id: number) => {
          this.settingsFor = id
          this.overlay = 'settings'
        }
        if (this.accounts.length > 1) {
          // The current account first.
          const list = [...this.accounts].sort((x, y) => Number(y.id === this.account) - Number(x.id === this.account))
          this.choice = {
            title: t('哪个账号的设置？'),
            hint: t('回车打开'),
            items: list.map((a) => ({ label: a.email })),
            pick: (i) => list[i] && open(list[i].id),
          }
          this.overlay = 'choose'
        } else if (this.accounts[0]) {
          open(this.accounts[0].id)
        }
        break
      }
      case 'list.toggle_threads':
        this.setThreads(!this.byThread)
        break
      case 'message.export':
        if (one.length) this.exportRows(one)
        break
      case 'message.import':
        if (this.solo && this.solo.location < 0) {
          this.picking = 'import'
          this.overlay = 'picker'
        }
        break
      case 'folder.import':
      case 'folder.export': {
        const box = this.mailbox
        if (!box || box.account_id <= 0) {
          this.toast(t('先打开一个账号里的文件夹'), true)
          break
        }
        if (command === 'folder.import') this.importInto(box)
        else this.exportFolder(box)
        break
      }
      case 'file.open_eml':
        api.openEml().catch((e) => this.toast(errorText(e), true))
        break
      case 'message.open_window': {
        const row = one[0]
        if (row) api.openWindow(row.location_id).catch((e) => this.toast(errorText(e), true))
        break
      }
      case 'list.sort':
        this.chooseSort()
        break
      case 'list.sort_reverse':
        this.setSort({ ...this.sort, ascending: !this.sort.ascending })
        break
      case 'list.sort_default':
        this.setSort(DEFAULT_SORT)
        break
      case 'reader.toggle_preview':
        this.preview = !this.preview
        if (this.preview) this.show(this.current, false)
        break
      case 'select.toggle': {
        const r = this.current
        if (!r) break
        for (let i = 0; i < count; i++) {
          const row = this.rows[this.cursor + i]
          if (!row) break
          if (this.selected.has(row.location_id)) this.selected.delete(row.location_id)
          else this.selected.add(row.location_id)
        }
        this.moveCursor(this.cursor + count)
        break
      }
      case 'select.all':
        for (const r of this.rows) this.selected.add(r.location_id)
        break
      case 'select.clear':
        // Escape with nothing selected leaves the search.
        if (!this.selected.size && this.search) this.closeSearch()
        else this.selected.clear()
        break
      case 'message.delete':
        this.operate('delete', targets)
        break
      case 'message.archive':
        this.operate('archive', targets)
        break
      case 'message.mark_read':
      case 'message.mark_unread':
      case 'message.toggle_read': {
        // Marked by hand, so the preview leaves it as it is now.
        if (this.shown && one.some((r) => r.message_id === this.shown?.message_id)) this.settled = this.shown.message_id
        const read =
          command === 'message.toggle_read' ? !one.every((r) => r.flags & SEEN) : command === 'message.mark_read'
        this.operate(read ? 'read' : 'unread', one)
        break
      }
      case 'message.toggle_flag':
        this.operate(one.every((r) => r.flags & FLAGGED) ? 'unflag' : 'flag', one)
        break
      case 'message.junk':
        this.operate(this.mailbox?.role === 'junk' ? 'not_junk' : 'junk', targets)
        break
      case 'message.to_inbox':
      case 'message.to_junk': {
        const [role, already] = command === 'message.to_inbox' ? ['inbox', t('已经在收件箱里了')] : ['junk', t('已经在垃圾邮件里了')]
        const away = targets.filter((r) => this.boxes.find((b) => b.id === r.mailbox_id)?.role !== role)
        if (away.length) this.operate(role === 'inbox' ? 'not_junk' : 'junk', away)
        else if (targets.length) this.toast(already)
        break
      }
      case 'message.move':
      case 'message.copy_to':
        if (targets.length) {
          this.moving = { rows: targets, keep: !!this.sole }
          this.picking = command === 'message.move' ? 'move' : 'copy'
          this.overlay = 'picker'
        }
        break
      case 'message.charset': {
        const of = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
        if (of) this.chooseCharset(of)
        break
      }
      case 'message.unsubscribe':
        this.unsubscribe()
        break
      case 'invite.accept':
      case 'invite.tentative':
      case 'invite.decline':
        this.answerInvite(command.slice('invite.'.length) as InviteAnswer)
        break
      case 'invite.open': {
        const v = this.shownView()
        if (v?.invite) api.openInvite(v.detail.message_id).catch((e) => this.toast(errorText(e), true))
        break
      }
      case 'invite.calendar':
      case 'invite.uncalendar': {
        const v = this.shownView()
        const inv = v?.invite
        if (!v || !inv) break
        if (!inv.calendar && !inv.in_calendar) {
          this.toast(t('还没有设置 CalDAV 日历：设置 → 通讯录和日历同步'), true)
          break
        }
        const remove = command === 'invite.uncalendar'
        api
          .calendarInvite(v.detail.message_id, remove)
          .then((text) => {
            this.patchInvite(v.detail.message_id, { in_calendar: !remove && !inv.cancelled })
            this.toast(t`会议${tr(text)}`)
          })
          .catch((e) => this.toast(t`没能放进日历：${errorText(e)}`, true))
        break
      }
      case 'message.print': {
        const of = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
        if (!of) break
        if (this.view?.detail.message_id === of.message_id && !this.view.rendered) {
          this.toast(t('正文还没取下来，等一下再打印'))
          break
        }
        api.printMessage(of.message_id, this.preferText).catch((e) => this.toast(t`没能打印：${errorText(e)}`, true))
        break
      }
      case 'message.copy_text':
      case 'message.copy_source':
      case 'message.copy_link': {
        // In the reader, use the message being read, which can be any message
        // of the conversation.
        const of = this.mode === 'reader' ? (this.shown ?? this.current) : this.current
        const what = command === 'message.copy_text' ? 'text' : command === 'message.copy_link' ? 'link' : 'source'
        if (of) this.copyMessage(of.message_id, what)
        break
      }

      case 'reader.close':
        // Escape closes the find bar first.
        if (this.find) {
          this.closeFind()
          break
        }
        if (this.solo) {
          api.closeWindow()
          break
        }
        this.mode = 'list'
        this.thread = null
        this.threadToken++
        if (this.preview) this.show(this.current, false)
        else this.show(null, false)
        break
      case 'reader.scroll_down':
        this.frame?.({ type: 'yoji:scroll', lines: 3 * count })
        break
      case 'reader.scroll_up':
        this.frame?.({ type: 'yoji:scroll', lines: -3 * count })
        break
      case 'reader.page_down':
        this.frame?.({ type: 'yoji:scroll', pages: 0.9 * count })
        break
      case 'reader.page_up':
        this.frame?.({ type: 'yoji:scroll', pages: -0.9 * count })
        break
      case 'reader.top':
        this.frame?.({ type: 'yoji:scroll', to: 'top' })
        break
      case 'reader.bottom':
        this.frame?.({ type: 'yoji:scroll', to: 'bottom' })
        break
      case 'reader.next_message':
        this.moveCursor(this.cursor + count)
        break
      case 'reader.prev_message':
        this.moveCursor(this.cursor - count)
        break
      case 'reader.toggle_text':
        this.preferText = !this.preferText
        this.warm = []
        this.show(this.shown, false)
        this.prefetchSoon()
        break
      case 'reader.toggle_quotes':
        this.frame?.({ type: 'yoji:quotes' })
        break
      case 'reader.find':
        if (!this.shown) break
        this.find ??= { query: '', count: 0, at: -1, most: false }
        this.findAsked++
        break
      case 'reader.zoom_in':
        this.setZoom(this.zoom * 1.1)
        break
      case 'reader.zoom_out':
        this.setZoom(this.zoom / 1.1)
        break
      case 'reader.zoom_reset':
        this.setZoom(1)
        break
      case 'thread.next':
        this.threadStep(count)
        break
      case 'thread.prev':
        this.threadStep(-count)
        break
      default:
        this.toast(t`没有这个命令：${title(command)}`, true)
    }
  }

  /** Called when the picker chose a folder. */
  async picked(box: MailboxView) {
    this.overlay = null
    if (this.picking === 'goto') return this.openMailbox(box.id)
    if (this.picking === 'import') return this.importInto(box, this.solo && this.solo.location < 0 ? this.solo.location : null)
    const { rows, keep } = this.moving
    this.moving = { rows: [], keep: false }
    const done = this.act(this.picking, rows, false, box.id)
    if (this.mode !== 'reader' && !keep) this.selected.clear()
    await done
  }

  // Mouse actions. Every entry runs a command that keys also run, and shows
  // which keys.

  /** Returns the keys for a command in the current key mode, formatted for
   *  the user. */
  keyOf(command: string, mode: string = this.keyMode): string {
    void this.keymapRev
    const keys = this.keys.keysFor(command, mode)
    return keys.length ? showSequence(keys[0]) : ''
  }

  /** Returns a tooltip: what a button does, and its keys. */
  tip(label: string, command: string, mode?: string): string {
    const keys = this.keyOf(command, mode)
    return keys ? t`${label}（${keys}）` : label
  }

  private item(label: string, command: string, more: Partial<MenuItem> = {}): MenuItem {
    return { label, keys: this.keyOf(command), run: () => this.run(command), ...more }
  }

  openMenu(at: MenuAt, items: (MenuItem | null | false | undefined)[]) {
    this.keys.reset()
    const list: (MenuItem | null)[] = []
    for (const i of items) {
      if (i === false || i === undefined) continue
      // Skip a divider at the start or after another divider.
      if (i === null && (!list.length || list[list.length - 1] === null)) continue
      list.push(i)
    }
    while (list.length && list[list.length - 1] === null) list.pop()
    if (!list.length) this.menu = null
    else if (at instanceof Element) {
      const r = at.getBoundingClientRect()
      this.menu = { x: r.left, y: r.bottom + 4, above: r.top - 4, items: list }
    } else this.menu = { x: at.x, y: at.y, items: list }
  }

  /** Menu items for the mail the keys point at: the selected rows or the
   *  cursor's row, or in the reader, the message being read. */
  private mailItems(): (MenuItem | null | false)[] {
    const targets = this.targets
    const reading = this.mode === 'reader'
    const one = reading && this.shown ? [this.shown] : targets
    const many = !reading && targets.length > 1
    const drafts = this.mailbox?.role === 'drafts'
    const read = one.length > 0 && one.every((r) => r.flags & SEEN)
    const starred = one.length > 0 && one.every((r) => r.flags & FLAGGED)
    return [
      many && { label: t`已勾选 ${targets.length} 封`, disabled: true },
      !reading && !many && this.item(drafts ? t('接着写') : t('打开'), 'message.open'),
      !drafts && !many && !this.solo && this.item(t('在新窗口打开'), 'message.open_window'),
      !drafts && !many && this.item(t('回复'), 'compose.reply'),
      !drafts && !many && this.item(t('回复全部'), 'compose.reply_all'),
      !drafts && !many && this.item(t('转发'), 'compose.forward'),
      !drafts && this.item(many ? t`作为附件转发这 ${targets.length} 封` : t('作为附件转发'), 'compose.forward_attached'),
      !drafts && !many && this.item(t('重定向…'), 'message.redirect'),
      !drafts && !many && this.item(t('作为新邮件编辑'), 'compose.again'),
      this.item(many ? t`存为 .eml 文件（${targets.length} 封）…` : t('存为 .eml 文件…'), 'message.export'),
      null,
      this.item(read ? t('标为未读') : t('标为已读'), 'message.toggle_read'),
      this.item(starred ? t('去掉星标') : t('加星标'), 'message.toggle_flag'),
      null,
      this.item(t('归档'), 'message.archive'),
      this.item(t('移动到…'), 'message.move'),
      this.item(t('复制到…'), 'message.copy_to'),
      this.item(this.mailbox?.role === 'junk' ? t('不是垃圾邮件') : t('垃圾邮件'), 'message.junk'),
      this.item(t('删除'), 'message.delete', { danger: true }),
      null,
      !many && this.item(t('打印… / 存为 PDF'), 'message.print'),
      !many && this.item(t('复制为文字'), 'message.copy_text'),
      !many && this.item(t('复制源码（.eml）'), 'message.copy_source'),
      !many && this.item(t('复制邮件链接'), 'message.copy_link'),
      !many && this.item(t('把发件人加到通讯录…'), 'contact.add_sender'),
    ]
  }

  /** Handles a right click on a row. As in a file manager, a row that is not
   *  selected is acted on alone. */
  rowMenu(index: number, at: MenuAt) {
    const row = this.rows[index]
    if (!row) return
    if (this.mode === 'folders') this.mode = 'list'
    if (!this.selected.has(row.location_id) && !this.visual) this.selected.clear()
    this.moveCursor(index)
    this.openMenu(at, this.mailItems())
  }

  /** Menu items for how the shown message is displayed. */
  private viewItems(): (MenuItem | null | false)[] {
    const r = this.view?.rendered
    return [
      this.item(this.preferText ? t('看 HTML') : t('看纯文本'), 'reader.toggle_text'),
      this.mode === 'reader' && this.item(t('展开 / 收起引用的旧邮件'), 'reader.toggle_quotes'),
      !!r?.remote.length && this.item(t('加载远程图片'), 'images.load'),
      !!r?.remote.length && !this.view?.sender?.images && this.item(t('总是加载这个发件人的图片…'), 'images.always'),
      !!r?.remote.length && !!this.view?.sender?.images && this.item(t('这个发件人的图片不再自动加载'), 'images.never'),
      this.item(t('打开链接（标字母）'), 'link.hints'),
      { ...this.item(t('在这封邮件里找…'), 'reader.find', { keys: this.keyOf('reader.find', 'reader') }) },
      { label: t`放大（现在 ${Math.round(this.zoom * 100)}%）`, keys: this.keyOf('reader.zoom_in', 'reader'), run: () => this.run('reader.zoom_in') },
      { label: t('缩小'), keys: this.keyOf('reader.zoom_out', 'reader'), run: () => this.run('reader.zoom_out') },
      this.zoom !== 1 && { label: t('恢复原来的大小'), keys: this.keyOf('reader.zoom_reset', 'reader'), run: () => this.run('reader.zoom_reset') },
      { ...this.item(t('乱码？换一种编码…'), 'message.charset'), run: () => this.runShown('message.charset') },
    ]
  }

  /** The shown message's ⋯ menu, for what its button row has no room for. */
  moreMenu(at: MenuAt) {
    const row = this.mode === 'reader' ? this.shown : this.current
    if (!row) return
    const on = (label: string, command: string, more: Partial<MenuItem> = {}): MenuItem => ({
      ...this.item(label, command, more),
      run: () => this.runShown(command),
    })
    // An .eml file opened from disk is in no folder and must be imported
    // first.
    const file = !!this.solo && this.solo.location < 0
    this.openMenu(at, [
      !this.solo && on(t('在新窗口打开'), 'message.open_window'),
      file && this.item(t('导入到文件夹…'), 'message.import'),
      !file && on(t('移动到…'), 'message.move'),
      !file && on(t('复制到…'), 'message.copy_to'),
      !file && on(this.mailbox?.role === 'junk' ? t('不是垃圾邮件') : t('垃圾邮件'), 'message.junk'),
      null,
      ...this.viewItems(),
      null,
      !!this.view?.unsubscribe && this.view.detail.message_id === row.message_id && on(t('退订…'), 'message.unsubscribe'),
      on(t('打印… / 存为 PDF'), 'message.print'),
      on(t('复制为文字'), 'message.copy_text'),
      on(t('复制源码（.eml）'), 'message.copy_source'),
      !file && on(t('复制邮件链接'), 'message.copy_link'),
      on(t('存为 .eml 文件…'), 'message.export'),
      on(t('把发件人加到通讯录…'), 'contact.add_sender'),
      !!this.view?.rendered?.attachments.length && this.item(t('附件：打开 / 另存为…'), 'attachment.pick'),
      this.filesOf(this.view).length > 1 && this.item(t('附件：全部存到…'), 'attachment.save_all'),
    ])
  }

  /** Runs a command on the shown message. In the reader it behaves like its
   *  key. Beside the list it acts on the cursor's row alone, regardless of
   *  the selection. */
  runShown(command: string) {
    if (this.mode === 'reader') this.run(command)
    else if (this.current) this.runOn(this.current, command)
  }

  /** Handles a right click in the message text, on a link or on selected
   *  words. */
  textMenu(at: MenuAt, link: { href: string; text: string } | null, selection: string) {
    const quoting = this.mailbox?.role !== 'drafts' ? this.shown?.message_id : undefined
    this.openMenu(at, [
      link && { label: t('打开链接'), run: () => this.followLink(link.href, link.text) },
      link && { label: t('复制链接地址'), run: () => this.copy(link.href, t('已复制链接地址')) },
      !!selection && { label: t('复制'), keys: showSequence('Mod+c'), run: () => this.copy(selection, t('已复制')) },
      !!selection && !!quoting && { label: t('引用这段回复'), run: () => this.compose('reply', quoting, null, null, selection) },
      !!selection && !!quoting && { label: t('引用这段回复全部'), run: () => this.compose('reply_all', quoting, null, null, selection) },
      null,
      ...this.viewItems(),
    ])
  }

  /** Handles a click on a person in a message's header. */
  addressMenu(at: MenuAt, a: Addr, field: 'from' | 'to') {
    const who = a.name || a.addr
    this.openMenu(at, [
      { label: t`写信给 ${who}`, run: () => this.compose('new', null, `mailto:${a.addr}`) },
      { label: t('复制邮箱地址'), run: () => this.copy(a.addr, t`已复制 ${a.addr}`) },
      { label: t('加到通讯录…'), run: () => this.openContacts(a) },
      { label: field === 'from' ? t('找这个人发来的邮件') : t('找发给这个人的邮件'), run: () => this.searchFor(`${field}:${a.addr}`) },
    ])
  }

  /** Handles a right click on a folder in the sidebar. */
  folderMenu(at: MenuAt, box: MailboxView) {
    const own = box.account_id > 0 && !box.role
    this.openMenu(at, [
      { label: t('打开'), run: () => this.openMailbox(box.id) },
      { label: t('全部标为已读'), disabled: !box.unread, run: () => this.markAllRead(box) },
      { label: t('运行过滤规则'), disabled: !box.total, run: () => this.runFilters(box) },
      (box.role === 'trash' || box.role === 'junk') && { label: t`清空${box.name}…`, danger: true, disabled: !box.total, run: () => this.emptyFolder(box) },
      null,
      { label: own ? t`在「${box.name}」里新建文件夹…` : t('新建文件夹…'), run: () => this.newFolder(box.account_id, own ? box : null) },
      own && { label: t('改名…'), run: () => this.renameFolder(box) },
      own && { label: t('删除文件夹…'), danger: true, run: () => this.deleteFolder(box) },
      box.account_id > 0 && null,
      box.account_id > 0 && { label: t('导入邮件（.eml / mbox）…'), run: () => this.importInto(box) },
      box.account_id > 0 && { label: t('把文件夹存为 mbox…'), disabled: !box.total, run: () => this.exportFolder(box) },
    ])
  }

  /** Returns why a folder cannot have this name, if it cannot. */
  private folderName(text: string, taken: string[]): { text: string; bad: boolean } | null {
    const name = text.trim()
    if (taken.includes(name)) return { text: t`已经有「${name}」了`, bad: true }
    return null
  }

  /** Asks for a name and creates the folder, inside `parent` or at the top
   *  level of the account. */
  newFolder(account: number | null, parent: MailboxView | null) {
    if (!account || account <= 0) return
    const beside = this.boxes.filter((b) => b.account_id === account).map((b) => b.name)
    const check = (text: string) => this.folderName(text, parent ? beside.filter((n) => n.startsWith(`${parent.name}/`)).map((n) => n.slice(parent.name.length + 1)) : beside)
    this.choice = {
      title: parent ? t`在「${parent.name}」里新建文件夹` : t('新建文件夹'),
      hint: t('文件夹建在服务器上，别的客户端也看得到'),
      items: [],
      pick: () => {},
      input: {
        placeholder: t('文件夹的名字'),
        preview: check,
        submit: async (text) => {
          if (check(text)?.bad) return
          this.overlay = null
          try {
            await api.folder({ kind: 'create', account, name: text.trim(), parent: parent?.id ?? null })
            await this.loadCounts()
            this.toast(t`已新建文件夹「${text.trim()}」`)
          } catch (e) {
            this.toast(t`没能新建文件夹：${errorText(e)}`, true)
          }
        },
      },
    }
    this.overlay = 'choose'
  }

  /** Returns whether `box` is a folder the user created. Folders with a role
   *  (inbox, sent…) keep their names and cannot be deleted. */
  private ownFolder(box: MailboxView | null, what: 'rename' | 'delete'): box is MailboxView {
    if (box && box.account_id > 0 && !box.role) return true
    if (!box) this.toast(t('先打开一个文件夹'))
    else this.toast(what === 'rename' ? t`「${box.name}」是邮箱自带的文件夹，不能改名` : t`「${box.name}」是邮箱自带的文件夹，不能删除`)
    return false
  }

  renameFolder(box: MailboxView | null) {
    if (!this.ownFolder(box, 'rename')) return
    const leaf = box.leaf ?? box.name
    const beside = this.boxes.filter((b) => b.account_id === box.account_id && b.id !== box.id).map((b) => b.name)
    const within = box.name.slice(0, box.name.length - leaf.length)
    const check = (text: string) => this.folderName(text, beside.filter((n) => n.startsWith(within)).map((n) => n.slice(within.length)))
    this.choice = {
      title: t`给「${box.name}」改名`,
      hint: t('里面的邮件和文件夹跟着走'),
      items: [],
      pick: () => {},
      input: {
        placeholder: t('新的名字'),
        value: leaf,
        preview: check,
        submit: async (text) => {
          if (check(text)?.bad) return
          this.overlay = null
          if (text.trim() === leaf) return
          try {
            await api.folder({ kind: 'rename', mailbox: box.id, name: text.trim() })
            await this.loadCounts()
            this.toast(t`已改名为「${text.trim()}」`)
          } catch (e) {
            this.toast(t`没能改名：${errorText(e)}`, true)
          }
        },
      },
    }
    this.overlay = 'choose'
  }

  deleteFolder(box: MailboxView | null) {
    if (!this.ownFolder(box, 'delete')) return
    this.choice = {
      title: t`确定删除文件夹「${box.name}」？`,
      hint: box.total ? t`里面的 ${box.total} 封邮件会从服务器上一起删掉，不能撤销` : t('文件夹是空的；删除不能撤销'),
      // Enter alone does not delete.
      items: [{ label: t('取消') }, { label: box.total ? t`删除「${box.name}」和里面的 ${box.total} 封邮件` : t`删除「${box.name}」`, warn: true }],
      pick: async (i) => {
        this.overlay = null
        if (i !== 1) return
        try {
          await api.folder({ kind: 'delete', mailbox: box.id })
          await this.loadCounts()
          if (this.mailboxId === box.id) await this.openHome()
          this.toast(t`已删除文件夹「${box.name}」`)
        } catch (e) {
          this.toast(t`没能删除：${errorText(e)}`, true)
        }
      },
    }
    this.overlay = 'choose'
  }

  /** Permanently deletes everything in the trash or the junk folder. */
  emptyFolder(box: MailboxView | null) {
    if (!box || (box.role !== 'trash' && box.role !== 'junk')) {
      this.toast(t('只有已删除和垃圾邮件可以清空'))
      return
    }
    if (!box.total) {
      this.toast(t`「${box.name}」已经是空的`)
      return
    }
    this.choice = {
      title: t`确定清空「${box.name}」？`,
      hint: t`里面的邮件（这里看得到 ${box.total} 封，服务器上更早的也算）会彻底删除，不能撤销`,
      items: [{ label: t('取消') }, { label: t`彻底删除「${box.name}」里的全部邮件`, warn: true }],
      pick: async (i) => {
        this.overlay = null
        if (i !== 1) return
        const busy = this.toast(t`正在清空「${box.name}」…`, false, false, 180_000)
        try {
          await api.folder({ kind: 'empty', mailbox: box.id })
          this.dismiss(busy)
          this.toast(t`已清空「${box.name}」`)
          if (this.shows(box.id)) this.scheduleReload()
          this.scheduleCounts()
        } catch (e) {
          this.dismiss(busy)
          this.toast(t`没能清空：${errorText(e)}`, true)
        }
      },
    }
    this.overlay = 'choose'
  }

  /** Marks everything unread in a folder (or in the unified inbox) as read. */
  async markAllRead(box: MailboxView | null) {
    if (!box) return
    try {
      const n = await api.markAllRead(box.id)
      if (!n) {
        this.toast(t`「${box.name}」里没有未读的`)
        return
      }
      this.toast(t`「${box.name}」的 ${n} 封已全部标为已读`, false, true)
      if (this.shows(box.id) || box.id === this.mailboxId) this.scheduleReload()
      this.scheduleCounts()
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  /** Opens the address book on `who` if given: an existing entry, or one
   *  ready to be added. */
  openContacts(who: Addr | null = null) {
    this.contactsFor = who
    this.overlay = 'contacts'
  }

  /** Runs the filter rules over what a folder shows, as one action that undo
   *  can revert. */
  async runFilters(box: MailboxView | null) {
    if (!box) return
    try {
      const [n, problems] = await api.runFilters(box.id)
      for (const p of problems) this.toast(t`过滤规则：${tr(p)}`, true)
      if (!n) {
        if (!problems.length) this.toast(t`「${box.name}」里没有过滤规则要处理的邮件`)
        return
      }
      this.toast(t`过滤规则处理了「${box.name}」的 ${n} 封`, false, true)
      this.scheduleReload()
      this.scheduleCounts()
    } catch (e) {
      this.toast(errorText(e), true)
    }
  }

  accountMenu(at: MenuAt, id: number) {
    const a = this.accounts.find((v) => v.id === id)
    if (!a) return
    const inbox = this.boxes.find((b) => b.account_id === id && b.role === 'inbox')
    this.openMenu(at, [
      inbox && { label: t('打开收件箱'), run: () => this.openMailbox(inbox.id) },
      { label: t('新建文件夹…'), run: () => this.newFolder(id, null) },
      {
        label: t('账号设置…'),
        run: () => {
          this.settingsFor = id
          this.overlay = 'settings'
        },
      },
      {
        label: a.auth === 'password' ? t('重新输入授权码…') : t('重新登录…'),
        run: () => {
          this.passwordFor = id
          this.overlay = 'setup'
        },
      },
      { label: t('给自己发一封测试信'), run: () => this.sendTest(id) },
      null,
      { label: t('删除账号…'), danger: true, run: () => this.confirmRemove(a) },
    ])
  }

  /** Menu of the sidebar's settings button, with commands otherwise only in
   *  the palette. */
  appMenu(at: MenuAt) {
    this.openMenu(at, [
      this.item(t('设置…'), 'app.settings', { keys: this.keyOf('app.settings') }),
      null,
      this.item(t('添加账号…'), 'account.add'),
      this.item(t('账号设置…'), 'account.settings'),
      this.item(t('图片代理…'), 'images.proxy'),
      this.item(t('图片自动加载的发件人…'), 'images.senders'),
      this.item(t('本地数据加密…'), 'app.encryption'),
      this.item(t('加密密钥…'), 'app.keys'),
      this.item(t('通讯录和日历同步…'), 'app.dav'),
      this.item(t('检查更新…'), 'app.update'),
      null,
      this.item(t('打开 .eml 文件…'), 'file.open_eml'),
      this.item(t('立即同步'), 'sync.now'),
      this.item(this.preview ? t('收起预览') : t('显示预览'), 'reader.toggle_preview', { keys: this.keyOf('reader.toggle_preview', 'list') }),
      null,
      this.item(t('全部命令…'), 'palette.open'),
      this.item(t('键位一览'), 'help.keys'),
      null,
      this.item(t('退出 yoji'), 'app.quit'),
    ])
  }

  async copy(text: string, done: string) {
    try {
      await navigator.clipboard.writeText(text)
    } catch {
      // Fallback for when the page may not write to the clipboard itself.
      const area = document.createElement('textarea')
      area.value = text
      area.style.cssText = 'position:fixed;opacity:0'
      document.body.append(area)
      area.select()
      const ok = document.execCommand('copy')
      area.remove()
      if (!ok) {
        this.toast(t('复制失败'), true)
        return
      }
    }
    this.toast(done)
  }

  /** Searches for `query` and moves keyboard focus to the results. */
  searchFor(query: string) {
    if (this.mode === 'reader') this.run('reader.close')
    this.openSearch()
    this.searchFocus = false
    this.setQuery(query)
  }

  /** Handles the mouse's back button: leaves the reader, then the search. */
  back() {
    if (this.overlay || this.composing) return
    if (this.mode === 'reader') this.run('reader.close')
    else if (this.search) this.closeSearch()
  }

  /** Starts dragging a row: the row alone, or every selected row if it is
   *  one of them. */
  startDrag(index: number, x: number, y: number) {
    const row = this.rows[index]
    if (!row) return
    const rows = this.selected.has(row.location_id) ? this.rows.filter((r) => this.selected.has(r.location_id)) : [row]
    const accounts = new Set(rows.map((r) => this.accountOf(r)))
    this.drag = { rows, account: accounts.size === 1 ? [...accounts][0] : null, x, y, over: null }
  }

  /** Returns whether the dragged mail can go to a folder: one in its own
   *  account that not all of it is already in. */
  canDrop(box: MailboxView): boolean {
    const d = this.drag
    return !!d && box.account_id > 0 && box.account_id === d.account && d.rows.some((r) => r.mailbox_id !== box.id)
  }

  /** Ends the drag. Over a folder it can go to, the mail moves there. */
  endDrag(drop: boolean) {
    const d = this.drag
    this.drag = null
    const box = d && drop ? this.boxes.find((b) => b.id === d.over) : null
    if (!d || !box) return
    const rows = d.rows.filter((r) => r.mailbox_id !== box.id)
    const ticked = rows.some((r) => this.selected.has(r.location_id))
    this.act('move', rows, false, box.id)
    if (ticked) this.selected.clear()
  }

  /** Searches for the text typed in the find field, starting from the top of
   *  what is on the screen. */
  findFor(query: string) {
    if (!this.find) return
    this.find = { query, count: 0, at: -1, most: false }
    this.frame?.({ type: 'yoji:find', query, step: 0 })
  }

  findStep(step: 1 | -1) {
    if (this.find?.query) this.frame?.({ type: 'yoji:find', query: this.find.query, step })
  }

  /** Receives the frame's reply to a find. */
  found(count: number, at: number, most: boolean) {
    if (this.find) this.find = { ...this.find, count, at, most }
  }

  /** Called when another message is shown, or it has just finished loading.
   *  The find continues there, and off-screen frames lose their highlights. */
  refind() {
    this.frameAll?.({ type: 'yoji:find', query: '', step: 0 })
    if (!this.find) return
    this.find = { ...this.find, count: 0, at: -1, most: false }
    if (this.find.query) this.frame?.({ type: 'yoji:find', query: this.find.query, step: 0 })
  }

  closeFind() {
    this.find = null
    this.frameAll?.({ type: 'yoji:find', query: '', step: 0 })
  }

  /** Zooms messages in or out, from half to three times, and stores the
   *  zoom. */
  setZoom(factor: number) {
    const z = Math.round(Math.max(0.5, Math.min(factor, 3)) * 100) / 100
    // Snap to exactly 1 when a step lands close to it.
    this.zoom = Math.abs(z - 1) < 0.04 ? 1 : z
    this.frameAll?.({ type: 'yoji:zoom', factor: this.zoom })
    this.toast(this.zoom === 1 ? t('邮件正文：原来的大小') : t`邮件正文：${Math.round(this.zoom * 100)}%`, false, false, 1500)
    try {
      localStorage.setItem(ZOOM, String(this.zoom))
    } catch {
      // Kept for this run only.
    }
  }

  private loadLayout() {
    try {
      const z = Number(localStorage.getItem(ZOOM))
      if (z >= 0.5 && z <= 3) this.zoom = z
      this.byThread = localStorage.getItem(THREADS) === '1'
      this.sort = parseSort(localStorage.getItem(SORT))
    } catch {
      // Keep the initial values.
    }
    try {
      const l = JSON.parse(localStorage.getItem(LAYOUT) ?? 'null') as { side?: unknown; list?: unknown } | null
      if (typeof l?.side === 'number') this.side = Math.max(160, Math.min(l.side, 360))
      if (typeof l?.list === 'number') this.listWidth = Math.max(280, l.list)
    } catch {
      // Sizes that were not stored keep the built-in defaults.
    }
  }

  /** Sets the pane widths after a drag. `null` restores a pane's built-in
   *  width. */
  setLayout(side: number | null, list: number | null | undefined = undefined) {
    this.side = side == null ? SIDE : Math.max(160, Math.min(Math.round(side), 360))
    if (list !== undefined) this.listWidth = list == null ? null : Math.max(280, Math.round(list))
    try {
      localStorage.setItem(LAYOUT, JSON.stringify({ side: this.side, list: this.listWidth }))
    } catch {
      // Kept for this run only.
    }
  }
}

export function fileSize(n: number): string {
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`
  return `${(n / 1024 / 1024).toFixed(1)} MB`
}

export const mail = new Mail()
