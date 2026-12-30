// SPDX-License-Identifier: LGPL-3.0-or-later
// A real browser, a local fixture, and the same two modules used by the SDK.
import { createHeicReader, createHeicStillDecoder, createHeicAnimationDecoder } from './webcodecs.mjs';

function check(ok, detail) {
  if (!ok) throw new Error(detail);
}

async function sha(bytes) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, b => b.toString(16).padStart(2, '0')).join('');
}

const read = async name => new Uint8Array(await (await fetch(name)).arrayBuffer());
const tick = () => new Promise(resolve => setTimeout(resolve, 0));
const time = n => Math.round(n * 1e6 / 12);

async function* split(bytes) {
  // Split the leading header, boxes, and coded pictures.
  for (let off = 0; off < bytes.length;) {
    const size = off === 0 ? 5 : 8191;
    yield bytes.subarray(off, off + size);
    off += size;
  }
}

export async function run() {
  const [demux, module, movie, still] = await Promise.all([
    read('heif_webcodecs.wasm'), read('heif_software.wasm'),
    read('sequence24.heic'), read('srgb8.heic'),
  ]);
  const reader = await createHeicReader(demux);
  const animation = await createHeicAnimationDecoder(module);
  const software = await createHeicStillDecoder(module);
  const probe = await reader.probeDecode(still);
  const backing = new WebAssembly.Memory({ initial: Math.ceil(still.length / 65536) });
  const view = new Uint8Array(backing.buffer, 0, still.length);
  view.set(still);
  const pending = reader.decodeStill(view, {softwareFallback: software});
  backing.grow(1);
  check(!view.length, "fixture did not detach");
  const frame = await pending;
  if (frame.backend === 'wasm') {
    check(frame.nativeFailure && await sha(frame.data) === await sha(software(still).data),
          "fallback lost caller input");
  } else {
    check(probe.status === "decoded" && frame.backend === "webcodecs", "native probe");
  }

  let memory, grows = 0, cancelled = 0;
  const held = [], hashes = [];
  const Memory = WebAssembly.Memory;
  try {
    // Capture the actual memory supplied to heif_software.wasm, without
    // modifying the production decoder or exporting file state in its API.
    WebAssembly.Memory = new Proxy(Memory, {
      construct(target, args) { return memory = Reflect.construct(target, args); }
    });
    for (const reuseOutput of [false, true]) {
      let previous;
      const count = await animation.decodeFragments(split(movie), {
        maxInputBytes: movie.length, reuseOutput,
        async onFrame(f, i) {
          check(f.timestamp === time(i) && f.duration === time(i + 1) - time(i), "timing");
          check(f.data.length === 640 * 480 * 4 && f.backend === "wasm", "output size");
          if (i) check((previous === f.data) === reuseOutput, "buffer ownership");
          previous = f.data;
          const digest = await sha(f.data);
          await tick();
          const prior = memory.buffer;
          memory.grow(1);
          check(!prior.byteLength, "wasm view was not detached");
          grows++;
          await tick();
          check(await sha(f.data) === digest, "pending frame changed during growth");
          if (reuseOutput) {
            check(hashes[i] === digest, "reuse changed pixels");
          } else {
            held.push(f.data);
            hashes.push(digest);
          }
        }
      });
      check(count === 24, "missing frames");
    }

    const controller = new AbortController();
    const reason = new Error("consumer cancelled");
    try {
      await animation(movie, {signal: controller.signal, onFrame() {
        cancelled++;
        setTimeout(() => controller.abort(reason), 0);
        return new Promise(() => {});
      }});
      throw new Error("lost cancellation");
    } catch (err) {
      check(err === reason && cancelled === 1, "wrong cancellation");
    }
    for (const [i, bytes] of held.entries())
      check(await sha(bytes) === hashes[i], "retained pixels changed after cancellation");
  } finally {
    WebAssembly.Memory = Memory;
  }
  return [probe.status, frame.backend, frame.nativeFailure ?? "-", hashes.length, grows, cancelled,
          await sha(new TextEncoder().encode(hashes.join('\n')))];
}
