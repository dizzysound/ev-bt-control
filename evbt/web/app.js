let specs = {}, state = {speakers: [], scenes: [], snapshots: {}, groups: {}, app: {}};
const $ = (s) => document.querySelector(s);
const msg = (t) => { $('#msg').textContent = t || ''; };
const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };

const TOKEN_KEY = 'evbt-token';
let authRequired = false;
const token = () => localStorage.getItem(TOKEN_KEY) || '';
// A paired link looks like /#token=...: keep the token, then remove it from the address bar and history.
(function takeTokenFromLink() {
  const m = /^#token=(.+)$/.exec(location.hash);
  if (!m) return;
  try { localStorage.setItem(TOKEN_KEY, decodeURIComponent(m[1])); } catch { /* keep going: the prompt asks later */ }
  history.replaceState(null, '', location.pathname + location.search);
})();
// On the computer that runs evbt, the server hands out the token without typing (loopback only).
async function fetchLocalToken() {
  if (!['127.0.0.1', 'localhost', '[::1]'].includes(location.hostname)) return false;
  try {
    const r = await fetch('/api/pair-token', {cache: 'no-store'});
    const t = r.ok ? (await r.json()).token : null;
    if (t) localStorage.setItem(TOKEN_KEY, t);
    return !!t;
  } catch { return false; }
}
async function askToken() {
  if (await fetchLocalToken()) return true;
  const t = prompt('Paste the API token.\nEasier: on the computer that runs evbt open  http://127.0.0.1:8765/pair  and scan the QR code with this device.');
  if (t) localStorage.setItem(TOKEN_KEY, t.trim());
  return !!t;
}
async function request(method, url, body) {
  const headers = {'Content-Type': 'application/json'};
  if (token()) headers.Authorization = 'Bearer ' + token();
  return fetch(url, {method, headers, body: body !== undefined ? JSON.stringify(body) : undefined});
}
async function api(method, url, body) {
  let r = await request(method, url, body);
  if (r.status === 401 && await askToken()) r = await request(method, url, body);
  const j = await r.json().catch(() => ({}));
  if (!r.ok) {
    if (r.status === 401) localStorage.removeItem(TOKEN_KEY);
    const d = typeof j.detail === 'string' ? j.detail : 'error';
    msg(`${r.status}: ${d}`); throw new Error(d);
  }
  msg(''); return j;
}
const CONFIRM_KEYS = ['phantom1', 'phantom2', 'preset'];
const set = (sid, key, value) => {
  let confirmed = !state.simulated;   // a click on a live speaker is the per-change confirm
  if (CONFIRM_KEYS.includes(key)) {
    if (!confirm(`Change ${key} on ${sid}? Phantom power and preset recall can cause loud noise or large level changes.`)) return Promise.resolve();
    confirmed = true;
  }
  return api('PATCH', `/api/speakers/${encodeURIComponent(sid)}/settings/${encodeURIComponent(key)}`, {value, confirm: confirmed});
};
const A = () => state.app || {};

function control(sp, s) {
  const v = sp.settings[s.key];
  const row = el('div', {className: 'row' + (s.writable === false ? ' ro' : '')}, el('label', {textContent: s.name + (s.unit ? ` (${s.unit})` : '')}));
  const dflt = s.default;
  if (s.writable === false) {
    const out = el('span', {className: 'val' + (v === 'CLIP' || (s.key === 'overheat' && v) ? ' clip' : ''), textContent: v === undefined ? 'n/a' : String(v)});
    row.append(out); return row;
  }
  if (s.virtual_of) {
    const b = el('input', {type: 'checkbox', checked: !!v, onchange: () => set(sp.id, s.key, b.checked)}); row.append(b); return row;
  }
  if (s.kind === 'enum') {
    const e = el('select', {onchange: () => set(sp.id, s.key, e.value)});
    for (const o of s.options) e.append(el('option', {textContent: o, selected: o === v}));
    row.append(e);
  } else if (s.kind === 'bool') {
    row.append(el('input', {type: 'checkbox', checked: !!v, onchange: (ev) => set(sp.id, s.key, ev.target.checked)}));
  } else if (s.kind === 'text') {
    const t = el('input', {value: v || '', maxLength: s.maxlen, placeholder: 'max ' + s.maxlen + ' bytes'});
    row.append(t, el('button', {textContent: 'Set', onclick: () => set(sp.id, s.key, t.value)}));
  } else {
    const sens = A().fader_sensitivity || 1;
    const e = el('input', {type: 'range', min: s.min, max: s.max, step: s.step * (sens > 1 ? Math.ceil(sens) : 1), value: v ?? s.min});
    const out = el('span', {className: 'val', textContent: v ?? 'unset (raw 0)'});
    e.oninput = () => { out.textContent = e.value; };
    e.onchange = () => set(sp.id, s.key, Number(e.value));
    e.ondblclick = () => {   // double-tap setting
      const m = A().double_tap;
      if (m === 'ResetValueAll' || (m === 'ResetValueNoVolume' && !['level', 'sub_level'].includes(s.key))) set(sp.id, s.key, dflt);
    };
    row.append(e, out);
  }
  return row;
}

function speakerPanel(sp) {
  const p = el('div', {className: 'panel'});
  const h = el('h2', {textContent: sp.display_name + ' '}, el('small', {textContent: `(${sp.model}) `}),
    el('small', {className: 'st-' + sp.connection, textContent: sp.connection + (sp.error ? ': ' + sp.error : '') + (sp.rssi != null ? `  ${sp.rssi} dBm` : '')}));
  p.append(h);
  const bar = el('div', {className: 'row'});
  for (const a of ['connect', 'disconnect', 'reconnect']) bar.append(el('button', {textContent: a, onclick: () => api('POST', `/api/speakers/${encodeURIComponent(sp.id)}/${a}`)}));
  bar.append(el('button', {textContent: 'rename', onclick: () => { const l = prompt('Speaker name', sp.display_name); if (l !== null) api('PUT', `/api/speakers/${encodeURIComponent(sp.id)}/label`, {label: l}); }}));
  bar.append(el('button', {textContent: 'up', onclick: () => api('PUT', `/api/speakers/${encodeURIComponent(sp.id)}/order`, {to: Math.max(0, state.speakers.findIndex(x => x.id === sp.id) - 1)})}));
  bar.append(el('button', {textContent: 'forget', onclick: () => confirm('Forget this speaker?') && api('POST', `/api/speakers/${encodeURIComponent(sp.id)}/remove`)}));
  p.append(bar);
  const i = sp.info || {};
  p.append(el('div', {className: 'small', textContent: `${i.manufacturer || ''} ${i.model_number || ''} firmware ${i.firmware_version || 'n/a'} (read-only; firmware update not supported)`}));
  if (sp.connection === 'connected') {
    for (const s of specs[sp.model]) {
      if (s.key === 'overheat' && sp.settings.overheat === undefined) continue;
      p.append(control(sp, s));
    }
    if (sp.inputs.length) {
      const r = el('div', {className: 'row'}, el('label', {textContent: 'Input names'}));
      for (const inp of sp.inputs) r.append(el('button', {textContent: (sp.input_labels[inp] || inp), onclick: () => { const l = prompt('Input name (max 12)', sp.input_labels[inp] || ''); if (l !== null) api('PUT', `/api/speakers/${encodeURIComponent(sp.id)}/inputs/${inp}/label`, {label: l}); }}));
      p.append(r);
    }
    const rs = el('div', {className: 'row'}, el('label', {textContent: 'Reset'}));
    for (const sc of ['eq', 'input', 'device']) rs.append(el('button', {textContent: sc, onclick: () => confirm(`Reset ${sc} settings to defaults?`) && api('POST', `/api/speakers/${encodeURIComponent(sp.id)}/reset`, {scope: sc})}));
    p.append(rs);
  }
  for (const [k, e] of Object.entries(sp.errors || {})) p.append(el('div', {className: 'small st-error', textContent: `${k}: ${e}`}));
  return p;
}

function render() {
  const app = A();
  document.body.className = (app.theme || '').toLowerCase().includes('light') ? 'light' : '';
  if ((app.theme || '').startsWith('Live')) document.body.classList.add('live');
  if ((app.theme || '').startsWith('Dynacord')) document.body.classList.add('dynacord');
  document.body.classList.toggle('lefty', !!app.left_handed);
  $('#badge').textContent = state.simulated ? 'SIMULATED' : 'LIVE';
  $('#badge').style.display = state.simulated ? '' : 'none';
  $('#lock-btn').textContent = state.locked ? 'Locked (unlock)' : (state.protection ? 'Lock' : 'Lock app...');
  const main = $('#speakers'); main.replaceChildren();
  for (const sp of state.speakers) main.append(speakerPanel(sp));
  const sl = $('#scene-list'); sl.replaceChildren();
  for (const n of state.scenes) {
    const b = el('button', {textContent: `${n} [${state.snapshots[n].scope}]`, onclick: () => api('POST', `/api/scenes/${encodeURIComponent(n)}/recall`, {})});
    b.oncontextmenu = (e) => { e.preventDefault(); const a = prompt(`rename "${n}" to (empty = delete)`, n);
      if (a === '') api('DELETE', `/api/scenes/${encodeURIComponent(n)}`); else if (a && a !== n) api('POST', `/api/scenes/${encodeURIComponent(n)}/rename`, {new_name: a}); };
    sl.append(b);
  }
  const gl = $('#group-list'); gl.replaceChildren();
  for (const [n, g] of Object.entries(state.groups)) {
    const gp = encodeURIComponent(n);
    const w = el('span', {className: 'small'}, ` ${g.label}: `);
    w.append(el('button', {textContent: 'mute', onclick: () => api('POST', `/api/groups/${gp}/settings/mute/toggle`, {})}),
      el('button', {textContent: 'level -1', onclick: () => api('POST', `/api/groups/${gp}/settings/level/step`, {delta: -1})}),
      el('button', {textContent: 'level +1', onclick: () => api('POST', `/api/groups/${gp}/settings/level/step`, {delta: 1})}),
      el('button', {textContent: 'mode>', onclick: () => api('POST', `/api/groups/${gp}/settings/mode/cycle`, {})}),
      el('button', {textContent: 'delete', onclick: () => api('DELETE', `/api/groups/${gp}`)}));
    gl.append(w);
  }
  const gm = $('#group-members'); const keep = new Set([...gm.querySelectorAll('input:checked')].map(x => x.value));
  gm.replaceChildren();
  for (const sp of state.speakers) gm.append(el('label', {}, el('input', {type: 'checkbox', value: sp.id, checked: keep.has(sp.id)}), sp.display_name + ' '));
}

$('#scene-save').onclick = async () => {
  const n = $('#scene-name').value.trim(); if (!n) return;
  await api('PUT', `/api/scenes/${encodeURIComponent(n)}`, {scope: $('#scene-scope').value});
};
$('#group-save').onclick = async () => {
  const n = $('#group-name').value.trim();
  const members = [...document.querySelectorAll('#group-members input:checked')].map(x => x.value);
  if (n) await api('PUT', `/api/groups/${encodeURIComponent(n)}`, {members});
};
$('#discover').onclick = () => api('POST', '/api/discovery/refresh');
$('#connect-all').onclick = () => api('POST', '/api/connect-all');
$('#copy').onclick = async () => { const j = await api('GET', '/api/export'); await navigator.clipboard.writeText(JSON.stringify(j, null, 2)); msg('copied'); };
$('#lock-btn').onclick = () => {
  if (state.locked) { const p = prompt('Password'); if (p) api('POST', '/api/protection/unlock', {password: p}); }
  else if (state.protection) api('POST', '/api/protection/lock');
  else $('#settings').showModal();
};
$('#settings-btn').onclick = async () => {
  const app = await api('GET', '/api/app-settings'); const f = $('#app-form'); f.replaceChildren();
  const opts = {theme: ['ElectroVoiceDark', 'ElectroVoiceLight', 'DynacordDark', 'DynacordLight', 'LiveDark', 'LiveLight', 'System'],
    language: ['English', 'German', 'ChineseSimplified', 'Spanish'], double_tap: ['Ignore', 'ResetValueNoVolume', 'ResetValueAll']};
  for (const [k, v] of Object.entries(app)) {
    if (k === 'demo_mode') { f.append(el('div', {textContent: `demo mode (simulated speakers): ${v}`})); continue; }
    const row = el('div', {className: 'row'}, el('label', {textContent: k}));
    let inp;
    if (opts[k]) { inp = el('select', {onchange: () => api('PUT', `/api/app-settings/${encodeURIComponent(k)}`, {value: inp.value})}); for (const o of opts[k]) inp.append(el('option', {textContent: o, selected: o === v})); }
    else if (typeof v === 'boolean') inp = el('input', {type: 'checkbox', checked: v, onchange: () => api('PUT', `/api/app-settings/${encodeURIComponent(k)}`, {value: inp.checked})});
    else inp = el('input', {type: 'number', min: 0.1, max: 2, step: 0.1, value: v, onchange: () => api('PUT', `/api/app-settings/${encodeURIComponent(k)}`, {value: Number(inp.value)})});
    row.append(inp); f.append(row);
  }
  $('#settings').showModal();
};
$('#pw-set').onclick = () => api('POST', '/api/protection/set', {password: $('#pw').value});
$('#pw-unlock').onclick = () => api('POST', '/api/protection/unlock', {password: $('#pw').value});
$('#pw-remove').onclick = () => api('POST', '/api/protection/remove', {password: $('#pw').value});
$('#wire-refresh').onclick = async () => { const l = await api('GET', '/api/wire-log'); $('#wire').textContent = l.map(e => `${e.dir} ${e.speaker} ${e.uuid.slice(0, 13)} ${e.hex} ${e.key || ''}=${e.value ?? ''}`).join('\n'); };

function connect() {
  const ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/ws`);
  ws.onopen = () => { if (authRequired) ws.send(JSON.stringify({type: 'auth', token: token()})); $('#conn').textContent = 'live'; };
  let got = false;
  ws.onclose = async (ev) => {
    $('#conn').textContent = 'reconnecting...';
    // only code 1008 is the server refusing the token; other closes are transport failures, keep the token
    if (authRequired && !got && ev.code === 1008) { localStorage.removeItem(TOKEN_KEY); await askToken(); }
    setTimeout(connect, 1500);
  };
  ws.onmessage = (m) => {
    got = true;
    const e = JSON.parse(m.data);
    if (e.type === 'state') { state = e; render(); }
    else if (e.type === 'change') { const sp = state.speakers.find(x => x.id === e.speaker); if (sp) { sp.settings[e.key] = e.value; render(); } }
    else if (e.type === 'connection') { const sp = state.speakers.find(x => x.id === e.speaker); if (sp) { sp.connection = e.connection; sp.error = e.error; render(); } }
    else if (e.type === 'scenes') { api('GET', '/api/state').then(s => { state = s; render(); }); }
    else if (e.type === 'app') { state.app = e.app; render(); }
  };
}
(async () => {
  authRequired = (await (await fetch('/api/auth-required')).json()).required;
  if (authRequired && !token()) await askToken();
  specs = await api('GET', '/api/specs'); connect();
})();
