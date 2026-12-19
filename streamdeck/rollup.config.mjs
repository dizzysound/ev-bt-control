import resolve from "@rollup/plugin-node-resolve";
import commonjs from "@rollup/plugin-commonjs";
export default {
  input: "io.github.dizzysound.evbt.sdPlugin/src/plugin.js",
  output: {file: "io.github.dizzysound.evbt.sdPlugin/bin/plugin.js", format: "esm", sourcemap: true},
  plugins: [resolve({preferBuiltins: true, exportConditions: ["node"]}), commonjs()],
  external: [/^node:/]
};
