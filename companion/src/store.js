/** Mirror of the app state. Pure data, no I/O, so tests can drive it directly. */
export class Store {
	constructor() {
		this.speakers = new Map()
		this.scenes = []
		this.groups = {}
		this.locked = false
		this.lastScene = ''
	}

	/** Apply a full snapshot from /api/state or a WS "state" message. */
	setState(s) {
		this.speakers = new Map((s.speakers || []).map((sp) => [sp.id, sp]))
		this.scenes = s.scenes || []
		this.groups = s.groups || {}
		this.locked = !!s.locked
	}

	/** Apply one WS message. Returns true when the speaker list or scene list changed shape. */
	apply(m) {
		if (m.type === 'state') {
			const before = this.shapeKey()
			this.setState(m)
			return before !== this.shapeKey()
		}
		if (m.type === 'change') {
			const sp = this.speakers.get(m.speaker)
			if (sp) sp.settings[m.key] = m.value
		} else if (m.type === 'connection') {
			const sp = this.speakers.get(m.speaker)
			if (sp) {
				sp.connection = m.connection
				sp.error = m.error
			}
		} else if (m.type === 'scenes') {
			this.scenes = m.scenes
		}
		return false
	}

	shapeKey() {
		return JSON.stringify([[...this.speakers.keys()], Object.keys(this.groups)])
	}

	speakerList() {
		return [...this.speakers.values()]
	}

	get(id, key) {
		return this.speakers.get(id)?.settings?.[key]
	}
}

export const limitActive = (v) => v !== undefined && v !== null && v !== 'IDLE' && v !== false
