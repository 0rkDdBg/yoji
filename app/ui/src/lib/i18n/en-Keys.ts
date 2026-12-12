import { plural, type Dict } from '../i18n'

export default {
  '写信时点「签名」「加密」用这里的密钥。OpenPGP：你自己的私钥（导入或生成）签名、解密，别人的公钥用来加密给他们；':
    '“Sign” and “Encrypt” in the composer use the keys here. OpenPGP: your own secret keys (imported or generated) sign and decrypt, and other people’s public keys encrypt to them.',
  '对方的公钥也会从他们发来的信头（Autocrypt）里自动记下。':
    'Their public keys are also picked up from the headers (Autocrypt) of the mail they send you.',
  // In Chinese, these two follow the previous sentence without a space.
  'S/MIME：你自己的证书放在系统钥匙串里（双击 .p12 导入），对方的证书从他们签名的信里自动记下。':
    ' S/MIME: your own certificate is in the system keychain (double-click a .p12 to import it), and other people’s are picked up from their signed mail.',
  '这个版本不支持 S/MIME。': ' This version doesn’t support S/MIME.',

  '导入密钥或证书…': 'Import keys or certificates…',
  '给 {0} 生成 OpenPGP 密钥': 'Generate an OpenPGP key for {0}',
  '{0} 的口令': 'Passphrase for {0}',
  '口令只用这一次：导入后 yoji 换上自己的随机口令锁住私钥，那个口令存在系统钥匙串里。':
    'The passphrase is used only this once: after importing, yoji locks the secret key with a random passphrase of its own, kept in the system keychain.',

  // A key.
  我的: 'Mine',
  导入的: 'Imported',
  '在 yoji 里生成的': 'Generated in yoji',
  '对方邮件头里带来的（Autocrypt）': 'From their mail headers (Autocrypt)',
  对方签名的信带来的: 'From their signed mail',
  '，{0} 生成': ', created {0}',
  '，{0} 到期': ', expires {0}',
  导出公钥: 'Export public key',
  '真删？私钥删了就解不开了': 'Really delete? Mail to it can’t be decrypted without it',
  再按一次删除: 'Press again to delete',
  '还没有密钥。': 'No keys yet.',

  // Results.
  '导入了 {0} 把': (n: number) => `Imported ${plural(n, 'key')}`,
  '导入了 {0} 把（{1} 把是你自己的私钥）': (n: number, own: number) =>
    `Imported ${plural(n, 'key')} (${own === 1 ? 'one is your own secret key' : `${own} are your own secret keys`})`,
  '给 {0} 生成了 OpenPGP 密钥：写信时点「签名」「加密」就用它，发出的信会在 Autocrypt 头里带上公钥':
    'Generated an OpenPGP key for {0}: “Sign” and “Encrypt” in the composer use it, and the mail you send carries its public key in the Autocrypt header',
  '公钥存到了 {0}': 'Public key saved to {0}',
  '删掉了 {0} 的私钥：加密给它的信再也解不开了': 'Deleted the secret key of {0}: mail encrypted to it can never be decrypted again',
  '删掉了 {0}': 'Deleted {0}',
} satisfies Dict
