// node npm/pack.mjs OUT PLATFORM-ARCH=BINARY ...
// Lays out the npm packages in OUT: one per binary, and `codescope-mcp`, which picks one.
// It publishes nothing.
import { chmodSync, copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { execFileSync } from 'node:child_process'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const engine = join(dirname(fileURLToPath(import.meta.url)), '..')
const [out, ...builds] = process.argv.slice(2)
if (!out || !builds.length) throw new Error('usage: node npm/pack.mjs OUT PLATFORM-ARCH=BINARY ...')
if (existsSync(out) && readdirSync(out).length) throw new Error(`${out} is not empty`)
const version = readFileSync(join(engine, 'Cargo.toml'), 'utf8').match(/^version = "(.+)"/m)[1]
const about = {
  version,
  license: 'MIT',
  author: 'Abdulmunim Jundurahman',
  repository: { type: 'git', url: 'git+https://github.com/abdulmunimjemal/codescope-mcp.git' },
}
const write = (dir, pkg) => writeFileSync(join(dir, 'package.json'), JSON.stringify(pkg, null, 2) + '\n')

// Everything compiled into the program, with its licence.
function notices() {
  const args = ['metadata', '--format-version=1', '--locked', '--manifest-path', join(engine, 'Cargo.toml')]
  const meta = JSON.parse(execFileSync('cargo', args, { maxBuffer: 1 << 28 }))
  const node = new Map(meta.resolve.nodes.map((n) => [n.id, n]))
  const used = new Set()
  const visit = (id) => {
    if (used.has(id)) return
    used.add(id)
    for (const d of node.get(id).deps) if (d.dep_kinds.some((k) => k.kind !== 'dev')) visit(d.pkg)
  }
  visit(meta.resolve.root)
  const texts = new Map()
  const bare = []
  for (const p of meta.packages.filter((p) => used.has(p.id) && p.id !== meta.resolve.root)) {
    const dir = dirname(p.manifest_path)
    const files = readdirSync(dir).filter((f) => /^(licen[sc]e|copying|notice|unlicense)/i.test(f) && /^[^.]+(\.(md|txt))?$|-/i.test(f))
    const what = `${p.name} ${p.version} (${p.license ?? 'see its files'})`
    if (!files.length) bare.push(what)
    for (const f of files) {
      let t
      try {
        t = readFileSync(join(dir, f), 'utf8').trim()
      } catch {
        continue
      }
      texts.set(t, [...(texts.get(t) ?? []), what])
    }
  }
  const line = '\n\n' + '='.repeat(78) + '\n\n'
  const own = readdirSync(join(engine, 'licenses')).sort().map((f) => `${f}\n\n${readFileSync(join(engine, 'licenses', f), 'utf8').trim()}`)
  const crates = [...texts].map(([t, who]) => `${[...new Set(who)].join('\n')}\n\n${t}`)
  const rest = bare.length ? [`These name their licence and ship no text of it:\n${bare.join('\n')}`] : []
  return ['codescope contains the following work of others.', ...own, ...crates, ...rest].join(line) + '\n'
}

const legal = notices()
const optional = {}
for (const b of builds) {
  const [target, file] = b.split('=')
  const [os, cpu] = target.split('-')
  const name = `codescope-mcp-${target}`
  const dir = join(out, name)
  const program = os === 'win32' ? 'codescope.exe' : 'codescope'
  mkdirSync(dir, { recursive: true })
  copyFileSync(file, join(dir, program))
  chmodSync(join(dir, program), 0o755)
  copyFileSync(join(engine, '..', 'LICENSE'), join(dir, 'LICENSE'))
  writeFileSync(join(dir, 'THIRD-PARTY-NOTICES.txt'), legal)
  write(dir, { name, ...about, description: `The ${target} build of codescope-mcp`, os: [os], cpu: [cpu], files: [program, 'THIRD-PARTY-NOTICES.txt'] })
  optional[name] = version
}
const main = join(out, 'codescope-mcp')
mkdirSync(main, { recursive: true })
copyFileSync(join(engine, 'npm', 'codescope.js'), join(main, 'codescope.js'))
chmodSync(join(main, 'codescope.js'), 0o755)
copyFileSync(join(engine, 'README.md'), join(main, 'README.md'))
copyFileSync(join(engine, '..', 'LICENSE'), join(main, 'LICENSE'))
write(main, {
  name: 'codescope-mcp',
  ...about,
  description: 'Tells coding agents what an edit really broke, what it affects and which tests to run. TypeScript, JavaScript, Python and Go.',
  type: 'module',
  bin: { codescope: 'codescope.js' },
  files: ['codescope.js'],
  engines: { node: '>=18' },
  keywords: ['mcp', 'model-context-protocol', 'coding-agent', 'claude-code', 'cursor', 'codex', 'code-review', 'impact-analysis', 'test-selection'],
  homepage: 'https://github.com/abdulmunimjemal/codescope-mcp#readme',
  bugs: { url: 'https://github.com/abdulmunimjemal/codescope-mcp/issues' },
  optionalDependencies: optional,
})
console.log(`${readdirSync(out).length} packages, version ${version}, in ${out}`)
