import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { openLab } from "../public/lab/bridge.mjs";

const binary = await readFile(new URL("../public/lab/rcrs.wasm", import.meta.url));
const { instance } = await WebAssembly.instantiate(binary);
const analyze = openLab(instance);

const words = analyze("colors=(red blue)\necho colors:^$#colors", 4);
assert.equal(words.output, "colors:2\n");
assert.match(words.tree, /Assign/);
assert.match(words.tokens, /Count/);
assert.equal(analyze("echo café", 4).output, "café\n");
assert.equal(analyze('colors=(red blue)\necho paint:^$"colors', 4).output, "paint:red blue\n");
assert.match(analyze("echo prefix^$unset", 4).executionError, /Null list/);
assert.equal(analyze("echo prefix^$unset", 5).output, "\n");
assert.equal(analyze("echo -n hi", 5).output, "hi");
assert.match(analyze(Array(150).fill("echo").join(" | "), 0).diagnostic, /chain limit/);
const expansion = 'words=(' + 'x '.repeat(256) + ')\necho ' + 'a'.repeat(128) + '^$words';
assert.match(analyze(expansion, 4).executionError, /word expansion limit/);

const pipeline = analyze("echo hello | cat", 4);
assert.match(pipeline.tree, /Pipe/);
assert.match(pipeline.executionError, /classroom/);

const data = analyze("vector 42 |> count", 2);
assert.match(data.tree, /DataPipe/);
assert.equal(data.output, undefined);

const incomplete = analyze("echo 'hello", 0);
assert.equal(incomplete.incomplete, true);
assert.equal(incomplete.tree, undefined);

assert.throws(() => analyze("é".repeat(5000), 0), /8192/);
console.log("Wasm parser and classroom shell smoke checks passed.");
