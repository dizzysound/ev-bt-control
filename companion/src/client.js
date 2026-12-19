import WebSocket from 'ws'

/** HTTP and WebSocket client for the EV BT control local API. */
export class ApiClient {
	constructor({ host, port, token, tls }, log = () => {}) {
		this.base = `${tls ? 'https' : 'http'}://${host.includes(':') ? `[${host}]` : host}:${port}`
		this.wsUrl = `${tls ? 'wss' : 'ws'}://${host.includes(':') ? `[${host}]` : host}:${port}/api/ws`
		this.token = token || ''
		this.log = log
		this.sockets = new Set()
		this.closed = false
	}

	headers(json = true) {
		const h = {}
		if (json) h['Content-Type'] = 'application/json'
		if (this.token) h.Authorization = `Bearer ${this.token}`
		return h
	}

	async call(method, path, body) {
		const r = await fetch(this.base + path, {
			method,
			headers: this.headers(body !== undefined),
			body: body === undefined ? undefined : JSON.stringify(body),
			signal: AbortSignal.timeout(15000),
		})
		if (!r.ok) {
			await r.body?.cancel().catch(() => {})
			throw new Error(`HTTP ${r.status}`)
		}
		const text = await r.text()
		if (!text) return {}
		try {
			return JSON.parse(text)
		} catch {
			// never put the response text in the error: it can come from a proxy or a remote host
			throw new Error('invalid JSON response')
		}
	}

	getState() {
		return this.call('GET', '/api/state')
	}

	getSpecs() {
		return this.call('GET', '/api/specs')
	}

	/** Open the event socket. Reconnects with backoff until close() is called. */
	openSocket(onMessage, onStatus) {
		if (this.closed) return
		let delay = 1000
		const connect = () => {
			if (this.closed) return
			const ws = new WebSocket(this.wsUrl, { headers: this.headers(false) })
			this.ws = ws
			this.sockets.add(ws)
			ws.on('open', () => {
				delay = 1000
				onStatus(true)
			})
			ws.on('message', (data) => {
				try {
					onMessage(JSON.parse(data.toString()))
				} catch (e) {
					this.log('warn', 'bad socket message')
				}
			})
			ws.on('error', () => this.log('debug', 'socket error'))
			ws.on('close', () => {
				this.sockets.delete(ws)
				onStatus(false)
				if (this.closed) return
				this.timer = setTimeout(connect, delay)
				delay = Math.min(delay * 2, 15000)
			})
		}
		connect()
	}

	close() {
		this.closed = true
		clearTimeout(this.timer)
		for (const ws of this.sockets) ws.terminate()
		this.sockets.clear()
	}
}
