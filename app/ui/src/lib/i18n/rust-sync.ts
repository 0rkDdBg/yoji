import type { Dict } from '../i18n'

/** Messages never shown in the window: notes written only to sync.log (the
 *  sync's `note`, the inbox watcher's, and the NOOP probe's report except its
 *  last line), the NOOP probe's test mail, folder names that identify special
 *  folders and search words (data), file names and subjects that go into a
 *  message, and the Chinese half of code that already chooses English. */
export const skip = [
  // yoji-sync/account.rs: notes, sync.log only
  '服务器会自己把发出的邮件存进已发送，yoji 不再另存',
  '服务器不保存发出的邮件，以后由 yoji 存进已发送',
  '已发送里有 {0} 封重复（服务器也存了一份），删掉 yoji 存的那份',
  '{0} 条 FETCH 回应没有 UID 或 FLAGS',
  '服务器说有 {0} 封，UID FETCH 1:{1} 只列出 {2} 封',
  '补取 {0} 封之前没取到的邮件：UID {1}',
  '{0} 在捞回名单上，但服务器的认证结果对不上这个发件人（可能是冒充的），没捞：{1}',
  '{0} 封重复：本机移过来的同时别处也移了一份，删掉多的',
  'UID {0} 要了没给，少要几项再试（{1}）',
  '用 {0} 取到了 {1} 封',
  'UID {0} 的头部被服务器拒绝：{1}',
  '服务器没有搜这个文件夹：{0}',
  // yoji-sync/watcher.rs: notes, sync.log only
  '收件箱观察连接登录被拒，不再重试：{0}',
  '收件箱观察连接断开：{0}；{1} 秒后重连',
  // yoji-sync/outbox.rs: file names of attachments and forwarded messages,
  // and a forward's subject, which go into the message. 附件{0} is the
  // Chinese half of `english()`.
  '附件{0}',
  '邮件',
  '{0}（共 {1} 封）',
  // yoji-sync/probe.rs: all report lines but the last, sync.log only
  '（什么都没报）',
  '状态 {0}',
  '，',
  '  {0} 秒，NOOP 报了：{1}',
  '  {0} 秒内 NOOP 没报{1}',
  '{0} 秒',
  '30 秒内没看到',
  '出错（{0}）',
  '{0}多久能看到：NOOP（一直选中）{1}；每次重新 SELECT {2}；STATUS {3}',
  '观察连接选中收件箱：{0} 封',
  '第一次 NOOP：{0}',
  '另一条连接放进一封测试信（已读），APPENDUID {0}',
  '新邮件',
  '另一条连接给测试信加星标',
  '标记变化',
  '另一条连接删掉测试信',
  '删除',
  // yoji-sync/probe.rs: the test mail
  "Message-ID: <yoji-noop-{0}@yoji.invalid>\r\nDate: {1}\r\nFrom: yoji <noop-test@yoji.invalid>\r\nSubject: =?utf-8?b?{2}?=\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nyoji 测试 163 会不会通过 NOOP 报新邮件，几十秒后自动删掉。\r\n",
  'yoji NOOP 测试（会自动删掉）',
  // yoji-sync/roles.rs, yoji-store/search.rs: folder names that identify a
  // special folder, and words that search for one (data)
  '收件箱',
  '已发送',
  '已发送邮件',
  '发件箱',
  '草稿箱',
  '草稿',
  '已删除',
  '已删除邮件',
  '废件箱',
  '垃圾桶',
  '垃圾邮件',
  '垃圾箱',
  '归档',
  '存档',
  // yoji-store/mailbox.rs: 163's own folders (data)
  '广告邮件',
  '订阅邮件',
  // yoji-search/query.rs: search words (data)
  '发件人',
  '发件',
  '发',
  '收件人',
  '收件',
  '收',
  '标题',
  '主题',
  '正文',
  '文件夹',
  '在',
  '是',
  '有',
  '之前',
  '早于',
  '之后',
  '晚于',
  '未读',
  '已读',
  '星标',
  '加星',
  '附件',
]

export default {
  // yoji-sync: folder changes, resending, the account's commands
  '没连上服务器，连上以后再试': 'Not connected to the server; try again once connected',
  这个账号没有在运行: 'This account isn’t running',
  '和服务器的连接断了，连上以后再试': 'The connection to the server was lost; try again once it’s back',
  文件夹要有名字: 'The folder needs a name',
  '文件夹的名字里不能有「{0}」': 'A folder name can’t contain “{0}”',
  上一级文件夹已经不在了: 'The parent folder is no longer there',
  '已经有「{0}」了': '“{0}” already exists',
  这个文件夹已经不在了: 'This folder is no longer there',
  '收件箱、已发送这些文件夹不能改名': 'Special folders such as Inbox and Sent can’t be renamed',
  '收件箱、已发送这些文件夹不能删': 'Special folders such as Inbox and Sent can’t be deleted',
  '里面还有文件夹，先删掉或移走它们': 'It has folders inside; delete or move them first',
  只有已删除和垃圾邮件可以清空: 'Only Trash and Junk can be emptied',
  服务器没让打开这个文件夹: 'The server wouldn’t open this folder',
  没有选中邮件: 'No message selected',
  没有这个账号: 'No such account',
  还没有收件人: 'No recipients yet',
  这封邮件的原文还没取到: 'This message hasn’t been downloaded in full yet',
  这封邮件没有要回执: 'This message doesn’t ask for a read receipt',

  // Labels of queued actions, shown in toasts (“… couldn’t be synced”,
  // “Undone: …”)
  存到已发送: 'Save to Sent',
  导入邮件: 'Import messages',
  保存草稿到服务器: 'Save draft to the server',

  // yoji-sync/junk.rs: the rules file's never_junk list, shown in the settings
  // window
  捞回名单里有一条是空的: 'An entry in never_junk is empty',
  '“{0}” 要以发件人开头：完整地址，或者 @域名': '“{0}” must start with the sender: a full address, or @domain',
  '“{0}” 里的 {1} 看不懂：条件写成 邮件头:值，前面加 - 是「不含」':
    'Can’t read {1} in “{0}”: write a condition as header:value, with a - in front for “doesn’t contain”',

  // yoji-sync/probe.rs: the report's last line, shown in a notice
  '结论：NOOP 报新邮件 {0}；报标记变化 {1}；报删除 {2}':
    'Result: NOOP reports new mail: {0}; flag changes: {1}; deletions: {2}',
  '会（{0} 秒）': 'yes ({0} s)',
  不会: 'no',
  '服务器没给 APPENDUID，测试信没法自动删，标题是「yoji NOOP 测试（会自动删掉）」':
    'The server gave no APPENDUID, so the test message can’t be deleted automatically; its subject is “yoji NOOP 测试（会自动删掉）”',
  '测试中断：{0}': 'Test stopped: {0}',

  // yoji-store
  '「{0}」不是邮箱地址': '“{0}” is not an email address',
  名字和邮箱至少写一个: 'Give a name or an email address',
  分组的名字是空的: 'The group name is empty',
  '不认识的 DAV 种类：{0}': 'Unknown DAV kind: {0}',

  // yoji-search: errors in the search query
  'is:{0} 不认识，可以用 unread、read、starred': 'Unknown is:{0}; use unread, read or starred',
  'has:{0} 不认识，可以用 has:attachment': 'Unknown has:{0}; use has:attachment',
  '{0} 不是日期，可以写 2026-10-18、2026-10 或 7d': '{0} isn’t a date; write 2026-10-18, 2026-10 or 7d',
} satisfies Dict
