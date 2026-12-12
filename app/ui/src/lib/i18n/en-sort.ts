import type { Dict } from '../i18n'

// The directions and details are lowercase because they are shown after a
// label ("Date: newest first", "A→Z; one person’s mail together") and inside
// sortLabel's phrase ("by size, largest first").
export default {
  日期: 'Date',
  发件人: 'Sender',
  主题: 'Subject',
  大小: 'Size',
  未读在前: 'Unread first',
  星标在前: 'Starred first',
  新的在前: 'newest first',
  旧的在前: 'oldest first',
  大的在前: 'largest first',
  小的在前: 'smallest first',
  同一个人的信排在一起: 'one person’s mail together',
  '不算 Re:、回复：这些前缀': 'ignores prefixes like Re: and Fwd:',
  找占地方的信: 'to find mail taking up space',
  '按{0}，{1}': (label: string, way: string) => `by ${label.toLowerCase()}, ${way}`,
  '未读在前，{0}': 'unread first, {0}',
  '星标在前，{0}': 'starred first, {0}',
} satisfies Dict
