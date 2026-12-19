import streamDeck, { action, SingletonAction } from "@elgato/streamdeck";
import { apiBase } from "./api-url.js";
import { keyItems } from "./keys.js";

// Thin client of the local evbt HTTP API. Per-key settings come from the property inspector.
// No token typed in the plugin: ask the evbt on this computer for it (it answers only a loopback request).
// A token typed in the property inspector always wins.
const localTokens = new Map();   // base URL -> token, only for loopback bases, only non-empty
const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]"]);
async function tokenFor(base, g) {
  if (g.token) return g.token;
  const u = new URL(base);
  if (u.protocol !== "http:" || !LOOPBACK.has(u.hostname)) return "";
  if (!localTokens.has(base)) {
    try {
      const r = await fetch(base + "/api/pair-token", {redirect: "error"});
      if (r.ok) {
        const t = (await r.json()).token || "";
        if (t) localTokens.set(base, t);
      }
    } catch { /* the app is not running yet: try again on the next key press */ }
  }
  return localTokens.get(base) || "";
}

async function call(s, method, path, body) {
  const g = (await streamDeck.settings.getGlobalSettings()) || {};
  const base = apiBase(s.url);
  const send = async () => {
    const headers = {"Content-Type": "application/json"};
    const tok = await tokenFor(base, g);
    if (tok) headers.Authorization = "Bearer " + tok;
    return fetch(base + path, {
      method, headers, redirect: "error",
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  };
  let r = await send();
  if (r.status === 401 && !g.token && localTokens.delete(base)) r = await send();   // token file was replaced
  if (!r.ok) throw new Error(`${r.status} ${(await r.text()).slice(0, 200)}`);
  return r.json();
}

// Dropdown data for the property inspector (sdpi-select datasource). Read-only GETs.
async function lists(ev, kind) {
  const s = (await ev.action.getSettings()) || {};
  const st = await call(s, "GET", "/api/state");
  const sp = st.speakers || [];
  if (kind === "speakers" || kind === "speakersAll") {
    const items = sp.map((x) => ({value: x.id, label: `${x.display_name || x.name} - ${String(x.id).slice(-5)}`}));
    return kind === "speakersAll" ? [{value: "", label: "All speakers"}, ...items] : items;
  }
  if (kind === "scenes") return (st.scenes || []).map((n) => ({value: n, label: n}));
  if (kind === "groups") return Object.entries(st.groups || {}).map(([n, g]) => ({value: n, label: g.label || n}));
  if (kind === "keys" || kind === "stepKeys" || kind === "toggleKeys" || kind === "cycleKeys") {
    const specs = await call(s, "GET", "/api/specs");
    const cur = sp.find((x) => x.id === s.speaker);
    const models = cur ? [cur.model] : [...new Set(sp.map((x) => x.model))];
    const filter = {stepKeys: "steppable", toggleKeys: "toggleable", cycleKeys: "cyclable"}[kind];
    return keyItems(models.map((m) => specs[m]), filter);
  }
  return [];
}
const KINDS = {getSpeakers: "speakers", getSpeakersAll: "speakersAll", getScenes: "scenes", getGroups: "groups", getKeys: "keys", getStepKeys: "stepKeys", getToggleKeys: "toggleKeys", getCycleKeys: "cycleKeys"};

// "true"/"false" become booleans only when the chosen setting is on/off; text settings keep the literal word.
async function typedValue(s, v) {
  if (v === "true" || v === "false") {
    let isBool = false;
    try {
      const specs = await call(s, "GET", "/api/specs");
      const kinds = Object.values(specs).flatMap((l) => (l || []).filter((k) => k.key === s.key).map((k) => k.kind));
      isBool = kinds.includes("bool") && !kinds.includes("text");
    } catch { /* specs unavailable: send the text */ }
    return isBool ? v === "true" : v;
  }
  return v === undefined || v === "" || isNaN(Number(v)) ? v : Number(v);
}

class Base extends SingletonAction {
  async onSendToPlugin(ev) {
    const event = ev.payload && ev.payload.event;
    if (!KINDS[event]) return;
    try { await streamDeck.ui.sendToPropertyInspector({event, items: await lists(ev, KINDS[event])}); }
    catch (e) {
      streamDeck.logger.error(String(e));
      await streamDeck.ui.sendToPropertyInspector({event, items: [{value: "", label: "Cannot reach evbt: " + String(e).slice(0, 80)}]});
    }
  }
  async run(ev, fn) {
    try { await fn(ev.payload.settings || {}); await ev.action.showOk(); }
    catch (e) { streamDeck.logger.error(String(e)); await ev.action.showAlert(); }
  }
}

class Scene extends Base {
  onKeyDown(ev) {
    return this.run(ev, (s) => call(s, "POST", `/api/scenes/${encodeURIComponent(s.scene)}/recall`, {confirm: !!s.confirm}));
  }
}
class Step extends Base {
  onKeyDown(ev) {
    return this.run(ev, (s) => call(s, "POST", `/api/speakers/${encodeURIComponent(s.speaker)}/settings/${encodeURIComponent(s.key || "level")}/step`,
      {delta: Number(s.delta || 1), confirm: !!s.confirm}));
  }
}
class Toggle extends Base {
  onKeyDown(ev) {
    return this.run(ev, (s) => call(s, "POST", `/api/speakers/${encodeURIComponent(s.speaker)}/settings/${encodeURIComponent(s.key || "mute")}/toggle`, {confirm: !!s.confirm}));
  }
}
class Preset extends Base {
  onKeyDown(ev) {
    return this.run(ev, async (s) => call(s, "PATCH", `/api/speakers/${encodeURIComponent(s.speaker)}/settings/${encodeURIComponent(s.key || "preset")}`,
      {value: await typedValue({...s, key: s.key || "preset"}, s.value), confirm: !!s.confirm}));
  }
}

class Cycle extends Base {
  onKeyDown(ev) {
    return this.run(ev, (s) => call(s, "POST", `/api/speakers/${encodeURIComponent(s.speaker)}/settings/${encodeURIComponent(s.key || "mode")}/cycle`,
      {delta: Number(s.delta || 1), confirm: !!s.confirm}));
  }
}
class Reset extends Base {
  onKeyDown(ev) {
    return this.run(ev, (s) => call(s, "POST", `/api/speakers/${encodeURIComponent(s.speaker)}/reset`, {scope: s.scope || "eq", confirm: !!s.confirm}));
  }
}
class Conn extends Base {
  onKeyDown(ev) {
    return this.run(ev, async (s) => {
      const r = await call(s, "POST", s.speaker ? `/api/speakers/${encodeURIComponent(s.speaker)}/${s.op || "reconnect"}` : "/api/connect-all");
      // connect-all answers 200 even when a speaker times out: check each result
      const failed = Object.values((r && r.connect_results) || {}).filter((x) => x.connection !== "connected").length;
      if (failed) throw new Error(`${failed} speaker(s) did not connect`);
    });
  }
}
class Lock extends Base {
  onKeyDown(ev) { return this.run(ev, (s) => call(s, "POST", "/api/protection/lock")); }
}
// op: set | step | toggle | cycle. Sends to every member of a group.
class Group extends Base {
  onKeyDown(ev) {
    return this.run(ev, async (s) => {
      const op = s.op || "step", key = encodeURIComponent(s.key || "level"), g = `/api/groups/${encodeURIComponent(s.group)}/settings/${key}`;
      if (op === "set") return call(s, "PATCH", g, {value: await typedValue({...s, key: s.key || "level"}, s.value), confirm: !!s.confirm});
      if (op === "step") return call(s, "POST", `${g}/step`, {delta: Number(s.delta || 1), confirm: !!s.confirm});
      return call(s, "POST", `${g}/${op}`, {confirm: !!s.confirm, delta: Number(s.delta || 1)});
    });
  }
}

// action() returns a subclass that carries manifestId; register that subclass.
const reg = (id, C) => streamDeck.actions.registerAction(new (action({UUID: "io.github.dizzysound.evbt." + id})(C))());
for (const [id, C] of [["scene", Scene], ["step", Step], ["toggle", Toggle], ["preset", Preset],
  ["cycle", Cycle], ["reset", Reset], ["connection", Conn], ["lock", Lock], ["group", Group]]) reg(id, C);
streamDeck.connect();
