import { plural, type Dict } from '../i18n'

export default {
  '「{0}」不是有效的邮箱地址': (list: string, n: number) =>
    n === 1 ? `“${list}” isn’t a valid email address` : `These aren’t valid email addresses: ${list}`,
  '、': ', ',
  '{0}（双击修改）': '{0} (double-click to edit)',
  去掉: 'Remove',
  '分组 · {0} 人': (n: number) => `Group · ${plural(n, 'person', 'people')}`,
  在通讯录里: 'In your contacts',
  通讯录: 'Contacts',
} satisfies Dict
