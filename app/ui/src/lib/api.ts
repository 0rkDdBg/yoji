// Every call from the UI to the Rust side. Outside Tauri (a plain browser on
// the dev server) the calls go to a mock with sample mail, so the UI and its
// keyboard handling can be tried and tested without a build.

import type { LangSetting } from './i18n'

/** A double pinyin scheme, in which two keys spell one syllable. */
export type DoublePinyin = 'xiaohe' | 'ziranma' | 'microsoft' | 'ziguang' | 'abc' | 'jiajia'
/** How jumping reads two keys: full pinyin and initials, or a double
 *  pinyin scheme. */
export type PinyinSetting = 'full' | DoublePinyin
import { mock } from './mock'
import type { Sort } from './sort'

export const SEEN = 1
export const ANSWERED = 2
export const FLAGGED = 4
export const DELETED = 8
export const DRAFT = 16

/** How an account signs in: with a password, or in the browser. */
export type Auth = 'password' | 'google' | 'microsoft'

export interface AccountView {
  id: number
  email: string
  display_name: string
  auth: Auth
  /** connecting, syncing, idle, offline, auth_failed, no_password */
  state: string
  error: string | null
}

export interface MailboxView {
  id: number
  account_id: number
  name: string
  /** Last component of the folder's path, which renaming changes. Absent
   *  for the combined folders of all accounts. */
  leaf?: string
  /** inbox, sent and so on. The combined inbox of all accounts is
   *  `unified`, its unread mail is `unread`, and the combined sent folder is
   *  `all_sent`. */
  role: string | null
  /** Set for junk and for folders where the server files mail by itself
   *  (such as 163's ads). The count shown there is `from_inbox`, not the
   *  unread count. Absent for the combined folders of all accounts. */
  junk_like?: boolean
  total: number
  unread: number
  /** Unread mail that was in the inbox until the server moved it here. */
  from_inbox?: number
}

/** Mailbox id of the combined inbox of all accounts. */
export const UNIFIED = -1
/** Mailbox id for the unread mail of all inboxes, as `in:inbox is:unread`. */
export const UNREAD = -2
/** Mailbox id of the combined sent folder of all accounts. */
export const ALL_SENT = -3

export type Security = 'tls' | 'starttls'

export interface ServerSettings {
  imap_host: string
  imap_port: number
  imap_security: Security
  smtp_host: string
  smtp_port: number
  smtp_security: Security
  username: string
}

export interface Provider {
  name: string
  secret_name: string
  help: string
  settings: ServerSettings
  /** Browser sign-in, if the provider supports it. */
  oauth: Auth | null
  /** Whether a password works at all. */
  password: boolean
}

export interface ProviderView {
  provider: Provider | null
}

/** Server settings found for a domain yoji does not know. */
export interface Found {
  name: string
  /** Where the settings came from: the domain's own autoconfig file,
   *  Thunderbird's database, or its MX. */
  source: 'domain' | 'ispdb' | 'mx'
  settings: ServerSettings
  /** Set for mail hosted at Google or Microsoft. Such accounts sign in in
   *  the browser. */
  hosted: Auth | null
}

/** Providers that have a client registered for sign-in. */
export interface OAuthClients {
  google: boolean
  microsoft: boolean
}

export interface Counts {
  mailbox_id: number
  total: number
  unread: number
  from_inbox: number
}

export interface ListRow {
  location_id: number
  message_id: number
  thread_id: number
  mailbox_id: number
  date: number | null
  from_name: string | null
  from_addr: string | null
  subject: string | null
  snippet: string | null
  flags: number
  has_attachments: boolean
  /** Unread, and was in the inbox until the server moved it here. */
  from_inbox: boolean
  pending: boolean
  /** Size in bytes, as the server counts them. */
  size?: number | null
  /** For a row in a conversation list: the number of the thread's messages
   *  it represents, and their locations, which an action on the row applies
   *  to. The row is unread if any of them is, and flagged if any is. */
  count?: number
  members?: number[]
}

export interface Addr {
  name: string | null
  addr: string
}

export interface MessageDetail {
  message_id: number
  account_id: number
  thread_id: number
  msgid: string | null
  date: number | null
  from_name: string | null
  from_addr: string | null
  to: Addr[]
  cc: Addr[]
  subject: string | null
  has_attachments: boolean
  body_state: number
  charset_override: string | null
  /** [location, mailbox, shown flags] */
  locations: [number, number, number][]
}

export interface Attachment {
  index: number
  name: string | null
  content_type: string
  size: number
  /** An image that the HTML displays inline. */
  inline: boolean
}

/** An attachment previewed without saving it. */
export interface Preview {
  name: string
  kind: 'image' | 'pdf' | 'text'
  /** A data: URL for an image, the text, or the URL the frame loads the PDF
   *  from. */
  src: string
  /** Whether the text was truncated. */
  cut: boolean
}

export interface Rendered {
  html: string
  from_text: boolean
  /** Remote images, indexed by the N of their yoji-img:N placeholder. */
  remote: string[]
  /** Number of known tracking pixels that were removed. */
  trackers: number
  attachments: Attachment[]
}

/** Result of fetching one remote image, or the reason it failed, sent on
 *  yoji://image. */
export interface ImageEvent {
  message: number
  index: number
  data: string | null
  /** Image pixels per CSS pixel. It is 2 for an SVG, which is drawn as a
   *  PNG. */
  density: number
  error: string | null
}

export interface MessageView {
  detail: MessageDetail
  rendered: Rendered | null
  error: string | null
  /** How to unsubscribe from the mailing list the message came from, if it
   *  says. */
  unsubscribe?: Unsubscribe | null
  /** The meeting the message invites to, responds to or cancels. */
  invite?: Invite | null
  /** Who requests a read receipt, until the user responds. */
  receipt?: Addr | null
  /** Whether the message is from who it claims, where replies go, and
   *  whether its images load automatically. */
  sender?: SenderNote
  /** The message's signature and encryption. */
  security?: SecurityNote | null
}

export type Scheme = 'pgp' | 'smime'

/** Result of a signature check:
 *  - good: made by the named key (for S/MIME, also with a certificate the
 *    system trusts);
 *  - untrusted: valid, but made with a certificate the system does not
 *    trust;
 *  - bad: does not match;
 *  - unknown: the OpenPGP key is not available locally;
 *  - error: not checked. */
export type SignState = 'good' | 'untrusted' | 'bad' | 'unknown' | 'error'

export interface SecurityNote {
  scheme: Scheme
  encrypted: boolean
  /** Why the message could not be decrypted locally. */
  locked: string | null
  signature: {
    state: SignState
    signer: string | null
    addrs: string[]
    /** Fingerprint, the signer's key ID, or the certificate's SHA-256. */
    key: string | null
    note: string | null
  } | null
  /** The inner subject, when the outer one hides it. */
  subject: string | null
  /** Inline PGP with uncovered text around the block. */
  partial: boolean
  /** Signed by a key or certificate that does not match the sender's
   *  address. */
  other_signer: boolean
}

/** An entry in the key list. */
export interface CryptoKey {
  fingerprint: string
  kind: Scheme
  label: string
  addrs: string[]
  /** The user's own key, used to sign and decrypt. */
  secret: boolean
  created: number | null
  expires: number | null
  /** import, generated, autocrypt (from a header), or signed (came with a
   *  signed message). */
  source: string
}

export interface KeyList {
  keys: CryptoKey[]
  /** Whether this build supports S/MIME (macOS). */
  smime: boolean
}

export interface ImportedKeys {
  added: CryptoKey[]
  /** Secret keys locked with a passphrase. Import `paths` again with the
   *  passphrase. */
  locked: string[]
  paths: string[]
  problems: string[]
}

/** What the composer can do for a message. */
export interface Readiness {
  scheme: Scheme | null
  can_sign: boolean
  /** Recipients the message cannot be encrypted to because their key is
   *  missing. */
  missing: string[]
  smime: boolean
}

/** Encryption state of the local data. */
export interface Encryption {
  /** Whether this build supports encryption (the macOS build). */
  available: boolean
  on: boolean
  /** Whether message files are still being converted to the current
   *  setting. */
  converting: boolean
}

export interface SenderNote {
  /** The receiving server found that the message does not come from the
   *  domain of its From address. */
  unverified: boolean
  /** Reply addresses outside the sender's organization. */
  reply_elsewhere: Addr[]
  /** The entry that lets the message's remote images load automatically:
   *  the address, or `@domain`. */
  images: string | null
}

/** A time. `at` is an instant. `floating` (clock time) and `day` are read in
 *  UTC. */
export interface When {
  at: number
  kind: 'at' | 'floating' | 'day'
}

export interface Attendee {
  addr: string
  name: string | null
  /** NEEDS-ACTION, ACCEPTED, TENTATIVE, DECLINED… */
  partstat: string | null
}

export interface Invite {
  /** REQUEST, CANCEL, REPLY… */
  method: string
  summary: string | null
  location: string | null
  description: string | null
  start: When | null
  end: When | null
  repeats: boolean
  cancelled: boolean
  organizer: Attendee | null
  attendees: Attendee[]
  /** The user's address among those invited. */
  me: string | null
  answered: { partstat: string; sequence: number; at: number } | null
  can_answer: boolean
  /** The CalDAV calendar the event would go into, if one is set up. */
  calendar: string | null
  /** Whether yoji added the event to a calendar. */
  in_calendar: boolean
}

export type InviteAnswer = 'accept' | 'tentative' | 'decline'

/** Unsubscribe methods from List-Unsubscribe (RFC 2369) and
 *  List-Unsubscribe-Post (RFC 8058). */
export interface Unsubscribe {
  /** An https URL. yoji posts the request and nothing else is needed. */
  one_click: string | null
  /** A page to open in the browser. */
  web: string | null
  /** A mail to send. The user sends it. */
  mailto: string | null
}

export interface Undone {
  label: string
  cancelled: number
  reversed: number
  irreversible: number
}

export interface Keymap {
  modes: Record<string, Record<string, string>>
  path: string
  error: string | null
}

export type SyncEvent =
  | { kind: 'state'; account: number; state: { state: string; error: string | null } }
  | { kind: 'mailboxes'; account: number }
  | { kind: 'changed'; account: number; mailbox: number }
  | { kind: 'new_mail'; account: number; mailbox: number; messages: number[] }
  | { kind: 'rescued'; account: number; from: number; messages: number[] }
  | { kind: 'flags'; account: number; messages: number[] }
  | { kind: 'op_failed'; account: number; label: string; error: string }
  | { kind: 'body'; account: number; message: number }

export interface SearchView {
  rows: ListRow[]
  problems: string[]
  /** Number of rows found only by a server-side search. */
  from_server: number
}

/** Result of a server-side search. */
export interface ServerSearch {
  /** Whether the query had text for a server to search for in bodies. */
  asked: boolean
  found: number
  /** Accounts whose server did not respond, and why. */
  problems: string[]
}

export interface RulesLoaded {
  path: string
  error: string | null
  /** The filters in effect, for the settings window. */
  filters: { when: string[]; account: string | null; does: string }[]
  never_junk: number
  notify: { enabled: boolean; max_cards: number }
}

/** Config files that the settings window opens. */
export type ConfigFile = 'view' | 'rules' | 'keymap'

/** Display settings from view.toml. */
export interface View {
  /** The interface itself. `lang` is as in view.toml, with `auto` not
   *  resolved. */
  ui: {
    lang: LangSetting
    /** What the two keys after `s` (jumping) spell. */
    pinyin: PinyinSetting
  }
  /** How a list with mail from several accounts shows which account each
   *  message belongs to. */
  accounts: {
    bar: boolean
    tag: 'right' | 'front' | 'none'
    /** Address → a palette name or `#rrggbb`. */
    colors: Record<string, string>
  }
  compose: {
    /** Number of seconds during which a sent message can be undone. */
    undo_send: number
    /** Edits the message body with Vim keys. */
    vim: boolean
  }
  window: {
    /** Closing the window hides it, and yoji keeps running. */
    background: boolean
  }
  update: {
    /** Checks for a newer yoji once a day. */
    check: boolean
    url: string
  }
}

export interface ViewLoaded {
  view: View
  path: string
  error: string | null
}

export type DraftKind = 'new' | 'reply' | 'reply_all' | 'forward'

export interface DraftAttachment {
  id: number
  name: string
  content_type: string
  size: number
}

export interface Draft {
  id: number
  account_id: number
  msgid: string
  kind: DraftKind
  source_id: number | null
  to: Addr[]
  cc: Addr[]
  bcc: Addr[]
  subject: string
  body: string
  plain: boolean
  quote_html: string | null
  quote_text: string | null
  include_quote: boolean
  /** editing, waiting (can still be undone) or scheduled (both until
   *  `send_at`), sending, or failed */
  state: string
  error: string | null
  unsure: boolean
  rev: number
  server_copy: number | null
  attachments: DraftAttachment[]
  send_at: number | null
  receipt: boolean
  priority: boolean
  from_name: string | null
  from_addr: string | null
  /** Scheme the message is signed and/or encrypted with. */
  crypto: Scheme | null
  sign: boolean
  encrypt: boolean
}

export interface DraftView {
  draft: Draft
  /** The quote, sanitized for display here. */
  quote_preview: string | null
  from: string
  /** The address without the name. */
  from_addr: string
  /** No sender name is set yet. */
  unnamed?: boolean
  /** Set when a reply goes where the original message asked rather than to
   *  its sender. `to` lists those recipients. */
  reply_note?: { sender: string; to: string[] } | null
}

export interface DraftEdit {
  to: Addr[]
  cc: Addr[]
  bcc: Addr[]
  subject: string
  body: string
  plain: boolean
  include_quote: boolean
  receipt: boolean
  priority: boolean
  crypto?: Scheme | null
  sign?: boolean
  encrypt?: boolean
}

/** A message template: a file in the config folder's templates/. */
export interface Template {
  name: string
  subject: string
  to: Addr[]
  cc: Addr[]
  bcc: Addr[]
  body: string
  plain: boolean
}

/** Images for the body, as `data:` URLs. Files that are too big are added as
 *  attachments. */
export interface InlineImages {
  urls: string[]
  too_big: string[]
}

export interface OutboxRow {
  id: number
  account_id: number
  to: Addr[]
  subject: string
  state: string
  error: string | null
  unsure: boolean
  updated_at: number
  send_at: number | null
}

/** A recipient suggested by the composer: a person, or a group from the
 *  address book. */
export interface Contact {
  name: string | null
  /** Empty for a group. */
  addr: string
  /** For a group, the addresses of its members. */
  members?: Addr[] | null
  /** Whether the contact is in the address book. */
  saved?: boolean
}

/** A person in the address book. `id` 0 means not saved yet. */
export interface Person {
  id: number
  uid: string
  name: string
  /** The first one is the address mail is sent to. */
  emails: string[]
  phones: string[]
  org: string
  note: string
  groups: string[]
  /** The server address book the person is stored in, or null if stored
   *  only locally. */
  book: number | null
}

/** An address book or calendar on a CardDAV or CalDAV server. */
export interface DavBook {
  id: number
  server: number
  url: string
  name: string
  color: string | null
  /** Whether new contacts (or invitations) go here. */
  main: boolean
  count: number
}

export interface DavServer {
  id: number
  kind: 'card' | 'cal'
  account: number | null
  own_secret: boolean
  url: string
  username: string
  synced_at: number | null
  error: string | null
  books: DavBook[]
  /** The address of the server's account. */
  email: string | null
}

/** Where an account's provider keeps address books and calendars. */
export interface DavKnown {
  card: string | null
  cal: string | null
  username: string
  oauth: boolean
}

export interface DavReport {
  added: number
  updated: number
  removed: number
  sent: number
  deleted: number
  /** Changed both locally and on the server. The server's change was
   *  kept. */
  overwritten: string[]
  errors: string[]
}

/** A newer yoji release. */
export interface UpdateInfo {
  version: string
  current: string
  notes: string | null
  /** RFC 3339. */
  date: string | null
}

export interface UpdateStatus {
  current: string
  platform: string
  /** The latest.json that was checked. */
  url: string | null
  /** Why this yoji does not update itself. */
  off: string | null
  /** Whether it checks automatically once a day. */
  auto: boolean
  found: UpdateInfo | null
  /** Set when the update is installed and waiting for a restart. Holds the
   *  location of the old version. */
  installed: string | null
  /** What an update replaces, or why it cannot. */
  place: string | null
  stuck: string | null
}

export interface Imported {
  added: number
  updated: number
}

export interface AccountSettings {
  email: string
  display_name: string
  signature: string
  plain: boolean
  /** Other addresses the account sends as, one `Name <address>` per line. */
  identities: string
  /** Whether the server or the client saves sent mail, once known. */
  sent_copy?: 'server' | 'client' | null
}

/** An address mail can be sent from. */
export interface Sender {
  account: number
  /** `null` for the account's own address. */
  identity: string | null
  label: string
}

export interface SentEvent {
  draft: number
  subject: string
  ok: boolean
  error: string | null
  unsure: boolean
  /** Set when the server deferred the message. It is retried automatically
   *  at that time. */
  retry_at: number | null
}

export type Action = 'read' | 'unread' | 'flag' | 'unflag' | 'delete' | 'archive' | 'junk' | 'not_junk' | 'move' | 'copy'

/** A change to an account's folders. It is made on the server immediately
 *  and cannot be undone. */
export type FolderChange =
  | { kind: 'create'; account: number; name: string; parent: number | null }
  | { kind: 'rename'; mailbox: number; name: string }
  | { kind: 'delete'; mailbox: number }
  | { kind: 'empty'; mailbox: number }

interface Tauri {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>
}

const tauri = (window as unknown as { __TAURI_INTERNALS__?: Tauri }).__TAURI_INTERNALS__
export const inTauri = !!tauri

async function call<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (tauri) {
    const { invoke } = await import('@tauri-apps/api/core')
    return invoke<T>(cmd, args)
  }
  return mock.invoke<T>(cmd, args)
}

export const api = {
  accounts: () => call<AccountView[]>('accounts'),
  provider: (email: string) => call<ProviderView>('provider', { email }),
  /** Looks up the settings on the network, which takes seconds. Returns
   *  `null` when nothing was found. */
  autoconfig: (email: string) => call<Found | null>('autoconfig', { email }),
  addAccount: (email: string, password: string, settings: ServerSettings | null) =>
    call<number>('add_account', { email, password, settings }),
  removeAccount: (account: number) => call<void>('remove_account', { account }),
  unifiedCounts: () => call<Counts>('unified_counts'),
  setPassword: (account: number, password: string) => call<void>('set_password', { account, password }),
  oauthClients: () => call<OAuthClients>('oauth_clients'),
  setOAuthClient: (auth: Auth, id: string, secret: string) => call<void>('set_oauth_client', { auth, id, secret }),
  /** Opens the provider's sign-in page in the browser and waits for it. */
  addOAuthAccount: (email: string, auth: Auth, settings: ServerSettings | null) =>
    call<number>('add_oauth_account', { email, auth, settings }),
  signInAgain: (account: number) => call<void>('sign_in_again', { account }),
  cancelSignIn: () => call<void>('cancel_sign_in'),
  mailboxes: (account: number) => call<MailboxView[]>('mailboxes', { account }),
  /** Lays out the message as a page in a separate window and prints it (the
   *  print dialog can also save as PDF). */
  printMessage: (message: number, preferText: boolean) =>
    call<null>('print_message', { message, preferText, tzOffset: -new Date().getTimezoneOffset() }),
  /** Marks all unread mail in a folder as read and returns the count. Undo
   *  reverts it. */
  markAllRead: (mailbox: number) => call<number>('mark_all_read', { mailbox }),
  /** Runs the filter rules. Returns the number of messages they acted on and
   *  the folders they could not find. */
  runFilters: (mailbox: number) => call<[number, string[]]>('run_filters', { mailbox }),
  /** Returns the new folder's id when one is created. */
  folder: (change: FolderChange) => call<number | null>('folder', { change }),
  list: (mailbox: number, offset: number, limit: number, sort?: Sort) =>
    call<ListRow[]>('list', { mailbox, offset, limit, sort }),
  listThreads: (mailbox: number, offset: number, limit: number, sort?: Sort) =>
    call<ListRow[]>('list_threads', { mailbox, offset, limit, sort }),
  /** `tzOffset`: minutes east of UTC. */
  search: (query: string, limit: number) =>
    call<SearchView>('search', { query, tzOffset: -new Date().getTimezoneOffset(), limit }),
  /** Asks the servers for mail whose body is not stored locally. `search`
   *  then shows what they found together with its own results. */
  searchServer: (query: string) =>
    call<ServerSearch>('search_server', { query, tzOffset: -new Date().getTimezoneOffset() }),
  /** `names` matches full pinyin and initials. A double pinyin scheme
   *  matches two keys per character. */
  pinyinMatch: (pattern: string, items: string[], mode: 'names' | DoublePinyin) =>
    call<boolean[]>('pinyin_match', { pattern, items, mode }),
  /** With `fetch` false, returns only what is stored locally, and a missing
   *  body means it is not downloaded yet. */
  message: (message: number, preferText: boolean, fetch = true) =>
    call<MessageView>('message', { message, preferText, fetch }),
  /** Decodes the message with `charset` from now on. `null` uses the charset
   *  the message declares. */
  setCharset: (message: number, charset: string | null) => call<void>('set_charset', { message, charset }),
  thread: (message: number, mailbox: number) => call<ListRow[]>('thread', { message, mailbox }),
  /** Unsubscribes from the message's mailing list in one click. Returns the
   *  status the list responded with. */
  unsubscribe: (message: number) => call<number>('unsubscribe', { message }),
  /** Sends a response to the invitation's organizer. It is sent like any
   *  mail, with the usual seconds to undo it. */
  answerInvite: (message: number, answer: InviteAnswer) =>
    call<{ draft: number; at: number | null; subject: string }>('answer_invite', { message, answer, tzOffset: tz() }),
  /** Opens the invitation in the system's calendar. */
  openInvite: (message: number) => call<void>('open_invite', { message }),
  /** Adds the invitation to the CalDAV calendar, or removes it. Returns what
   *  was done. */
  calendarInvite: (message: number, remove: boolean) => call<string>('calendar_invite', { message, remove }),
  /** Copies the message to the clipboard as text, raw source or a `yoji://`
   *  link. Returns the number of bytes copied. */
  copyMessage: (message: number, what: 'text' | 'source' | 'link') =>
    call<number>('copy_message', { message, what, tzOffset: tz() }),
  /** Returns the text on the system clipboard, or `null` when it holds
   *  none. */
  clipboardText: () => call<string | null>('clipboard_text'),
  setClipboardText: (text: string) => call<void>('set_clipboard_text', { text }),
  /** `quiet` marks an action taken by yoji, not the user. Undo skips it. */
  act: (action: Action, locations: number[], dest?: number, quiet = false) =>
    call<number | null>('act', { action, locations, dest: dest ?? null, quiet }),
  undo: () => call<Undone | null>('undo'),
  syncNow: () => call<void>('sync_now'),
  openLink: (href: string) => call<void>('open_link', { href }),
  keymap: () => call<Keymap>('keymap'),
  rules: () => call<RulesLoaded>('rules'),
  view: () => call<ViewLoaded>('view'),
  /** Writes one setting to view.toml. null removes it, restoring the
   *  default. */
  setView: (keys: string[], value: unknown) => call<ViewLoaded>('set_view', { keys, value }),
  setRules: (keys: string[], value: unknown) => call<RulesLoaded>('set_rules', { keys, value }),
  /** Opens the user's file, or a copy of the defaults. Returns the path. */
  openConfig: (name: ConfigFile, defaults: boolean) => call<string>('open_config', { name, defaults }),
  testCard: (message: number) => call<void>('test_card', { message }),
  startupOpen: () => call<string | null>('startup_open'),
  /** Returns the message a `yoji://mid/` link refers to, if it is stored
   *  locally. */
  findMessage: (msgid: string) => call<number | null>('find_message', { msgid }),
  /** Whether `mailto:` links open in yoji. */
  defaultMailApp: () => call<boolean>('default_mail_app'),
  /** Makes yoji the default mail app, as far as the system allows. Returns a
   *  message to show. */
  setDefaultMailApp: () => call<string>('set_default_mail_app'),

  /** `again` edits the message as a new one (作为新邮件编辑). */
  compose: (kind: DraftKind | 'again', message: number | null, account: number | null, mailto: string | null = null, selection: string | null = null) =>
    call<DraftView>('compose', { kind, message, account, mailto, selection, tzOffset: tz() }),
  /** Forwards the messages, each as a complete attachment. */
  forwardAttached: (messages: number[]) => call<DraftView>('forward_attached', { messages, tzOffset: tz() }),
  /** Redirects the message unchanged. Returns the number of recipients. */
  redirectMessage: (message: number, to: string) => call<number>('redirect_message', { message, to, tzOffset: tz() }),
  /** Sends the requested read receipt, or declines it. */
  answerReceipt: (message: number, sendIt: boolean) => call<null>('answer_receipt', { message, sendIt, tzOffset: tz() }),
  openDraft: (message: number) => call<DraftView>('open_draft', { message }),
  draft: (id: number) => call<DraftView>('draft', { id }),
  /** Reports that the composer closed the draft, for yoji-cli waiting on it. */
  composerClosed: (id: number) => call<void>('composer_closed', { id }),
  setDraftFrom: (id: number, account: number, identity: string | null, edit: DraftEdit) =>
    call<DraftView>('set_draft_from', { id, account, identity, edit }),
  saveDraft: (id: number, edit: DraftEdit, upload: boolean) =>
    call<number>('save_draft', { id, edit, upload, tzOffset: tz() }),
  discardDraft: (id: number) => call<void>('discard_draft', { id }),
  /** `at` schedules sending, in seconds since 1970. Returns when the message
   *  goes out: `null` for now, otherwise the end of the undo delay or the
   *  chosen time. */
  sendDraft: (id: number, edit: DraftEdit, at: number | null = null) =>
    call<{ at: number | null }>('send_draft', { id, edit, at, tzOffset: tz() }),
  unsend: (id: number) => call<DraftView>('unsend', { id }),
  sendTest: (account: number) => call<string>('send_test', { account, tzOffset: tz() }),
  outbox: () => call<OutboxRow[]>('outbox'),
  imageProxy: () => call<string | null>('image_proxy'),
  setImageProxy: (proxy: string) =>
    call<{ proxy: string | null; check: string; warn: boolean }>('set_image_proxy', { proxy }),
  fetchImages: (message: number, wanted: [number, string][], asked: boolean) =>
    call<void>('fetch_images', { message, wanted, asked }),
  /** `pattern`: an address, or `@domain`. */
  allowImages: (pattern: string, allow: boolean) => call<void>('allow_images', { pattern, allow }),
  imageSenders: () => call<string[]>('image_senders'),
  encryption: () => call<Encryption>('encryption'),
  setEncryption: (on: boolean) => call<Encryption>('set_encryption', { on }),
  cryptoKeys: () => call<KeyList>('crypto_keys'),
  importKeys: (paths: string[] | null = null, passphrase: string | null = null) =>
    call<ImportedKeys | null>('import_keys', { paths, passphrase }),
  generateKey: (account: number, addr: string | null = null) => call<CryptoKey>('generate_key', { account, addr }),
  exportKey: (fingerprint: string) => call<string | null>('export_key', { fingerprint }),
  deleteKey: (fingerprint: string) => call<boolean>('delete_key', { fingerprint }),
  cryptoReadiness: (from: string, to: string[], scheme: Scheme | null) =>
    call<Readiness>('crypto_readiness', { from, to, scheme }),
  attachFiles: (id: number) => call<DraftAttachment[]>('attach_files', { id }),
  attachPaths: (id: number, paths: string[]) => call<DraftAttachment[]>('attach_paths', { id, paths }),
  pickImages: () => call<InlineImages>('pick_images'),
  templates: () => call<{ list: Template[]; dir: string }>('templates'),
  saveTemplate: (template: Omit<Template, 'bcc'>) => call<void>('save_template', { template }),
  deleteTemplate: (name: string, plain: boolean) => call<void>('delete_template', { name, plain }),
  imagePaths: (paths: string[]) => call<InlineImages>('image_paths', { paths }),
  removeAttachment: (id: number, attachment: number) =>
    call<DraftAttachment[]>('remove_attachment', { id, attachment }),
  contacts: (query: string, limit: number) => call<Contact[]>('contacts', { query, limit }),
  addressBook: () => call<Person[]>('address_book'),
  contactFor: (addr: string) => call<Person | null>('contact_for', { addr }),
  saveContact: (person: Person) => call<Person>('save_contact', { person }),
  deleteContacts: (ids: number[]) => call<number>('delete_contacts', { ids }),
  /** Renames a group. With no new name, removes everyone from it. */
  changeGroup: (name: string, newName: string | null) => call<number>('change_group', { name, new: newName }),
  importContacts: () => call<Imported | null>('import_contacts'),
  /** Returns the count and the path, or null if the user cancelled. */
  exportContacts: (ids: number[] | null) => call<[number, string] | null>('export_contacts', { ids }),
  davServers: () => call<DavServer[]>('dav_servers'),
  davKnown: (account: number) => call<DavKnown>('dav_known', { account }),
  /** Discovers the address books or calendars at `url` and saves them.
   *  Without a password, the account's login is used. */
  addDav: (kind: 'card' | 'cal', account: number | null, url: string, username: string, password: string | null) =>
    call<DavServer>('add_dav', { kind, account, url, username, password }),
  removeDav: (id: number) => call<void>('remove_dav', { id }),
  mainBook: (book: number) => call<void>('main_book', { book }),
  /** Syncs every address book now. */
  syncDav: () => call<DavReport>('sync_dav'),
  updateStatus: () => call<UpdateStatus>('update_status'),
  checkUpdate: () => call<UpdateInfo | null>('check_update'),
  /** Returns where the old version is kept. */
  installUpdate: () => call<string>('install_update'),
  restartApp: () => call<void>('restart_app'),
  /** Sets the resolved language for the tray menu, the new-mail cards and
   *  folder names. */
  setLang: (lang: 'zh' | 'en') => call<void>('set_lang', { lang }),
  saveAttachment: (message: number, index: number) => call<string | null>('save_attachment', { message, index }),
  openAttachment: (message: number, index: number) => call<void>('open_attachment', { message, index }),
  /** Saves into a folder the user picks. Returns the count and the path, or
   *  null if cancelled. */
  saveAttachments: (message: number, indices: number[]) =>
    call<[number, string] | null>('save_attachments', { message, indices }),
  previewAttachment: (message: number, index: number) => call<Preview>('preview_attachment', { message, index }),
  /** Starts the system's drag of the attachment as a file. */
  dragAttachment: (message: number, index: number) => call<void>('drag_attachment', { message, index }),
  accountSettings: (account: number) => call<AccountSettings>('account_settings', { account }),
  setAccountSettings: (account: number, displayName: string, signature: string, plain: boolean, identities: string) =>
    call<void>('set_account_settings', { account, displayName, signature, plain, identities }),
  senders: () => call<Sender[]>('senders'),
  htmlToText: (html: string) => call<string>('html_to_text', { html }),
  uiNote: (lines: string[]) => call<void>('ui_note', { lines }),
  /** Whether the system starts yoji at login. */
  autostart: () => call<boolean>('autostart'),
  setAutostart: (on: boolean) => call<void>('set_autostart', { on }),
  quit: () => call<void>('quit'),
  /** Opens the message in a separate window. */
  openWindow: (location: number) => call<void>('open_window', { location }),
  /** Returns the row for a message window, with the message's current
   *  location, or null once the message is gone. */
  listRow: (location: number) => call<ListRow | null>('list_row', { location }),
  /** Closes this message window. */
  closeWindow: () => call<void>('close_window'),
  /** Opens an .eml file in a separate window, asking for the file if no
   *  `path` is given. Returns false if the user cancelled. */
  openEml: (path?: string) => call<boolean>('open_eml', { path: path ?? null }),
  /** Exports messages as .eml files. Returns the count and the path, or null
   *  if cancelled. */
  exportMessages: (locations: number[]) => call<[number, string] | null>('export_messages', { locations }),
  /** Exports a folder as mbox. Returns the count, the number that could not
   *  be fetched, and the path. */
  exportMailbox: (mailbox: number) => call<[number, number, string] | null>('export_mailbox', { mailbox }),
  /** Imports .eml or mbox files the user picks (or the opened `file`) into a
   *  folder. Returns the count, or null if cancelled. */
  importMessages: (mailbox: number, file: number | null = null) =>
    call<number | null>('import_messages', { mailbox, file }),
}

/** Minutes east of UTC. */
function tz(): number {
  return -new Date().getTimezoneOffset()
}

export async function listen<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  if (tauri) {
    const { listen } = await import('@tauri-apps/api/event')
    return listen<T>(event, (e) => handler(e.payload))
  }
  return mock.listen(event, handler as (p: unknown) => void)
}
