import { limitActive } from './store.js'

const FIELDS = [
	['name', 'name'],
	['connection', 'connection'],
	['level', 'level (dB)'],
	['mode', 'mode'],
	['mute', 'mute'],
	['signal', 'signal'],
	['limiter', 'limiter state'],
	['preset', 'preset'],
	['preset_title', 'preset title'],
]
const id = (sid, f) => `${sid.replace(/[^A-Za-z0-9_-]/g, '_')}_${f}`

export function variableDefinitions(store) {
	const defs = []
	for (const sp of store.speakerList()) {
		for (const [f, label] of FIELDS) defs.push({ variableId: id(sp.id, f), name: `${sp.display_name || sp.name} ${label}` })
	}
	defs.push({ variableId: 'locked', name: 'App locked' }, { variableId: 'last_scene', name: 'Last recalled scene' }, { variableId: 'connected_count', name: 'Connected speakers' })
	return defs
}

export function variableValues(store) {
	const v = { locked: store.locked ? 'locked' : 'unlocked', last_scene: store.lastScene, connected_count: 0 }
	for (const sp of store.speakerList()) {
		const s = sp.settings || {}
		if (sp.connection === 'connected') v.connected_count++
		v[id(sp.id, 'name')] = sp.display_name || sp.name
		v[id(sp.id, 'connection')] = sp.connection
		v[id(sp.id, 'level')] = s.level ?? ''
		v[id(sp.id, 'mode')] = s.mode ?? ''
		v[id(sp.id, 'mute')] = s.mute ? 'MUTE' : ''
		v[id(sp.id, 'signal')] = s.signal ? 'SIG' : ''
		v[id(sp.id, 'limiter')] = limitActive(s.limiter) ? String(s.limiter) : ''
		v[id(sp.id, 'preset')] = s.preset ?? ''
		v[id(sp.id, 'preset_title')] = s.preset_title ?? ''
	}
	return v
}
