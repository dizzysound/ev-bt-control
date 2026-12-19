// Which setting kinds fit which key action, and how to label a setting so its unit and range show.
export const KIND_FOR = {steppable: ["number"], toggleable: ["bool"], cyclable: ["enum"]};

function label(k) {
  let range = "";
  if (k.kind === "number") {
    const u = k.unit ? " " + k.unit : "";
    range = k.min !== undefined && k.max !== undefined ? `, ${k.min} to ${k.max}${u}` : u ? `, ${k.unit}` : "";
    if (k.step) range += `, step ${k.step}`;
  } else if (k.kind === "bool") range = ", on/off";
  else if (k.kind === "enum") range = ", choices";
  return `${k.name} (${k.key})${range}`;
}

// specs: list of public setting specs; filter: key of KIND_FOR, or undefined for every writable setting.
export function keyItems(specLists, filter) {
  const kinds = filter ? KIND_FOR[filter] : null;
  const seen = new Map();
  for (const list of specLists) for (const k of list || []) {
    if (k.writable === false || seen.has(k.key)) continue;
    if (kinds && !kinds.includes(k.kind)) continue;
    seen.set(k.key, label(k));
  }
  return [...seen].map(([value, label]) => ({value, label}));
}
