import { plural, type Dict } from '../i18n'

export default {
  // Message type, shown above the composer.
  回复: 'Reply',
  回复全部: 'Reply all',
  转发: 'Forward',

  // Signing and encrypting.
  '还没有 {0} 自己的{1}密钥，签不了名：F1 → 加密密钥… 导入或生成一把':
    'No {1}key of your own for {0} yet, so it can’t be signed: import or generate one with F1 → Encryption keys…',
  '还没有 {0} 自己的{1}密钥，加不了密：F1 → 加密密钥… 导入或生成一把':
    'No {1}key of your own for {0} yet, so it can’t be encrypted: import or generate one with F1 → Encryption keys…',
  '（S/MIME 证书放进系统钥匙串）': ' (S/MIME certificates go in the system keychain)',
  '用 {0} 签名：收件人能验证是你发的、没被改过': 'Signing with {0}: recipients can check it’s from you and unchanged',
  不签名: 'Not signing',
  '用 {0} 加密：只有收件人和你能读；主题不加密，加密的信也不往服务器草稿箱存':
    'Encrypting with {0}: only the recipients and you can read it. The subject isn’t encrypted, and encrypted mail isn’t saved to the server’s Drafts',
  不加密: 'Not encrypting',
  '没有 {0} 的 {1} 密钥，还用 {2}': 'No {1} key for {0}, staying with {2}',
  '没有 {0} 的 {1} 公钥，加密的信发不出去：请对方先发一封签了名的信来，或在 F1 → 加密密钥… 里导入':
    'No {1} public key for {0}, so the encrypted message can’t be sent: ask them to send you a signed message first, or import one in F1 → Encryption keys…',
  '没有 {0} 的公钥，加密的信发不出去：请对方先发一封签了名的信来，或在 F1 → 加密密钥… 里导入':
    'No public key for {0}, so the encrypted message can’t be sent: ask them to send you a signed message first, or import one in F1 → Encryption keys…',
  '、': ', ',

  // Saving, sending, discarding.
  '草稿没存上：{0}': 'Draft not saved: {0}',
  还没有收件人: 'No recipients yet',
  '还没有主题；真要这样发，再按一次': 'No subject yet. To send it like this, press again',
  '信里提到了附件，可还没有附件（{0} 添加）；不用附件的话，再按一次发送':
    'The message mentions an attachment, but there’s none yet ({0} to add one). To send it without one, press send again',
  '信里提到了附件，可还没有附件；不用附件的话，再按一次发送':
    'The message mentions an attachment, but there’s none yet. To send it without one, press send again',
  '已存为草稿（草稿箱里，回车接着写）': 'Saved as a draft (in Drafts, Enter to keep writing)',
  再按一次丢弃这封草稿: 'Press again to discard this draft',
  草稿已丢弃: 'Draft discarded',
  '草稿已存（也会存到服务器的草稿箱）': 'Draft saved (to the server’s Drafts too)',
  已保存: 'Saved',
  '保存中…': 'Saving…',
  没存上: 'Not saved',

  // Attachments and images.
  '已添加 {0} 个附件': (n: number) => `Added ${plural(n, 'attachment')}`,
  '{0} 张图片超过 8 MB，作为附件添加': (n: number) =>
    n === 1 ? 'An image is over 8 MB, added as an attachment' : `${n} images are over 8 MB, added as attachments`,

  // Templates.
  '用了模板「{0}」': 'Used template “{0}”',
  '还没有模板：写好一封后 F1 →「存为模板」，或者在 {0} 里放 .html / .txt 文件':
    'No templates yet: write one, then F1 → “Save as template”, or put .html / .txt files in {0}',
  '模板「{0}」已删除': 'Template “{0}” deleted',
  '已存为模板「{0}」（{1}）': 'Saved as template “{0}” ({1})',
  '配置目录的 templates': 'templates in the config folder',

  // Rich or plain text, and the quote.
  改为纯文本: 'Switched to plain text',
  改为富文本: 'Switched to rich text',
  发送时附上原文: 'The original will be included',
  发送时不附原文: 'The original won’t be included',
  '原文放进了正文：删掉不要的，在段落之间写回复': 'The original is in the body now: cut what you don’t need and reply between paragraphs',
  '转发的原文已放进正文，这里的不再附上': 'The forwarded message is in the body now and won’t be added below',
  '原文已放进正文，这里的不再附上': 'The original is in the body now and won’t be added below',
  '转发的原文，发送时附在后面': 'Forwarded message, added below when sent',
  '原文，发送时附在后面': 'Original message, added below when sent',
  '转发的原文，这次不附': 'Forwarded message, left out this time',
  '原文，这次不附': 'Original message, left out this time',
  '删减、逐段回复（{0}）': 'Cut it down, reply paragraph by paragraph ({0})',
  '删减、逐段回复': 'Cut it down, reply paragraph by paragraph',
  在正文里改: 'Edit in the body',
  不附原文: 'Leave out the original',
  附上原文: 'Include the original',
  原文: 'Original message',

  // The sending address.
  '只有这一个发件地址；别名在 F1 → 账号设置里加': 'This is the only sending address. Add aliases in F1 → Account settings',
  '从哪个地址发？': 'Send from which address?',
  回车换: 'Enter to switch',
  现在用的: 'Current',
  '改从 {0} 发出': 'Now sending from {0}',
  '换发件地址（{0}）': 'Change the sending address ({0})',
  '（还没设发件人名字：F1 → 账号设置）': ' (no sender name yet: F1 → Account settings)',

  // Receipt and priority.
  '要已读回执：对方打开时，他的邮件客户端会问要不要告诉你（很多人会拒绝，网页邮箱多半不支持）':
    'Read receipt requested: when they open it, their mail app asks whether to tell you (many say no, and most webmail doesn’t support it)',
  不要已读回执: 'No read receipt',
  '标为重要：对方的邮件客户端会显示一个重要标记': 'Marked as important: their mail app shows an importance mark',
  不标重要: 'Not marked as important',

  // The More menu.
  存草稿: 'Save draft',
  '存为模板…': 'Save as template…',
  收起抄送和密送: 'Hide Cc and Bcc',
  抄送和密送: 'Cc and Bcc',
  在正文里改原文: 'Edit the original in the body',
  这次不附原文: 'Leave out the original this time',
  '丢弃这封草稿…': 'Discard this draft…',
  '丢弃这封草稿？': 'Discard this draft?',
  丢弃后找不回来: 'It can’t be brought back once discarded',
  丢弃: 'Discard',
  接着写: 'Keep writing',

  // The header.
  '标为重要（X-Priority）': 'Mark as important (X-Priority)',
  重要: 'Important',
  '请对方回执：打开时他的客户端会问要不要告诉你': 'Ask for a read receipt: when they open it, their mail app asks whether to tell you',
  要回执: 'Receipt',
  '签名：收件人能验证是你发的、没被改过（{0}）': 'Sign: recipients can check it’s from you and unchanged ({0})',
  'compose|签名': 'Sign',
  '加密：只有收件人和你能读（{0}）': 'Encrypt: only the recipients and you can read it ({0})',
  加密: 'Encrypt',
  '换 OpenPGP / S/MIME': 'Switch between OpenPGP and S/MIME',
  '关闭并存为草稿（{0}）': 'Close and save as draft ({0})',
  '上次没发出去：{0}': 'Couldn’t send last time: {0}',
  '原信要求回复到 {0}，不是发件人 {1} 那边的地址：确认这是你要回的人':
    'The original asks for replies to go to {0}, not to the sender {1}: make sure this is who you mean to answer',

  // The fields.
  收件人: 'To',
  抄送: 'Cc',
  密送: 'Bcc',
  主题: 'Subject',
  '抄送 / 密送': 'Cc / Bcc',
  链接: 'Link',
  留空去掉链接: 'Leave empty to remove the link',
  确定: 'OK',
  取消: 'Cancel',
  正文: 'Body',
  '写点什么…': 'Write something…',
  去掉附件: 'Remove attachment',

  // The footer.
  发送: 'Send',
  定时: 'Schedule',
  'compose|附件': 'Attach',
  富文本: 'Rich text',
  纯文本: 'Plain text',
  '用模板（{0}）；F1 →「存为模板」把这封存下来': 'Use a template ({0}). F1 → “Save as template” keeps this one',
  模板: 'Template',
  存草稿并关闭: 'save draft and close',
  也可以把文件拖进窗口: 'files can be dropped on the window too',
  更多: 'More',
  '更多：存草稿、存为模板、丢弃…': 'More: save draft, save as template, discard…',

  // Vim keys in the body.
  没有可以撤销的了: 'Already at oldest change',
  没有可以重做的了: 'Already at newest change',
  '不认识的命令 :{0}（能用的有 :w :x :q :q!）': 'Not a command: :{0} (try :w, :x, :q or :q!)',
} satisfies Dict
