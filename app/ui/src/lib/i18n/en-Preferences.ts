import { plural, type Dict } from '../i18n'

export default {
  // Sections.
  列表: 'Message list',
  新邮件通知: 'New mail notifications',
  窗口和启动: 'Window and startup',
  账号: 'Accounts',
  远程图片: 'Remote images',
  安全: 'Security',
  过滤规则: 'Filters',
  更新: 'Updates',
  设置分类: 'Settings sections',

  // Account colors.
  橙: 'Orange',
  青: 'Teal',
  紫: 'Purple',
  品红: 'Magenta',
  绿: 'Green',
  棕: 'Brown',

  '默认值在 {0}（只供参考，改它没用）': 'The defaults are in {0} (for reference only: changing it does nothing)',
  '已打开 {0}': 'Opened {0}',
  '更新地址要是 http(s):// 开头的一个 latest.json 地址': 'The update address must be the address of a latest.json, starting with http(s)://',

  // Message list.
  按会话折叠: 'Group by conversation',
  拼音跳转: 'Pinyin jump',
  '按 s 或 S 之后的两个键怎么读': 'How the two keys after s or S are read',
  全拼和首字母: 'Full pinyin and initials',
  小鹤双拼: 'Xiaohe double pinyin',
  自然码双拼: 'Ziranma double pinyin',
  微软双拼: 'Microsoft double pinyin',
  紫光双拼: 'Ziguang double pinyin',
  '智能 ABC 双拼': 'Intelligent ABC double pinyin',
  拼音加加双拼: 'Pinyin Jiajia double pinyin',
  '同一个会话的几封信合成一行；关掉就一封一行。只记在这台电脑上；列表里按 {0} 也能切换':
    'The messages of a conversation share one row; off, each message has its own. Kept on this computer only; {0} in the list switches it too',
  '同一个会话的几封信合成一行；关掉就一封一行。只记在这台电脑上':
    'The messages of a conversation share one row; off, each message has its own. Kept on this computer only',
  几个账号的信在一起时: 'When mail of several accounts is shown together',
  '所有收件箱、所有未读、搜索结果里，怎么看出每封信是哪个账号的。只有一个账号时什么都不标。':
    'How to tell which account each message belongs to in All inboxes, All unread and search results. With one account nothing is marked.',
  账号颜色竖条: 'Account color bar',
  '每行最左边一道账号颜色；侧栏账号前的圆点也变成竖条，当图例看':
    'A stripe of the account’s color at the left of each row; the dots before the accounts in the sidebar become bars too, as a legend',
  账号名: 'Account name',
  '163、gmail 这样的短名字放在哪': 'Where a short name like 163 or gmail goes',
  '日期前，描边小字': 'Before the date, outlined',
  '发件人前，实心色块': 'Before the sender, filled',
  不显示: 'Hidden',
  账号颜色: 'Account colors',
  没选的按添加顺序取还没被占的颜色: 'An account without one takes a color not yet used, in the order the accounts were added',
  '{0} 的颜色': 'Color of {0}',
  自动: 'Automatic',
  '自定…': 'Custom…',
  '{0} 的色值': 'Color value of {0}',

  // Compose.
  撤回发送: 'Undo send',
  '按了发送以后等这么久才真的发出去，这期间按 u 能撤回来接着改':
    'How long a message waits after you press Send before it really goes out; until then, u takes it back to keep editing',
  '{0} 秒': (n: number) => plural(n, 'second'),
  '不等，立刻发': 'Don’t wait, send right away',
  'Vim 键位': 'Vim keys',
  '正文里用 Vim 的键位：i 打字，Esc 回普通模式，:x 存草稿并关闭':
    'Edit the message body with Vim keys: i to type, Esc for normal mode, :x to save the draft and close',

  // New mail notifications.
  新邮件发通知: 'Notify of new mail',
  '一个会话一条；点通知打开那封信，信读了通知就收起':
    'One notification per conversation; click it to open the message. It goes away once the mail is read',
  合成一条: 'Combine into one',
  '一次来了超过这么多个会话的新邮件，只发一条「收到 N 封新邮件」':
    'When new mail comes in more than this many conversations at once, show just one notification: “N new messages”',
  'cards|{0} 个': (n: number) => plural(n, 'conversation'),
  '通知停留多久、响不响，在系统设置的通知里改。':
    'How long notifications stay and whether they make a sound is set in the system’s notification settings.',
  没有: 'None',

  // Window and startup.
  关掉窗口后留在后台: 'Keep running when the window is closed',
  '接着收信、发通知、到点发定时的信；点 Dock 或托盘里的图标窗口就回来。关掉这项就是关窗口即退出':
    'Keeps receiving mail, showing notifications and sending scheduled mail on time; click the icon in the Dock or tray to bring the window back. Off, closing the window quits',
  开机自动启动: 'Start at login',
  '不弹窗口，留在后台收信': 'Without a window, receiving mail in the background',
  默认邮件程序: 'Default mail app',
  '点网页上的 mailto: 链接在 yoji 里写信': 'mailto: links on web pages start a message in yoji',
  'yoji 就是': 'yoji is the default',
  设为默认: 'Make default',

  // Language. The language names are not translated.
  界面语言: 'Interface language',
  '改了以后窗口重新载入一次。错误提示和配置文件里的说明目前只有中文':
    'The window reloads once after a change. Error messages and the comments in the config files are in Chinese only for now',
  '跟系统（{0}）': 'Same as the system ({0})',

  // Accounts.
  '设置…': 'Settings…',
  '账号的设置：名字、签名、服务器、密码、发信地址、定时同步的文件夹……':
    'An account’s settings: name, signature, servers, password, sending addresses, folders synced on a schedule…',
  '添加账号…': 'Add account…',
  '通讯录和日历同步…': 'Contacts and calendar sync…',

  // Remote images.
  图片代理: 'Image proxy',
  '远程图片经 {0} 自动加载': 'Remote images load by themselves through {0}',
  '没设：远程图片不自动加载，看信时按键直连加载':
    'Not set: remote images don’t load by themselves; while reading, a key loads them directly',
  '改…': 'Change…',
  'proxy|设置…': 'Set up…',
  自动加载图片的发件人: 'Senders whose images load by themselves',
  '没设代理时，这些人的远程图片也自动加载（直连）。看信时可以加':
    'With no proxy, remote images from these senders load anyway (directly). Add them while reading',
  这个域名的所有人: 'Everyone at this domain',
  '去掉 {0}': 'Remove {0}',
  去掉: 'Remove',

  // Security.
  本地数据加密: 'Local data encryption',
  '这个版本的 yoji 不能加密本地数据（目前只有 macOS 版能）':
    'This version of yoji can’t encrypt local data (only the macOS version can, for now)',
  '数据库和邮件文件用钥匙串里的密钥加密着；邮件文件还在后台处理':
    'The database and mail files are encrypted with a key in the Keychain; the mail files are still being done in the background',
  数据库和邮件文件用钥匙串里的密钥加密着: 'The database and mail files are encrypted with a key in the Keychain',
  '没加密：拿到这个文件夹的人能读到邮件': 'Not encrypted: anyone who gets this folder can read the mail',
  '解密…': 'Decrypt…',
  '加密…': 'Encrypt…',
  加密密钥: 'Encryption keys',
  '签名和加密邮件用的 OpenPGP 密钥、S/MIME 证书：导入、生成、导出':
    'OpenPGP keys and S/MIME certificates for signed and encrypted mail: import, generate, export',
  '管理…': 'Manage…',

  // Filters.
  'rules.toml 有错，暂用默认：{0}': 'rules.toml has an error, so the defaults are used for now: {0}',
  '新邮件进收件箱时按顺序看，命中的照做；碰到第一条有去处的就停。要改在 rules.toml 里写 [[filter]]，写法见「默认值」。':
    'New mail coming into the inbox goes through these in order, and each one that matches is done; the first that moves it somewhere is the last. To change them, write [[filter]] in rules.toml; see “Defaults” for how.',
  或: 'or',
  '（只管 {0}）': ' (only {0})',
  还没有过滤规则: 'No filters yet',
  '另有 {0} 条「不进垃圾箱」的发件人规则（never_junk）。': (n: number) =>
    `Also ${plural(n, '“never junk” sender rule')} (never_junk).`,
  '对「{0}」运行一遍': 'Run on “{0}”',
  对当前文件夹运行一遍: 'Run on the current folder',

  // Updates.
  现在的版本: 'Current version',
  'yoji {0}（{1}）': 'yoji {0} ({1})',
  '；{0}': '; {0}',
  '检查更新…': 'Check for updates…',
  每天自动看一次: 'Check once a day',
  '有新版本时右下角提示，点了才下载、才装':
    'A note at the bottom right when there is a new version; it downloads and installs only when you click',
  更新地址: 'Update address',
  '一个 latest.json 的地址；空着用这份 yoji 编进去的。不管从哪下，签名对得上才装':
    'The address of a latest.json; empty uses the one built into this yoji. Wherever it comes from, it installs only if the signature matches',
  没有编进去的地址: 'No address built in',

  // Keys.
  '每个键做什么都写在 keymap.toml 里：只写想改的那几行，同名的键覆盖默认的，写成 "" 是取消这个键。保存即生效。':
    'What each key does is in keymap.toml: write only the lines you want to change. A key there replaces the default one, and "" takes the key away. Saving applies it.',

  // The footer.
  '按会话折叠以外的这些设置存在 {0}，也可以直接改这个文件。':
    'These settings, apart from grouping by conversation, are kept in {0}; you can also edit that file directly.',
  '规则存在 {0}，也可以直接改这个文件。': 'The rules are kept in {0}; you can also edit that file directly.',
  '键位存在 {0}，也可以直接改这个文件。': 'The keys are kept in {0}; you can also edit that file directly.',
  '这些设置存在 {0}，也可以直接改这个文件。': 'These settings are kept in {0}; you can also edit that file directly.',
  打开: 'Open',
  默认值: 'Defaults',
} satisfies Dict
