#!/usr/bin/env node
// Starts the program built for this machine, which npm installed next to this one.
import { spawn } from 'node:child_process'
import { createRequire } from 'node:module'
import { fileURLToPath } from 'node:url'

const name = `codescope-mcp-${process.platform}-${process.arch}`
let program = process.env.CODESCOPE_BINARY
if (!program) {
  try {
    program = createRequire(import.meta.url).resolve(`${name}/codescope${process.platform === 'win32' ? '.exe' : ''}`)
  } catch {
    console.error(
      `codescope: the package ${name} is not installed. Either there is no build for this kind of machine, ` +
        `or npm was told to leave out optional dependencies. Try: npm install -g codescope-mcp --include=optional`,
    )
    process.exit(1)
  }
}

const child = spawn(program, process.argv.slice(2), {
  stdio: 'inherit',
  windowsHide: true,
  env: { ...process.env, CODESCOPE_LAUNCHER: fileURLToPath(import.meta.url) },
})
for (const s of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(s, () => child.kill(s))
child.on('error', (e) => {
  console.error(`codescope: could not start ${program}: ${e.message}`)
  process.exit(1)
})
child.on('exit', (code, signal) => {
  if (!signal) process.exit(code ?? 1)
  process.removeAllListeners(signal)
  process.kill(process.pid, signal)
})
