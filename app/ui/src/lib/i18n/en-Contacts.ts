import { plural, type Dict } from '../i18n'

const people = (n: number) => plural(n, 'person', 'people')

export default {
  通讯录: 'Contacts',
  '找人：名字、拼音、邮箱、电话': 'Find people: name, pinyin, email, phone',
  找人: 'Find people',
  '新建（{0}N）': 'New ({0}N)',
  新建: 'New',
  '从 .vcf 文件导入（手机、Google、Outlook、苹果通讯录导出的都行）':
    'Import from a .vcf file (exported from a phone, Google, Outlook or Apple Contacts)',
  导入: 'Import',
  '导出成 .vcf 文件；选了分组或在找人时，只导出列出来的': 'Export to a .vcf file. With a group picked or a search on, only the people listed',
  导出: 'Export',
  同步: 'Sync',
  '和 iCloud、QQ 邮箱、Fastmail、Nextcloud 等的通讯录（CardDAV）同步':
    'Sync with the contacts (CardDAV) of iCloud, QQ Mail, Fastmail, Nextcloud and others',
  '服务器…': 'Servers…',
  分组: 'Groups',
  全部: 'All',
  分组的新名字: 'New name for the group',
  双击改名: 'Double-click to rename',
  写信给整组: 'Write to the group',
  改名: 'Rename',
  人还留在通讯录里: 'The people stay in your contacts',
  解散分组: 'Remove group',
  '给人填上分组（如：同事），写信时输入分组名就能一次加上整组。':
    'Put people in groups (e.g. Colleagues), then type a group’s name as a recipient to add everyone in it at once.',
  '（没有名字）': '(no name)',
  'contacts|没有找到': 'Nobody found',
  '通讯录还是空的：新建，或者导入 .vcf 文件': 'No contacts yet: add someone, or import a .vcf file',
  名字: 'Name',
  邮箱: 'Email',
  '一行一个，第一个是写信时用的': 'One per line, the first is the one mail goes to',
  电话: 'Phone',
  一行一个: 'One per line',
  单位: 'Organization',
  '用逗号隔开，如：同事，邻居': 'Separated by commas, e.g. Colleagues, Neighbors',
  备注: 'Note',
  存在: 'Saved in',
  '存在服务器的通讯录里的，会同步到那里（和手机等别的设备上）':
    'Saved in a server’s address book, it syncs there (and to your phone and other devices)',
  只在本机: 'This computer only',
  保存: 'Save',
  '确定删除？': 'Really delete?',
  删除: 'Delete',
  取消: 'Cancel',
  '左边选一个人，或者新建。': 'Pick someone on the left, or add someone new.',

  '{0}（{1}）': '{0} ({1})',
  '上次同步出错：{0}': 'Last sync failed: {0}',
  '上次同步 {0}': 'Last synced {0}',
  还没同步过: 'Never synced yet',
  '，': ', ',
  '；': '; ',
  '同步好了：来了 {0} 人的变化，传上去 {1} 人的': (got: number, sent: number) =>
    `Synced: changes to ${people(got)} came in, changes to ${people(sent)} went up`,
  '同步好了，两边一样': 'Synced, both sides were the same',
  '已保存 {0}': 'Saved {0}',
  '已把 {0} 加到通讯录': 'Added {0} to your contacts',
  '已从通讯录删除 {0}': 'Deleted {0} from your contacts',
  '分组「{0}」改名为「{1}」（{2} 人）': (from: string, to: string, n: number) =>
    `Renamed group “${from}” to “${to}” (${people(n)})`,
  '已解散分组「{0}」，{1} 人还在通讯录里': (g: string, n: number) =>
    `Removed group “${g}”, ${n === 1 ? 'the person in it is' : `the ${n} people in it are`} still in your contacts`,
  '导入了 {0} 人，合并了 {1} 个已有的': (added: number, merged: number) =>
    `Imported ${people(added)}, merged ${merged} with ${merged === 1 ? 'someone' : 'people'} already here`,
  '导入了 {0} 人': (n: number) => `Imported ${people(n)}`,
  '没能导入：{0}': 'Couldn’t import: {0}',
  '已导出 {0} 人到 {1}': (n: number, path: string) => `Exported ${people(n)} to ${path}`,
  '没能导出：{0}': 'Couldn’t export: {0}',
} satisfies Dict
