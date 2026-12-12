<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { FLAGGED, SEEN, api, type Attachment, type Invite, type MessageView, type Rendered, type When } from '../lib/api'
  import { previewable } from '../lib/attachments'
  import { lang, t, tr } from '../lib/i18n'
  import { dispatchKey } from '../lib/input'
  import { misleading } from '../lib/links'
  import { errorText, fileSize, imagesTrusted, mail } from '../lib/state.svelte'
  import Icon from './Icon.svelte'

  // The frames are sandboxed with allow-scripts only, so they have an opaque
  // origin that cannot reach the app or its IPC. Their own CSP can only
  // narrow what they inherit. The only script that runs is yoji's helper,
  // loaded from the app, which the message cannot change.
  //
  // The body does not get overflow-wrap: anywhere, because it lets a table
  // cell shrink to one letter (GitHub Actions mail showed "Status" one
  // letter per line). The helper marks long URLs and the like with
  // yoji-long, which may break anywhere.
  const FRAME_CSS = `
    html { color-scheme: light; }
    body { margin: 0; padding: 18px 22px 40px; font: 14px/1.6 'Segoe UI', 'Microsoft YaHei UI', 'PingFang SC', system-ui, sans-serif;
      color: #1c1b1a; background: #fff; overflow-wrap: break-word; }
    .yoji-long { overflow-wrap: anywhere; }
    img { max-width: 100%; height: auto; }
    table { max-width: 100%; }
    pre { white-space: pre-wrap; }
    a { color: #2f6fe4; }
    .yoji-text { white-space: pre-wrap; }
    .yoji-quote { color: #75716c; }
    .yoji-fold:not(.yoji-open) > .yoji-folded { display: none; }
    .yoji-fold > button { font: 12px/1 system-ui, sans-serif; color: #75716c; background: #f1f0ee; border: 0;
      border-radius: 4px; padding: 3px 8px; margin: 10px 0 4px; cursor: pointer; }
    .yoji-fold > button:hover { background: #e6e4e1; }
    body.text.dark { background: #1c1b1a; color: #ebe9e6; color-scheme: dark; }
    body.text.dark a { color: #6b9cff; }
    body.text.dark .yoji-quote { color: #a29d97; }
    body.text.dark .yoji-fold > button { background: #2b2a28; color: #a29d97; }
    .yoji-hints { position: absolute; top: 0; left: 0; width: 0; height: 0; z-index: 2147483647; }
    .yoji-hint { position: absolute; transform: translate(-4px, -55%); padding: 1px 4px; white-space: nowrap;
      font: 700 12px/1.25 ui-monospace, Consolas, Menlo, monospace; color: #1c1b1a; background: #ffd94a;
      border: 1px solid #b8960a; border-radius: 3px; box-shadow: 0 1px 3px rgba(0, 0, 0, 0.3); }
    .yoji-hint i { font-style: normal; opacity: 0.4; }
    ::highlight(yoji-find) { background: #ffe58a; color: #1c1b1a; }
    ::highlight(yoji-find-at) { background: #ff9a3c; color: #1c1b1a; }
  `

  function srcdoc(r: Rendered): string {
    const origin = location.origin
    const csp = [
      "default-src 'none'",
      `script-src ${origin}/frame-helper.js`,
      "style-src 'unsafe-inline'",
      'img-src data:',
      'font-src data:',
      "connect-src 'none'",
      "frame-src 'none'",
      "form-action 'none'",
      "base-uri 'none'",
    ].join('; ')
    const dark = matchMedia('(prefers-color-scheme: dark)').matches
    const cls = r.from_text ? `text${dark ? ' dark' : ''}` : 'html'
    return (
      `<!doctype html><html${mail.zoom === 1 ? '' : ` style="zoom:${mail.zoom}"`}><head><meta charset="utf-8">` +
      `<meta http-equiv="Content-Security-Policy" content="${csp}">` +
      `<meta http-equiv="x-dns-prefetch-control" content="off"><meta name="referrer" content="no-referrer">` +
      `<style>${FRAME_CSS}</style><script src="${origin}/frame-helper.js"></` +
      `script></head><body class="${cls}">${r.html}</body></html>`
    )
  }

  // A few frames, each holding a message: the one shown and the ones near
  // it, rendered out of sight so that moving to one only has to show it. A
  // frame is never moved in the page, since that would load it again. A
  // message that is no longer wanted gives its frame up to the next one. An
  // empty frame has no srcdoc at all. When a frame was created with an empty
  // srcdoc and given a message right after (the reader coming back when the
  // composer closes), Chromium (WebView2) kept showing the empty page.
  const SLOTS = 5
  let slots = $state<{ key: number; doc: string; message: number }[]>(
    Array.from({ length: SLOTS }, () => ({ key: 0, doc: '', message: 0 })),
  )
  let frames = $state<(HTMLIFrameElement | undefined)[]>([])
  const lastWanted = new Map<number, number>()
  let tick = 0

  let serial = 0
  const ids = new WeakMap<MessageView, number>()
  function idOf(v: MessageView): number {
    let id = ids.get(v)
    if (!id) ids.set(v, (id = ++serial))
    return id
  }

  /** The view of the message shown, once its body has loaded. */
  const current = $derived(
    mail.view?.rendered && mail.shown && mail.view.detail.message_id === mail.shown.message_id ? mail.view : null,
  )

  $effect(() => {
    const want: MessageView[] = []
    for (const v of [current, ...mail.warm]) if (v?.rendered && !want.includes(v)) want.push(v)
    untrack(() => place(want.slice(0, SLOTS)))
  })

  function place(want: MessageView[]) {
    const keys = new Set(want.map(idOf))
    for (const v of want) {
      const key = idOf(v)
      lastWanted.set(key, ++tick)
      if (slots.some((s) => s.key === key)) continue
      let free = -1
      for (let i = 0; i < SLOTS; i++) {
        if (keys.has(slots[i].key)) continue
        if (free < 0 || (lastWanted.get(slots[i].key) ?? 0) < (lastWanted.get(slots[free].key) ?? 0)) free = i
      }
      if (free < 0) break
      lastWanted.delete(slots[free].key)
      slots[free] = { key, doc: srcdoc(v.rendered!), message: v.detail.message_id }
    }
  }

  const shownSlot = $derived(current ? slots.findIndex((s) => s.key === idOf(current)) : -1)

  // Blur a frame that goes out of sight, which would otherwise keep keyboard
  // focus.
  $effect(() => {
    const at = shownSlot
    untrack(() => {
      const active = document.activeElement
      if (active instanceof HTMLIFrameElement && frames.includes(active) && active !== frames[at]) active.blur()
    })
  })

  // An active find carries over to the message moved to. The message left
  // loses its highlights.
  let findInput: HTMLInputElement | undefined = $state()
  $effect(() => {
    void shownSlot
    untrack(() => mail.refind())
  })
  $effect(() => {
    void mail.findAsked
    if (findInput) {
      findInput.focus()
      findInput.select()
    }
  })

  function onFindKey(e: KeyboardEvent) {
    if (e.isComposing) return
    if (e.key === 'Escape') mail.closeFind()
    else if (e.key === 'Enter') mail.findStep(e.shiftKey ? -1 : 1)
    else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'g') mail.findStep(e.shiftKey ? -1 : 1)
    else return
    e.preventDefault()
    e.stopPropagation()
  }

  /** What is known about the message shown, complete once its view has
   *  loaded. */
  const detail = $derived(
    mail.view && mail.shown && mail.view.detail.message_id === mail.shown.message_id ? mail.view.detail : null,
  )
  const invite = $derived(current?.invite ?? null)
  // Images the HTML shows inline are not listed as files, nor is the
  // calendar of an invitation, because its card has 加到日历.
  const files = $derived(mail.filesOf(current ?? null))

  /** Set when a press on a file moves a little. The system drag then takes
   *  the file out of the window, to a folder, the desktop or an app, and the
   *  click that follows does nothing. */
  let draggedOut = false
  function dragOut(e: PointerEvent, message: number, a: Attachment) {
    if (e.button !== 0) return
    draggedOut = false
    const [x, y] = [e.clientX, e.clientY]
    const stop = () => {
      removeEventListener('pointermove', move)
      removeEventListener('pointerup', stop)
    }
    const move = (m: PointerEvent) => {
      if (Math.hypot(m.clientX - x, m.clientY - y) < 6) return
      stop()
      draggedOut = true
      api.dragAttachment(message, a.index).catch((err) => mail.toast(errorText(err), true))
    }
    addEventListener('pointermove', move)
    addEventListener('pointerup', stop)
  }

  function clickFile(message: number, a: Attachment) {
    if (draggedOut) draggedOut = false
    else mail.clickAttachment(message, a)
  }

  function fileMenu(e: MouseEvent, message: number, a: Attachment) {
    e.preventDefault()
    mail.openMenu({ x: e.clientX, y: e.clientY }, [
      previewable(a) && { label: t('预览'), run: () => mail.previewAttachment(message, a.index) },
      { label: t('打开'), run: () => mail.attachment(message, a.index, false) },
      { label: t('另存为…'), run: () => mail.attachment(message, a.index, true) },
      files.length > 1 && { label: t`全部 ${files.length} 个存到…`, run: () => mail.saveAttachments(message) },
    ])
  }

  // An invitation response as a status, in whole sentences, because 接受 is
  // also its button label and other languages word the two differently.
  // `they` is another person's response (a REPLY), `tip` an invitee's in the
  // tooltip of the list, `sent` the user's response sent from here, and
  // `mine` the user's response as the invitation records it.
  const ANSWER: Record<string, { they: (who: string) => string; tip: (who: string) => string; sent: string; mine: string }> = {
    ACCEPTED: { they: (w) => t`${w}：接受`, tip: (w) => t`${w}　接受`, sent: t('你已回复：接受'), mine: t('你：接受') },
    TENTATIVE: { they: (w) => t`${w}：暂定`, tip: (w) => t`${w}　暂定`, sent: t('你已回复：暂定'), mine: t('你：暂定') },
    DECLINED: { they: (w) => t`${w}：拒绝`, tip: (w) => t`${w}　拒绝`, sent: t('你已回复：拒绝'), mine: t('你：拒绝') },
    DELEGATED: { they: (w) => t`${w}：转给别人`, tip: (w) => t`${w}　转给别人`, sent: t('你已回复：转给别人'), mine: t('你：转给别人') },
    'NEEDS-ACTION': { they: (w) => t`${w}：还没回复`, tip: (w) => t`${w}　还没回复`, sent: t('你已回复：还没回复'), mine: t('你：还没回复') },
  }

  /** Converts a time of the invitation to a Date in local time. */
  function clock(w: When): Date {
    const d = new Date(w.at * 1000)
    return w.kind === 'at' ? d : new Date(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCHours(), d.getUTCMinutes())
  }

  /** Formats the invitation's time, as in 12月5日（周六）15:00–16:30 or
   *  12月5日（周六）全天, and in English "Sat, Dec 5 15:00–16:30" or
   *  "Sat, Dec 5, all day". */
  function inviteTime(inv: Invite): string {
    if (!inv.start) return t('没写时间')
    const pad = (n: number) => String(n).padStart(2, '0')
    const day = (d: Date) => {
      const sameYear = d.getFullYear() === new Date().getFullYear()
      if (lang === 'en') return d.toLocaleDateString('en', { weekday: 'short', month: 'short', day: 'numeric', year: sameYear ? undefined : 'numeric' })
      return `${sameYear ? '' : `${d.getFullYear()}年`}${d.getMonth() + 1}月${d.getDate()}日（周${'日一二三四五六'[d.getDay()]}）`
    }
    const hm = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`
    const a = clock(inv.start)
    if (inv.start.kind === 'day') {
      // The end of an all-day event is the day after its last day.
      const last = inv.end ? clock({ ...inv.end, at: inv.end.at - 86400 }) : a
      return last > a ? t`${day(a)}到${day(last)}` : t`${day(a)} 全天`
    }
    if (!inv.end) return `${day(a)} ${hm(a)}`
    const b = clock(inv.end)
    return a.toDateString() === b.toDateString() ? `${day(a)} ${hm(a)}–${hm(b)}` : t`${day(a)} ${hm(a)} 到 ${day(b)} ${hm(b)}`
  }

  /** Describes where the user stands with the invitation in a few words. */
  function inviteStatus(inv: Invite): string {
    if (inv.cancelled) return t('会议已取消')
    if (inv.method === 'REPLY') {
      const p = inv.attendees[0]
      if (!p) return ''
      const who = p.name || p.addr
      return ANSWER[p.partstat ?? '']?.they(who) ?? (p.partstat != null ? t`${who}：${p.partstat}` : t`${who}：回复了`)
    }
    if (inv.answered) return ANSWER[inv.answered.partstat]?.sent ?? t`你已回复：${inv.answered.partstat}`
    const mine = inv.attendees.find((p) => p.addr.toLowerCase() === inv.me)?.partstat
    if (mine && mine !== 'NEEDS-ACTION') return ANSWER[mine]?.mine ?? t`你：${mine}`
    return inv.can_answer ? t('还没回复') : ''
  }

  const people = (inv: Invite) => {
    const names = inv.attendees.map((p) => p.name || p.addr)
    return names.length > 3 ? t`${names.slice(0, 3).join(t('、'))} 等 ${names.length} 人` : names.join(t('、'))
  }

  /** Lists each invitee and their response, one per line. */
  const invitees = (inv: Invite) =>
    inv.attendees
      .map((p) => {
        const who = p.name ? `${p.name} <${p.addr}>` : p.addr
        return ANSWER[p.partstat ?? '']?.tip(who) ?? who
      })
      .join('\n')

  /** One line on what happened to the message's remote images, and what
   *  the user can do about it. */
  const imageNotice = $derived.by(() => {
    const r = current?.rendered
    if (!r || (!r.remote.length && !r.trackers)) return null
    const st = mail.images[current!.detail.message_id]
    const pixels = r.trackers + (st?.pixels ?? 0)
    const caught = pixels ? t`挡掉 ${pixels} 个追踪像素` : ''
    const n = st ? st.want.length : r.remote.length
    if (!n) return { text: caught, load: '', proxy: false, always: false, never: false }
    const sender = current!.sender
    const trusted = imagesTrusted(current)
    let text: string
    let load = ''
    let proxy = false
    // Without a proxy the sender sees the user's IP address, so an allowlist
    // is worthwhile.
    let always = false
    let never = false
    if (st?.loading) text = mail.imageProxy ? t`正在经代理取 ${st.loading} 张图片…` : t`正在直连取 ${st.loading} 张图片…`
    else if (st?.failed.length) {
      text = t`${st.failed.length} 张图片没取到：${tr(st.error ?? '')}`
      load = t('再试')
    } else if (st?.asked && mail.imageProxy) text = t('图片经代理加载')
    else if (st?.asked && trusted) {
      text = t`图片是直连自动加载的：${sender!.images} 在自动加载名单上`
      never = true
    } else if (st?.asked) {
      text = t('图片是直连加载的，发件人能看到你的 IP')
      always = !sender?.unverified && !!current!.detail.from_addr
    } else if (mail.imageProxy) text = t`${n} 张远程图片等着加载`
    else {
      text = sender?.images
        ? t`${n} 张远程图片没加载：${sender.images} 在自动加载名单上，但服务器没能确认这封信真是它发的`
        : t`${n} 张远程图片没加载`
      load = t('直连加载（发件人能看到你的 IP）')
      proxy = true
    }
    return { text: caught ? `${text} · ${caught}` : text, load, proxy, always, never }
  })

  /** Warnings about the sender of the message shown: the server could not
   *  verify it, or replies to it go somewhere else. */
  const caution = $derived.by(() => {
    const v = current
    const sender = v?.sender
    if (!v || !sender) return []
    const from = v.detail.from_addr ?? ''
    const lines: string[] = []
    if (sender.unverified)
      lines.push(t`服务器没能确认这封信真是 ${from.slice(from.lastIndexOf('@') + 1)} 发的，可能是冒充的：别点里面的链接，别照着它付款、填密码或验证码`)
    if (sender.reply_elsewhere.length) {
      const to = sender.reply_elsewhere.map((a) => a.addr).join(t('、'))
      lines.push(t`回复会发到 ${to}，不是发件人 ${from} 那边的地址`)
    }
    return lines
  })

  /** Summary of the signature and encryption of the message shown. The tone
   *  is `good` when all is well, `warn` when it could not be checked, and
   *  `bad` when the content or the sender shown may not be genuine. */
  const security = $derived.by(() => {
    const v = current
    const sec = v?.security
    if (!v || !sec) return null
    const kind = sec.scheme === 'pgp' ? 'OpenPGP' : 'S/MIME'
    const lines: string[] = []
    let tone: 'good' | 'warn' | 'bad' = 'good'
    const worse = (t: 'warn' | 'bad') => {
      if (tone !== 'bad') tone = t
    }
    if (sec.encrypted) {
      if (sec.locked) {
        lines.push(t`加密的信（${kind}），解不开：${tr(sec.locked)}`)
        worse('warn')
      } else lines.push(t`加密的信（${kind}），在这台电脑上解开了；解开的内容不存盘`)
    }
    const sig = sec.signature
    if (sig) {
      const addr = sig.addrs[0]
      const who = sig.signer ? `${sig.signer}${addr && !sig.signer.includes(addr) ? ` <${addr}>` : ''}` : (addr ?? '')
      // The last 16 hex digits in groups of four, as GnuPG shows a key ID.
      const id = sig.key ? sig.key.slice(-16).replace(/(.{4})(?=.)/g, '$1 ') : ''
      const idText = id ? t`（${id}）` : ''
      switch (sig.state) {
        case 'good':
          lines.push(t`${kind} 签名有效：${who}${idText}`)
          break
        case 'untrusted':
          lines.push(t`签名对得上，但证书不是系统信任的机构发的：${who}${sig.note ? t`（${tr(sig.note)}）` : ''}`)
          worse('warn')
          break
        case 'bad':
          lines.push(t`签名对不上：信在路上被改过，或者不是这把密钥签的${idText}`)
          worse('bad')
          break
        case 'unknown':
          lines.push(t`有 ${kind} 签名，但本机没有签名人的公钥${idText}，验不了`)
          worse('warn')
          break
        case 'error':
          lines.push(sig.note ? t`签名没验成：${tr(sig.note)}` : t('签名没验成'))
          worse('warn')
      }
      if (sec.other_signer) {
        const from = v.detail.from_addr ?? ''
        lines.push(sig.addrs.length ? t`签名的是 ${sig.addrs.join(t('、'))}，不是发件人 ${from}` : t`签名的是 别人，不是发件人 ${from}`)
        worse('bad')
      }
    }
    if (sec.partial) {
      lines.push(t('正文只有中间一段在签名或加密里，前后的文字谁都能改'))
      worse('warn')
    }
    if (sec.subject) lines.push(t`加密的主题：${sec.subject}`)
    return { lines, tone, icon: sec.encrypted ? 'lock' : 'seal' }
  })

  const reading = $derived(mail.mode === 'reader')
  /** Tooltip with a command's keys for the message shown, in the current
   *  key context (reader or list). */
  const tip = (label: string, command: string) => mail.tip(label, command, reading ? 'reader' : 'list')
  const keys = (command: string) => mail.keyOf(command, reading ? 'reader' : 'list')
  const drafts = $derived(mail.mailbox?.role === 'drafts')
  // An .eml file opened from disk, in no folder. It can be read, and must be
  // imported for anything more.
  const fromFile = $derived(!!mail.solo && mail.solo.location < 0)

  let threadList: HTMLOListElement | undefined = $state()
  const threadAt = $derived(mail.thread?.findIndex((r) => r.message_id === mail.shown?.message_id) ?? -1)
  $effect(() => {
    const at = threadAt
    threadList?.children[at]?.scrollIntoView({ block: 'nearest' })
  })

  function onMessage(e: MessageEvent) {
    // Accept only our frames, and only the message shapes the helper sends.
    // Keys come from any frame (one may still have keyboard focus), links only
    // from the one shown.
    const from = frames.findIndex((f) => f && e.source === f.contentWindow)
    if (from < 0) return
    const d = e.data
    if (!d || typeof d !== 'object') return
    if (d.type === 'yoji:link' && typeof d.href === 'string' && from === shownSlot) {
      mail.followLink(d.href, typeof d.text === 'string' ? d.text : '')
    } else if (d.type === 'yoji:hints' && Array.isArray(d.links) && from === shownSlot) {
      const links = d.links
        .filter((l: unknown): l is { href: string; text: string } => {
          const x = l as { href?: unknown; text?: unknown }
          return !!x && typeof x.href === 'string' && typeof x.text === 'string'
        })
        .map((l: { href: string; text: string }) => ({ href: l.href, text: l.text }))
      mail.gotLinks(links)
    } else if (d.type === 'yoji:remote' && Array.isArray(d.want) && Number.isInteger(d.pixels)) {
      const want = d.want.filter((n: unknown): n is number => Number.isInteger(n) && (n as number) >= 0)
      if (slots[from].message) mail.noteRemote(slots[from].message, want, d.pixels)
    } else if (d.type === 'yoji:engaged' && from === shownSlot) {
      mail.engaged()
    } else if (d.type === 'yoji:ready' && from === shownSlot) {
      mail.refind()
    } else if (d.type === 'yoji:found' && from === shownSlot && Number.isInteger(d.count) && Number.isInteger(d.at)) {
      mail.found(d.count, d.at, !!d.most)
    } else if (d.type === 'yoji:quotes' && from === shownSlot) {
      if (d.folds === 0) mail.toast(t('这封邮件没有折起来的引用'))
    } else if (d.type === 'yoji:hover' && from === shownSlot) {
      const text = typeof d.text === 'string' ? d.text : ''
      mail.linkHover = typeof d.href === 'string' && d.href ? { href: d.href.slice(0, 2000), odd: !!misleading(d.href, text) } : null
    } else if (d.type === 'yoji:menu' && from === shownSlot && Number.isFinite(d.x) && Number.isFinite(d.y)) {
      const r = frames[from]!.getBoundingClientRect()
      const link = typeof d.href === 'string' ? { href: d.href, text: typeof d.text === 'string' ? d.text : '' } : null
      mail.pointing = true
      mail.textMenu({ x: r.left + d.x, y: r.top + d.y }, link, typeof d.selection === 'string' ? d.selection : '')
    } else if (d.type === 'yoji:back' && from === shownSlot) {
      mail.back()
    } else if (d.type === 'yoji:key' && typeof d.key === 'string' && mail.menu) {
      mail.menuKey?.(d.key)
    } else if (d.type === 'yoji:key' && typeof d.key === 'string' && !mail.overlay) {
      if (!['Shift', 'Control', 'Alt', 'Meta'].includes(d.key)) mail.pointing = false
      // A reply started by this key quotes the selection in the message
      // shown.
      mail.keySelection = from === shownSlot && typeof d.selection === 'string' ? d.selection : ''
      try {
        dispatchKey({ key: d.key, ctrlKey: !!d.ctrl, altKey: !!d.alt, metaKey: !!d.meta, shiftKey: !!d.shift })
      } finally {
        mail.keySelection = ''
      }
    }
  }

  onMount(() => {
    window.addEventListener('message', onMessage)
    mail.frame = (m) => frames[shownSlot]?.contentWindow?.postMessage(m, '*')
    mail.frameAll = (m) => frames.forEach((f) => f?.contentWindow?.postMessage(m, '*'))
    mail.frameFor = (message, m) =>
      slots.forEach((s, i) => s.message === message && frames[i]?.contentWindow?.postMessage(m, '*'))
    return () => {
      window.removeEventListener('message', onMessage)
      mail.frame = null
      mail.frameAll = null
      mail.frameFor = null
    }
  })

  function who(name: string | null, addr: string | null): string {
    if (name && addr) return `${name} <${addr}>`
    return name || addr || t('（没有发件人）')
  }

  function when(unix: number | null): string {
    if (!unix) return ''
    return new Date(unix * 1000).toLocaleString(lang === 'en' ? 'en' : 'zh-CN', { dateStyle: 'medium', timeStyle: 'short' })
  }

  function short(unix: number | null): string {
    if (!unix) return ''
    const d = new Date(unix * 1000)
    const pad = (n: number) => String(n).padStart(2, '0')
    const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`
    if (lang === 'en') return `${d.toLocaleDateString('en', { month: 'short', day: 'numeric' })} ${time}`
    return `${d.getMonth() + 1}月${d.getDate()}日 ${time}`
  }
</script>

<section class="reader" class:active={mail.mode === 'reader'} class:wide={mail.mode === 'reader'}>
  <div class="column">
    {#if mail.shown}
      {@const s = mail.shown}
      {@const read = !!(s.flags & SEEN)}
      {@const starred = !!(s.flags & FLAGGED)}
      <header>
        <!-- Mouse access to the key commands for this message. Each button
             runs the same command as its key, and its tooltip names the key. -->
        <div class="bar" role="toolbar" aria-label={t('这封邮件')}>
          {#if reading && mail.solo}
            <button onclick={() => mail.run('reader.close')} title={tip(t('关掉这个窗口'), 'reader.close')}><Icon name="x" /><span class="always">{t('关闭')}</span></button>
            <span class="sep"></span>
          {:else if reading}
            <button onclick={() => mail.run('reader.close')} title={tip(t('返回列表'), 'reader.close')}><Icon name="back" /><span class="always">{t('返回')}</span></button>
            <span class="sep"></span>
          {/if}
          {#if fromFile}
            <button onclick={() => mail.run('message.import')} title={t('从文件打开的邮件不在哪个文件夹里：放进一个文件夹（也存到服务器上），才能回复、转发、移动')}>
              <Icon name="download" /><span class="always">{t('导入到文件夹…')}</span>
            </button>
          {:else if drafts}
            <button onclick={() => mail.runShown('message.open')} title={tip(t('接着写这封草稿'), 'message.open')}><Icon name="compose" /><span class="always">{t('接着写')}</span></button>
          {:else}
            <button onclick={() => mail.runShown('compose.reply')} title={tip(t('回复'), 'compose.reply')} aria-label={t('回复')}><Icon name="reply" /><span>{t('回复')}</span></button>
            <button onclick={() => mail.runShown('compose.reply_all')} title={tip(t('回复全部'), 'compose.reply_all')} aria-label={t('回复全部')}><Icon name="reply_all" /><span>{t('全部')}</span></button>
            <button onclick={() => mail.runShown('compose.forward')} title={tip(t('转发'), 'compose.forward')} aria-label={t('转发')}><Icon name="forward" /><span>{t('转发')}</span></button>
          {/if}
          {#if !fromFile}
          <span class="sep"></span>
          <button onclick={() => mail.runShown('message.archive')} title={tip(t('归档'), 'message.archive')} aria-label={t('归档')}><Icon name="archive" /></button>
          <button onclick={() => mail.runShown('message.delete')} title={tip(t('删除'), 'message.delete')} aria-label={t('删除')}><Icon name="trash" /></button>
          <span class="sep"></span>
          <button onclick={() => mail.runShown('message.toggle_read')} title={tip(read ? t('标为未读') : t('标为已读'), 'message.toggle_read')} aria-label={read ? t('标为未读') : t('标为已读')}>
            <Icon name={read ? 'mail' : 'read'} />
          </button>
          <button class="star" aria-pressed={starred} onclick={() => mail.runShown('message.toggle_flag')} title={tip(starred ? t('去掉星标') : t('加星标'), 'message.toggle_flag')} aria-label={t('星标')}>
            <Icon name="star" fill={starred} />
          </button>
          {/if}
          <span class="grow"></span>
          {#if reading && mail.solo}
            <!-- A standalone message has nothing before or after it. -->
          {:else if reading}
            <button onclick={() => mail.run('reader.prev_message')} title={tip(t('列表里的上一封'), 'reader.prev_message')} aria-label={t('上一封')}><Icon name="up" /></button>
            <button onclick={() => mail.run('reader.next_message')} title={tip(t('列表里的下一封'), 'reader.next_message')} aria-label={t('下一封')}><Icon name="down" /></button>
          {:else if !drafts}
            <button onclick={() => mail.runShown('message.open')} title={tip(t('打开：占满窗口细读'), 'message.open')} aria-label={t('打开')}><Icon name="expand" /></button>
          {/if}
          <button onclick={(e) => mail.moreMenu(e.currentTarget)} title={t('更多：移动、垃圾邮件、纯文本、复制…')} aria-label={t('更多')} aria-haspopup="menu"><Icon name="more" /></button>
        </div>
        <h2>{s.subject || t('（没有标题）')}</h2>
        {#if mail.mode === 'reader' && mail.thread}
          <div class="thread-title">{t`会话 · ${mail.thread.length} 封`} · <kbd>n</kbd> <kbd>p</kbd> {t('下一封 / 上一封')}</div>
          <ol class="thread" bind:this={threadList}>
            {#each mail.thread as r, i (r.location_id)}
              <!-- svelte-ignore a11y_click_events_have_key_events -->
              <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
              <li class:at={i === threadAt} class:unread={!(r.flags & SEEN)} onclick={() => mail.threadShow(i)}>
                <span class="from">{r.from_name || r.from_addr || t('（没有发件人）')}</span>
                <span class="snippet">{r.snippet ?? ''}</span>
                <span class="date">{short(r.date)}</span>
              </li>
            {/each}
          </ol>
        {/if}
        <div class="who">
          {#if s.from_addr}
            <button class="person" title={t('写信给他、复制地址、找他发来的邮件')} onclick={(e) => mail.addressMenu(e.currentTarget, { name: s.from_name, addr: s.from_addr! }, 'from')}>
              {who(s.from_name, s.from_addr)}
            </button>
          {:else}
            {who(s.from_name, s.from_addr)}
          {/if}
          {#if detail && mail.view?.unsubscribe}
            <button class="unsub" title={tip(t('退订这个邮件列表：一键退订、退订网页或退订邮件'), 'message.unsubscribe')} onclick={() => mail.runShown('message.unsubscribe')}>{t('退订')}</button>
          {/if}
        </div>
        <div class="meta">
          <span class="date">{when(s.date)}</span>
          {#if detail?.to.length}
            {t('收件人：')}{#each detail.to as a, i (i)}{i ? t('、') : ''}<button class="person" title={a.addr} onclick={(e) => mail.addressMenu(e.currentTarget, a, 'to')}>{a.name || a.addr}</button>{/each}
          {/if}
          {#if detail?.cc.length}
            {t('　抄送：')}{#each detail.cc as a, i (i)}{i ? t('、') : ''}<button class="person" title={a.addr} onclick={(e) => mail.addressMenu(e.currentTarget, a, 'to')}>{a.name || a.addr}</button>{/each}
          {/if}
        </div>
        {#if files.length}
          <div class="attachments">
            {#each files as a (a.index)}
              <span
                class="attachment"
                role="group"
                title={previewable(a)
                  ? t`${a.content_type}　点名字预览，点 ↓ 另存为，拖到别处就是文件（空格 a 用键盘选）`
                  : t`${a.content_type}　点名字打开，点 ↓ 另存为，拖到别处就是文件（空格 a 用键盘选）`}
                oncontextmenu={(e) => fileMenu(e, s.message_id, a)}
              >
                <button class="open" onpointerdown={(e) => dragOut(e, s.message_id, a)} onclick={() => clickFile(s.message_id, a)}>
                  <Icon name="clip" size={13} />
                  {a.name ?? t('（没有名字）')} <small>{fileSize(a.size)}</small>
                </button>
                <button class="save" aria-label={t('另存为')} onclick={() => mail.attachment(s.message_id, a.index, true)}>
                  <Icon name="download" size={13} />
                </button>
              </span>
            {/each}
            {#if files.length > 1}
              <button class="all" title={t('这封邮件的附件都存到一个文件夹')} onclick={() => mail.saveAttachments(s.message_id)}>{t('全部保存')}</button>
            {/if}
          </div>
        {/if}
        {#if security}
          <div class="security {security.tone}" role="note">
            <Icon name={security.icon} size={14} />
            <div>
              {#each security.lines as line, i (i)}<p>{line}</p>{/each}
            </div>
          </div>
        {/if}
        {#if caution.length}
          <div class="caution" role="note">
            <Icon name="warn" size={14} />
            <div>
              {#each caution as line, i (i)}<p>{line}</p>{/each}
            </div>
          </div>
        {/if}
        {#if mail.view?.receipt && mail.view.detail.message_id === s.message_id}
          {@const who = mail.view.receipt}
          <div class="receipt">
            <span><b title={who.addr}>{who.name || who.addr}</b> {t('想知道你读了这封邮件（已读回执）')}</span>
            <button onclick={() => mail.answerReceipt(true)}>{t('发送回执')}</button>
            <button onclick={() => mail.answerReceipt(false)}>{t('不发')}</button>
          </div>
        {/if}
        {#if invite}
          <div class="invite" class:off={invite.cancelled}>
            <div class="what">
              <Icon name="calendar" size={14} />
              <span class="summary">{invite.summary ?? t('会议')}</span>
              {#if invite.repeats}<small>{t('重复')}</small>{/if}
            </div>
            <div class="facts">
              <span>{inviteTime(invite)}</span>
              {#if invite.location}<span>{invite.location}</span>{/if}
              {#if invite.organizer && invite.method !== 'REPLY'}<span>{t`组织者 ${invite.organizer.name || invite.organizer.addr}`}</span>{/if}
              {#if invite.attendees.length && invite.method !== 'REPLY'}
                <span title={invitees(invite)}>{t`受邀：${people(invite)}`}</span>
              {/if}
            </div>
            <div class="answer">
              {#if invite.can_answer}
                {#each [['accept', t('接受'), 'ACCEPTED'], ['tentative', t('暂定'), 'TENTATIVE'], ['decline', t('拒绝'), 'DECLINED']] as [what, label, partstat] (what)}
                  <button
                    class:chosen={invite.answered?.partstat === partstat}
                    title={tip(t`${label}：回复组织者，和普通邮件一样有几秒可以撤回`, `invite.${what}`)}
                    onclick={() => mail.run(`invite.${what}`)}>{label}</button
                  >
                {/each}
              {/if}
              {#if invite.in_calendar}
                <button onclick={() => mail.run('invite.uncalendar')} title={tip(t('从 CalDAV 日历里拿出来（不通知组织者）'), 'invite.uncalendar')}
                  >{t('从日历里去掉')}</button
                >
              {:else if invite.calendar && !invite.cancelled && invite.method !== 'REPLY'}
                <button onclick={() => mail.run('invite.calendar')} title={tip(t`放进 CalDAV 日历「${invite.calendar}」`, 'invite.calendar')}
                  >{t`加到「${invite.calendar}」`}</button
                >
              {/if}
              {#if invite.cancelled}
                <button onclick={() => mail.run('invite.open')} title={t('交给系统日历，让它把这个会议从日历里去掉')}
                  >{invite.calendar ? t('在系统日历里打开') : t('在日历里打开')}</button
                >
              {:else}
                <button onclick={() => mail.run('invite.open')} title={t('用系统日历打开这个会议，在那里加进日历')}
                  >{invite.calendar ? t('用系统日历打开') : t('加到日历')}</button
                >
              {/if}
              <span class="status">{inviteStatus(invite)}</span>
            </div>
          </div>
        {/if}
        {#if imageNotice}
          <div class="notice">
            {imageNotice.text}
            {#if imageNotice.load}
              <button onclick={() => mail.run('images.load')}>{imageNotice.load} <kbd>{keys('images.load')}</kbd></button>
            {/if}
            {#if imageNotice.proxy}
              <button onclick={() => mail.run('images.proxy')} title={t('设了代理，看信时图片自动经它加载，发件人看到的是代理的地址')}>{t('设图片代理…')}</button>
            {/if}
            {#if imageNotice.always}
              <button onclick={() => mail.run('images.always')} title={t('以后这个发件人（或这个域名）的信，图片打开就直连加载')}>{t('总是加载这个发件人的图片…')}</button>
            {/if}
            {#if imageNotice.never}
              <button onclick={() => mail.run('images.never')}>{t('不再自动加载')}</button>
            {/if}
          </div>
        {/if}
        {#if mail.preferText}
          <div class="notice">
            {t('正在看纯文本')}
            <button onclick={() => mail.run('reader.toggle_text')}>{t('切回 HTML')} <kbd>{keys('reader.toggle_text') || 't'}</kbd></button>
          </div>
        {/if}
      </header>
    {/if}
    <div class="body">
      {#each slots as slot, i (i)}
        <iframe
          bind:this={frames[i]}
          class:shown={i === shownSlot}
          title={t('邮件正文')}
          sandbox="allow-scripts"
          referrerpolicy="no-referrer"
          srcdoc={slot.doc || undefined}
          aria-hidden={i !== shownSlot}
        ></iframe>
      {/each}
      {#if !mail.shown}
        <p class="placeholder">{mail.solo ? t('这封邮件已经不在了：删掉了，或者在服务器上移走了。') : t('选一封邮件')}</p>
      {:else if detail && mail.view?.error}
        <p class="error">{tr(mail.view.error)}</p>
      {:else if !current}
        <p class="placeholder later">{t('正在取正文…')}</p>
      {/if}
      {#if mail.find && mail.shown}
        {@const f = mail.find}
        <div class="find" data-writing role="search">
          <input
            bind:this={findInput}
            value={f.query}
            oninput={(e) => mail.findFor(e.currentTarget.value)}
            onkeydown={onFindKey}
            placeholder={t('在这封邮件里找')}
            spellcheck="false"
            aria-label={t('在这封邮件里找')}
          />
          <span class="n" class:none={!!f.query && !f.count}>{f.query ? (f.count ? `${f.at + 1} / ${f.count}${f.most ? '+' : ''}` : t('没有')) : ''}</span>
          <button onclick={() => mail.findStep(-1)} disabled={!f.count} title={t('上一处（Shift+回车）')} aria-label={t('上一处')}><Icon name="up" size={14} /></button>
          <button onclick={() => mail.findStep(1)} disabled={!f.count} title={t('下一处（回车）')} aria-label={t('下一处')}><Icon name="down" size={14} /></button>
          <button onclick={() => mail.closeFind()} title={t('关闭（Esc）')} aria-label={t('关闭查找')}>×</button>
        </div>
      {/if}
      <!-- The link target under the pointer. The frame has no status bar. -->
      {#if mail.linkHover && current}
        <div class="leads" class:odd={mail.linkHover.odd}>
          {mail.linkHover.odd ? t('链接上写的不是这个网站：') : ''}{mail.linkHover.href}
        </div>
      {/if}
    </div>
  </div>
</section>

<style>
  .reader {
    display: flex;
    flex-direction: column;
    min-width: 0;
    background: var(--bg);
    container-type: inline-size;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 1px;
    margin: -6px -8px 8px -7px;
  }
  .bar button {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    min-width: 30px;
    height: 28px;
    padding: 0 7px;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--fg-dim);
    font: inherit;
    font-size: 13px;
    white-space: nowrap;
    cursor: pointer;
  }
  .bar button:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  .bar .star[aria-pressed='true'] {
    color: #e3a008;
  }
  /* Labels only where there is room. Beside the list the buttons are icons. */
  .bar button span:not(.always) {
    display: none;
  }
  @container (min-width: 600px) {
    .bar button span:not(.always) {
      display: inline;
    }
  }
  .bar .sep {
    flex: none;
    width: 1px;
    height: 16px;
    margin: 0 5px;
    background: var(--line);
  }
  .bar .grow {
    flex: 1;
  }
  /* A person in the header. A click offers to write to them. */
  .person {
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .person:hover {
    color: var(--accent);
    text-decoration: underline;
  }
  .unsub {
    margin-left: 8px;
    padding: 0 7px;
    border: 1px solid var(--line);
    border-radius: 5px;
    background: none;
    color: var(--fg-dim);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }
  .unsub:hover {
    color: var(--accent);
    border-color: var(--accent);
  }
  .notice button {
    margin-left: 6px;
    padding: 1px 8px;
    border: 1px solid var(--line);
    border-radius: 5px;
    background: var(--bg-side);
    color: var(--fg);
    font: inherit;
    cursor: pointer;
  }
  .notice button:hover {
    background: var(--bg-hover);
  }
  .notice kbd {
    font-size: 11px;
    padding: 0 4px;
  }
  .leads {
    position: absolute;
    left: 0;
    bottom: 0;
    max-width: min(80%, 720px);
    padding: 2px 10px 3px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    font-size: 12px;
    color: var(--fg-dim);
    background: var(--bg-side);
    border: 1px solid var(--line);
    border-width: 1px 1px 0 0;
    border-top-right-radius: 6px;
    pointer-events: none;
  }
  .leads.odd {
    color: var(--danger);
  }
  .column {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
    width: 100%;
  }
  /* An opened message: the list steps aside and the message gets the room,
     at a width that is easy to read. */
  .wide .column {
    max-width: 1040px;
    margin: 0 auto;
    border-left: 1px solid var(--line);
    border-right: 1px solid var(--line);
  }
  .reader.active header {
    box-shadow: inset 3px 0 0 var(--accent);
  }
  header {
    padding: 14px 22px 10px;
    border-bottom: 1px solid var(--line);
  }
  h2 {
    margin: 0 0 6px;
    font-size: 18px;
    font-weight: 600;
    line-height: 1.35;
  }
  .who {
    font-weight: 500;
  }
  .meta {
    color: var(--fg-dim);
    font-size: 12px;
    margin-top: 2px;
    min-height: 1.45em;
  }
  .meta .date {
    float: right;
  }
  .thread-title {
    font-size: 12px;
    color: var(--fg-dim);
    margin: 2px 0 4px;
  }
  .thread {
    list-style: none;
    margin: 0 0 10px;
    padding: 0;
    max-height: calc(6 * 29px);
    overflow-y: auto;
    border: 1px solid var(--line);
    border-radius: 6px;
  }
  .thread li {
    display: grid;
    grid-template-columns: minmax(4em, 9em) minmax(0, 1fr) auto;
    gap: 10px;
    align-items: center;
    height: 28px;
    padding: 0 10px;
    font-size: 13px;
    color: var(--fg-dim);
    cursor: pointer;
    border-left: 3px solid transparent;
  }
  .thread li + li {
    border-top: 1px solid var(--line);
  }
  .thread li:hover {
    background: var(--bg-hover);
  }
  .thread li.at {
    background: var(--bg-cursor);
    border-left-color: var(--accent);
    color: var(--fg);
  }
  .thread li.unread .from {
    font-weight: 600;
    color: var(--fg);
  }
  .thread .from,
  .thread .snippet {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .thread .date {
    font-size: 12px;
    color: var(--fg-faint);
  }
  .attachments {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 8px;
  }
  .attachment {
    display: inline-flex;
    border: 1px solid var(--line);
    border-radius: 6px;
    font-size: 12px;
    overflow: hidden;
  }
  .attachment button {
    border: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    padding: 2px 8px;
    cursor: pointer;
  }
  .attachment button:hover {
    background: var(--bg-hover);
  }
  .attachment .save {
    border-left: 1px solid var(--line);
    padding: 2px 6px;
    color: var(--fg-dim);
  }
  .attachment small {
    color: var(--fg-faint);
  }
  .attachments .all {
    border: 0;
    background: none;
    color: var(--fg-dim);
    font: inherit;
    font-size: 12px;
    padding: 2px 6px;
    border-radius: 6px;
    cursor: pointer;
  }
  .attachments .all:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  .security {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    margin-top: 8px;
    padding: 5px 10px;
    border: 1px solid var(--line);
    border-left: 3px solid var(--acct-green);
    border-radius: 6px;
    font-size: 12px;
  }
  .security :global(svg) {
    flex: none;
    margin-top: 1px;
    color: var(--acct-green-ink);
  }
  .security.warn {
    border-left-color: var(--fg-faint);
  }
  .security.warn :global(svg) {
    color: var(--fg-dim);
  }
  .security.bad {
    border-color: color-mix(in srgb, var(--danger) 40%, var(--line));
    border-left-color: var(--danger);
  }
  .security.bad :global(svg) {
    color: var(--danger);
  }
  .security p {
    margin: 0;
  }
  .security p + p {
    margin-top: 3px;
  }
  .caution {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    margin-top: 8px;
    padding: 6px 10px;
    border: 1px solid color-mix(in srgb, var(--danger) 40%, var(--line));
    border-left: 3px solid var(--danger);
    border-radius: 6px;
    font-size: 12px;
    color: var(--fg);
  }
  .caution :global(svg) {
    flex: none;
    margin-top: 1px;
    color: var(--danger);
  }
  .caution p {
    margin: 0;
  }
  .caution p + p {
    margin-top: 3px;
  }
  .receipt {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 8px;
    padding: 5px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .receipt span {
    flex: 1;
  }
  .receipt b {
    color: var(--fg);
    font-weight: 600;
  }
  .receipt button {
    border: 1px solid var(--line);
    border-radius: 5px;
    background: var(--panel);
    color: var(--fg);
    font: inherit;
    padding: 1px 8px;
    cursor: pointer;
  }
  .receipt button:hover {
    background: var(--bg-hover);
  }
  .invite {
    margin-top: 8px;
    padding: 8px 10px;
    border: 1px solid var(--line);
    border-left: 3px solid var(--accent);
    border-radius: 6px;
    font-size: 12px;
  }
  .invite.off {
    border-left-color: var(--fg-dim);
  }
  .invite.off .summary {
    text-decoration: line-through;
    color: var(--fg-dim);
  }
  .invite .what {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    font-weight: 500;
  }
  .invite .what small {
    font-weight: normal;
    color: var(--fg-dim);
  }
  .invite .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 14px;
    margin-top: 3px;
    color: var(--fg-dim);
  }
  .invite .answer {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-top: 6px;
  }
  .invite button {
    padding: 1px 10px;
    border: 1px solid var(--line);
    border-radius: 5px;
    background: var(--bg-side);
    color: var(--fg);
    font: inherit;
    cursor: pointer;
  }
  .invite button:hover {
    border-color: var(--accent);
  }
  .invite button.chosen {
    border-color: var(--accent);
    color: var(--accent);
  }
  .invite .status {
    margin-left: 4px;
    color: var(--fg-dim);
  }
  .notice {
    margin-top: 8px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .body {
    position: relative;
    flex: 1;
    min-height: 0;
  }
  iframe {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    border: 0;
    background: #fff;
    visibility: hidden;
  }
  iframe.shown {
    visibility: visible;
  }
  .find {
    position: absolute;
    top: 8px;
    right: 22px;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 4px 4px 4px 8px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: 0 4px 16px rgba(0, 0, 0, 0.14);
  }
  .find input {
    width: 190px;
    border: 0;
    outline: 0;
    background: none;
    color: var(--fg);
    font: inherit;
  }
  .find .n {
    min-width: 52px;
    text-align: right;
    font-size: 12px;
    color: var(--fg-faint);
    font-variant-numeric: tabular-nums;
    margin-right: 4px;
  }
  .find .n.none {
    color: var(--danger);
  }
  .find button {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--fg-dim);
    cursor: pointer;
  }
  .find button:hover:not(:disabled) {
    background: var(--hover);
  }
  .find button:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .placeholder,
  .error {
    position: relative;
    color: var(--fg-faint);
    text-align: center;
    margin: 60px 0 0;
  }
  .error {
    color: var(--danger);
  }
  /* Show the notice only when loading takes a while, so a body that arrives
     quickly does not flash it first. */
  .later {
    opacity: 0;
    animation: appear 0s 0.25s forwards;
  }
  @keyframes appear {
    to {
      opacity: 1;
    }
  }
</style>
