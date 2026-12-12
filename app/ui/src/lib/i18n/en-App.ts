import { plural, type Dict } from '../i18n'

export default {
  复制: 'Copy',
  已复制: 'Copied',
  '拖动改变宽度，双击还原': 'Drag to change the width, double-click to reset',
  '{0} 封': (n: number) => plural(n, 'message'),
  '{0} 封：不同账号的邮件不能一起移动': (n: number) => `${plural(n, 'message')}: mail of different accounts can’t be moved together`,
} satisfies Dict
