import { combineRgb } from '@companion-module/base'

const WHITE = combineRgb(255, 255, 255)
const BLACK = combineRgb(0, 0, 0)
const vid = (sid, f) => `${sid.replace(/[^A-Za-z0-9_-]/g, '_')}_${f}`

const press = (actionId, options) => ({ down: [{ actionId, options }], up: [] })
const btn = (category, name, text, steps, feedbacks = []) => ({
	type: 'button',
	category,
	name,
	style: { text, size: 'auto', color: WHITE, bgcolor: BLACK },
	steps: [steps],
	feedbacks,
})

/** Ready button set: per speaker level, mode, mute, status; plus scene recall and global keys. */
export function buildPresets(store) {
	const out = {}
	for (const sp of store.speakerList()) {
		const sid = sp.id
		const cat = sp.display_name || sp.name
		const fb = (feedbackId, extra = {}, style) => ({ feedbackId, options: { speaker: sid, ...extra }, ...(style ? { style } : {}) })
		out[`${sid}_level_up`] = btn(cat, `${cat} level up`, `${cat}\\n$(evbt:${vid(sid, 'level')}) dB\\nUP`, { down: [{ actionId: 'step', options: { speaker: sid, key: 'level', delta: 1, confirm: true } }], up: [] })
		out[`${sid}_level_down`] = btn(cat, `${cat} level down`, `${cat}\\n$(evbt:${vid(sid, 'level')}) dB\\nDOWN`, { down: [{ actionId: 'step', options: { speaker: sid, key: 'level', delta: -1, confirm: true } }], up: [] })
		out[`${sid}_mute`] = btn(cat, `${cat} mute`, `${cat}\\nMUTE`, press('toggle', { speaker: sid, key: 'mute', confirm: true }), [fb('mute', {}, { bgcolor: combineRgb(180, 0, 0), color: WHITE })])
		if (sp.model === 'evolve50' || sp.settings?.mode !== undefined) {
			out[`${sid}_mode`] = btn(cat, `${cat} mode`, `${cat}\\n$(evbt:${vid(sid, 'mode')})`, press('cycle', { speaker: sid, key: 'mode', delta: 1, confirm: true }))
		}
		out[`${sid}_status`] = btn(cat, `${cat} status`, `${cat}\\n$(evbt:${vid(sid, 'connection')})\\n$(evbt:${vid(sid, 'limiter')})`, press('connect', { speaker: sid, op: 'reconnect' }), [
			fb('connected', {}, { bgcolor: combineRgb(0, 140, 0), color: WHITE }),
			fb('limit', {}, { bgcolor: combineRgb(200, 120, 0), color: BLACK }),
		])
	}
	store.scenes.forEach((scene, i) => {
		out[`scene_${i}`] = btn('Scenes', `Recall ${scene}`, `Scene\\n${scene}`, press('scene_recall', { scene, confirm: true }), [
			{ feedbackId: 'scene', options: { scene }, style: { bgcolor: combineRgb(0, 140, 0), color: WHITE } },
		])
	})
	out.connect_all = btn('System', 'Connect all', 'Connect\\nall', press('connect_all', {}))
	out.lock = btn('System', 'Lock app', 'Lock', press('lock', {}), [{ feedbackId: 'lock', options: {}, style: { bgcolor: combineRgb(180, 0, 0), color: WHITE } }])
	return out
}
