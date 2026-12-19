import { combineRgb } from '@companion-module/base'
import { limitActive } from './store.js'

const spOpt = (store) => ({
	type: 'dropdown',
	id: 'speaker',
	label: 'Speaker',
	default: store.speakerList()[0]?.id ?? '',
	allowCustom: true,
	choices: store.speakerList().map((s) => ({ id: s.id, label: s.display_name || s.name })),
})
const red = { bgcolor: combineRgb(180, 0, 0), color: combineRgb(255, 255, 255) }
const green = { bgcolor: combineRgb(0, 140, 0), color: combineRgb(255, 255, 255) }
const amber = { bgcolor: combineRgb(200, 120, 0), color: combineRgb(0, 0, 0) }

export function buildFeedbacks(store) {
	const bool = (name, defaultStyle, extra, cb) => ({
		type: 'boolean',
		name,
		defaultStyle,
		options: [spOpt(store), ...extra],
		callback: ({ options: o }) => cb(o),
	})
	return {
		connected: bool('Speaker connected', green, [], (o) => store.speakers.get(o.speaker)?.connection === 'connected'),
		mute: bool('Speaker muted', red, [], (o) => store.get(o.speaker, 'mute') === true),
		signal: bool('Signal present', green, [], (o) => store.get(o.speaker, 'signal') === true),
		limit: bool('Limiter active', amber, [], (o) => limitActive(store.get(o.speaker, 'limiter'))),
		mode: bool('Mode equals', green, [{ type: 'textinput', id: 'mode', label: 'Mode', default: 'LIVE' }], (o) => store.get(o.speaker, 'mode') === o.mode),
		preset: bool('Preset active', green, [{ type: 'number', id: 'preset', label: 'Preset', default: 1, min: 0, max: 99 }], (o) => Number(store.get(o.speaker, 'preset')) === Number(o.preset)),
		scene: {
			type: 'boolean',
			name: 'Scene was the last one recalled',
			defaultStyle: green,
			options: [{ type: 'textinput', id: 'scene', label: 'Scene', default: '' }],
			callback: ({ options: o }) => store.lastScene !== '' && store.lastScene === o.scene,
		},
		lock: {
			type: 'boolean',
			name: 'App locked (System Protection)',
			defaultStyle: red,
			options: [],
			callback: () => store.locked,
		},
	}
}
