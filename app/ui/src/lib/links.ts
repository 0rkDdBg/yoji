// Links in a message: the hint labels that `o` shows on them, and detection of
// links whose text names one site but that lead to another.

/** Keys used to label links, home row first. Jumps use the same keys. */
const KEYS = 'asdfghjklqwertyuiopzxcvbnm'

/** Returns `n` labels of equal length, so that none is a prefix of another. */
export function hintLabels(n: number): string[] {
  if (n <= KEYS.length) return [...KEYS].slice(0, n)
  const out: string[] = []
  for (const a of KEYS) for (const b of KEYS) out.push(a + b)
  return out.slice(0, n)
}

/** Returns the host named by a link's text when the text looks like an
 *  address, such as "github.com/foo" or "https://例子.中国". The host is
 *  returned as ASCII (punycode). */
function namedHost(text: string): string | null {
  const m = text.trim().match(/^(?:https?:\/\/)?((?:[\p{L}\p{N}-]+\.)+[\p{L}]{2,})(?::\d+)?(?:[/?#]\S*)?$/u)
  if (!m) return null
  try {
    return new URL(`http://${m[1]}`).hostname.toLowerCase()
  } catch {
    return null
  }
}

/** Returns the host a link actually leads to, as ASCII (punycode), or null if
 *  it cannot be determined. */
export function hostOf(href: string): string | null {
  try {
    return new URL(href.trim()).hostname.toLowerCase() || null
  } catch {
    return null
  }
}

/** Returns both hosts when the text names one site and the link leads to
 *  another. A subdomain of the named site, or the other way round, counts as
 *  the same site. */
export function misleading(href: string, text: string): { named: string; real: string } | null {
  const named = namedHost(text)
  const real = hostOf(href)
  if (!named || !real) return null
  const a = named.replace(/^www\./, '')
  const b = real.replace(/^www\./, '')
  if (a === b || b.endsWith(`.${a}`) || a.endsWith(`.${b}`)) return null
  return { named, real }
}
