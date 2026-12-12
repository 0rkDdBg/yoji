// The Rust side's messages from app/src-tauri/src and crates/yoji-ctl:
// setup, settings, account sign-in, the credential store, updates, filters
// and rules, address books and calendars.
import { plural, type Dict } from '../i18n'

/** Messages never shown in the window:
 *  - text the Rust side already provides in English with `en()`/`pick`
 *    (this is its Chinese half);
 *  - text written to files and the registry (config file headers, template
 *    header lines);
 *  - text the system shows itself (native file dialogs, the dialog shown
 *    when the local data cannot be opened, the browser page after an OAuth
 *    sign-in);
 *  - joiners and `{0}：{1}` (each part is translated separately). */
export const skip = [
  // A path or name and its cause. Each part is translated separately.
  '{0}：{1}',
  // List separators inside other messages.
  '、',
  '」「',
  // The Chinese half. The English comes from Rust.
  'yoji：{0} 封新邮件',
  '移到「{0}」',
  '收到 {0} 封新邮件',
  '（这个会话 {0} 封未读）',
  '\n已从「{0}」移回收件箱',
  '在网页版 设置 → POP3/SMTP/IMAP 里开启 IMAP 服务，再新增一个授权码。不是登录密码。',
  '在 QQ 邮箱网页版 设置 → 账号（账户）→ POP3/IMAP/SMTP 服务 里开启 IMAP，按提示生成授权码。不是 QQ 密码。',
  '微软不让个人 Outlook 邮箱用密码登录 IMAP，要在浏览器里登录。',
  '用应用专用密码的话：Google 账号要先开两步验证，再打开 myaccount.google.com/apppasswords，起个名字（如 yoji）点「创建」，把显示的 16 个字母填在这里（中间的空格去掉）。不是 Google 密码。Gmail 要经代理才连得上，第一次同步的流量也走代理。',
  'Proton 邮箱经 Proton Mail Bridge 收发（付费套餐才有）。先装好 Bridge 并登录，在 Bridge 里打开这个邮箱的 IMAP/SMTP 设置，这里填 Bridge 给的密码，不是 Proton 的登录密码。Bridge 的端口改过的话，在下面的服务器设置里改。',
  // Native dialogs (crypto.rs, main.rs) and text shown only in them (the
  // error from vault.rs `open` is the startup dialog's text).
  'yoji 打不开本地数据',
  '本地数据是加密的，但{0}',
  '本地数据是加密的，但钥匙串里找不到它的密钥（io.github.0rkddbg.yoji 下的 data-key），没有它读不了。\n\n要从头来：退出后把 {0} 挪到别处，yoji 会从服务器重新同步邮件；只在本机的东西（没发出去的草稿、通讯录、回执记录这些）就没有了。',
  // The registry's description of yoji (Windows' default apps).
  'yoji 邮件',
  // Config file headers, and the names filled into them.
  '# yoji 的{0}。只写跟默认不同的项，保存即生效；设置窗口里改的也写在这里。\n# 每一项是什么、默认是多少：设置窗口里点「默认值」。\n\n',
  '# yoji 自带的默认值，只供参考，改这份没用：要改的项写进 {0}。\n\n',
  '界面设置',
  '规则',
  '键位',
  // A template file's header lines, read and written.
  '主题',
  '收件人',
  '抄送',
  '密送',
  '主题: {0}\n',
]

/** Nouns for `{0} 的{1}：{2}` (dav.rs). `{1}` is the name from `Kind::noun`
 *  (yoji-dav) as it arrives here, in Chinese or already translated. */
const DAV_NOUN: Record<string, string> = {
  通讯录: 'Address book',
  日历: 'Calendar',
  'address book': 'Address book',
  contacts: 'Address book',
  calendar: 'Calendar',
}

export default {
  // autoconfig.rs: providers recognized by their MX, named in the setup
  // window.
  网易企业邮箱: 'NetEase Enterprise Mail',
  网易免费企业邮: 'NetEase Free Enterprise Mail',
  腾讯企业邮: 'Tencent Exmail',
  阿里企业邮箱: 'Alibaba Mail',
  飞书邮箱: 'Feishu Mail',
  'Lark 邮箱': 'Lark Mail',

  // background.rs, default_app.rs: starting at login, the default mail app.
  'yoji 所在的路径不是合法的文字': 'The path yoji runs from is not valid text',
  找不到主目录: 'Can’t find the home folder',
  'reg.exe：{0}': 'reg.exe: {0}',
  没能写进注册表的启动项: 'Couldn’t add the startup entry to the registry',
  没能从注册表的启动项里删掉: 'Couldn’t remove the startup entry from the registry',
  'yoji 要从 yoji.app 启动，才能设为默认邮件程序': 'yoji must be started from yoji.app to become the default mail app',
  '系统还不知道 {0} 能打开 {1}: 链接，重新打开 yoji 再试':
    'The system doesn’t know yet that {0} opens {1}: links; reopen yoji and try again',
  '系统没让设成 {0}: 的默认程序（错误 {1}）': 'The system didn’t let yoji become the default app for {0}: (error {1})',
  'yoji 现在是默认邮件程序了：点 mailto: 链接会在 yoji 里写信':
    'yoji is now the default mail app: a mailto: link you click opens a new message in yoji',
  '没能写进注册表：{0}': 'Couldn’t write to the registry: {0}',
  'yoji 已经是默认邮件程序': 'yoji is already the default mail app',
  '打不开系统设置：{0}': 'Can’t open the system settings: {0}',
  '已打开系统设置的「默认应用」：在那里把 MAILTO 的默认程序选成 yoji':
    'Opened “Default apps” in the system settings: choose yoji there as the default app for MAILTO',
  'xdg-mime 没能设上默认程序': 'xdg-mime couldn’t set the default app',

  // config.rs, prefs.rs, keymap.rs, rules.rs, view.rs: the config files.
  '{0} 现在有错，先改好它再在这里改：{1}': '{0} has an error now; fix it before changing it here: {1}',
  没说改哪一项: 'No setting given to change',
  '这样改 {0} 就不对了：{1}': 'This change would make {0} wrong: {1}',
  '{0} 不是一个表': '{0} is not a table',
  '{0} 写不进去': '{0} can’t be written',
  '空值写不进 TOML': 'An empty value can’t be written in TOML',
  '没有 {0} 这个设置文件': 'There is no settings file called {0}',
  '打不开 {0}：{1}': 'Can’t open {0}: {1}',
  '“{0}” 应该是一个 [表]': '“{0}” should be a [table]',
  '[{0}] 里的 “{1}” 要写成字符串命令': '“{1}” in [{0}] must be a command, written as a string',
  '“{0}” 里的 {1}: 不认识，只能用 from: to: subject:': 'Unknown {1}: in “{0}”; only from:, to: and subject: work',
  '“{0}” 里有空的条件': '“{0}” has an empty condition',
  有一条规则是空的: 'A rule is empty',
  '“{0}” 不是颜色：写 {1} 之一，或者 #1e88e5 这样的色值': (text: string, names: string) =>
    `“${text}” is not a color: write one of ${names.replaceAll('、', ', ')}, or a value like #1e88e5`,

  // crypto.rs, secrets.rs, vault.rs: keys, the keychain, encrypting local data.
  口令存进钥匙串以后读不回来: 'The passphrase saved in the keychain can’t be read back',
  '这个版本读不了 S/MIME 证书（目前只有 macOS 版能）':
    'This version can’t read S/MIME certificates (only the macOS version can for now)',
  没有口令: 'No passphrase',
  没有这个账号: 'No such account',
  没有这把密钥: 'No such key',
  '存不了：{0}': 'Can’t save: {0}',
  登录凭据里有看不懂的字符: 'The sign-in token has characters that can’t be read',
  '保存登录凭据失败：{0}': 'Couldn’t save the sign-in token: {0}',
  '保存密码失败：{0}': 'Couldn’t save the password: {0}',
  '读不了钥匙串里的密钥：{0}': 'Can’t read the key in the keychain: {0}',
  '读不了钥匙串里私钥的口令：{0}': 'Can’t read the secret keys’ passphrase in the keychain: {0}',
  '口令存不进钥匙串：{0}': 'Can’t save the passphrase in the keychain: {0}',
  '密码存不进钥匙串：{0}': 'Can’t save the password in the keychain: {0}',
  '密钥存不进钥匙串：{0}': 'Can’t save the key in the keychain: {0}',
  '钥匙串里的密钥不是 yoji 存的样子': 'The key in the keychain is not one yoji saved',
  '这个版本的 yoji 不能加密本地数据（目前只有 macOS 版能）':
    'This version of yoji can’t encrypt local data (only the macOS version can for now)',
  '密钥存进钥匙串以后读不回来，没有加密': 'The key saved in the keychain can’t be read back; nothing was encrypted',
  '没改成：{0}': 'Couldn’t change it: {0}',
  '本地邮件文件没能全部{0}：{1}': 'Not all local mail files could be {0}: {1}',
  加密: 'encrypted',
  解密: 'decrypted',

  // dav.rs: address books and calendars.
  没有这个邮箱账号: 'No such mail account',
  '{0} 还没有密码': '{0} has no password yet',
  '钥匙串里没有这个服务器的密码：删掉它再添加一次':
    'The keychain has no password for this server: remove it and add it again',
  '它没有邮箱账号，也没有自己的密码': 'It has no mail account and no password of its own',
  '{0} 还没有登录': '{0} isn’t signed in yet',
  不认识的种类: 'Unknown kind',
  要填用户名: 'Enter a user name',
  要填密码: 'Enter a password',
  刚加的不见了: 'The server just added has gone missing',
  // Who (an address or the server's URL), Kind::noun, and why.
  '{0} 的{1}：{2}': (who: string, what: string, why: string) => {
    const noun = DAV_NOUN[what.toLowerCase()]
    return noun ? `${noun} of ${who}: ${why}` : `${who} 的${what}：${why}`
  },
  '通讯录同步：{0} 在这里和服务器上都改过，留下的是服务器上的': (names: string) =>
    `Address book sync: ${names.replaceAll('、', ', ')} changed both here and on the server; the server’s version was kept`,
  邀请看不懂: 'Can’t read the invitation',
  '还没有设置 CalDAV 日历': 'No CalDAV calendar set up yet',
  从日历里去掉了: 'removed from the calendar',
  '加到了「{0}」': 'added to “{0}”',
  // Only the two results above are translated. Text that merely starts with
  // 会议 is left unchanged.
  '会议{0}': (done: string) => (/^(added to|removed from) /.test(done) ? `The meeting was ${done}` : `会议${done}`),
  '会议没能放进日历：{0}': 'Couldn’t put the meeting in the calendar: {0}',
  这封邮件里没有日历: 'This message has no calendar in it',

  // filters.rs: `{0}` is the filter's `when`, with several joined by 」「.
  '有一条过滤规则的 when 是空的': 'A filter’s when is empty',
  '过滤规则「{0}」的 move 是空的': (when: string) => `Filter “${filterWhen(when)}” has an empty move`,
  '过滤规则「{0}」写了不止一个去处（move、archive、delete、junk 只能写一个）': (when: string) =>
    `Filter “${filterWhen(when)}” has more than one destination (write only one of move, archive, delete, junk)`,
  '过滤规则「{0}」什么也没做：写个去处，或者 read、star': (when: string) =>
    `Filter “${filterWhen(when)}” does nothing: give it a destination, or read or star`,
  '{0} 没有{1}文件夹': '{0} has no {1} folder',
  归档: 'Archive',
  已删除: 'Trash',
  垃圾邮件: 'Junk',
  '{0} 没有叫「{1}」的文件夹': '{0} has no folder named “{1}”',
  '{0} 有好几个叫「{1}」的文件夹，写完整名字': '{0} has several folders named “{1}”: write the full name',
  '过滤规则（{0} 封）': (n: string) => `Filters (${plural(+n, 'message')})`,

  // images.rs: the image proxy.
  '存设置失败：{0}': 'Couldn’t save the settings: {0}',
  '没法核对出口：{0}': 'Can’t check where the traffic comes out: {0}',
  '经这个代理查不到出口地址（{0}），图片可能取不到':
    'Can’t find the address traffic comes out from through this proxy ({0}); images may not load',
  '经这个代理访问国内网站，出口还是你自己的地址（{0}），和直连一样：它多半按规则分流，国内图床的图片会直连，发件人能看到你的 IP。换成全局模式，或者在代理里开一个固定走节点的端口再填':
    'Through this proxy, sites in China still see your own address ({0}), the same as without it: the proxy most likely routes by rules, so images on Chinese image hosts go direct and senders can see your IP. Switch it to global mode, or open a port in the proxy that always goes through a node and enter that',
  '经代理的出口是 {0}，直连走的是另一种 IP（v4/v6），比不出来':
    'Through the proxy, traffic comes out from {0}; without it, it uses the other kind of IP (v4/v6), so the two can’t be compared',
  '经这个代理访问国内网站，出口是 {0}，和直连不同：国内的图片也经代理':
    'Through this proxy, sites in China see {0}, not your own address: images from China go through the proxy too',
  '经代理的出口是 {0}；直连查不到地址，没法比较':
    'Through the proxy, traffic comes out from {0}; without it no address could be found, so they can’t be compared',
  看不懂这个代理地址: 'Can’t read this proxy address',
  '连不上 {0}:{1}（{2}）：代理开着吗？': 'Can’t connect to {0}:{1} ({2}): is the proxy running?',
  '连 {0}:{1} 超时：代理开着吗？': 'Connecting to {0}:{1} timed out: is the proxy running?',
  取图片的功能没能启动: 'Fetching images couldn’t start',
  '没设图片代理，不自动加载图片': 'No image proxy set, so images don’t load by themselves',

  // notify.rs: the system's notifications.
  '这个系统上 yoji 还不会发通知': 'yoji can’t show notifications on this system yet',
  'yoji 要从 yoji.app 启动才能发通知': 'yoji has to be started from yoji.app to show notifications',
  通知还没准备好: 'Notifications aren’t ready yet',

  // oauth.rs: signing in in the browser.
  'oauth.toml：{0}': 'oauth.toml: {0}',
  '请填写 client ID': 'Enter the client ID',
  '密码登录不用 client': 'Signing in with a password needs no client',
  '存 oauth.toml 失败：{0}': 'Couldn’t save oauth.toml: {0}',
  '取不到随机数：{0}': 'Can’t get random numbers: {0}',
  在浏览器里没有同意: 'Access was not allowed in the browser',
  '开不了本机端口：{0}': 'Can’t open a local port: {0}',
  '五分钟内没在浏览器里登录完，请再试一次': 'Signing in in the browser didn’t finish within five minutes; please try again',
  已取消登录: 'Sign-in cancelled',
  '{0} 不给登录凭据：{1}': '{0} wouldn’t give a sign-in token: {1}',
  '连不上 {0}：{1}': 'Can’t reach {0}: {1}',
  '{0} 没给长期的登录凭据（refresh token），请再试一次':
    '{0} gave no lasting sign-in token (refresh token); please try again',
  '这个账号不用 OAuth': 'This account doesn’t use OAuth',
  'oauth.toml 里没有 {0} 的 client ID': 'oauth.toml has no client ID for {0}',
  没有保存的登录凭据: 'No saved sign-in token',
  网络还没准备好: 'The network isn’t ready yet',

  // templates.rs
  模板要有名字: 'A template needs a name',
  '模板名字里不能有 < > : " / \\ | ? * 这些字符': 'A template name can’t have any of < > : " / \\ | ? *',
  '建不了模板文件夹：{0}': 'Can’t make the templates folder: {0}',
  '存不了模板：{0}': 'Can’t save the template: {0}',
  '删不了：{0}': 'Can’t delete it: {0}',
  没有这个模板: 'No such template',

  // update.rs
  '这份 yoji 编的时候没带更新用的签名公钥，不会自己更新':
    'This yoji was built without the public key that updates are signed with, so it won’t update itself',
  '没有更新地址：编的时候没给，view.toml 的 [update] url 也空着':
    'No update address: none was given when it was built, and [update] url in view.toml is empty',
  '看不懂更新地址：{0}': 'Can’t read the update address: {0}',
  已经在下载了: 'Already downloading',
  还没找到新版本: 'No new version found yet',
  '还有信在发、或者有改动在往服务器上传，等了两分钟还没完；过一会儿再重启':
    'Mail is still being sent or changes are still going to the server, not done after two minutes; restart a little later',
} satisfies Dict

/** Formats a filter's `when`, which the Rust side joins as a」「b. */
function filterWhen(when: string): string {
  return when.replaceAll('」「', '”, “')
}
