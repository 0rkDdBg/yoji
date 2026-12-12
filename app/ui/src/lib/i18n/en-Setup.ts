import type { Dict } from '../i18n'

export default {
  添加邮箱: 'Add an email account',
  '重新登录 {0}': 'Sign in to {0} again',
  '重新输入 {0} 的授权码': 'Enter the app password for {0} again',
  邮箱地址: 'Email address',
  '（{0}）': ' ({0})',
  '正在查找服务器设置…': 'Looking for the server settings…',
  这个域名自己公布的设置: 'settings the domain publishes itself',
  'Thunderbird 的服务器数据库里查到的': 'found in Thunderbird’s server database',
  按这个域名的收信服务器认出来的: 'recognized by the domain’s mail servers',

  // Signing in.
  登录方式: 'How to sign in',
  密码: 'Password',
  在浏览器里登录: 'Sign in in the browser',
  授权码: 'App password',
  '授权码 / 密码': 'App password / password',
  '客户端 ID': 'Client ID',
  客户端密钥: 'Client secret',
  '先在 console.cloud.google.com 建一个项目，启用 Gmail API；「OAuth 同意屏幕」选「外部」，把自己加为测试用户；再在「凭据」里创建 OAuth 客户端 ID，类型选「桌面应用」，把客户端 ID 和密钥填在这里。应用停在「测试」状态时，登录 7 天后要重来，发布后就不会。':
    'First create a project at console.cloud.google.com and enable the Gmail API. On the “OAuth consent screen”, choose “External” and add yourself as a test user. Then under “Credentials”, create an OAuth client ID of type “Desktop app”, and enter its client ID and secret here. While the app is in “Testing”, you have to sign in again after 7 days; once it is published you don’t.',
  '先在 entra.microsoft.com 的「应用注册」里新注册一个应用，账户类型选「任何组织目录中的帐户和个人 Microsoft 帐户」，重定向 URI 选「公共客户端/本机」，填 http://localhost；把「应用程序(客户端) ID」填在这里。':
    'First register a new application under “App registrations” at entra.microsoft.com. For the account types choose “Accounts in any organizational directory and personal Microsoft accounts”; for the redirect URI choose “Public client/native” and enter http://localhost. Enter its “Application (client) ID” here.',
  '已在浏览器里打开 Google 的登录页。登录并同意以后回到这里；五分钟内没登录完就作废。':
    'Google’s sign-in page is open in the browser. Sign in, agree, then come back here; it expires if you haven’t finished within five minutes.',
  '已在浏览器里打开微软的登录页。登录并同意以后回到这里；五分钟内没登录完就作废。':
    'Microsoft’s sign-in page is open in the browser. Sign in, agree, then come back here; it expires if you haven’t finished within five minutes.',
  '点「在浏览器里登录」会在系统浏览器里打开 Google 的登录页。yoji 不经手密码，只把登录凭据存在系统的凭据管理器里。':
    '“Sign in in the browser” opens Google’s sign-in page in your default browser. yoji never sees the password; it keeps only the sign-in token, in the system’s credential manager.',
  '点「在浏览器里登录」会在系统浏览器里打开微软的登录页。yoji 不经手密码，只把登录凭据存在系统的凭据管理器里。':
    '“Sign in in the browser” opens Microsoft’s sign-in page in your default browser. yoji never sees the password; it keeps only the sign-in token, in the system’s credential manager.',
  'Gmail 要经代理才连得上，换取凭据的请求也走图片代理。':
    'Gmail can only be reached through a proxy: getting the sign-in token goes through the image proxy too.',

  // Which password to use, for providers yoji does not know.
  '企业邮箱要先由管理员开启 IMAP；开了安全登录（微信动态码、二次验证等）的话，要在网页版的设置里生成「客户端专用密码」填这里，不是登录密码。':
    'For business mail, an admin has to turn on IMAP first. With secure login on (WeChat codes, two-step verification and the like), generate a “client password” in the settings of the web version and enter it here, not your login password.',
  '163 / 126 / QQ 邮箱要用「授权码」，不是登录密码：在网页版的设置里开启 IMAP 服务，再新增一个授权码。Gmail 用应用专用密码，Proton 用 Bridge 给的密码。':
    'NetEase 163 / 126 and QQ Mail need an “authorization code” (an app password the provider gives you), not your login password: turn on IMAP in the settings of the web version, then add an authorization code. Gmail uses an app password, Proton the password Bridge gives you.',
  '密码只存在系统的凭据管理器里。':'The password is kept only in the system’s credential manager.',

  // Servers.
  服务器设置: 'Server settings',
  '服务器设置（查找中，先按常见写法猜）': 'Server settings (still looking; guessed from the usual names for now)',
  '服务器设置（没查到这个邮箱的设置，按常见写法猜的，请确认）':
    'Server settings (none found for this address, so guessed from the usual names: please check)',
  '收信 IMAP': 'Incoming IMAP',
  'IMAP 服务器': 'IMAP server',
  'IMAP 端口': 'IMAP port',
  'IMAP 加密': 'IMAP encryption',
  '发信 SMTP': 'Outgoing SMTP',
  'SMTP 服务器': 'SMTP server',
  'SMTP 端口': 'SMTP port',
  'SMTP 加密': 'SMTP encryption',
  用户名: 'Username',

  // Buttons and their results.
  取消登录: 'Cancel sign-in',
  '等浏览器里登录完…': 'Waiting for the browser sign-in…',
  '正在登录…': 'Signing in…',
  添加: 'Add',
  已重新登录: 'Signed in again',
  '授权码已更新，正在重新登录': 'App password updated; signing in again',
  '账号已添加，正在同步': 'Account added; syncing',
} satisfies Dict
