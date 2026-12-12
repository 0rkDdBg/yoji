// Parsing of natural-language times for scheduled sending: "20:00",
// "明天 9:30", "下午3点", "周五 8:00", "11-05 14:00", "2h", "30分钟", and in
// English "tomorrow 9:00", "mon 9am", "in 2h".

import { lang, t } from './i18n'

const WEEK = '日一二三四五六'
const EN_WEEK = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat']

function at(day: Date, h: number, m: number): Date {
  const d = new Date(day)
  d.setHours(h, m, 0, 0)
  return d
}

function addDays(day: Date, n: number): Date {
  const d = new Date(day)
  d.setDate(d.getDate() + n)
  return d
}

/** Returns the time given in `text`, after `now`. Returns `null` if the text
 *  is not a time or the time is past. */
export function parseWhen(text: string, now: Date): Date | null {
  const t = text.trim().toLowerCase().replace(/\s+/g, ' ').replace(/：/g, ':')
  if (!t) return null

  // Relative times: "30m", "2h", "1.5小时", "3天", "in 2 hours".
  const rel = /^(?:\+|过|in)?\s*(\d+(?:\.\d+)?)\s*(m|mins?|minutes?|分钟?|h|hrs?|hours?|小时|个小时|d|days?|天)后?$/.exec(t)
  if (rel) {
    const n = Number(rel[1])
    const unit = rel[2]
    const minutes = /^(m|分)/.test(unit) ? n : /^(h|小时|个小时)/.test(unit) ? n * 60 : n * 1440
    return minutes > 0 ? new Date(now.getTime() + minutes * 60_000) : null
  }

  let rest = t
  let day: Date | null = null
  let dayGiven = false
  /** Set for 周X, which means today if the time is still to come, else next
   *  week's. */
  let weekday = false
  const take = (re: RegExp): RegExpExecArray | null => {
    const m = re.exec(rest)
    if (m) rest = (rest.slice(0, m.index) + rest.slice(m.index + m[0].length)).trim()
    return m
  }

  let m: RegExpExecArray | null
  if ((m = take(/(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})日?/))) {
    day = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]))
  } else if ((m = take(/(\d{1,2})(?:[-/.]|月)(\d{1,2})[日号]?/))) {
    day = new Date(now.getFullYear(), Number(m[1]) - 1, Number(m[2]))
    if (at(day, 23, 59) < now) day.setFullYear(day.getFullYear() + 1)
  } else if ((m = take(/^(今天|今晚|明天|明晚|明早|后天|today|tonight|tomorrow)/))) {
    day = addDays(now, { 今天: 0, 今晚: 0, 明天: 1, 明晚: 1, 明早: 1, 后天: 2, today: 0, tonight: 0, tomorrow: 1 }[m[1]] ?? 0)
    if (m[1].endsWith('晚') || m[1] === 'tonight') rest = `晚上 ${rest}`
    if (m[1] === '明早') rest = `早上 ${rest}`
  } else if ((m = take(/^(下)?(?:周|星期|礼拜)([一二三四五六日天])/) ?? take(/^(next )?(sun|mon|tue|wed|thu|fri|sat)[a-z]*/))) {
    // "next mon" means 下周一.
    const want = m[2] === '天' ? 0 : WEEK.includes(m[2]) ? WEEK.indexOf(m[2]) : EN_WEEK.indexOf(m[2])
    if (m[1]) {
      // Weeks start on Monday, so 下周 is the week after this Sunday.
      const monday = addDays(now, (8 - now.getDay()) % 7 || 7)
      day = addDays(monday, (want + 6) % 7)
    } else {
      day = addDays(now, (want - now.getDay() + 7) % 7)
      weekday = true
    }
  }
  dayGiven = day != null

  let part = ''
  if ((m = take(/^(早上|上午|中午|下午|晚上|傍晚|凌晨)/))) part = m[1]
  if ((m = take(/\s*([ap])\.?m\.?$/))) part = `${m[1]}m`

  let h: number
  let min = 0
  if (!rest) {
    // A day alone means the morning. A part of the day alone means its usual
    // hour.
    if (!dayGiven && !part) return null
    h = { '': 8, 早上: 8, 上午: 9, 中午: 12, 下午: 14, 傍晚: 18, 晚上: 20, 凌晨: 6, am: 9, pm: 14 }[part] ?? 8
    part = ''
  } else if ((m = /^(\d{1,2})(?::(\d{2})|点(?:(\d{1,2})分?|半)?)?$/.exec(rest))) {
    h = Number(m[1])
    min = m[2] != null ? Number(m[2]) : m[3] != null ? Number(m[3]) : rest.endsWith('半') ? 30 : 0
    if (m[2] == null && !rest.includes('点') && !dayGiven && !part) return null
  } else {
    return null
  }
  if (['下午', '晚上', '傍晚', 'pm'].includes(part) && h < 12) h += 12
  if (part === 'am' && h === 12) h = 0
  if (part === '中午' && h < 6) h += 12
  if (h > 23 || min > 59) return null

  let when = at(day ?? now, h, min)
  // A time alone that has already passed today means tomorrow.
  if (!dayGiven && when <= now) when = at(addDays(now, 1), h, min)
  if (weekday && when <= now) when = at(addDays(when, 7), h, min)
  return when > now ? when : null
}

function pad(n: number): string {
  return String(n).padStart(2, '0')
}

/** Formats a time as "今天 20:00", "明天 08:00" or "11月7日 周六 09:30", and in
 *  English as "Today 20:00" or "Sat, Nov 7 09:30". */
export function whenText(d: Date, now: Date): string {
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`
  const days = Math.round((at(d, 0, 0).getTime() - at(now, 0, 0).getTime()) / 86_400_000)
  if (days === 0) return t`今天 ${time}`
  if (days === 1) return t`明天 ${time}`
  const sameYear = d.getFullYear() === now.getFullYear()
  if (lang === 'en') {
    const date = new Intl.DateTimeFormat('en', { weekday: 'short', month: 'short', day: 'numeric', year: sameYear ? undefined : 'numeric' })
    return `${date.format(d)} ${time}`
  }
  if (days === 2) return `后天 ${time}`
  const year = sameYear ? '' : `${d.getFullYear()}年`
  return `${year}${d.getMonth() + 1}月${d.getDate()}日 周${WEEK[d.getDay()]} ${time}`
}

/** Returns the common preset times, relative to `now`. */
export function presets(now: Date): { label: string; when: Date }[] {
  const out = [{ label: t('1 小时后'), when: new Date(now.getTime() + 3_600_000) }]
  if (now.getHours() < 19) out.push({ label: t('今晚 8 点'), when: at(now, 20, 0) })
  out.push({ label: t('明天早上 8 点'), when: at(addDays(now, 1), 8, 0) })
  out.push({ label: t('明天下午 2 点'), when: at(addDays(now, 1), 14, 0) })
  const toMonday = ((8 - now.getDay()) % 7) || 7
  out.push({ label: t('下周一早上 8 点'), when: at(addDays(now, toMonday), 8, 0) })
  return out
}
