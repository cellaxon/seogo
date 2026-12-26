// The worker of the panel. All it does is run the seogo that target.json names, with
// one of four commands, and hand its answer to the panel. seogo decides who is shown,
// which chat a click goes to and what it says.
import { spawn } from 'node:child_process'
import { readFile } from 'node:fs/promises'
import { delimiter, dirname, join } from 'node:path'

const MOST = 1000 * 1000
const WAIT = 100 * 1000

/** What a number of a room or a person looks like. It is an argument, never a part of a command line. */
const number = (v) => typeof v === 'string' && v.length <= 200 && !v.startsWith('-') && !/[\u0000-\u001f\u007f]/.test(v)

function refuse(message) {
  return Object.assign(new Error(message), { code: 'invalid_params' })
}

function arguments_of(name, input) {
  const { room = '', ids = [] } = input ?? {}
  if (!number(room) || !Array.isArray(ids) || ids.length > 100 || !ids.every((i) => number(i) && i !== '')) {
    throw refuse('this is no number of a room or a person')
  }
  const who = ids.flatMap((i) => ['--id', i])
  switch (name) {
    case 'show':
      return ['show']
    case 'faces':
      return ['faces', ...who]
    case 'open':
      return ['open', '--room', room]
    default:
      return ['call', '--room', room, ...who]
  }
}

/** Orca runs this file with variables that would turn other programs into something else. */
export function environment(env, extra, execPath) {
  const out = {}
  let path = ''
  for (const [k, v] of Object.entries(env)) {
    if (/^path$/i.test(k)) path = v ?? ''
    else if (!/^(ELECTRON_|NODE_)/i.test(k)) out[k] = v
  }
  // seogo asks Orca with its command, which a worker does not always have in its PATH
  const beside = dirname(execPath)
  out.PATH = [path, join(beside, 'resources', 'bin'), join(beside, '..', 'Resources', 'bin'), beside].filter(Boolean).join(delimiter)
  return { ...out, ...extra }
}

function run(target, args, signal, start) {
  return new Promise((resolve, reject) => {
    const child = start(target.seogo, ['--workspace', target.workspace, ...target.options, 'panel', ...args], {
      env: environment(process.env, target.env, process.execPath),
      shell: false,
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'pipe']
    })
    const parts = []
    let size = 0
    let said = ''
    let ended = false
    const end = (f, v) => {
      if (ended) return
      ended = true
      clearTimeout(timer)
      signal?.removeEventListener('abort', stop)
      f(v)
    }
    const stop = () => {
      child.kill()
      end(reject, new Error('stopped'))
    }
    const timer = setTimeout(stop, WAIT)
    signal?.addEventListener('abort', stop)
    child.stdout.on('data', (d) => {
      size += d.length
      if (size > MOST) stop()
      else parts.push(d)
    })
    child.stderr.on('data', (d) => {
      if (said.length < 2000) said += d
    })
    child.on('error', (e) => end(reject, e))
    child.on('close', () => end(resolve, { out: Buffer.concat(parts).toString('utf8'), said }))
  })
}

/** What became of a command that gave no answer. The panel has the sentences. */
function without_answer(name, said) {
  // the clap of a seogo that has no such command
  if (/unrecognized subcommand|unexpected argument/.test(said)) return { v: 1, state: 'old_seogo' }
  const line = said.split('\n').find((l) => l.startsWith('error: '))
  return { v: 1, state: name === 'call' ? 'unknown' : 'failed', text: line ? line.slice(7, 500) : '' }
}

export async function ask(name, input, signal, folder = new URL('..', import.meta.url), start = spawn) {
  const args = arguments_of(name, input)
  const target = { options: [], env: {}, ...JSON.parse(await readFile(new URL('target.json', folder), 'utf8')) }
  try {
    const { out, said } = await run(target, args, signal, start)
    try {
      return JSON.parse(out)
    } catch {
      return without_answer(name, said)
    }
  } catch (e) {
    return e?.code === 'ENOENT' ? { v: 1, state: 'no_seogo' } : { v: 1, state: name === 'call' ? 'unknown' : 'failed', text: '' }
  }
}

export default function activate(orca) {
  for (const name of ['show', 'faces', 'open', 'call']) {
    orca.panels.handle(name, (input, { signal } = {}) => ask(name, input, signal))
  }
}
