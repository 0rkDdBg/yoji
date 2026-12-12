import { plural, type Dict } from '../i18n'

/** Messages never shown in the window:
 *  - text that goes into a message (the subject and body of an invitation
 *    response, the test mail);
 *  - lines written only to sync.log;
 *  - titles and filter names of the system's file dialogs and windows (set in
 *    Rust, never passed through the window);
 *  - the print page's list separator;
 *  - the Chinese half of code that already chooses English with `en()`. */
export const skip = [
  // compose.rs: subject and body of an invitation response, the test mail
  '{0}：{1}',
  // compose.rs, files.rs, attachments.rs, contacts.rs: file dialogs
  '邮件',
  '把这 {0} 封邮件存到…',
  '导入邮件',
  // commands.rs: Chinese halves of `if en()`
  '移动到「{0}」',
  '复制到「{0}」',
  '{0}（{1} 封）',
  '全部标为已读（{0} 封）',
  // state.rs: sync.log only
  '界面',
  'NOOP 测试',
  '过滤规则没能运行：{0}',
  '{0} 账号 {1} {2}{3}\n',
  '「{0}」',
  // print.rs: between names on the print page
  '、',
]

export default {
  // compose.rs
  没有这个账号: 'No such account',
  这个账号没有在同步: 'This account isn’t syncing',
  '取原文失败：{0}': 'Couldn’t fetch the message: {0}',
  还没有添加账号: 'No account added yet',
  没有选中邮件: 'No message selected',
  '不认识的写信方式 {0}': 'Unknown way of writing: {0}',
  这个账号没有这个发件地址: 'This account has no such sending address',
  没有收件人: 'No recipients',
  '没发出去：{0}': 'Not sent: {0}',
  '试了几次都没发出去：{0}': 'Not sent after several tries: {0}',
  已撤回: 'Sending undone',
  '发信服务器拒绝登录：{0}。请确认授权码，并在网页版设置里开启 SMTP 服务':
    'The sending server refused the login: {0}. Check the app password, and turn on SMTP in the webmail settings',
  '收件人 {0} 被拒收，没发出去：{1}': 'Recipient {0} was refused, not sent: {1}',
  '不确定发出去没有（{0}）。先去「已发送」看看或问问收件人，再决定要不要重发':
    'Not sure whether it went out ({0}). Look in “Sent” or ask the recipients before sending it again',
  '这个账号没有发信服务器，或还没登录': 'This account has no sending server, or isn’t signed in yet',
  还没有收件人: 'No recipients yet',
  这个时间已经过去了: 'That time has already passed',
  '不认识的答复：{0}': 'Unknown answer: {0}',
  这封邮件里没有会议邀请: 'This message has no meeting invitation',
  '邀请里没写组织者，回复不了': 'The invitation names no organizer, so it can’t be answered',
  这封邮件里没有日历: 'This message has no calendar',
  '存不了：{0}': 'Can’t save: {0}',
  '打不开：{0}': 'Can’t open: {0}',
  '已经在发了，撤不回来': 'Already being sent, too late to take it back',
  '已经发出去了，撤不回来': 'Already sent, too late to take it back',
  '到点时这个账号还没登录，没发出去': 'The account wasn’t signed in when the time came, so it wasn’t sent',
  附件: 'Attachment',
  '「{0}」是文件夹，请先压缩成一个文件': '“{0}” is a folder: compress it into one file first',
  '读不了「{0}」：{1}': 'Can’t read “{0}”: {1}',
  '加上「{0}」附件就超过 35 MB 了，服务器可能拒收；大文件请用网盘分享':
    'With “{0}” the attachments come to more than 35 MB, which the server may refuse; share big files through cloud storage instead',
  '「{0}」不是能放进正文的图片（PNG、JPEG、GIF、WebP、BMP）':
    '“{0}” isn’t an image that can go in the text (PNG, JPEG, GIF, WebP, BMP)',
  '「{0}」是可以直接运行的文件，yoji 不替你打开；要用的话先另存为，确认来源再说':
    '“{0}” is a file that runs when opened, so yoji won’t open it. To use it, save it first and make sure where it came from',
  '其他发件地址第 {0} 行「{1}」不是邮件地址': 'Other addresses, line {0}: “{1}” isn’t an email address',

  // commands.rs
  网络还没准备好: 'The network isn’t ready yet',
  '这个邮箱不能用密码登录，要在浏览器里登录': 'This address can’t sign in with a password: sign in in the browser',
  请填写服务器设置: 'Fill in the server settings',
  '请填写 IMAP 服务器和用户名': 'Fill in the IMAP server and user name',
  这个邮箱已经添加过了: 'This address has already been added',
  // Used in 登录被拒绝 below when the provider has no specific name for it.
  密码: 'password',
  账号没存上: 'The account wasn’t saved',
  不能不加密登录: 'Can’t sign in without encryption',
  '连不上 {0}:{1}：{2}。Proton Mail Bridge 开着吗？': 'Can’t reach {0}:{1}: {2}. Is Proton Mail Bridge running?',
  '连不上 {0}：{1}': 'Can’t reach {0}: {1}',
  '登录被拒绝：{0}。请确认填的是{1}，并且已经开启了 IMAP':
    'Login refused: {0}. Check that you entered the {1}, and that IMAP is turned on',
  '邮件服务器不认这次登录：{0}。登录的是不是这个邮箱？IMAP 开着吗？':
    'The mail server didn’t accept this sign-in: {0}. Did you sign in to this address? Is IMAP turned on?',
  '登录时出错：{0}': 'Error while signing in: {0}',
  这个邮箱不用浏览器登录: 'This address doesn’t sign in in the browser',
  '先填 {0} 的 client ID': 'Fill in the client ID for {0} first',
  '打不开浏览器：{0}': 'Can’t open the browser: {0}',
  请填写邮箱地址: 'Fill in the email address',
  '{0} 的服务器没搜成：{1}': 'The server of {0} couldn’t search: {1}',
  '{0} 的服务器一分半钟没有回答': 'The server of {0} didn’t answer for a minute and a half',
  '不认识的拼音方式 {0}': 'Unknown pinyin mode {0}',
  这封邮件不支持一键退订: 'This message doesn’t offer one-click unsubscribe',
  联网的功能没能启动: 'Networking didn’t start',
  '退订没成功：{0}': 'Unsubscribing failed: {0}',
  '取正文失败：{0}': 'Couldn’t fetch the body: {0}',
  服务器没有返回正文: 'The server sent no body',
  '写不进剪贴板：{0}': 'Can’t write to the clipboard: {0}',
  '不认识的复制方式 {0}': 'Unknown way of copying: {0}',
  '不认识的编码 {0}': 'Unknown encoding {0}',
  这封邮件已经不在了: 'This message is gone',
  // Used with the folder kinds below.
  '这个账号没有{0}文件夹': 'This account has no {0} folder',
  已删除: 'Trash',
  归档: 'Archive',
  垃圾邮件: 'Junk',
  收件: 'Inbox',
  没有选目标文件夹: 'No folder picked to go to',
  邮件不能移到另一个账号的文件夹: 'Mail can’t be moved to another account’s folder',
  邮件不能复制到另一个账号的文件夹: 'Mail can’t be copied to another account’s folder',
  '不认识的操作 {0}': 'Unknown action {0}',
  '规则文件里还没有过滤规则（[[filter]]）': 'The rules file has no filters yet ([[filter]])',
  这个账号没有在运行: 'This account isn’t running',
  '服务器一直没有答复，过一会儿同步完再看': 'The server didn’t answer. Look again in a while, once it has synced',
  '打不开这个链接：{0}': 'Can’t open this link: {0}',
  'mailto 链接由写信窗口打开': 'mailto links open in the composer',
  '不允许打开 {0}: 链接': '{0}: links aren’t allowed',
  '系统设置没有允许 yoji 发通知': 'The system’s settings don’t allow yoji to show notifications',

  // state.rs
  '{0}（{1} 秒后重试）': (error: string, n: string) => `${error} (retrying in ${plural(+n, 'second')})`,
  '正在测 {0} 的 NOOP，约一分钟…': 'Testing NOOP on {0}, about a minute…',
  '{0}：{1}（详情在 sync.log）': '{0}: {1} (details in sync.log)',
  没有保存的密码: 'No saved password',
  没有保存的登录凭据: 'No saved sign-in',
  '过滤规则：{0}': 'Filters: {0}',
  '系统设置没有允许 yoji 发通知，新邮件只能在窗口里提示':
    'The system’s settings don’t allow yoji to show notifications: new mail can only be shown in the window',
  '新邮件通知没发出去：{0}': 'The new-mail notification wasn’t shown: {0}',

  // files.rs
  这个文件已经关掉了: 'This file has been closed',
  '「{0}」打不开：{1}': 'Can’t open “{0}”: {1}',
  '「{0}」太大了（{1} MB）': '“{0}” is too big ({1} MB)',
  '「{0}」读不了：{1}': 'Can’t read “{0}”: {1}',
  'yoji 还没准备好，稍后再打开': 'yoji isn’t ready yet: open it again in a moment',
  '「{0}」里有 {1} 封邮件：在侧栏的文件夹上点右键，「导入邮件…」把它们放进去再看': (name: string, n: string) =>
    `“${name}” holds ${plural(+n, 'message')}: right-click a folder in the sidebar and choose “Import mail…” to put them there, then read them`,
  '「{0}」存不了：{1}': 'Can’t save “{0}”: {1}',
  '建不了文件：{0}': 'Can’t create the file: {0}',
  '写不进去：{0}': 'Can’t write to it: {0}',
  文件里没有邮件: 'No mail in the file',

  // attachments.rs
  这封邮件的正文还没取到: 'This message’s body isn’t here yet',
  没有这个附件: 'No such attachment',
  这个附件读不出来: 'This attachment can’t be read',
  这封邮件没有附件: 'This message has no attachments',
  '「{0}」（{1}）没法在这里看，可以打开或另存为': '“{0}” ({1}) can’t be shown here: open it or save it',
  '「{0}」太大了，打开来看吧': '“{0}” is too big to show here: open it instead',
  '拖不出去：{0}': 'Can’t drag it out: {0}',
  拖不出去: 'Can’t drag it out',

  // contacts.rs
  通讯录里还没有人: 'No contacts yet',

  // resend.rs
  这个账号还不能发信: 'This account can’t send mail yet',
  '收件人：{0}': 'Recipients: {0}',
  '这封邮件没有 Message-ID': 'This message has no Message-ID',

  // solo.rs
  这封邮件已经不在这里了: 'This message is no longer here',
  '开不了新窗口：{0}': 'Can’t open a new window: {0}',

  // print.rs
  这封邮件的正文还没取下来: 'This message’s body isn’t here yet',
  '没能打开打印窗口：{0}': 'Couldn’t open the print window: {0}',

  // web.rs
  没有能打开网页的应用: 'No app is set to open web pages',
} satisfies Dict
