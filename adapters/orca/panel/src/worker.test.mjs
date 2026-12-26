import { assert, mockHost, mountWorker, test } from 'orca/testing'
import { spawn } from 'node:child_process'
import { mkdtemp, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import * as main from './worker.mjs'

// seogo is played by a script of node; what the worker gave it is kept in `given`.
let given
async function played(script) {
  const dir = await mkdtemp(join(tmpdir(), 'seogo-panel-'))
  await writeFile(join(dir, 'play.cjs'), script)
  await writeFile(join(dir, 'target.json'), JSON.stringify({ seogo: 'seogo', workspace: 'W', options: ['--config', 'C'], env: { SEOGO_X: '1' } }))
  const start = (program, args, options) => {
    given = { program, args, options }
    return spawn(process.execPath, [join(dir, 'play.cjs')], { ...options, env: process.env })
  }
  return [undefined, pathToFileURL(dir + '/'), start]
}

test('the worker answers the four requests and says when seogo is gone', async () => {
  const worker = await mountWorker(main, { host: mockHost() })
  assert.deepEqual(await worker.request('show'), { v: 1, state: 'no_seogo' })
  await assert.rejects(worker.request('call', { room: '--x', ids: ['1'] }))
  await assert.rejects(worker.request('call', { room: '01', ids: ['-1'] }))
  await assert.rejects(worker.request('call', { room: '01', ids: ['a\nb'] }))
  assert.deepEqual(worker.refusals, [])
})

test('it gives seogo the numbers as arguments, and none of the variables of Orca', async () => {
  process.env.ELECTRON_X = '1'
  assert.deepEqual(await main.ask('call', { room: '01', ids: ['0002', '; rm x'] }, ...(await played('console.log(JSON.stringify({ v: 1, state: "sent" }))'))), { v: 1, state: 'sent' })
  assert.deepEqual(given.args, ['--workspace', 'W', '--config', 'C', 'panel', 'call', '--room', '01', '--id', '0002', '--id', '; rm x'])
  const { env, shell } = given.options
  assert.equal(shell, false)
  assert.ok(env.SEOGO_X === '1' && env.PATH && !Object.keys(env).some((k) => /^(ELECTRON|NODE)_/.test(k)), Object.keys(env).join())
})

test('an old seogo, a broken one, and one that ends without an answer', async () => {
  const says = (text) => played(`process.stderr.write(${JSON.stringify(text)});process.exitCode=2`)
  assert.equal((await main.ask('show', {}, ...(await says("error: unrecognized subcommand 'panel'\n")))).state, 'old_seogo')
  assert.deepEqual(await main.ask('show', {}, ...(await says('error: a broken config\n'))), { v: 1, state: 'failed', text: 'a broken config' })
  // it may have been sent, so nobody says that it failed
  assert.equal((await main.ask('call', { room: '01', ids: ['1'] }, ...(await says('')))).state, 'unknown')
})

test('a request that is given up ends its seogo', async () => {
  const [, folder, start] = await played('setInterval(() => {}, 1000)')
  const stop = new AbortController()
  setTimeout(() => stop.abort(), 200)
  assert.equal((await main.ask('open', { room: '01' }, stop.signal, folder, start)).state, 'failed')
})
