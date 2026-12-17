// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) 2026 TPT Solutions

// A thin wrapper over the playground's C ABI. It works in a browser and in Node.js.
// Results come back as text: the first line is the status (ok, agree, diverged or error).

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** Wraps an instance of tpt_wasm_playground.wasm. */
export function wrap(instance) {
  const { memory, tpt_alloc, tpt_free, tpt_run, tpt_diff, tpt_version } = instance.exports;

  // Copies bytes into the module's memory. The caller releases the buffer with `release`.
  function put(bytes) {
    const ptr = tpt_alloc(bytes.length);
    new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
    return { ptr, len: bytes.length };
  }

  function release(buffer) {
    tpt_free(buffer.ptr, buffer.len);
  }

  // Reads a result packed as (ptr << 32) | len, and releases it.
  function take(packed) {
    const ptr = Number(packed >> 32n);
    const len = Number(packed & 0xffffffffn);
    const text = decoder.decode(new Uint8Array(memory.buffer, ptr, len));
    tpt_free(ptr, len);
    return text;
  }

  // Calls one of the two entry points with the module, the export and the arguments as buffers.
  function call(entry, moduleBytes, exportName, args, extra) {
    const buffers = [put(moduleBytes), put(encoder.encode(exportName)), put(encoder.encode(args))];
    try {
      const [module, name, argText] = buffers;
      return take(entry(module.ptr, module.len, name.ptr, name.len, argText.ptr, argText.len, ...extra));
    } finally {
      buffers.forEach(release);
    }
  }

  return {
    /** Runs one export on one mode: 0 Micro, 1 Baseline, 2 Optimizing. */
    run(moduleBytes, exportName, args, mode = 0) {
      return call(tpt_run, moduleBytes, exportName, args, [mode]);
    },
    /** Runs one export on every mode and reports whether they agree. */
    diff(moduleBytes, exportName, args) {
      return call(tpt_diff, moduleBytes, exportName, args, []);
    },
    version() {
      return take(tpt_version());
    },
  };
}

/** Loads the playground module from a URL, in a browser. */
export async function loadUrl(url) {
  const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {});
  return wrap(instance);
}

/** Loads the playground module from a file, in Node.js. */
export async function loadFile(path) {
  const { readFile } = await import("node:fs/promises");
  const { instance } = await WebAssembly.instantiate(await readFile(path), {});
  return wrap(instance);
}
