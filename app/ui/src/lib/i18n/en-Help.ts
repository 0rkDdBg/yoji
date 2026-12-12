import type { Dict } from '../i18n'

export default {
  到处都能用: 'Everywhere',
  邮件列表: 'Message list',
  '可视模式（V，其余同列表）': 'Visual mode (V; otherwise as in the list)',
  文件夹栏: 'Folder list',
  阅读: 'Reading',
  写信: 'Compose',
  // Text around the keymap file's path: "To change keys, edit <path>; saving
  // applies it."
  '改键位：编辑': 'To change keys, edit',
  '，保存即生效。': '; saving it applies the changes.',
  '鼠标：右键出菜单，拖邮件到左边的文件夹是移动，{0}+点、Shift+点多选，拖分栏线改宽度。按钮的提示和菜单右侧写着对应的键。':
    'Mouse: right-click for a menu; drag messages onto a folder on the left to move them; {0}+click and Shift+click select several; drag the dividers to change widths. Button tips and the right side of menus show the keys.',
} satisfies Dict
