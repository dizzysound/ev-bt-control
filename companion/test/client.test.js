import { test } from 'node:test'
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { ApiClient } from '../src/client.js'

test('urls use TLS only when asked', () => {
	assert.equal(new ApiClient({ host: '127.0.0.1', port: 1 }).base, 'http://127.0.0.1:1')
	const c = new ApiClient({ host: 'example.test', port: 2, tls: true })
	assert.equal(c.base, 'https://example.test:2')
	assert.equal(c.wsUrl, 'wss://example.test:2/api/ws')
})

test('error text from the server never reaches the exception', async () => {
	const srv = createServer((req, res) => {
		res.statusCode = 500
		res.end('secret-reflected-value ' + req.headers.authorization)
	})
	await new Promise((r) => srv.listen(0, '127.0.0.1', r))
	const c = new ApiClient({ host: '127.0.0.1', port: srv.address().port, token: 'tok' })
	await assert.rejects(c.getState(), (e) => e.message === 'HTTP 500')
	srv.close()
})

test('close() terminates every socket and blocks reopening', () => {
	const c = new ApiClient({ host: '127.0.0.1', port: 1 })
	let n = 0
	c.sockets.add({ terminate: () => n++ })
	c.sockets.add({ terminate: () => n++ })
	c.close()
	assert.equal(n, 2)
	c.openSocket(() => {}, () => {})
	assert.equal(c.sockets.size, 0)
})

test('invalid JSON from a 200 reply never reaches the exception', async () => {
	const srv = createServer((req, res) => res.end('<html>secret-proxy-text</html>'))
	await new Promise((r) => srv.listen(0, '127.0.0.1', r))
	const c = new ApiClient({ host: '127.0.0.1', port: srv.address().port })
	await assert.rejects(c.getState(), (e) => e.message === 'invalid JSON response')
	srv.close()
})
