import test from "node:test";
import assert from "node:assert/strict";
import { keyItems } from "../io.github.dizzysound.evbt.sdPlugin/src/keys.js";

const specs = [[
  {key: "level", name: "Level", kind: "number", unit: "dB", min: -20, max: 10, step: 1},
  {key: "phantom1", name: "Phantom 1 (+15 V)", kind: "bool"},
  {key: "mode", name: "Mode", kind: "enum"},
  {key: "ro", name: "Read only", kind: "number", writable: false},
]];
test("step lists only numbers, with unit and range", () => {
  assert.deepEqual(keyItems(specs, "steppable"), [{value: "level", label: "Level (level), -20 to 10 dB, step 1"}]);
});
test("toggle lists only on/off settings", () => {
  assert.deepEqual(keyItems(specs, "toggleable").map((x) => x.value), ["phantom1"]);
});
test("cycle lists only choice settings", () => {
  assert.deepEqual(keyItems(specs, "cyclable").map((x) => x.value), ["mode"]);
});
test("no filter lists every writable setting", () => {
  assert.deepEqual(keyItems(specs).map((x) => x.value), ["level", "phantom1", "mode"]);
});
