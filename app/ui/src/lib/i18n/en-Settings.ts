import type { Dict } from '../i18n'

export default {
  '账号设置 · {0}': 'Account settings · {0}',
  发件人名字: 'Your name',
  '收件人看到的名字，如：李雷': 'The name recipients see, e.g. Jane Doe',
  签名: 'Signature',
  '写在每封新邮件下面，可以加粗、加链接、贴图片': 'Goes under every new message; bold, links and pictures work',
  其他发件地址: 'Other addresses',
  '一行一个，比如：\n李雷（工作） <lilei@example.com>': 'One per line, e.g.:\nJane Doe (work) <jane@example.com>',
  '服务器允许这个账号用的别名（Gmail 的「以其他地址发送邮件」、QQ 的英文邮箱等）。写信时 Ctrl+Shift+F 换；回复发到别名的信会自动用它。服务器不认的别名会被拒收或改回本来的地址。':
    'Aliases the server lets this account send as (Gmail’s “Send mail as”, QQ Mail’s English address and the like). Ctrl+Shift+F switches while writing; a reply to mail sent to an alias uses it by itself. An alias the server doesn’t accept is refused, or changed back to the account’s own address.',
  '默认用纯文本写（每封信里还能用 Ctrl+Shift+T 切换）': 'Write plain text by default (Ctrl+Shift+T switches in each message)',
  '账号设置已保存，下一封信开始用': 'Account settings saved; they apply from the next message',
} satisfies Dict
