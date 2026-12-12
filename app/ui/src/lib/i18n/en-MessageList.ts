import { plural, type Dict } from '../i18n'

const messages = (n: number) => plural(n, 'message')

export default {
  昨天: 'Yesterday',
  '搜索：词、拼音，from: to: subject: in: is:unread has:attachment after:2026-10':
    'Search: words, pinyin, from: to: subject: in: is:unread has:attachment after:2026-10',

  // The line under the folder's name
  '跳转：': 'Jump: ',
  按标出的字母: 'type the marked letters',
  '再按两个键（拼音或首字母）': 'type two more keys (pinyin or initials)',
  '再按两个键（双拼）': 'type two more keys (double pinyin)',
  可视: 'Visual',
  '{0} 封': (n: number) => plural(n, 'message'),
  换头: 'other end',
  结束: 'end',
  撤掉: 'cancel',
  '已勾选 {0} 封': (n: number) => `${messages(n)} selected`,
  '；': '; ',
  '正在搜…': 'Searching…',
  '找到 {0}{1} 封': (n: number, more: string) => `${n}${more} ${n === 1 && !more ? 'message' : 'messages'} found`,
  '，正在问服务器…': ', asking the servers…',
  '，其中 {0} 封是服务器上找到的': ', {0} of them from the servers',
  有服务器没搜成: 'Not every server could be searched',
  '{0} 封未读': '{0} unread',
  '{0} 封，{1} 封原在收件箱': (n: number, was: number) => `${messages(n)}, ${was} ${was === 1 ? 'was' : 'were'} in the inbox`,
  '{0} 封，{1} 封未读': (n: number, unread: number) => `${messages(n)}, ${unread} unread`,

  // The buttons
  '已读 / 未读': 'Read / unread',
  星标: 'Star',
  '星标 / 取消星标': 'Star / unstar',
  归档: 'Archive',
  '移动到…': 'Move to…',
  删除: 'Delete',
  取消勾选: 'Deselect',
  退出搜索: 'Leave search',
  '退出搜索（Esc）': 'Leave search (Esc)',
  搜索: 'Search',
  立即同步: 'Sync now',
  按会话折叠: 'Group by conversation',
  '按会话折叠（点一下逐封列出）': 'Grouped by conversation (click to list message by message)',
  '逐封列出（点一下按会话折叠）': 'Message by message (click to group by conversation)',
  排序: 'Sort',
  '排序：现在{0}': 'Sort: now {0}',

  // The list
  没有找到: 'Nothing found',
  没有未读邮件: 'No unread mail',
  这里没有邮件: 'No mail here',
  '（没有发件人）': '(no sender)',
  '（没有标题）': '(no subject)',
  '这个会话在这里有 {0} 封': (n: number) => `${messages(n)} of this conversation here`,
  '在收件箱里待过，后来被服务器挪到了这里': 'Was in the inbox, then the server moved it here',
  原在收件箱: 'Was in inbox',
  已勾选: 'Selected',
  还没同步到服务器: 'Not synced to the server yet',
  有附件: 'Has attachments',
  勾选: 'Select',
  '勾选（{0}；{1}点一封，Shift+点一段）': 'Select ({0}; {1}click for one, Shift+click for a range)',
  标为未读: 'Mark as unread',
  标为已读: 'Mark as read',
  去掉星标: 'Unstar',
  加星标: 'Star',
  '拖动改变宽度，双击还原':'Drag to change the width, double-click to reset',
  'row|星标': 'Starred',
} satisfies Dict
