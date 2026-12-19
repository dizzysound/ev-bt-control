import { InstanceBase, InstanceStatus, runEntrypoint } from '@companion-module/base'
import { ApiClient } from './client.js'
import { Store } from './store.js'
import { buildActions } from './actions.js'
import { buildFeedbacks } from './feedbacks.js'
import { buildPresets } from './presets.js'
import { variableDefinitions, variableValues } from './variables.js'

const LOOPBACK = new Set(['127.0.0.1', 'localhost', '::1'])

class EvbtInstance extends InstanceBase {
	constructor(internal) {
		super(internal)
		this.store = new Store()
	}

	async init(config) {
		await this.configUpdated(config)
	}

	async destroy() {
		this.client?.close()
	}

	getConfigFields() {
		return [
			{ type: 'textinput', id: 'host', label: 'App host', width: 8, default: '127.0.0.1' },
			{ type: 'number', id: 'port', label: 'App port', width: 4, default: 8765, min: 1, max: 65535 },
			{ type: 'checkbox', id: 'tls', label: 'Use HTTPS/WSS (required for any non-local host)', width: 12, default: false },
			{ type: 'textinput', id: 'token', label: 'API token (secret)', width: 12, default: '', secret: true },
		]
	}

	async configUpdated(config) {
		this.config = config
		this.client?.close()
		this.client = null
		const host = config.host || '127.0.0.1'
		if (!config.tls && !LOOPBACK.has(host)) {
			this.updateStatus(InstanceStatus.BadConfig, 'remote host needs HTTPS/WSS (enable TLS)')
			return
		}
		const client = new ApiClient(
			{ host, port: config.port || 8765, token: config.token, tls: config.tls },
			(level, msg) => this.log(level, msg),
		)
		this.client = client
		this.updateStatus(InstanceStatus.Connecting)
		await this.reload(client)
		if (this.client !== client) return // a newer configUpdated replaced this one
		client.openSocket(
			(m) => {
				if (this.client === client) this.onMessage(m)
			},
			(up) => {
				if (this.client !== client) return
				if (up) {
					this.reload(client)
				} else {
					this.updateStatus(InstanceStatus.ConnectionFailure, 'event socket closed')
				}
			},
		)
	}

	async reload(client = this.client) {
		if (!client) return
		try {
			const state = await client.getState()
			if (this.client !== client) return
			this.store.setState(state)
			this.updateStatus(InstanceStatus.Ok)
			this.rebuild()
		} catch (e) {
			if (this.client !== client) return
			const bad = /^HTTP 40[13]$/.test(String(e.message))
			this.updateStatus(bad ? InstanceStatus.AuthenticationFailure : InstanceStatus.ConnectionFailure, bad ? 'API token rejected' : 'cannot reach the app')
		}
	}

	onMessage(m) {
		const reshape = this.store.apply(m)
		if (m.type === 'state' || m.type === 'scenes' || reshape) this.rebuild()
		else this.refresh()
		if (m.type === 'app') this.reload()
	}

	/** Re-publish definitions that depend on the speaker, group and scene lists. */
	rebuild() {
		this.setActionDefinitions(
			buildActions(this.store, (m, p, b) => this.send(m, p, b), (scene) => {
				this.store.lastScene = scene
				this.refresh()
			}),
		)
		this.setFeedbackDefinitions(buildFeedbacks(this.store))
		this.setVariableDefinitions(variableDefinitions(this.store))
		this.setPresetDefinitions(buildPresets(this.store))
		this.refresh()
	}

	refresh() {
		this.setVariableValues(variableValues(this.store))
		this.checkFeedbacks()
	}

	async send(method, path, body) {
		if (!this.client) throw new Error('not connected')
		try {
			const r = await this.client.call(method, path, body)
			this.log('debug', `${method} ${path} ok`)
			const bad = Object.values(r?.connect_results ?? {}).filter((x) => x.connection !== 'connected').length
			if (bad) this.log('warn', `${bad} speaker(s) did not connect`)
			return r
		} catch (e) {
			this.log('error', `${method} ${path} failed: ${e.message}`)
			throw e
		}
	}
}

runEntrypoint(EvbtInstance, [])
