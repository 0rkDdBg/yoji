import type { Dict } from '../i18n'

/** Messages never shown in the window:
 *  - values joined to other messages by a colon (`{0}：{1}`, where each part
 *    has its own English);
 *  - the list separator `、`, which the English below replaces;
 *  - text that goes into a message (reply and forward headers, whose Chinese
 *    half the Rust side chooses with `english()`, and the read receipt);
 *  - data (subject prefixes, the Chinese date format);
 *  - output of the release tool (yoji-release) and the developer tool
 *    (yoji-probe) in the terminal. */
export const skip = [
  // yoji-ctl: folder names yoji-cli accepts.
  '所有邮件',
  '星标邮件',
  // yoji-cli: sync.log only.
  'yoji-cli 连服务器（yoji 没开着）',
  // yoji-update, yoji-dav, yoji-fetch: an error and its cause.
  '{0}：{1}',
  // yoji-crypto: the separator between recipients.
  '、',
  // yoji-update: packing a release (yoji-release).
  '打不了包 {0}：{1}',
  '{0} 不是文件',
  // yoji-compose: text that goes into the message.
  '{0}年{1}月{2}日 {3}:{4}',
  '回复',
  '答复',
  '转发',
  '回覆',
  '，',
  '对方',
  '{0}，{1} 写道：',
  '{0} 写道：',
  '---------- 转发的邮件 ----------',
  '\n\n附件：',
  '{0}：',
  '发件人',
  '日期',
  '收件人',
  '抄送',
  '主题',
  '已读：',
  '你发给 {0} 的邮件「{1}」已经被打开。\n\nThe message you sent to {0} with the subject "{1}" was displayed. This does not say it was read or understood.\n',
  // yoji-probe: a search term.
  '发票',
]

export default {
  // yoji-update
  '找不到正在跑的 yoji 在哪：{0}': 'Can’t find where the running yoji is: {0}',
  '这个 yoji 不是从 .app 里跑的，没法自己换成新的': 'This yoji isn’t running from a .app, so it can’t replace itself with the new one',
  '解不开下载的包：{0}': 'Can’t unpack the download: {0}',
  '下载的包里没有 .app': 'There’s no .app in the download',
  '下载的包里没有程序文件': 'There’s no program file in the download',
  '去不掉上次留下的 {0}：{1}': 'Can’t remove {0}, left from last time: {1}',
  '挪不开现在的 yoji（{0}）': 'Can’t move the current yoji out of the way ({0})',
  '新的放不进去（{0}），旧的放回原处了': 'Can’t put the new one in place ({0}); the old one is back where it was',
  '{0} 没有上一层': '{0} has no parent folder',
  '{0} 里不让写（{1}）：把 yoji 放到自己能改的地方，或者手动换':
    'Can’t write in {0} ({1}): move yoji to a place you can change, or replace it by hand',
  '连不上更新地址：{0}': 'Can’t reach the update address: {0}',
  '更新地址上没有东西（404）': 'Nothing at the update address (404)',
  '更新地址回了 {0}': 'The update address answered {0}',
  '新版本没有这个平台（{0}）的包': 'The new version has no build for this platform ({0})',
  '下载的文件签名对不上，可能被改过，没有装':
    'The download’s signature doesn’t match; it may have been tampered with, so it wasn’t installed',
  '看不懂版本号「{0}」': 'Can’t make sense of the version number “{0}”',
  超时了: 'Timed out',
  '更新地址上的 latest.json 看不懂：{0}': 'Can’t make sense of latest.json at the update address: {0}',
  '看不懂下载地址：{0}': 'Can’t make sense of the download address: {0}',
  '下载的文件大得不对劲，没有下': 'The download is suspiciously large; not downloaded',
  '下载的文件大得不对劲，没有下完': 'The download is suspiciously large; stopped downloading',
  '这份 yoji 里的更新公钥坏了：{0}': 'This yoji’s update public key is broken: {0}',

  // yoji-crypto
  这台电脑上没有能解开它的私钥: 'No private key on this computer can decrypt it',
  '解密失败：{0}': 'Decryption failed: {0}',
  '没有 {0} 自己的密钥，签不了名也加不了密': 'You have no key of your own for {0}, so it can’t be signed or encrypted',
  '没有这些收件人的公钥，没法加密：{0}': (list: string) =>
    `No public key for these recipients, so it can’t be encrypted: ${list.split('、').join(', ')}`,
  口令不对: 'Wrong passphrase',
  '读不出密钥：{0}': 'Can’t read the key: {0}',
  '密钥的自签名不对：{0}': 'The key’s self-signature doesn’t verify: {0}',
  里面没有密钥: 'There’s no key in it',
  '签名读不出来：{0}': 'Can’t read the signature: {0}',
  '读不出加密的内容：{0}': 'Can’t read the encrypted content: {0}',
  '签名失败：{0}': 'Signing failed: {0}',
  '加密失败：{0}': 'Encryption failed: {0}',
  '验不了签名：{0}': 'Can’t check the signature: {0}',
  '读不出来：{0}': 'Can’t read it: {0}',
  '钥匙串里没有能解开它的证书私钥（{0}）': 'No certificate private key in the keychain can decrypt it ({0})',
  '钥匙串里没有 {0} 的 S/MIME 证书和私钥': 'No S/MIME certificate and private key for {0} in the keychain',
  'S/MIME 签名失败：{0}': 'S/MIME signing failed: {0}',
  'S/MIME 加密失败：{0}': 'S/MIME encryption failed: {0}',
  '这个版本的 yoji 不支持 S/MIME（目前只有 macOS 版支持）':
    'This version of yoji doesn’t support S/MIME (only the macOS version does for now)',

  // yoji-dav
  '看不懂服务器给的地址：{0}': 'Can’t make sense of the address the server gave: {0}',
  '日历不让放这个会议，里面也没找到同一个会议': 'The calendar won’t take this event, and doesn’t have it already',
  '本地数据库出错：{0}': 'Local database error: {0}',
  '看不懂这个地址：{0}': 'Can’t make sense of this address: {0}',
  '登录不上（{0}）：用户名或密码不对，或者这个服务器要单独的密码（应用专用密码、授权码），或者没开通讯录/日历同步':
    'Can’t sign in ({0}): the user name or password is wrong, or this server wants a separate password (an app-specific password or app password), or contacts/calendar sync isn’t turned on',
  服务器上的已经被改过了: 'It was changed on the server in the meantime',
  '服务器上没有这个地址（404）': 'Nothing at this address on the server (404)',
  '服务器回了 {0}': 'The server answered {0}',
  '服务器回了 {0}：{1}': 'The server answered {0}: {1}',
  连接超时: 'Connection timed out',
  '服务器让跳转（{0}），但没说去哪': 'The server redirected ({0}) without saying where to',
  服务器跳转太多次: 'Too many redirects from the server',
  '{0} 不像 WebDAV 服务器（{1} 回了 {2}）': '{0} doesn’t look like a WebDAV server ({1} answered {2})',
  通讯录: 'address book',
  日历: 'calendar',
  '要 https:// 开头的地址：{0}': 'The address must start with https://: {0}',
  默认: 'Default',
  '{0} 上没找到{1}': 'Found no {1} at {0}',
  '{0} 什么也没回': '{0} returned nothing',
  '{0} 没说用户在哪（current-user-principal）': '{0} didn’t say where the user is (current-user-principal)',
  '{0} 没说{1}在哪（{2}）': '{0} didn’t say where the {1} is ({2})',
  '{0} 下面没有{1}': 'No {1} under {0}',
  '服务器回的 XML 读不懂：{0}': 'Can’t read the XML the server returned: {0}',
  '服务器回的不是 multistatus，而是 {0}': 'The server returned {0}, not multistatus',

  // yoji-fetch
  '{0} 指向本机或局域网': '{0} points to this computer or the local network',
  '看不懂这个代理地址：{0}': 'Can’t make sense of this proxy address: {0}',
  '不支持 {0} 代理，用 http:// 或 socks5://': 'No support for {0} proxies; use http:// or socks5://',
  '要写上代理的地址和端口，比如 127.0.0.1:7890': 'Write the proxy’s address and port, such as 127.0.0.1:7890',
  '要写上代理的端口，比如 socks5://127.0.0.1:7890': 'Write the proxy’s port too, such as socks5://127.0.0.1:7890',
  '代理地址只要协议、地址和端口':'A proxy address takes only a scheme, a host and a port',
  '地址在本机或局域网，不取': 'The address is on this computer or the local network; not fetched',
  '是追踪像素，不取': 'A tracking pixel; not fetched',
  拿到的不是图片: 'What came back isn’t an image',
  '拿到的不是图片（{0}）': 'What came back isn’t an image ({0})',
  'SVG 图片画不出来': 'Can’t draw the SVG image',
  '图片超过 {0} MB': 'The image is over {0} MB',
  超时: 'Timed out',
  跳转太多次: 'Too many redirects',
  '代理地址不对：{0}': 'The proxy address is wrong: {0}',
  '{0} 没给出地址': '{0} didn’t give an IP address',

  // yoji-compose
  '「{0}」不是有效的邮箱地址': '“{0}” isn’t a valid email address',
} satisfies Dict
