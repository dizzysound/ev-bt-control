import { test, before, after } from 'node:test'
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { ApiClient } from '../src/client.js'
import { Store } from '../src/store.js'
import { buildActions } from '../src/actions.js'
import { buildFeedbacks } from '../src/feedbacks.js'
import { buildPresets } from '../src/presets.js'
import { variableDefinitions, variableValues } from '../src/variables.js'

// Needs the app checkout: EVBT_ROOT (default: parent folder) with a Python venv that has the app deps.
const ROOT = process.env.EVBT_ROOT || resolve(import.meta.dirname, '..', '..')
const PY = process.env.EVBT_PYTHON || join(ROOT, '.venv', 'bin', 'python')
const PORT = 18700 + Math.floor(Math.random() * 500)
let proc, client, store, scenesSeen = []

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
async function waitUp() {
	for (let i = 0; i < 100; i++) {
		try {
			await client.getState()
			return
		} catch {
			await sleep(100)
		}
	}
	throw new Error('simulator server did not start')
}
const run = (m, p, b) => client.call(m, p, b)
const actions = () => buildActions(store, run, (s) => (store.lastScene = s))
const act = (id, options) => actions()[id].callback({ options })
const refresh = async () => store.setState(await client.getState())

before(async () => {
	const data = join(mkdtempSync(join(tmpdir(), 'evbt-')), 'data.json')
	proc = spawn(PY, ['-m', 'evbt.api', '--transport', 'sim', '--no-auth', '--port', String(PORT), '--data', data], { cwd: ROOT, stdio: 'ignore' })
	proc.unref()
	client = new ApiClient({ host: '127.0.0.1', port: PORT, token: '' })
	store = new Store()
	await waitUp()
	await refresh()
})
after(() => {
	client?.close()
	proc?.kill('SIGKILL')
})

test('state lists the 3 simulated speakers', () => {
	assert.deepEqual(store.speakerList().map((s) => s.id), ['evolve-l', 'evolve-r', 'sub'])
})

test('set, step, toggle, cycle change the speaker', async () => {
	await act('set', { speaker: 'evolve-l', key: 'level', value: '-6', confirm: true })
	await act('step', { speaker: 'evolve-l', key: 'level', delta: 2, confirm: true })
	await act('toggle', { speaker: 'sub', key: 'mute', confirm: true })
	await act('cycle', { speaker: 'sub', key: 'mode', delta: 1, confirm: true })
	await refresh()
	assert.equal(store.get('evolve-l', 'level'), -4)
	assert.equal(store.get('sub', 'mute'), true)
	assert.notEqual(store.get('sub', 'mode'), 'MUSIC')
})

test('preset recall, reset, connect', async () => {
	await act('preset', { speaker: 'evolve-r', value: 2, confirm: true })
	await act('reset', { speaker: 'evolve-l', scope: 'eq', confirm: true })
	await act('connect', { speaker: 'sub', op: 'reconnect' })
	await act('connect_all', {})
	await refresh()
	assert.equal(store.get('evolve-r', 'preset'), 2)
})

test('invalid value is rejected with the server status', async () => {
	await assert.rejects(act('set', { speaker: 'evolve-l', key: 'treble', value: '99', confirm: true }), /422/)
	await assert.rejects(act('set', { speaker: 'nope', key: 'level', value: '1', confirm: true }), /404/)
})

test('scene save and recall, group step', async () => {
	await act('set', { speaker: 'evolve-l', key: 'level', value: '-10', confirm: true })
	await act('scene_save', { scene: 'Test' })
	await act('set', { speaker: 'evolve-l', key: 'level', value: '0', confirm: true })
	await refresh()
	assert.deepEqual(store.scenes, ['Test'])
	await act('scene_recall', { scene: 'Test', confirm: true })
	assert.equal(store.lastScene, 'Test')
	await refresh()
	assert.equal(store.get('evolve-l', 'level'), -10)
	await run('PUT', '/api/groups/Mains', { members: ['evolve-l', 'evolve-r'] })
	await refresh()
	await act('group', { group: 'Mains', op: 'step', key: 'level', delta: -1, confirm: true })
	await refresh()
	assert.equal(store.get('evolve-l', 'level'), -11)
})

test('lock and unlock', async () => {
	await run('POST', '/api/protection/set', { password: 'pass1234' })
	await act('lock', {})
	await refresh()
	assert.equal(store.locked, true)
	await assert.rejects(act('step', { speaker: 'sub', key: 'level', delta: 1, confirm: true }), /423/)
	await act('unlock', { password: 'pass1234' })
	await refresh()
	assert.equal(store.locked, false)
	await run('POST', '/api/protection/remove', { password: 'pass1234' })
})

test('websocket pushes changes into the store', async () => {
	const seen = []
	const up = new Promise((res) => client.openSocket((m) => { seen.push(m); store.apply(m) }, (ok) => ok && res()))
	await up
	await act('set', { speaker: 'sub', key: 'level', value: '-3', confirm: true })
	for (let i = 0; i < 50 && !seen.some((m) => m.type === 'change' && m.key === 'level'); i++) await sleep(50)
	client.close()
	assert.equal(store.get('sub', 'level'), -3)
})

test('feedbacks, variables, presets build from live state', async () => {
	await refresh()
	const fb = buildFeedbacks(store)
	assert.equal(fb.connected.callback({ options: { speaker: 'sub' } }), true)
	assert.equal(fb.mute.callback({ options: { speaker: 'sub' } }), false)
	assert.equal(fb.limit.callback({ options: { speaker: 'sub' } }), false)
	assert.equal(fb.preset.callback({ options: { speaker: 'evolve-r', preset: 2 } }), true)
	assert.equal(fb.lock.callback({}), false)
	const v = variableValues(store)
	assert.equal(v.sub_level, -3)
	assert.equal(v.connected_count, 3)
	const ids = new Set(variableDefinitions(store).map((d) => d.variableId))
	for (const k of Object.keys(v)) assert.ok(ids.has(k), `variable ${k} has a definition`)
	const p = buildPresets(store)
	for (const sid of ['evolve-l', 'evolve-r', 'sub']) {
		assert.ok(p[`${sid}_level_up`] && p[`${sid}_level_down`] && p[`${sid}_mute`])
	}
	assert.ok(p['evolve-l_mode'] && p.scene_0)
	const defs = actions()
	for (const pr of Object.values(p)) for (const st of pr.steps) for (const a of st.down) assert.ok(defs[a.actionId], a.actionId)
})

test('token goes out as a Bearer header', () => {
	const c = new ApiClient({ host: 'h', port: 1, token: 'abc' })
	assert.equal(c.headers().Authorization, 'Bearer abc')
	assert.equal(new ApiClient({ host: 'h', port: 1 }).headers().Authorization, undefined)
})
