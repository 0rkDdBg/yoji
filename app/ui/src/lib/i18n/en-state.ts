import { plural, type Dict } from '../i18n'

const DATA = 'The database (message lists, previews, contacts, drafts, search index) and the downloaded mail files'

export default {
  // Settings files reloaded
  '键位文件有错，暂用默认：{0}': 'The keys file has errors; using the defaults for now: {0}',
  键位已重新加载: 'Keys reloaded',
  '规则文件有错，暂用默认：{0}': 'The rules file has errors; using the defaults for now: {0}',
  规则已重新加载: 'Rules reloaded',
  '界面设置文件有错，暂用默认：{0}': 'The view settings file has errors; using the defaults for now: {0}',
  界面设置已重新加载: 'View settings reloaded',
  '键位文件：{0}': 'Keys file: {0}',
  '规则文件：{0}': 'Rules file: {0}',
  '界面设置文件：{0}': 'View settings file: {0}',

  'yoji {0} 出来了': 'yoji {0} is out',
  看看: 'Take a look',

  // Local data encryption
  '{0} 个本地邮件文件没能加密（密钥对不上或文件坏了）；其余的加密好了': (n: number) =>
    `${plural(n, 'local mail file')} could not be encrypted (the key does not match, or the file is damaged); the rest are encrypted`,
  '{0} 个本地邮件文件没能解密（密钥对不上或文件坏了）；其余的解密好了': (n: number) =>
    `${plural(n, 'local mail file')} could not be decrypted (the key does not match, or the file is damaged); the rest are decrypted`,
  '本地邮件文件都加密好了（{0} 个）': 'All local mail files are encrypted ({0})',
  '本地邮件文件都解密好了（{0} 个）': 'All local mail files are decrypted ({0})',
  '这个版本的 yoji 不能加密本地数据（目前只有 macOS 版能）':
    'This version of yoji can’t encrypt local data (only the macOS version can, for now)',
  本地数据加密着: 'Local data is encrypted',
  '数据库（邮件列表、摘要、通讯录、草稿、搜索索引）和下载下来的邮件文件用钥匙串里的密钥加密；邮件文件还在后台处理': `${DATA} are encrypted with a key in the Keychain; the mail files are still being processed in the background`,
  '数据库（邮件列表、摘要、通讯录、草稿、搜索索引）和下载下来的邮件文件用钥匙串里的密钥加密': `${DATA} are encrypted with a key in the Keychain`,
  保持加密: 'Keep encrypted',
  '解密，回到不加密': 'Decrypt and stop encrypting',
  '数据库马上解密，邮件文件在后台解密': 'The database is decrypted right away, the mail files in the background',
  '加密本地数据？': 'Encrypt local data?',
  '数据库（邮件列表、摘要、通讯录、草稿、搜索索引）和下载下来的邮件文件都加密，密钥存在钥匙串里。防的是这个文件夹被拿走（备份、拷贝、别的账户）；防不了你登录着时在这台电脑上跑的程序。钥匙串里的密钥丢了，本地数据就读不了，只能从服务器重新同步': `${DATA} are all encrypted, with the key kept in the Keychain. This protects them if the folder is taken away (backups, copies, other user accounts), not from programs running on this computer while you are logged in. If the key in the Keychain is lost, local data can’t be read and has to be synced from the server again`,
  加密: 'Encrypt',
  '数据库马上加密（期间 yoji 停几秒），邮件文件在后台加密': 'The database is encrypted right away (yoji pauses for a few seconds), the mail files in the background',
  先不: 'Not now',
  '正在加密本地数据…': 'Encrypting local data…',
  '正在解密本地数据…': 'Decrypting local data…',
  '数据库加密好了；邮件文件在后台加密': 'The database is encrypted; the mail files are being encrypted in the background',
  '数据库不再加密；邮件文件在后台解密': 'The database is no longer encrypted; the mail files are being decrypted in the background',

  // Opening a message from a link or a card
  '没找到这封邮件：可能删掉了，或者在别的电脑上的账号里':
    'Couldn’t find this message: it may have been deleted, or be in an account on another computer',
  '这封邮件打不开了：{0}': 'This message can’t be opened: {0}',
  'agent 写好了这封信：看过之后按发送，不想发就关掉，会留作草稿':
    'An agent wrote this message. Send it once you’ve read it, or close it to keep it as a draft',
  这封邮件已经不在任何文件夹里了: 'This message is no longer in any folder',
  在列表里没找到这封邮件: 'Couldn’t find this message in the list',

  // The combined folders
  所有收件箱: 'All inboxes',
  所有未读: 'All unread',
  所有已发送: 'All sent',
  垃圾邮件: 'Junk',

  // Sync
  '{0} 封邮件从「{1}」移回了收件箱（发件人在永不进垃圾箱的名单里）': (n: number, from: string) =>
    `${plural(n, 'message')} moved from “${from}” back to the inbox (the sender is on the never-junk list)`,
  '「{0}」没能同步到服务器：{1}': '“{0}” couldn’t be synced to the server: {1}',
  '正在同步…': 'Syncing…',

  // The list's order and folding
  '列表{0}': 'Sorted {0}',
  列表排序: 'Sort by',
  '{0}：{1}': '{0}: {1}',
  '倒过来（{0}）': 'Reverse ({0})',
  '回到按日期，新的在前': 'Back to date, newest first',
  '列表按什么排？': 'How should the list be sorted?',
  '现在{0}；再选一次同一种就倒过来。搜索结果总是新的在前':
    'Now sorted {0}. Pick the same one again to reverse it. Search results are always newest first',
  '{0}（{1}，现在）': '{0} ({1}, current)',
  '回车换成{0}': 'Enter switches to {0}',
  '；': '; ',
  '列表按会话折叠：一个会话一行': 'List by conversation: one line each',
  列表逐封列出: 'List message by message',

  // Import and export
  '导入了 {0} 封到「{1}」，正在放到服务器上': (n: number, box: string) =>
    `Imported ${plural(n, 'message')} into “${box}”; uploading to the server`,
  '导入了 {0} 封到「{1}」': (n: number, box: string) => `Imported ${plural(n, 'message')} into “${box}”`,
  '存了 {0} 封：{1}': (n: number, where: string) => `Saved ${plural(n, 'message')}: ${where}`,
  '「{0}」的 {1} 封存进了 {2}；{3} 封的正文取不到，没存': (box: string, n: number, where: string, failed: number) =>
    `Saved ${plural(n, 'message')} from “${box}” to ${where}; ${plural(failed, 'message')} left out (the text couldn’t be fetched)`,
  '「{0}」的 {1} 封存进了 {2}': (box: string, n: number, where: string) =>
    `Saved ${plural(n, 'message')} from “${box}” to ${where}`,

  // Remote images
  这封邮件没有远程图片: 'This message has no remote images',
  这封邮件没有发件人地址: 'This message has no sender address',
  '服务器没能确认这封信真是这个发件人发的，不能凭它把图片设成自动加载':
    'The server couldn’t confirm this message really comes from this sender, so it can’t be used to load images automatically',
  '以后谁的远程图片自动加载？': 'Whose remote images should load automatically from now on?',
  '设了图片代理，图片本来就经代理自动加载；名单留着，代理去掉以后用':
    'With an image proxy set, images already load automatically through it; the list is kept for when the proxy is removed',
  '直连加载，发件人能看到你的 IP 和打开的时间。服务器认证对不上的信照旧不加载':
    'They load directly, so the sender can see your IP and when you opened the message. Messages that fail the server’s checks still don’t load them',
  只是这个地址: 'Just this address',
  '@{0} 的所有人': 'Everyone at @{0}',
  这个域名和它下面的子域名: 'This domain and its subdomains',
  这个发件人的图片本来就不自动加载: 'This sender’s images don’t load automatically anyway',
  '还没有设成自动加载图片的发件人：看信时点“总是加载这个发件人的图片”':
    'No senders whose images load automatically yet: while reading, choose “Always load images from this sender”',
  这些发件人的远程图片自动加载: 'These senders’ remote images load automatically',
  '选一个，把它从名单上去掉': 'Pick one to take it off the list',
  这个域名的所有人: 'Everyone at this domain',
  // Used only inside the two sentences below.
  '{0} 的所有人': 'everyone at {0}',
  '以后 {0} 的远程图片自动加载': 'Remote images from {0} will load automatically from now on',
  '{0} 的远程图片以后不自动加载了': 'Remote images from {0} will no longer load automatically',

  // The conversation
  这封邮件没有别的往来: 'No other messages in this conversation',
  已经是会话里最新的一封: 'This is the newest message in the conversation',
  已经是会话里最早的一封: 'This is the oldest message in the conversation',

  // Invitations
  这封邮件不是会议邀请: 'This message is not a meeting invitation',
  会议已经取消了: 'The meeting has been cancelled',
  这封不用回复: 'This one needs no answer',
  '还没有设置 CalDAV 日历：设置 → 通讯录和日历同步': 'No CalDAV calendar set up yet: Settings → Contacts and calendar sync',
  // {0} is yoji's own text ("added to “X”").
  '会议{0}': 'Meeting: {0}',
  '没能放进日历：{0}': 'Couldn’t put it in the calendar: {0}',

  // Unsubscribing
  这封邮件还没打开: 'This message isn’t open yet',
  这封邮件没写怎么退订: 'This message doesn’t say how to unsubscribe',
  这个发件人: 'this sender',
  一键退订: 'One-click unsubscribe',
  'yoji 向 {0} 发一个退订请求，不打开网页，也不发邮件':
    'yoji sends an unsubscribe request to {0}, without opening a web page or sending an email',
  '已退订：{0} 收下了请求（有的列表要过几天才停）': 'Unsubscribed: {0} took the request (some lists take a few days to stop)',
  '{0}，可以再试试「打开退订网页」': '{0}. You can try “Open the unsubscribe page” instead',
  打开退订网页: 'Open the unsubscribe page',
  '在浏览器里打开 {0}，可能还要在网页上点一下确认': 'Opens {0} in the browser; you may still need to confirm on the page',
  写退订邮件: 'Write an unsubscribe email',
  '写好一封给 {0} 的信，你看过再发': 'Prepares a message to {0} for you to check and send',
  '退订「{0}」？': 'Unsubscribe from “{0}”?',
  '这封在垃圾邮件里：给真正的垃圾邮件退订，等于告诉对方这个地址有人看，直接删掉更好':
    'This message is in junk: unsubscribing from real spam tells the sender someone reads this address. Better to just delete it',
  '回车用第一种；退订以后已经收到的邮件不动': 'Enter uses the first way; mail already received stays as it is',

  // Encodings
  按邮件自己写的: 'As the message says',
  '不指定：邮件写了什么编码就用什么，没写就猜': 'None picked: the encoding the message names, or a guess if it names none',
  '简体中文 GBK / GB18030': 'Simplified Chinese GBK / GB18030',
  '大陆的旧邮件系统，标成别的或者没标': 'Older mail systems in mainland China, labelled wrongly or not at all',
  '繁体中文 Big5': 'Traditional Chinese Big5',
  港台: 'Hong Kong and Taiwan',
  '日文 Shift_JIS': 'Japanese Shift_JIS',
  '日文 EUC-JP': 'Japanese EUC-JP',
  '日文 ISO-2022-JP': 'Japanese ISO-2022-JP',
  '韩文 EUC-KR': 'Korean EUC-KR',
  '西欧 Windows-1252': 'Western European Windows-1252',
  '西里尔 Windows-1251': 'Cyrillic Windows-1251',
  '西里尔 KOI8-R': 'Cyrillic KOI8-R',
  '用哪种编码读这封邮件？': 'Read this message in which encoding?',
  '回车换成它：正文、标题、发件人和以后回复时引用的原文都跟着变':
    'Enter switches to it: the text, subject, sender and the quote in later replies all change with it',
  '{0}（现在）': '{0} (current)',
  '按 {0} 重新显示了': 'Shown again as {0}',
  按邮件自己写的编码显示: 'Shown in the encoding the message names',

  // s / S, o
  '下面屏幕上没有「{0}」': 'No “{0}” further down the screen',
  '上面屏幕上没有「{0}」': 'No “{0}” further up the screen',
  没有打开的邮件: 'No message is open',
  这一屏没有链接: 'No links on this screen',
  这个链接去的不是它写的网站: 'This link goes to a different site than it says',
  '链接上写的是 {0}，点了实际打开 {1}': 'The link says {0}, but opens {1}',
  不打开: 'Don’t open',
  '仍然打开 {0}': 'Open {0} anyway',

  // Sending
  '（没有主题）': '(no subject)',
  '（无主题）': '(no subject)',
  '正在发送「{0}」…': 'Sending “{0}”…',
  '「{0}」定在 {1} 发出。到时 yoji 要开着；在发件箱里（g o）可以改或取消':
    '“{0}” is scheduled: {1}. yoji needs to be open then; you can change or cancel it in the Outbox (g o)',
  '「{0}」{1} 秒后发出': (subject: string, n: number) => `“${subject}” will be sent in ${plural(n, 'second')}`,
  '撤回来了，改好再发': 'Taken back: change it and send again',
  '已发送「{0}」': 'Sent “{0}”',
  '「{0}」{1}。在发件箱里（g o），可以改了再发': '“{0}”: {1}. It’s in the Outbox (g o) to change and send again',
  '「{0}」没发出去。在发件箱里（g o），可以改了再发': '“{0}” wasn’t sent. It’s in the Outbox (g o) to change and send again',
  '「{0}」暂时没发出去（{1}），{2} 自动再试': '“{0}” wasn’t sent yet ({1}). Trying again: {2}',
  '暂时没发出去，{0} 自动再试：{1}': 'Not sent yet, trying again ({0}): {1}',
  只引用了选中的文字: 'Quoting only the selected text',
  定时发送: 'Send later',
  '回车定时 · 到时 yoji 要开着，关着的话下次打开时补发':
    'Enter to schedule · yoji needs to be open then; if it’s closed, the message goes the next time it opens',
  '或者写时间：20:00、明天 9:30、周五下午3点、11-05 14:00、2h': 'Or type a time: 20:00, tomorrow 9:30, fri 3pm, 11-05 14:00, in 2h',
  '{0} 发出（回车）': '{0} (Enter to schedule)',
  看不懂这个时间: 'Can’t read this time',

  // Test message
  '正在给 {0} 发测试信…': 'Sending a test message to {0}…',
  '{0}：发信服务器自己把信存进了已发送，yoji 以后不再另存':
    '{0}: the outgoing server files sent mail in Sent itself, so yoji won’t save its own copy any more',
  '{0}：服务器不存已发送，由 yoji 存一份': '{0}: the server doesn’t keep sent mail, so yoji saves a copy',
  '给哪个账号发测试信？': 'Send a test message to which account?',
  给自己发一封测试信: 'Send yourself a test message',

  // Templates
  '主题：{0}': 'Subject: {0}',
  纯文本: 'Plain text',
  '　': ' · ',
  '用哪个模板？': 'Which template?',
  '回车用 · Mod+回车 删除': 'Enter to use · Mod+Enter to delete',
  '删除模板「{0}」？': 'Delete the template “{0}”?',
  回车确认: 'Enter to confirm',
  '删除「{0}」': 'Delete “{0}”',
  存为模板: 'Save as template',
  '写名字回车，或者选一个覆盖': 'Type a name and press Enter, or pick one to replace',
  写名字回车: 'Type a name and press Enter',
  '覆盖「{0}」': 'Replace “{0}”',
  '模板的名字，比如：周报': 'Template name, e.g. Weekly report',
  '覆盖已有的「{0}」（回车）': 'Replace the existing “{0}” (Enter)',
  '存为「{0}」（回车）': 'Save as “{0}” (Enter)',
  '先按 c 写信，再用模板': 'Press c to write a message first, then use a template',
  在写信窗口里才能存为模板: 'Only a message being written can be saved as a template',

  // Redirect, receipts
  '重定向「{0}」': 'Redirect “{0}”',
  '原样转给别人：发件人、主题、正文都不变，对方回复会回给原发件人。立即发出，不进已发送。':
    'Passes it on as it is: the sender, subject and text stay the same, and replies go to the original sender. Sent at once, not kept in Sent.',
  '转给谁：地址，几个用逗号隔开': 'Redirect to: addresses, separated by commas',
  有地址看不懂: 'Some address can’t be read',
  '原样发给 {0}（回车发出）': 'Pass on as it is to {0} (Enter sends)',
  '、': ', ',
  '已原样转给 {0} 人': (n: number) => `Redirected to ${plural(n, 'person', 'people')}`,
  这封邮件没有要回执: 'This message doesn’t ask for a read receipt',
  '已给 {0} 发了已读回执': 'Sent a read receipt to {0}',
  这封邮件不发回执了: 'No read receipt will be sent for this message',

  // Outbox
  发件箱是空的: 'The Outbox is empty',
  '正在发送…': 'Sending…',
  '马上发出（还能撤回）': 'About to be sent (can still be undone)',
  '定时 {0}': 'Scheduled: {0}',
  '发件箱：等着发的和没发出去的邮件': 'Outbox: mail waiting to be sent, or that failed to send',
  '回车打开，改了再发（定时的会先取消定时）': 'Enter to open, change and send again (a scheduled one is unscheduled first)',
  '给 {0}　{1}': 'To {0} · {1}',
  '（没有收件人）': '(no recipients)',

  // Attachments
  这封邮件没有附件: 'This message has no attachments',
  '{0} 个附件已存到 {1}': (n: number, where: string) => `Saved ${plural(n, 'attachment')} to ${where}`,
  附件: 'Attachments',
  '回车打开 · Mod+回车 另存为': 'Enter to open · Mod+Enter to save as',
  另存为: 'Save as',
  '（没有名字）': '(no name)',
  '{0}　{1}': '{0} · {1}',
  '已存到 {0}': 'Saved to {0}',

  // Mail actions and undo
  '已标为已读 {0} 封': (n: number) => `Marked ${plural(n, 'message')} as read`,
  已标为已读: 'Marked as read',
  '已标为未读 {0} 封': (n: number) => `Marked ${plural(n, 'message')} as unread`,
  已标为未读: 'Marked as unread',
  '已加星标 {0} 封': (n: number) => `Starred ${plural(n, 'message')}`,
  已加星标: 'Starred',
  '已去掉星标 {0} 封': (n: number) => `Unstarred ${plural(n, 'message')}`,
  已去掉星标: 'Unstarred',
  '已删除 {0} 封': (n: number) => `Deleted ${plural(n, 'message')}`,
  已删除: 'Deleted',
  '已归档 {0} 封': (n: number) => `Archived ${plural(n, 'message')}`,
  已归档: 'Archived',
  '已移到垃圾邮件 {0} 封': (n: number) => `Moved ${plural(n, 'message')} to junk`,
  已移到垃圾邮件: 'Moved to junk',
  '已移回收件箱 {0} 封': (n: number) => `Moved ${plural(n, 'message')} back to the inbox`,
  已移回收件箱: 'Moved back to the inbox',
  '已移动 {0} 封': (n: number) => `Moved ${plural(n, 'message')}`,
  已移动: 'Moved',
  '已复制 {0} 封': (n: number) => `Copied ${plural(n, 'message')}`,
  // Also used for the clipboard.
  已复制: 'Copied',
  没有可以撤销的操作: 'Nothing to undo',
  '「{0}」已经无法撤销': '“{0}” can no longer be undone',
  '已撤销：{0}': 'Undone: {0}',
  已经在收件箱里了: 'Already in the inbox',
  已经在垃圾邮件里了: 'Already in junk',

  // Accounts
  这个账号没有这个文件夹: 'This account has no such folder',
  '删除哪个账号？': 'Remove which account?',
  '只删除这台电脑上的邮件、草稿和授权码，服务器上的邮件不受影响':
    'Only the mail, drafts and app password on this computer are deleted; mail on the server is not affected',
  '确定删除 {0}？': 'Remove {0}?',
  '删除 {0} 在本机的全部数据': 'Delete all data of {0} on this computer',
  '已删除账号 {0}': 'Removed the account {0}',
  '哪个账号的设置？': 'Settings of which account?',

  // Commands
  '这封邮件是从文件打开的，不在哪个文件夹里：先点上面的「导入到文件夹…」，才能回复、标记或移动':
    'This message was opened from a file and is in no folder: click “Import to folder…” above first to reply to, mark or move it',
  '通知已发出；点它会回到这封邮件，读了它通知会收起':
    'Notification sent; clicking it comes back to this message, and it goes away once the message is read',
  '通知没发出去：{0}': 'The notification wasn’t sent: {0}',
  下面没有未读邮件了: 'No more unread mail below',
  上面没有未读邮件了: 'No more unread mail above',
  '开机不再自动启动 yoji': 'yoji no longer starts at login',
  '开机会自动启动 yoji，不弹窗口，留在后台收信': 'yoji starts at login, without a window, getting mail in the background',
  'yoji 已经是默认邮件程序': 'yoji is already the default mail app',
  '开始记录按键（写进 sync.log，不记打的字）；F1 再执行一次停止':
    'Logging keys (to sync.log, not what is typed); F1 again to stop',
  按键记录已停止: 'Key logging stopped',
  先打开一个账号里的文件夹: 'Open a folder of an account first',
  '正文还没取下来，等一下再打印': 'The text isn’t here yet; print again in a moment',
  '没能打印：{0}': 'Couldn’t print: {0}',
  '没有这个命令：{0}': 'No such command: {0}',
  '{0}（{1}）': '{0} ({1})',
  回车选: 'Enter to pick',
  回车打开: 'Enter to open',

  // Clipboard
  '已复制这封邮件（信头和正文）': 'Copied this message (headers and text)',
  '已复制邮件链接，在别处点开会回到这封邮件': 'Copied the message link; clicking it elsewhere comes back to this message',
  '已复制这封邮件的源码（{0}）': 'Copied this message’s source ({0})',
  '复制失败：{0}': 'Couldn’t copy: {0}',
  复制失败: 'Couldn’t copy',
  已复制链接地址: 'Copied the link address',
  '已复制 {0}': 'Copied {0}',

  // The mail menu
  接着写: 'Keep writing',
  打开: 'Open',
  在新窗口打开: 'Open in a new window',
  回复: 'Reply',
  回复全部: 'Reply all',
  转发: 'Forward',
  '作为附件转发这 {0} 封': (n: number) => `Forward these ${plural(n, 'message')} as attachments`,
  作为附件转发: 'Forward as attachment',
  '重定向…': 'Redirect…',
  作为新邮件编辑: 'Edit as new message',
  '存为 .eml 文件（{0} 封）…': (n: number) => `Save as .eml files (${plural(n, 'message')})…`,
  '存为 .eml 文件…': 'Save as .eml file…',
  标为未读: 'Mark as unread',
  标为已读: 'Mark as read',
  去掉星标: 'Unstar',
  加星标: 'Star',
  归档: 'Archive',
  '移动到…': 'Move to…',
  '复制到…': 'Copy to…',
  不是垃圾邮件: 'Not junk',
  删除: 'Delete',
  '打印… / 存为 PDF': 'Print… / Save as PDF',
  复制为文字: 'Copy as text',
  '复制源码（.eml）': 'Copy source (.eml)',
  复制邮件链接: 'Copy message link',
  '把发件人加到通讯录…': 'Add the sender to contacts…',

  // Message display
  '看 HTML': 'Show HTML',
  看纯文本: 'Show plain text',
  '展开 / 收起引用的旧邮件': 'Show / hide quoted earlier mail',
  加载远程图片: 'Load remote images',
  这个发件人的图片不再自动加载: 'Stop loading this sender’s images automatically',
  '打开链接（标字母）': 'Open a link (by letters)',
  '在这封邮件里找…': 'Find in this message…',
  '放大（现在 {0}%）': 'Zoom in (now {0}%)',
  缩小: 'Zoom out',
  恢复原来的大小: 'Actual size',
  '乱码？换一种编码…': 'Garbled? Try another encoding…',
  '邮件正文：原来的大小': 'Message text: actual size',
  '邮件正文：{0}%': 'Message text: {0}%',

  // The ⋯ menu
  '退订…': 'Unsubscribe…',
  '附件：打开 / 另存为…': 'Attachment: open / save as…',
  '附件：全部存到…': 'Attachments: save all to…',

  // In the message's text and header
  打开链接: 'Open link',
  复制链接地址: 'Copy link address',
  复制: 'Copy',
  引用这段回复: 'Reply quoting this',
  引用这段回复全部: 'Reply all quoting this',
  '写信给 {0}': 'Write to {0}',
  复制邮箱地址: 'Copy address',
  '加到通讯录…': 'Add to contacts…',
  找这个人发来的邮件: 'Find mail from this person',
  找发给这个人的邮件: 'Find mail to this person',

  // Folders
  全部标为已读: 'Mark all as read',
  运行过滤规则: 'Run filters',
  '清空{0}…': 'Empty {0}…',
  '在「{0}」里新建文件夹…': 'New folder in “{0}”…',
  '新建文件夹…': 'New folder…',
  '改名…': 'Rename…',
  '删除文件夹…': 'Delete folder…',
  '导入邮件（.eml / mbox）…': 'Import mail (.eml / mbox)…',
  '把文件夹存为 mbox…': 'Save folder as mbox…',
  '已经有「{0}」了': '“{0}” already exists',
  '在「{0}」里新建文件夹': 'New folder in “{0}”',
  新建文件夹: 'New folder',
  '文件夹建在服务器上，别的客户端也看得到': 'The folder is made on the server, so other mail apps see it too',
  文件夹的名字: 'Folder name',
  '已新建文件夹「{0}」': 'Created the folder “{0}”',
  '没能新建文件夹：{0}': 'Couldn’t create the folder: {0}',
  先打开一个文件夹: 'Open a folder first',
  '「{0}」是邮箱自带的文件夹，不能改名': '“{0}” is a built-in folder and can’t be renamed',
  '「{0}」是邮箱自带的文件夹，不能删除': '“{0}” is a built-in folder and can’t be deleted',
  '给「{0}」改名': 'Rename “{0}”',
  里面的邮件和文件夹跟着走: 'The mail and folders in it go with it',
  新的名字: 'New name',
  '已改名为「{0}」': 'Renamed to “{0}”',
  '没能改名：{0}': 'Couldn’t rename: {0}',
  '确定删除文件夹「{0}」？': 'Delete the folder “{0}”?',
  '里面的 {0} 封邮件会从服务器上一起删掉，不能撤销': (n: number) =>
    `The ${plural(n, 'message')} in it will be deleted from the server too. This can’t be undone`,
  '文件夹是空的；删除不能撤销': 'The folder is empty; deleting it can’t be undone',
  取消: 'Cancel',
  '删除「{0}」和里面的 {1} 封邮件': (name: string, n: number) => `Delete “${name}” and the ${plural(n, 'message')} in it`,
  '已删除文件夹「{0}」': 'Deleted the folder “{0}”',
  '没能删除：{0}': 'Couldn’t delete: {0}',
  只有已删除和垃圾邮件可以清空: 'Only trash and junk can be emptied',
  '「{0}」已经是空的': '“{0}” is already empty',
  '确定清空「{0}」？': 'Empty “{0}”?',
  '里面的邮件（这里看得到 {0} 封，服务器上更早的也算）会彻底删除，不能撤销': (n: number) =>
    `The mail in it (${plural(n, 'message')} here, plus any older ones on the server) will be deleted for good. This can’t be undone`,
  '彻底删除「{0}」里的全部邮件': 'Delete all mail in “{0}” for good',
  '正在清空「{0}」…': 'Emptying “{0}”…',
  '已清空「{0}」': 'Emptied “{0}”',
  '没能清空：{0}': 'Couldn’t empty: {0}',
  '「{0}」里没有未读的': 'Nothing unread in “{0}”',
  '「{0}」的 {1} 封已全部标为已读': (name: string, n: number) => `Marked ${plural(n, 'message')} in “${name}” as read`,
  '过滤规则：{0}': 'Filters: {0}',
  '「{0}」里没有过滤规则要处理的邮件': 'No mail in “{0}” for the filters to act on',
  '过滤规则处理了「{0}」的 {1} 封': (name: string, n: number) => `Filters acted on ${plural(n, 'message')} in “${name}”`,

  // The account's menu
  打开收件箱: 'Open inbox',
  '账号设置…': 'Account settings…',
  '重新输入授权码…': 'Enter the app password again…',
  '重新登录…': 'Sign in again…',
  '删除账号…': 'Remove account…',

  // The settings button's menu
  '设置…': 'Settings…',
  '添加账号…': 'Add account…',
  '图片代理…': 'Image proxy…',
  '图片自动加载的发件人…': 'Senders whose images load automatically…',
  '本地数据加密…': 'Local data encryption…',
  '加密密钥…': 'Encryption keys…',
  '通讯录和日历同步…': 'Contacts and calendar sync…',
  '检查更新…': 'Check for updates…',
  '打开 .eml 文件…': 'Open .eml file…',
  立即同步: 'Sync now',
  收起预览: 'Hide preview',
  显示预览: 'Show preview',
  '全部命令…': 'All commands…',
  键位一览: 'All keys',
  '退出 yoji': 'Quit yoji',
} satisfies Dict
