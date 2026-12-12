import { plural, type Dict } from '../i18n'

export default {
  '移动 {0} 封到…': (n: number) => `Move ${plural(n, 'message')} to…`,
  '复制 {0} 封到…': (n: number) => `Copy ${plural(n, 'message')} to…`,
  '导入到哪个文件夹…': 'Import into which folder…',
  '跳到文件夹…': 'Jump to folder…',
} satisfies Dict
