const val = (v) => {
	if (v === undefined || v === null || v === '') return v
	const n = Number(v)
	return Number.isNaN(n) ? v : n
}
const enc = encodeURIComponent

const speakerOpt = (store) => ({
	type: 'dropdown',
	id: 'speaker',
	label: 'Speaker',
	default: store.speakerList()[0]?.id ?? '',
	allowCustom: true,
	choices: store.speakerList().map((s) => ({ id: s.id, label: s.display_name || s.name })),
})
const keyOpt = (def, extra = {}) => ({ type: 'textinput', id: 'key', label: 'Setting key', default: def, ...extra })
const confirmOpt = { type: 'checkbox', id: 'confirm', label: 'Confirm (allow the write)', default: false }
const deltaOpt = (def) => ({ type: 'number', id: 'delta', label: 'Delta', default: def, min: -100, max: 100 })
const groupOpt = (store) => ({
	type: 'dropdown',
	id: 'group',
	label: 'Group',
	default: Object.keys(store.groups)[0] ?? '',
	allowCustom: true,
	choices: Object.keys(store.groups).map((g) => ({ id: g, label: g })),
})
const sceneOpt = (store) => ({
	type: 'dropdown',
	id: 'scene',
	label: 'Scene',
	default: store.scenes[0] ?? '',
	allowCustom: true,
	choices: store.scenes.map((s) => ({ id: s, label: s })),
})

/** Build action definitions. `run(method, path, body)` sends a request and reports errors. */
export function buildActions(store, run, onScene) {
	const sp = (o) => `/api/speakers/${enc(o.speaker)}`
	const st = (o) => `${sp(o)}/settings/${enc(o.key)}`
	const grp = (o) => `/api/groups/${enc(o.group)}/settings/${enc(o.key)}`
	return {
		set: {
			name: 'Set a speaker setting',
			options: [speakerOpt(store), keyOpt('level'), { type: 'textinput', id: 'value', label: 'Value', default: '0' }, confirmOpt],
			callback: async ({ options: o }) => run('PATCH', st(o), { value: val(o.value), confirm: !!o.confirm }),
		},
		step: {
			name: 'Step a setting up or down',
			options: [speakerOpt(store), keyOpt('level'), deltaOpt(1), confirmOpt],
			callback: async ({ options: o }) => run('POST', `${st(o)}/step`, { delta: Number(o.delta), confirm: !!o.confirm }),
		},
		toggle: {
			name: 'Toggle a setting (mute, phantom)',
			options: [speakerOpt(store), keyOpt('mute'), confirmOpt],
			callback: async ({ options: o }) => run('POST', `${st(o)}/toggle`, { confirm: !!o.confirm }),
		},
		cycle: {
			name: 'Cycle a setting (mode, LED)',
			options: [speakerOpt(store), keyOpt('mode'), deltaOpt(1), confirmOpt],
			callback: async ({ options: o }) => run('POST', `${st(o)}/cycle`, { delta: Number(o.delta), confirm: !!o.confirm }),
		},
		preset: {
			name: 'Recall a speaker preset',
			options: [speakerOpt(store), { type: 'number', id: 'value', label: 'Preset number', default: 1, min: 0, max: 99 }, confirmOpt],
			callback: async ({ options: o }) => run('PATCH', `${sp(o)}/settings/preset`, { value: Number(o.value), confirm: !!o.confirm }),
		},
		scene_recall: {
			name: 'Recall a scene',
			options: [sceneOpt(store), confirmOpt],
			callback: async ({ options: o }) => {
				await run('POST', `/api/scenes/${enc(o.scene)}/recall`, { confirm: !!o.confirm })
				onScene(o.scene)
			},
		},
		scene_save: {
			name: 'Save the current state as a scene',
			options: [{ type: 'textinput', id: 'scene', label: 'Scene name', default: 'Scene 1' }],
			callback: async ({ options: o }) => run('PUT', `/api/scenes/${enc(o.scene)}`, {}),
		},
		group: {
			name: 'Group: set, step, toggle or cycle on every member',
			options: [
				groupOpt(store),
				{
					type: 'dropdown',
					id: 'op',
					label: 'Operation',
					default: 'step',
					choices: ['set', 'step', 'toggle', 'cycle'].map((x) => ({ id: x, label: x })),
				},
				keyOpt('level'),
				{ type: 'textinput', id: 'value', label: 'Value (set only)', default: '', isVisible: (o) => o.op === 'set' },
				{ ...deltaOpt(1), isVisible: (o) => o.op === 'step' || o.op === 'cycle' },
				confirmOpt,
			],
			callback: async ({ options: o }) => {
				const c = !!o.confirm
				if (o.op === 'set') return run('PATCH', grp(o), { value: val(o.value), confirm: c })
				if (o.op === 'step') return run('POST', `${grp(o)}/step`, { delta: Number(o.delta), confirm: c })
				if (o.op === 'cycle') return run('POST', `${grp(o)}/cycle`, { delta: Number(o.delta), confirm: c })
				return run('POST', `${grp(o)}/toggle`, { confirm: c })
			},
		},
		reset: {
			name: 'Reset a speaker (EQ or all)',
			options: [
				speakerOpt(store),
				{ type: 'dropdown', id: 'scope', label: 'Scope', default: 'eq', choices: [{ id: 'eq', label: 'EQ' }, { id: 'all', label: 'All' }] },
				confirmOpt,
			],
			callback: async ({ options: o }) => run('POST', `${sp(o)}/reset`, { scope: o.scope, confirm: !!o.confirm }),
		},
		connect: {
			name: 'Connect, disconnect or reconnect a speaker',
			options: [
				speakerOpt(store),
				{
					type: 'dropdown',
					id: 'op',
					label: 'Operation',
					default: 'reconnect',
					choices: ['connect', 'disconnect', 'reconnect'].map((x) => ({ id: x, label: x })),
				},
			],
			callback: async ({ options: o }) => run('POST', `${sp(o)}/${o.op}`),
		},
		connect_all: {
			name: 'Connect all speakers',
			options: [],
			callback: async () => run('POST', '/api/connect-all'),
		},
		lock: {
			name: 'Lock the app (System Protection)',
			options: [],
			callback: async () => run('POST', '/api/protection/lock'),
		},
		unlock: {
			name: 'Unlock the app (System Protection)',
			options: [{ type: 'textinput', id: 'password', label: 'Password', default: '', useVariables: false }],
			callback: async ({ options: o }) => run('POST', '/api/protection/unlock', { password: o.password }),
		},
	}
}
