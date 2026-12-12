import { openLab } from "./bridge.mjs";

let loading;

async function load() {
  const url = new URL("./rcrs.wasm", import.meta.url);
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Could not load the Rust module (HTTP ${response.status}).`);
  const { instance } = await WebAssembly.instantiate(await response.arrayBuffer());
  return openLab(instance);
}

self.addEventListener("message", async ({ data }) => {
  try {
    loading ??= load();
    const analyze = await loading;
    self.postMessage({ report: analyze(data.source, data.options) });
  } catch (error) {
    self.postMessage({ failure: error instanceof Error ? error.message : "Could not run the Rust module." });
  }
});
