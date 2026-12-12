// Sort orders for a folder's list. The store does the sorting. This module
// names the orders and puts a row back where the store would have.
import { FLAGGED, SEEN, type ListRow } from './api'
import { t } from './i18n'

export type SortBy = 'date' | 'from' | 'subject' | 'size' | 'unread' | 'flagged'

/** Sort order of a list. `ascending` means oldest, A or smallest first. For
 *  "unread first" and "starred first" it is the date direction within each
 *  group. */
export interface Sort {
  by: SortBy
  ascending: boolean
}

export const DEFAULT_SORT: Sort = { by: 'date', ascending: false }

interface Order {
  by: SortBy
  label: string
  /** Labels of the two directions: [descending, ascending]. */
  ways: [string, string]
  /** Initial direction when the order is selected. */
  ascending: boolean
  detail?: string
}

export const ORDERS: Order[] = [
  { by: 'date', label: t('日期'), ways: [t('新的在前'), t('旧的在前')], ascending: false },
  { by: 'from', label: t('发件人'), ways: ['Z→A', 'A→Z'], ascending: true, detail: t('同一个人的信排在一起') },
  { by: 'subject', label: t('主题'), ways: ['Z→A', 'A→Z'], ascending: true, detail: t('不算 Re:、回复：这些前缀') },
  { by: 'size', label: t('大小'), ways: [t('大的在前'), t('小的在前')], ascending: false, detail: t('找占地方的信') },
  { by: 'unread', label: t('未读在前'), ways: [t('新的在前'), t('旧的在前')], ascending: false },
  { by: 'flagged', label: t('星标在前'), ways: [t('新的在前'), t('旧的在前')], ascending: false },
]

export function orderOf(by: SortBy): Order {
  return ORDERS.find((o) => o.by === by) ?? ORDERS[0]
}

export function isDefault(sort: Sort): boolean {
  return sort.by === DEFAULT_SORT.by && sort.ascending === DEFAULT_SORT.ascending
}

/** Returns the label of a sort, such as "按大小，大的在前" or
 *  "未读在前，新的在前". */
export function sortLabel(sort: Sort): string {
  const o = orderOf(sort.by)
  const way = o.ways[sort.ascending ? 1 : 0]
  if (o.by === 'unread') return t`未读在前，${way}`
  if (o.by === 'flagged') return t`星标在前，${way}`
  return t`按${o.label}，${way}`
}

/** Parses a sort stored as text. Returns the default if the text is not a
 *  valid sort. */
export function parseSort(text: string | null): Sort {
  try {
    const s = JSON.parse(text ?? '')
    if (ORDERS.some((o) => o.by === s?.by)) return { by: s.by, ascending: !!s.ascending }
  } catch {
    // Fall back to the default.
  }
  return { ...DEFAULT_SORT }
}

const PREFIX = /^(re|fwd?|aw|回复|答复|转发|回覆)\s*(?:[[(]\d+[\])]\s*)?[:：]\s*/i

/** Returns the subject without leading reply and forward prefixes, so
 *  "Re: 回复：x" becomes "x". */
export function baseSubject(subject: string | null): string {
  let s = (subject ?? '').trimStart()
  for (let m = PREFIX.exec(s); m; m = PREFIX.exec(s)) s = s.slice(m[0].length)
  return s
}

const from = (r: ListRow) => (r.from_name?.trim() || r.from_addr || '').toLowerCase()

function cmp<T>(a: T, b: T): number {
  return a < b ? -1 : a > b ? 1 : 0
}

/** Returns a comparator that orders rows as the store does: by the sort key,
 *  then by date, newest first. For the date order and the two "first" orders,
 *  the date follows the sort's direction. */
export function compareRows(sort: Sort): (a: ListRow, b: ListRow) => number {
  const dir = sort.ascending ? 1 : -1
  const byDate = (a: ListRow, b: ListRow) => dir * (cmp(a.date ?? 0, b.date ?? 0) || cmp(a.location_id, b.location_id))
  const newest = (a: ListRow, b: ListRow) => -(cmp(a.date ?? 0, b.date ?? 0) || cmp(a.location_id, b.location_id))
  switch (sort.by) {
    case 'date':
      return byDate
    case 'from':
      return (a, b) => dir * cmp(from(a), from(b)) || newest(a, b)
    case 'subject':
      return (a, b) => dir * cmp(baseSubject(a.subject).toLowerCase(), baseSubject(b.subject).toLowerCase()) || newest(a, b)
    case 'size':
      return (a, b) => dir * cmp(a.size ?? 0, b.size ?? 0) || newest(a, b)
    case 'unread':
      return (a, b) => cmp(a.flags & SEEN, b.flags & SEEN) || byDate(a, b)
    case 'flagged':
      return (a, b) => cmp(b.flags & FLAGGED, a.flags & FLAGGED) || byDate(a, b)
  }
}
