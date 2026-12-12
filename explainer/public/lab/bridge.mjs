export function openLab(instance) {
  const wasm = instance.exports;
  const encode = new TextEncoder();
  const decode = new TextDecoder();

  return (text, options) => {
    const source = encode.encode(text);
    const capacity = wasm.input_capacity();
    if (source.byteLength > capacity) {
      throw new Error(`Source must fit in ${capacity} UTF-8 bytes.`);
    }
    new Uint8Array(wasm.memory.buffer, wasm.input_ptr(), source.byteLength).set(source);
    const length = wasm.analyze(source.byteLength, options);
    const output = new Uint8Array(wasm.memory.buffer, wasm.output_ptr(), length);
    return JSON.parse(decode.decode(output));
  };
}
