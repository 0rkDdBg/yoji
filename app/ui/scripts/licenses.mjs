// Prints the licenses of the npm packages compiled into the UI bundle.
// A build with source maps tells which packages the bundle contains, so a
// package used only by the build tools is left out.
//
//   node scripts/licenses.mjs

import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { build } from 'vite'

const out = mkdtempSync(join(tmpdir(), 'yoji-licenses-'))
try {
  await build({ logLevel: 'silent', build: { outDir: out, emptyOutDir: true, sourcemap: true } })
  const names = new Set()
  for (const file of readdirSync(join(out, 'assets'))) {
    if (!file.endsWith('.map')) continue
    for (const source of JSON.parse(readFileSync(join(out, 'assets', file), 'utf8')).sources) {
      const m = source.match(/node_modules\/((?:@[^/]+\/)?[^/]+)\//g)
      if (m) names.add(m.at(-1).slice('node_modules/'.length, -1))
    }
  }

  // Packages with the same license text are listed together.
  const byText = new Map()
  for (const name of [...names].sort()) {
    const dir = join('node_modules', name)
    const meta = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'))
    // A dual-licensed package has one file per license.
    const files = readdirSync(dir)
      .filter((f) => /^(licen[cs]e|copying)([.-]|$)/i.test(f) && !f.endsWith('.spdx'))
      .sort()
    if (!files.length) throw new Error(`${name} has no license file`)
    const text = files.map((f) => readFileSync(join(dir, f), 'utf8').trim()).join('\n\n')
    const entry = byText.get(text) ?? { license: meta.license, used: [] }
    entry.used.push(`${name} ${meta.version}`)
    byText.set(text, entry)
  }
  for (const [text, { license, used }] of byText) {
    console.log('-'.repeat(72))
    console.log(`${license}\n\nUsed by:\n${used.map((u) => `  ${u}`).join('\n')}\n\n${text}\n`)
  }
} finally {
  rmSync(out, { recursive: true, force: true })
}
