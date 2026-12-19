import test from "node:test";
import assert from "node:assert/strict";
import { apiBase } from "../io.github.dizzysound.evbt.sdPlugin/src/api-url.js";

test("default and loopback http are accepted", () => {
  assert.equal(apiBase(""), "http://127.0.0.1:8765");
  assert.equal(apiBase("http://localhost:9000/x"), "http://localhost:9000");
  assert.equal(apiBase("http://[::1]:8765"), "http://[::1]:8765");
});
test("remote http is refused, remote https is accepted", () => {
  assert.throws(() => apiBase("http://192.0.2.5:8765"), /https/);
  assert.equal(apiBase("https://speakers.example:8765"), "https://speakers.example:8765");
});
test("bad schemes, credentials and junk are refused", () => {
  assert.throws(() => apiBase("file:///etc/passwd"));
  assert.throws(() => apiBase("javascript:alert(1)"));
  assert.throws(() => apiBase("https://user:pw@host.example"));
  assert.throws(() => apiBase("not a url"));
});
