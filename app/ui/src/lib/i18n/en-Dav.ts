import { plural, type Dict } from '../i18n'

export default {
  日历: 'Calendar',
  通讯录和日历同步: 'Contacts and calendar sync',
  '通讯录（CardDAV）：服务器上的联系人和这里的通讯录两边同步，这里改了、删了，那边也改、也删；新建的人存到勾着的那个通讯录。':
    'Address books (CardDAV): the contacts on the server and in yoji are synced both ways, so what you change or delete here is changed or deleted there too. New contacts go into the address book that is checked.',
  '日历（CalDAV）：接受会议邀请时放进勾着的日历，拒绝或会议取消时拿出来。':
    'Calendars (CalDAV): accepting a meeting invitation puts it into the calendar that is checked; declining it, or the meeting being canceled, takes it out.',

  // Syncing.
  '正在同步…': 'Syncing…',
  '平时每 15 分钟同步一次，这里改了人几秒后就同步。':
    'Syncs every 15 minutes, and a few seconds after you change a contact here.',
  刚刚同步: 'Synced just now',
  '{0} 分钟前同步': (n: number) => `Synced ${plural(n, 'minute')} ago`,
  '{0} {1} 同步': 'Synced {0} {1}',
  '同步好了：{0}': 'Synced: {0}',
  '新来 {0} 人': (n: number) => plural(n, 'new contact'),
  '更新 {0} 人': '{0} updated',
  '去掉 {0} 人': '{0} removed',
  '传上去 {0} 人': '{0} uploaded',
  '在服务器上删了 {0} 人': '{0} deleted on the server',

  // A server.
  '真不同步了？': 'Really stop syncing?',
  '{0} 人': (n: number) => plural(n, 'contact'),
  新建的人存这里: 'New contacts go here',
  会议放这里: 'Meetings go here',
  '不再同步它了：它带来的联系人从这里去掉，服务器上的还在':
    'No longer synced: its contacts are gone from here, and still on the server',
  不再往这个日历里放会议了: 'Meetings no longer go into this calendar',

  // Adding a server.
  邮箱账号: 'Mail account',
  别的服务器: 'Another server',
  种类: 'Kind',
  地址: 'Address',
  '留空就用这个邮箱的密码（授权码）': 'Leave empty to use this account’s password (app password)',
  '这个邮箱的服务商没有通讯录同步（CardDAV/CalDAV）；有别的服务器的话，填它的地址。':
    'This account’s provider has no address book sync (CardDAV/CalDAV); if you have another server, enter its address.',
  '这个邮箱的服务商没有日历同步（CardDAV/CalDAV）；有别的服务器的话，填它的地址。':
    'This account’s provider has no calendar sync (CardDAV/CalDAV); if you have another server, enter its address.',
  '这个账号是在浏览器里登录的，那份登录多半进不了通讯录：不行的话，在服务商那里建一个应用专用密码填在这里。':
    'This account signs in in the browser, and that sign-in most likely won’t open the address book: if it doesn’t, create an app password at the provider and enter it here.',
  '这个账号是在浏览器里登录的，那份登录多半进不了日历：不行的话，在服务商那里建一个应用专用密码填在这里。':
    'This account signs in in the browser, and that sign-in most likely won’t open the calendar: if it doesn’t, create an app password at the provider and enter it here.',
  'QQ 邮箱要先在网页版 设置 → 账号 里开启 CardDAV/CalDAV 服务，授权码和收信的一样能用。':
    'QQ Mail: first turn on the CardDAV/CalDAV service under Settings → Account in the web version; the same authorization code as for mail works.',
  '正在连接…': 'Connecting…',
  连接: 'Connect',
  '找到了 {0} 个通讯录：{1}': (n: number, names: string) => `Found ${plural(n, 'address book')}: ${names}`,
  '找到了 {0} 个日历：{1}': (n: number, names: string) => `Found ${plural(n, 'calendar')}: ${names}`,
} satisfies Dict
