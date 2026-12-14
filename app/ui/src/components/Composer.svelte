<script lang="ts">
  // Message composer. The draft is saved as the user types, and a copy goes
  // to the drafts folder on close and every two minutes while writing. The
  // quoted original stays out of the editor and is shown below as it will be
  // sent, so its tables and styles survive. To trim it or reply paragraph by
  // paragraph, the user can move it into the body.
  import { onMount, untrack } from 'svelte'
  import type { Editor as TipTap } from '@tiptap/core'
  import {
    api,
    type Addr,
    type DraftAttachment,
    type DraftEdit,
    type DraftView,
    type Readiness,
    type Scheme,
    type Sender,
    type Template,
  } from '../lib/api'
  import { showSequence, keyToken } from '../lib/keys'
  import { diagNote } from '../lib/diag'
  import { t, tc, tr } from '../lib/i18n'
  import { errorText, mail } from '../lib/state.svelte'
  import Editor from './Editor.svelte'
  import FormatBar from './FormatBar.svelte'
  import { insertImages, isImagePath, overEditor } from '../lib/editor'
  import { mentionsAttachment, ownText } from '../lib/attachments'
  import Icon from './Icon.svelte'
  import RecipientField, { type Field } from './RecipientField.svelte'
  import { vimTextarea } from '../lib/vim/textarea'
  import type { VimControl, VimHost } from '../lib/vim/control'
  import type { Notice, Status } from '../lib/vim/engine'

  let { view }: { view: DraftView } = $props()
  const d = untrack(() => view.draft)

  let to = $state(d.to)
  let cc = $state(d.cc)
  let bcc = $state(d.bcc)
  /** Addresses that the original message asked replies to go to instead of
   *  its sender, as long as they are still among the recipients. */
  const elsewhere = $derived.by(() => {
    const note = untrack(() => view.reply_note)
    if (!note) return []
    const now = [...to, ...cc].map((a) => a.addr.trim().toLowerCase())
    return note.to.filter((a) => now.includes(a.trim().toLowerCase()))
  })
  let subject = $state(d.subject)
  let body = $state(d.body)
  let plain = $state(d.plain)
  let includeQuote = $state(d.include_quote)
  const hasQuote = !!(d.quote_html || d.quote_text)
  /** Whether the quote was moved into the body while this composer was
   *  open. */
  let quoteMoved = $state(false)
  let receipt = $state(d.receipt)
  let priority = $state(d.priority)
  /** The scheme used to sign and/or encrypt: OpenPGP or S/MIME. */
  let crypto = $state<Scheme | null>(d.crypto)
  let sign = $state(d.sign)
  let encrypt = $state(d.encrypt)
  /** What signing and encryption can do now for the sending address and
   *  the recipients. */
  let readiness = $state<Readiness | null>(null)
  /** The bare sending address, without a name. */
  let sendingAddr = $state(untrack(() => view.from_addr))
  let attachments = $state<DraftAttachment[]>(d.attachments)
  let showCc = $state(d.cc.length + d.bcc.length > 0)
  /** The sender. Another account can be picked while writing. */
  let from = $state(untrack(() => view.from))
  let unnamed = $state(untrack(() => !!view.unnamed))
  let accountId = $state(d.account_id)
  let fromAddr = $state(d.from_addr)
  /** The initial body, with the sending account's signature. While the body
   *  still equals it, nothing has been written. */
  let startBody = d.body
  let status = $state<'saved' | 'dirty' | 'saving' | 'error'>('saved')
  let linking = $state<string | null>(null)
  /** Incremented to recreate the editor after switching from plain text. */
  let editorKey = $state(0)

  let editor = $state.raw<TipTap | null>(null)
  /** Whether the quote can be moved into the body. It cannot once moved,
   *  unless it was put back below. */
  const movable = $derived(hasQuote && !(quoteMoved && !includeQuote))
  /** Incremented when the editor's selection moves, for the format bar. */
  let tick = $state(0)
  const fields: (Field | undefined)[] = []
  let textarea: HTMLTextAreaElement | undefined = $state()
  let subjectInput: HTMLInputElement | undefined = $state()
  let linkInput: HTMLInputElement | undefined = $state()
  let saveTimer: ReturnType<typeof setTimeout> | null = null
  /** Whether the body is edited with Vim keys. */
  const vimOn = $derived(mail.viewConfig.compose.vim)
  let vim: VimControl | null = null
  let vimStatus = $state<Status | null>(null)
  let sinceUpload = false
  let sending = false
  let closed = false
  let discardArmed = false
  let emptySubjectArmed = false
  let noAttachmentArmed = false

  const KIND: Record<string, string> = { new: t('写信'), reply: t('回复'), reply_all: t('回复全部'), forward: t('转发') }

  function edit(): DraftEdit {
    return { to, cc, bcc, subject, body, plain, include_quote: includeQuote, receipt, priority, crypto, sign, encrypt }
  }

  /** Checks what signing and encryption can do, for the chosen scheme or
   *  the one the sending address has a key for. */
  async function checkCrypto(scheme: Scheme | null = crypto): Promise<Readiness | null> {
    const recipients = [...to, ...cc, ...bcc].map((a) => a.addr)
    try {
      const r = await api.cryptoReadiness(sendingAddr, recipients, scheme)
      readiness = r
      return r
    } catch (e) {
      mail.toast(errorText(e), true)
      return null
    }
  }

  // When the recipients or the address change, the missing keys may too.
  $effect(() => {
    void [to.length, cc.length, bcc.length, sendingAddr, crypto]
    if (untrack(() => sign || encrypt)) untrack(() => void checkCrypto())
  })

  const SCHEME: Record<Scheme, string> = { pgp: 'OpenPGP', smime: 'S/MIME' }

  /** Turns signing or encryption on or off. Turning it on requires the
   *  sending address's own key, in the chosen or detected scheme. */
  async function toggleSeal(what: 'sign' | 'encrypt') {
    const on = what === 'sign' ? !sign : !encrypt
    if (on) {
      const r = await checkCrypto()
      if (!r?.scheme || !r.can_sign) {
        const scheme = r?.scheme ? SCHEME[r.scheme] + ' ' : ''
        const none =
          what === 'sign'
            ? t`还没有 ${sendingAddr} 自己的${scheme}密钥，签不了名：F1 → 加密密钥… 导入或生成一把`
            : t`还没有 ${sendingAddr} 自己的${scheme}密钥，加不了密：F1 → 加密密钥… 导入或生成一把`
        mail.toast(none + (r?.smime ? t('（S/MIME 证书放进系统钥匙串）') : ''), true)
        return
      }
      crypto = r.scheme
    }
    if (what === 'sign') sign = on
    else encrypt = on
    changed()
    const scheme = crypto ? SCHEME[crypto] : ''
    if (what === 'sign') mail.toast(on ? t`用 ${scheme} 签名：收件人能验证是你发的、没被改过` : t('不签名'))
    else mail.toast(on ? t`用 ${scheme} 加密：只有收件人和你能读；主题不加密，加密的信也不往服务器草稿箱存` : t('不加密'))
  }

  /** Switches between OpenPGP and S/MIME while signing or encrypting. */
  async function switchScheme() {
    const next: Scheme = crypto === 'smime' ? 'pgp' : 'smime'
    const r = await checkCrypto(next)
    if (!r?.can_sign) {
      mail.toast(t`没有 ${sendingAddr} 的 ${SCHEME[next]} 密钥，还用 ${crypto ? SCHEME[crypto] : ''}`, true)
      void checkCrypto()
      return
    }
    crypto = next
    changed()
  }

  /** While encrypting, the recipients whose keys are missing. */
  const missingKeys = $derived(encrypt && readiness ? readiness.missing : [])

  function changed() {
    status = 'dirty'
    sinceUpload = true
    if (saveTimer) clearTimeout(saveTimer)
    saveTimer = setTimeout(() => save(false), 1200)
  }

  async function save(upload: boolean) {
    if (saveTimer) clearTimeout(saveTimer)
    status = 'saving'
    try {
      await api.saveDraft(d.id, edit(), upload)
      status = 'saved'
      if (upload) sinceUpload = false
    } catch (e) {
      status = 'error'
      mail.toast(t`草稿没存上：${errorText(e)}`, true)
    }
  }

  // Upload a copy to the server every two minutes while writing, so a crash
  // or a switch to a second computer loses little.
  $effect(() => {
    const t = setInterval(() => {
      if (sinceUpload && !closed) save(true)
    }, 120_000)
    return () => clearInterval(t)
  })

  function commitAll(): string | null {
    for (const f of fields) {
      const e = f?.commit()
      if (e) return e
    }
    return null
  }

  /** Whether nothing was written at all (the signature alone does not
   *  count), so the draft is not worth keeping. */
  function empty(): boolean {
    const text = plain ? body : body.replace(/<[^>]*>/g, '')
    const untouched = body === startBody || !text.trim()
    return d.kind === 'new' && !d.server_copy && !to.length && !cc.length && !bcc.length && !subject.trim() && untouched && !attachments.length
  }

  /** Whether the message can be sent. It needs recipients, and a subject or
   *  a second press. */
  function ready(): boolean {
    const err = commitAll()
    if (err) {
      mail.toast(err, true)
      return false
    }
    if (!to.length && !cc.length && !bcc.length) {
      mail.toast(t('还没有收件人'), true)
      fields[0]?.focus()
      return false
    }
    if (!subject.trim() && !emptySubjectArmed) {
      emptySubjectArmed = true
      mail.toast(t('还没有主题；真要这样发，再按一次'))
      setTimeout(() => (emptySubjectArmed = false), 4000)
      return false
    }
    // The message mentions an attachment but has none. A reply's subject is
    // the original message's unless the user changed it.
    const ownSubject = d.kind === 'new' || subject.trim() !== d.subject.trim() ? subject : null
    if (!attachments.length && !noAttachmentArmed && mentionsAttachment(ownSubject, ownText(body, plain))) {
      noAttachmentArmed = true
      const keys = hint('compose.attach')
      mail.toast(
        keys
          ? t`信里提到了附件，可还没有附件（${keys} 添加）；不用附件的话，再按一次发送`
          : t('信里提到了附件，可还没有附件；不用附件的话，再按一次发送'),
        false,
        false,
        6000,
      )
      setTimeout(() => (noAttachmentArmed = false), 6000)
      return false
    }
    return true
  }

  /** Sends the message now (after the undo window) or at `when`. */
  async function send(when?: Date) {
    if (sending || (!when && !ready())) return
    sending = true
    if (saveTimer) clearTimeout(saveTimer)
    try {
      const at = when ? Math.floor(when.getTime() / 1000) : null
      const r = await api.sendDraft(d.id, edit(), at)
      closed = true
      mail.closeComposer()
      mail.onSending(d.id, subject, r.at, !!when)
    } catch (e) {
      sending = false
      mail.toast(errorText(e), true)
    }
  }

  function sendLater() {
    if (sending || !ready()) return
    mail.chooseSendTime((when) => send(when))
  }

  /** Saves the draft and closes. If the draft cannot be saved, the composer
   *  stays open, so that nothing typed since the last save is lost. */
  async function close(): Promise<boolean> {
    diagNote(`写信窗口关闭：开始（已关=${closed}）`)
    if (closed) return true
    closed = true
    if (saveTimer) clearTimeout(saveTimer)
    commitAll()
    if (empty()) {
      await api.discardDraft(d.id).catch(() => {})
      mail.closeComposer()
      return true
    }
    await save(true)
    diagNote(`写信窗口关闭：保存完（${status}）`)
    if (status === 'error') {
      closed = false
      return false
    }
    mail.closeComposer()
    mail.toast(t('已存为草稿（草稿箱里，回车接着写）'))
    return true
  }

  /** Saves the draft now, also to the server, and says so. */
  function saveNow() {
    return save(true).then(() => status === 'saved' && mail.toast(t('草稿已存（也会存到服务器的草稿箱）')))
  }

  function noticeText(n: Notice): string {
    if (n.kind === 'no-undo') return t('没有可以撤销的了')
    if (n.kind === 'no-redo') return t('没有可以重做的了')
    return t`不认识的命令 :${n.command}（能用的有 :w :x :q :q!）`
  }

  const vimHost: VimHost = {
    attach: (c) => {
      vim = c
      vimStatus = c.status()
    },
    detach: (c) => {
      if (vim === c) vim = null
    },
    onchange: (s) => (vimStatus = s),
    ex: (c) => {
      if (c === 'w') void saveNow()
      else if (c === 'q!') void discard()
      else void close()
    },
    clipboard: {
      write: (text) => void api.setClipboardText(text).catch((e) => mail.toast(errorText(e), true)),
      read: () => api.clipboardText().catch(() => null),
    },
    message: (n) => mail.toast(noticeText(n)),
  }

  const VIM_MODE = { normal: 'NORMAL', insert: 'INSERT', visual: 'VISUAL', vline: 'V-LINE' }

  async function discard() {
    if (!discardArmed) {
      discardArmed = true
      mail.toast(t('再按一次丢弃这封草稿'))
      setTimeout(() => (discardArmed = false), 3000)
      return
    }
    closed = true
    if (saveTimer) clearTimeout(saveTimer)
    try {
      await api.discardDraft(d.id)
      mail.toast(t('草稿已丢弃'))
    } catch (e) {
      mail.toast(errorText(e), true)
    }
    mail.closeComposer()
  }

  async function attach() {
    try {
      attachments = await api.attachFiles(d.id)
      sinceUpload = true
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  async function attachPaths(paths: string[]) {
    try {
      attachments = await api.attachPaths(d.id, paths)
      sinceUpload = true
      mail.toast(t`已添加 ${paths.length} 个附件`)
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  /** Inserts images dropped on the text where they were dropped. Other
   *  files, and images dropped elsewhere, are attached. */
  async function dropped(paths: string[], x: number, y: number) {
    const images = paths.filter(isImagePath)
    if (plain || !editor || !images.length || !overEditor(editor, x, y)) {
      attachPaths(paths)
      return
    }
    const rest = paths.filter((p) => !isImagePath(p))
    try {
      const got = await api.imagePaths(images)
      if (got.urls.length) await insertImages(editor, got.urls, { x, y })
      rest.push(...got.too_big)
      if (got.too_big.length) mail.toast(t`${got.too_big.length} 张图片超过 8 MB，作为附件添加`)
    } catch (e) {
      mail.toast(errorText(e), true)
    }
    if (rest.length) attachPaths(rest)
  }

  async function pickImages() {
    if (plain || !editor) return
    try {
      const got = await api.pickImages()
      if (got.urls.length) await insertImages(editor, got.urls)
      if (got.too_big.length) {
        mail.toast(t`${got.too_big.length} 张图片超过 8 MB，作为附件添加`)
        attachPaths(got.too_big)
      }
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  /** Replaces {日期}, {date} and {星期} in a template with today's values. */
  function fill(text: string): string {
    const n = new Date()
    const pad = (x: number) => String(x).padStart(2, '0')
    return text
      .replaceAll('{日期}', `${n.getMonth() + 1}月${n.getDate()}日`)
      .replaceAll('{date}', `${n.getFullYear()}-${pad(n.getMonth() + 1)}-${pad(n.getDate())}`)
      .replaceAll('{星期}', `周${'日一二三四五六'[n.getDay()]}`)
  }

  function merge(have: Addr[], more: Addr[]): Addr[] {
    const seen = new Set(have.map((a) => a.addr.toLowerCase()))
    return [...have, ...more.filter((a) => !seen.has(a.addr.toLowerCase()))]
  }

  /** Inserts the template's text at the cursor, uses its subject if there
   *  is none yet, and adds its recipients. */
  async function useTemplate(tpl: Template) {
    commitAll()
    if (!subject.trim() && tpl.subject) subject = fill(tpl.subject)
    to = merge(to, tpl.to)
    cc = merge(cc, tpl.cc)
    bcc = merge(bcc, tpl.bcc)
    if (cc.length || bcc.length) showCc = true
    const text = fill(tpl.body)
    if (plain) {
      const piece = tpl.plain ? text : await api.htmlToText(text).catch(() => text.replace(/<[^>]*>/g, ''))
      const el = textarea
      const [a, b] = el ? [el.selectionStart, el.selectionEnd] : [0, 0]
      body = body.slice(0, a) + piece + body.slice(b)
      setTimeout(() => {
        el?.focus()
        el?.setSelectionRange(a + piece.length, a + piece.length)
      }, 0)
    } else if (editor) {
      const html = tpl.plain ? text.split('\n').map((l) => `<p>${escape(l)}</p>`).join('') : text
      editor.chain().focus().insertContent(html).run()
    }
    changed()
    mail.toast(t`用了模板「${tpl.name}」`)
  }

  async function chooseTemplate() {
    let got: { list: Template[]; dir: string }
    try {
      got = await api.templates()
    } catch (e) {
      mail.toast(errorText(e), true)
      return
    }
    if (!got.list.length) {
      mail.toast(t`还没有模板：写好一封后 F1 →「存为模板」，或者在 ${got.dir} 里放 .html / .txt 文件`)
      return
    }
    mail.chooseTemplate(got.list, (tpl) => useTemplate(tpl), async (tpl) => {
      try {
        await api.deleteTemplate(tpl.name, tpl.plain)
        mail.toast(t`模板「${tpl.name}」已删除`)
      } catch (e) {
        mail.toast(errorText(e), true)
      }
    })
  }

  async function saveTemplate() {
    commitAll()
    const got = await api.templates().catch(() => ({ list: [] as Template[], dir: '' }))
    mail.nameTemplate(got.list, async (name) => {
      try {
        // A reply's recipients belong to the reply, not to the template.
        const mine = d.kind === 'new'
        await api.saveTemplate({ name, subject, to: mine ? to : [], cc: mine ? cc : [], body, plain })
        mail.toast(t`已存为模板「${name}」（${got.dir || t('配置目录的 templates')}）`)
      } catch (e) {
        mail.toast(errorText(e), true)
      }
    })
  }

  async function removeAttachment(a: DraftAttachment) {
    try {
      attachments = await api.removeAttachment(d.id, a.id)
      sinceUpload = true
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  function escape(s: string): string {
    return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  }

  async function togglePlain() {
    if (plain) {
      body = body
        .split('\n')
        .map((line) => `<p>${escape(line)}</p>`)
        .join('')
      plain = false
      editorKey++
    } else {
      // Keep the empty lines at the top, where the reply goes.
      const room = /^(<p><\/p>)*/.exec(body)?.[0].length ?? 0
      const text = await api.htmlToText(body).catch(() => editor?.getText({ blockSeparator: '\n\n' }) ?? '')
      body = '\n'.repeat(room / '<p></p>'.length) + text
      plain = true
      editor = null
    }
    changed()
    mail.toast(plain ? t('改为纯文本') : t('改为富文本'))
  }

  function toggleQuote() {
    if (!hasQuote) return
    includeQuote = !includeQuote
    changed()
    mail.toast(includeQuote ? t('发送时附上原文') : t('发送时不附原文'))
  }

  /** Moves the quote to the end of the body, where it would have been sent.
   *  There it can be trimmed and answered paragraph by paragraph, and the
   *  copy below is no longer sent. Its remote images stay out, because the
   *  app's own pages do not load them. Mod+Z and putting the copy below
   *  back undo it. */
  function editQuote() {
    if (!movable) return
    if (plain) {
      const quote = d.quote_text ?? ''
      body = `${body.trimEnd()}\n\n${quote}`
      const at = body.length - quote.length
      setTimeout(() => {
        textarea?.focus()
        textarea?.setSelectionRange(at, at)
      }, 0)
    } else {
      if (!editor) return
      const html = view.quote_preview ?? `<p>${escape(d.quote_text ?? '').replace(/\n/g, '<br>')}</p>`
      const end = editor.state.doc.content.size
      editor.chain().insertContentAt(end, html).setTextSelection(end + 1).scrollIntoView().focus().run()
      body = editor.getHTML()
    }
    includeQuote = false
    quoteMoved = true
    changed()
    mail.toast(t('原文放进了正文：删掉不要的，在段落之间写回复'))
  }

  /** Changes the sending address. With two addresses it switches to the
   *  other one, with more the user picks one. When the account changes, the
   *  signature changes with it and the copy in the old account's drafts
   *  folder is removed. */
  async function switchFrom() {
    const all = await api.senders().catch(() => [] as Sender[])
    const here = all.findIndex((s) => s.account === accountId && s.identity === fromAddr)
    if (all.length < 2) {
      mail.toast(t('只有这一个发件地址；别名在 F1 → 账号设置里加'))
    } else if (all.length === 2) {
      useFrom(all[here === 0 ? 1 : 0])
    } else {
      mail.choice = {
        title: t('从哪个地址发？'),
        hint: t('回车换'),
        items: all.map((s, i) => ({ label: s.label, detail: i === here ? t('现在用的') : undefined })),
        pick: (i) => {
          mail.overlay = null
          if (all[i] && i !== here) useFrom(all[i])
        },
      }
      mail.overlay = 'choose'
    }
  }

  async function useFrom(next: Sender) {
    commitAll()
    if (saveTimer) clearTimeout(saveTimer)
    try {
      const v = await api.setDraftFrom(d.id, next.account, next.identity, edit())
      accountId = v.draft.account_id
      fromAddr = v.draft.from_addr
      from = v.from
      unnamed = !!v.unnamed
      sendingAddr = v.from_addr
      if (v.draft.body !== body) {
        if (body === startBody) startBody = v.draft.body
        body = v.draft.body
        if (!plain) editorKey++
      }
      status = 'saved'
      sinceUpload = true
      mail.toast(t`改从 ${next.label} 发出`)
    } catch (e) {
      mail.toast(errorText(e), true)
    }
  }

  function toggleReceipt() {
    receipt = !receipt
    changed()
    mail.toast(receipt ? t('要已读回执：对方打开时，他的邮件客户端会问要不要告诉你（很多人会拒绝，网页邮箱多半不支持）') : t('不要已读回执'))
  }

  function togglePriority() {
    priority = !priority
    changed()
    mail.toast(priority ? t('标为重要：对方的邮件客户端会显示一个重要标记') : t('不标重要'))
  }

  function toggleCc() {
    showCc = !showCc
    if (showCc) setTimeout(() => fields[1]?.focus(), 0)
  }

  function link() {
    if (plain || !editor) return
    linking = (editor.getAttributes('link').href as string | undefined) ?? 'https://'
    setTimeout(() => linkInput?.select(), 0)
  }

  function setLink() {
    const href = (linking ?? '').trim()
    const chain = editor?.chain().focus().extendMarkRange('link')
    if (!href || href === 'https://') chain?.unsetLink().run()
    else chain?.setLink({ href }).run()
    linking = null
  }

  function cancelLink() {
    linking = null
    editor?.commands.focus()
  }

  function applyLink(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Enter') setLink()
    else if (e.key === 'Escape') {
      cancelLink()
      // Escape here closes the link bar, not the composer.
      e.stopPropagation()
    } else return
    e.preventDefault()
  }

  /** Opens a menu of the actions that have no button of their own.
   *  Discarding from here asks for confirmation once, while the key binding
   *  asks for a second press instead. */
  function more(e: MouseEvent) {
    mail.openMenu(e.currentTarget as Element, [
      { label: t('存草稿'), keys: hint('compose.save'), run: () => mail.run('compose.save') },
      { label: t('存为模板…'), run: saveTemplate },
      { label: showCc ? t('收起抄送和密送') : t('抄送和密送'), keys: hint('compose.toggle_cc'), run: toggleCc },
      movable && { label: t('在正文里改原文'), keys: hint('compose.edit_quote'), run: editQuote },
      hasQuote && { label: includeQuote ? t('这次不附原文') : t('附上原文'), keys: hint('compose.toggle_quote'), run: toggleQuote },
      null,
      {
        label: t('丢弃这封草稿…'),
        danger: true,
        keys: hint('compose.discard'),
        run: () => {
          mail.choice = {
            title: t('丢弃这封草稿？'),
            hint: t('丢弃后找不回来'),
            items: [{ label: t('丢弃'), warn: true }, { label: t('接着写') }],
            pick: (i) => {
              mail.overlay = null
              if (i !== 0) return
              discardArmed = true
              discard()
            },
          }
          mail.overlay = 'choose'
        },
      },
    ])
  }

  /** Runs Mod/Alt keys bound in compose mode before the editor sees them,
   *  since ProseMirror takes Mod+Enter for a line break. Escape in the
   *  editor is handled here too, because ProseMirror marks it handled to
   *  stop the browser's own Escape, and a handled key is not a command.
   *  Elsewhere Escape is left to the field, so the suggestions and the link
   *  bar close on it first. An Escape the input method uses to cancel
   *  composition arrives as "Process" and has no token. */
  function onKeyCapture(e: KeyboardEvent) {
    if (vim?.owns(e.target) && vim.key(e)) {
      e.preventDefault()
      e.stopPropagation()
      return
    }
    const token = keyToken(e)
    if (!token) return
    const inEditor = !!(e.target as HTMLElement | null)?.closest?.('.ProseMirror')
    if (!/^(Mod|Ctrl|Alt)\+/.test(token) && !(token === 'Escape' && inEditor)) return
    const command = mail.keys.single(token, 'compose')
    if (!command) return
    e.preventDefault()
    e.stopPropagation()
    mail.run(command)
  }

  function hint(command: string): string {
    const keys = mail.keys.keysFor(command, 'compose')
    return keys.length ? showSequence(keys[0]) : ''
  }

  function size(n: number): string {
    if (n < 1024) return `${n} B`
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`
    return `${(n / 1024 / 1024).toFixed(1)} MB`
  }

  const QUOTE_CSS = `
    html { color-scheme: light; }
    body { margin: 0; padding: 10px 14px; font: 13px/1.55 'Segoe UI', 'Microsoft YaHei UI', 'PingFang SC', system-ui, sans-serif;
      color: #1c1b1a; background: #fff; overflow-wrap: break-word; }
    img { max-width: 100%; height: auto; } table { max-width: 100%; } a { color: #2f6fe4; }`

  const quoteDoc = $derived(
    view.quote_preview
      ? `<!doctype html><html><head><meta charset="utf-8">` +
          `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:">` +
          `<style>${QUOTE_CSS}</style></head><body>${view.quote_preview}</body></html>`
      : '',
  )

  const statusText = $derived(
    { saved: t('已保存'), dirty: '…', saving: t('保存中…'), error: t('没存上') }[status],
  )

  /** Heading above the quote: what it is, and whether it is sent with the
   *  message. */
  const quoteHead = $derived.by(() => {
    const forward = d.kind === 'forward'
    if (quoteMoved && !includeQuote) return forward ? t('转发的原文已放进正文，这里的不再附上') : t('原文已放进正文，这里的不再附上')
    if (includeQuote) return forward ? t('转发的原文，发送时附在后面') : t('原文，发送时附在后面')
    return forward ? t('转发的原文，这次不附') : t('原文，这次不附')
  })

  /** Placeholder for the bold part of a note, where the text is split to
   *  insert it. */
  const MARK = '\u0000'

  onMount(() => {
    mail.composer = {
      send: () => send(),
      sendLater,
      chooseTemplate,
      saveTemplate,
      close,
      save: saveNow,
      attach,
      attachPaths,
      dropped,
      togglePlain,
      toggleQuote,
      editQuote,
      toggleCc,
      toggleReceipt,
      togglePriority,
      toggleSign: () => void toggleSeal('sign'),
      toggleEncrypt: () => void toggleSeal('encrypt'),
      switchFrom,
      link,
      discard,
    }
    // Start a new message or a forward at the recipients, a reply at the
    // text.
    setTimeout(() => {
      if (d.kind === 'forward' || (d.kind === 'new' && !to.length)) fields[0]?.focus()
      else if (!subject.trim()) subjectInput?.focus()
      else if (plain) textarea?.focus()
      else editor?.commands.focus('start')
    }, 0)
    return () => {
      mail.composer = null
    }
  })
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<section class="composer" data-writing onkeydowncapture={onKeyCapture}>
  <header>
    <span class="kind">{KIND[d.kind] ?? t('写信')}</span>
    <button class="from switch" title={t`换发件地址（${hint('compose.from')}）`} onclick={switchFrom}>
      {from}{#if unnamed}{t('（还没设发件人名字：F1 → 账号设置）')}{/if} <kbd>{hint('compose.from')}</kbd>
    </button>
    <span class="flags">
      <button class="flag" aria-pressed={priority} title={t('标为重要（X-Priority）')} onclick={togglePriority}>{t('重要')}</button>
      <button class="flag" aria-pressed={receipt} title={t('请对方回执：打开时他的客户端会问要不要告诉你')} onclick={toggleReceipt}>{t('要回执')}</button>
      <button class="flag" aria-pressed={sign} title={t`签名：收件人能验证是你发的、没被改过（${hint('compose.sign')}）`} onclick={() => toggleSeal('sign')}>{tc('compose', '签名')}</button>
      <button class="flag" aria-pressed={encrypt} title={t`加密：只有收件人和你能读（${hint('compose.encrypt')}）`} onclick={() => toggleSeal('encrypt')}>{t('加密')}</button>
      {#if (sign || encrypt) && crypto}
        <button class="flag scheme" title={t('换 OpenPGP / S/MIME')} onclick={switchScheme}>{SCHEME[crypto]}</button>
      {/if}
    </span>
    <span class="status" class:bad={status === 'error'}>{statusText}</span>
    <button class="icon" title={t`关闭并存为草稿（${hint('compose.close')}）`} onclick={close}><Icon name="x" /></button>
  </header>
  {#if d.state === 'failed' && d.error}
    <div class="failed" class:unsure={d.unsure}>{t`上次没发出去：${tr(d.error)}`}</div>
  {/if}
  {#if missingKeys.length}
    {@const [before, after] = (
      crypto
        ? t`没有 ${MARK} 的 ${SCHEME[crypto]} 公钥，加密的信发不出去：请对方先发一封签了名的信来，或在 F1 → 加密密钥… 里导入`
        : t`没有 ${MARK} 的公钥，加密的信发不出去：请对方先发一封签了名的信来，或在 F1 → 加密密钥… 里导入`
    ).split(MARK)}
    <div class="elsewhere" role="note">
      {before}<b>{missingKeys.join(t('、'))}</b>{after}
    </div>
  {/if}
  {#if elsewhere.length}
    {@const [before, after] = t`原信要求回复到 ${MARK}，不是发件人 ${view.reply_note?.sender ?? ''} 那边的地址：确认这是你要回的人`.split(MARK)}
    <div class="elsewhere" role="note">
      {before}<b>{elsewhere.join(t('、'))}</b>{after}
    </div>
  {/if}
  <RecipientField label={t('收件人')} bind:addrs={to} onchange={changed} onready={(f) => (fields[0] = f)} />
  {#if showCc}
    <RecipientField label={t('抄送')} bind:addrs={cc} onchange={changed} onready={(f) => (fields[1] = f)} />
    <RecipientField label={t('密送')} bind:addrs={bcc} onchange={changed} onready={(f) => (fields[2] = f)} />
  {/if}
  <div class="subject">
    <span class="label">{t('主题')}</span>
    <input bind:this={subjectInput} bind:value={subject} oninput={changed} spellcheck="false" aria-label={t('主题')} />
    {#if !showCc}
      <button class="link" onclick={toggleCc} title={hint('compose.toggle_cc')}>{t('抄送 / 密送')}</button>
    {/if}
  </div>
  {#if linking !== null}
    <div class="linkbar">
      <span>{t('链接')}</span>
      <input bind:this={linkInput} bind:value={linking} onkeydown={applyLink} spellcheck="false" />
      <small>{t('留空去掉链接')}</small>
      <button onclick={setLink}>{t('确定')} <kbd>Enter</kbd></button>
      <button onclick={cancelLink}>{t('取消')} <kbd>Esc</kbd></button>
    </div>
  {/if}
  {#if !plain}
    <FormatBar {editor} {tick} onlink={link} onimage={pickImages} />
  {/if}
  <div class="body">
    {#if plain}
      <textarea
        bind:this={textarea}
        bind:value={body}
        oninput={changed}
        use:vimTextarea={vimOn ? vimHost : null}
        spellcheck="false"
        aria-label={t('正文')}
      ></textarea>
    {:else}
      {#key `${editorKey}/${vimOn}`}
        <Editor
          vim={vimOn ? vimHost : null}
          content={body}
          placeholder={t('写点什么…')}
          onchange={(html) => {
            body = html
            changed()
          }}
          onready={(e) => (editor = e)}
          onstate={() => tick++}
        />
      {/key}
    {/if}
    {#if hasQuote}
      <div class="quote" class:off={!includeQuote}>
        <div class="quote-head">
          <span>
            {quoteHead}
          </span>
          {#if movable}
            <button
              class="link"
              onclick={editQuote}
              title={hint('compose.edit_quote') ? t`删减、逐段回复（${hint('compose.edit_quote')}）` : t('删减、逐段回复')}
            >
              {t('在正文里改')}
            </button>
          {/if}
          <button class="link" onclick={toggleQuote} title={hint('compose.toggle_quote')}>
            {includeQuote ? t('不附原文') : t('附上原文')}
          </button>
        </div>
        {#if includeQuote}
          {#if plain || !quoteDoc}
            <pre>{d.quote_text}</pre>
          {:else}
            <iframe sandbox="" srcdoc={quoteDoc} title={t('原文')} tabindex="-1"></iframe>
          {/if}
        {/if}
      </div>
    {/if}
  </div>
  {#if attachments.length}
    <div class="attachments">
      {#each attachments as a (a.id)}
        <span class="attachment" title={a.content_type}>
          <Icon name="clip" size={13} />
          {a.name}
          <small>{size(a.size)}</small>
          <button aria-label={t('去掉附件')} onclick={() => removeAttachment(a)}>×</button>
        </span>
      {/each}
    </div>
  {/if}
  <footer>
    <button class="primary" onclick={() => send()}>{t('发送')} <kbd>{hint('compose.send')}</kbd></button>
    <button onclick={sendLater}><Icon name="clock" size={14} /> {t('定时')} <kbd>{hint('compose.send_later')}</kbd></button>
    <button onclick={attach}><Icon name="clip" size={14} /> {tc('compose', '附件')} <kbd>{hint('compose.attach')}</kbd></button>
    <button onclick={togglePlain}>{plain ? t('富文本') : t('纯文本')} <kbd>{hint('compose.toggle_plain')}</kbd></button>
    <button onclick={chooseTemplate} title={t`用模板（${hint('compose.template')}）；F1 →「存为模板」把这封存下来`}><Icon name="template" size={14} /> {t('模板')}</button>
    {#if vimOn && vimStatus}
      <span class="vim" class:cmdline={vimStatus.cmdline != null}>
        {vimStatus.cmdline != null ? `:${vimStatus.cmdline}` : `${VIM_MODE[vimStatus.mode]}${vimStatus.keys ? ` ${vimStatus.keys}` : ''}`}
      </span>
    {/if}
    <span class="hints">
      {#if vimOn}
        <kbd>:x</kbd> {t('存草稿并关闭')} · {t('也可以把文件拖进窗口')}
      {:else}
        <kbd>{hint('compose.close')}</kbd> {t('存草稿并关闭')} · {t('也可以把文件拖进窗口')}
      {/if}
    </span>
    <button class="icon" aria-label={t('更多')} aria-haspopup="menu" title={t('更多：存草稿、存为模板、丢弃…')} onclick={more}><Icon name="more" /></button>
  </footer>
</section>

<style>
  .composer {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--bg);
    container-type: inline-size;
  }
  /* When narrow, the buttons keep their labels and drop their key hints. */
  @container (max-width: 700px) {
    footer kbd,
    .hints {
      display: none;
    }
    footer .icon {
      margin-left: auto;
    }
  }
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px 8px 18px;
    border-bottom: 1px solid var(--line);
  }
  .kind {
    font-weight: 600;
  }
  .elsewhere {
    padding: 6px 18px;
    background: color-mix(in srgb, var(--danger) 8%, transparent);
    border-left: 3px solid var(--danger);
    font-size: 13px;
    border-bottom: 1px solid var(--line);
  }
  .elsewhere b {
    font-weight: 600;
  }
  .failed {
    padding: 6px 18px;
    background: color-mix(in srgb, var(--danger) 12%, transparent);
    color: var(--danger);
    font-size: 13px;
    border-bottom: 1px solid var(--line);
  }
  .from {
    color: var(--fg-dim);
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .from.switch {
    font: inherit;
    font-size: 13px;
    background: none;
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 1px 8px;
    cursor: pointer;
  }
  .from.switch:hover {
    color: var(--fg);
  }
  .flags {
    display: inline-flex;
    gap: 4px;
    flex: none;
  }
  button.flag {
    font-size: 12px;
    padding: 1px 8px;
    color: var(--fg-dim);
    background: none;
  }
  button.flag[aria-pressed='true'] {
    color: var(--accent);
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }
  .status {
    margin-left: auto;
    font-size: 12px;
    color: var(--fg-faint);
  }
  .status.bad {
    color: var(--danger);
  }
  button {
    font: inherit;
    color: var(--fg);
    background: var(--bg-side);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 10px;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  button:hover {
    background: var(--bg-hover);
  }
  button.icon {
    border: 0;
    background: none;
    padding: 4px;
    color: var(--fg-dim);
  }
  button.link {
    border: 0;
    background: none;
    color: var(--accent);
    font-size: 13px;
    padding: 2px 4px;
  }
  button.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }
  button.primary kbd {
    background: transparent;
    color: #fff;
    border-color: rgba(255, 255, 255, 0.5);
  }
  .subject,
  .linkbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 18px;
    border-bottom: 1px solid var(--line);
  }
  .label,
  .linkbar span {
    flex: none;
    width: 3.2em;
    color: var(--fg-dim);
    font-size: 13px;
  }
  .subject input,
  .linkbar input {
    flex: 1;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--fg);
    font: inherit;
    padding: 6px 0;
  }
  .subject input {
    font-weight: 600;
  }
  .linkbar small {
    color: var(--fg-faint);
  }
  .linkbar button {
    font-size: 12px;
    padding: 2px 8px;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: auto;
  }
  .body > :global(.editor) {
    flex: 1 0 180px;
  }
  textarea {
    flex: 1 0 180px;
    border: 0;
    outline: none;
    resize: none;
    padding: 14px 18px;
    background: transparent;
    color: var(--fg);
    font: 14px/1.6 ui-monospace, 'Cascadia Mono', Consolas, monospace;
  }
  .quote {
    margin: 0 18px 14px;
    border: 1px solid var(--line);
    border-radius: 8px;
    overflow: hidden;
    flex: none;
  }
  .quote.off {
    opacity: 0.6;
  }
  .quote-head {
    display: flex;
    gap: 12px;
    align-items: center;
    padding: 4px 6px 4px 12px;
    background: var(--bg-side);
    font-size: 12px;
    color: var(--fg-dim);
  }
  .quote-head span {
    flex: 1;
  }
  .quote iframe {
    display: block;
    width: 100%;
    height: 260px;
    border: 0;
    background: #fff;
  }
  .quote pre {
    margin: 0;
    padding: 10px 14px;
    max-height: 260px;
    overflow: auto;
    white-space: pre-wrap;
    font: 13px/1.5 ui-monospace, 'Cascadia Mono', Consolas, monospace;
    color: var(--fg-dim);
  }
  .attachments {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 8px 18px;
    border-top: 1px solid var(--line);
  }
  .attachment {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 4px 2px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
    font-size: 13px;
  }
  .attachment small {
    color: var(--fg-dim);
  }
  .attachment button {
    border: 0;
    background: none;
    padding: 0 4px;
    color: var(--fg-dim);
  }
  footer {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 18px;
    border-top: 1px solid var(--line);
  }
  footer button {
    flex: none;
    white-space: nowrap;
  }
  textarea:global(.vim-block)::selection {
    background: var(--fg);
    color: var(--bg);
  }
  textarea:global(.vim-block) {
    caret-color: var(--fg);
  }
  .vim {
    flex: none;
    font: 12px/1 ui-monospace, 'Cascadia Mono', Consolas, monospace;
    color: var(--fg-dim);
    white-space: pre;
  }
  .vim.cmdline {
    color: var(--fg);
  }
  .vim.cmdline::after {
    content: '▏';
  }
  .hints {
    flex: 1 1 0;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    text-align: right;
    font-size: 12px;
    color: var(--fg-faint);
  }
</style>
