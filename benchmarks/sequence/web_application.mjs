// SPDX-License-Identifier: LGPL-3.0-or-later
// A local-only Worker → ImageData → Canvas consumer. Acknowledge each frame
// before the worker asks for another one, including reordered pictures.
async function decode(api, module, input, { movie, options, measureUsage, ids, chunks }, onFrame) {
  try {
    if (movie) {
      const play = await api.createHeicAnimationDecoder(module);
      if (ids && !chunks) {
        const available = play.listTracks(input, options).map(t => t.trackId);
        if (available.join(",") !== ids.join(",")) throw Error("wrong HEVC track directory");
      }
      let buffers = 0;
      const seen = new WeakSet();
      async function* pieces() {
        // Split box headers and media payloads at unrelated boundaries.
        let offset = 0, part = 0;
        while (offset < input.length) {
          const n = chunks[part++ % chunks.length];
          yield input.subarray(offset, offset + n);
          offset += n;
        }
      }
      const submit = chunks ? play.decodeFragments : play;
      const frames = await submit(chunks ? pieces() : input, { ...options, onFrame(frame, i) {
        if (ids && frame.trackId !== (options.trackId || ids[0])) throw Error("wrong HEVC track");
        if (!seen.has(frame.data.buffer)) {
          seen.add(frame.data.buffer);
          buffers++;
        }
        return onFrame(frame, i);
      } });
      return measureUsage ? { frames, buffers } : { frames };
    }
    const still = await api.createHeicStillDecoder(module);
    await onFrame(still(input, options));
    return { frames: 1 };
  } catch (e) {
    if (!(e instanceof api.HeicError)) throw e;
    return { error: e.code, message: e.message };
  }
}

async function measure(frame, task, index, read, canvas) {
  const { width, height, timestamp, duration, data, memoryBytes, colorSpace } = frame;
  if (colorSpace !== task.options.colorSpace || data.length !== width * height * 4 ||
      memoryBytes > task.options.maxMemoryBytes || memoryBytes % 65536 !== 0)
    throw Error("software frame contract");
  if (canvas && task.movie) {
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    context.putImageData(new ImageData(new Uint8ClampedArray(data.buffer), width, height), 0, 0);
    const pixels = context.getImageData(0, 0, width, height).data;
    // Transparent Canvas readback includes premultiplication round-off. Check
    // coverage after Canvas, all straight RGBA bytes against libheif below.
    if (data.some((b, i) => (!task.transparent || i % 4 === 3) && b !== pixels[i]))
      throw Error("canvas round-trip");
  }
  const digest = await crypto.subtle.digest("SHA-256", data);
  const sha = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
  const expected = task.frames[index];
  if (!expected || expected.width !== width || expected.height !== height ||
      expected.timestamp !== timestamp || expected.duration !== duration)
    throw Error("unexpected display time or dimensions");
  let changed = 0, max = 0;
  if (sha !== expected.sha) {
    if (!task.reference) throw Error("reference pixel mismatch: " + task.name + " frame " + index);
    const reference = await read(task.reference);
    if (reference.length !== data.length) throw Error("color reference length");
    for (let i = 0; i < data.length; i++) {
      if (data[i] === reference[i]) continue;
      if (i % 4 === 3) throw Error("alpha changed");
      changed++;
      max = Math.max(max, Math.abs(data[i] - reference[i]));
    }
    if (max > 1) throw Error("color conversion error " + max);
  }
  return { width, height, timestamp, duration, sha, changed, max, memoryBytes };
}

async function readAsset(name) {
  return new Uint8Array(await (await fetch(name)).arrayBuffer());
}

export async function run(task) {
  const input = await readAsset(task.file);
  const module = await WebAssembly.compile(await readAsset("heif_software.wasm"));
  const script = data => URL.createObjectURL(new Blob([data], { type: "text/javascript" }));
  const api = script(await readAsset("webcodecs.mjs"));
  const entry = script(`
    import * as api from "${api}";
    ${decode}
    self.onmessage = async ({ data: { module, input, task } }) => {
      const onFrame = frame => new Promise(done => {
        self.onmessage = done;
        self.postMessage({ frame }, task.options.reuseOutput ? [] : [frame.data.buffer]);
      });
      const status = await decode(api, module, input, task, onFrame);
      self.postMessage(status);
    };
  `);
  const start = performance.now();
  let firstMs;
  const worker = new Worker(entry, { type: "module" });
  const frames = [];
  const canvas = document.createElement("canvas");
  document.body.replaceChildren(canvas);
  try {
    return await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(Error("worker timeout")), 600000);
      worker.onerror = e => { clearTimeout(timer); reject(Error(e.message)); };
      worker.onmessage = async ({ data }) => {
        try {
          if (data.frame) {
            firstMs ??= performance.now() - start;
            frames.push(await measure(data.frame, task, frames.length, readAsset, canvas));
            worker.postMessage("next");
          } else {
            clearTimeout(timer);
            if (task.measureUsage && frames.length) data.firstMs = firstMs;
            resolve({ status: data, frames });
          }
        } catch (e) {
          clearTimeout(timer);
          reject(e);
        }
      };
      worker.postMessage({ input, task, module }, [input.buffer]);
    });
  } finally {
    worker.terminate();
    URL.revokeObjectURL(entry);
    URL.revokeObjectURL(api);
  }
}

export async function direct(api, module, task, read) {
  const frames = [];
  const input = await read(task.file);
  const start = performance.now();
  let firstMs;
  const status = await decode(api, module, input, task, async frame => {
    firstMs ??= performance.now() - start;
    frames.push(await measure(frame, task, frames.length, read));
  });
  if (task.measureUsage && frames.length) status.firstMs = firstMs;
  return { status, frames };
}
