// SPDX-License-Identifier: LGPL-3.0-or-later
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { setImmediate as turn } from "node:timers/promises";
import { createHeicReader, createHeicStillDecoder, createHeicAnimationDecoder, decodeSegments } from "./webcodecs.mjs";

const noop = () => {};
const blocked = () => new Promise(noop);
const failure = code => ({ name: "HeicError", code });
const range = n => Array.from({ length: n }, (_, i) => i);

function segment(times = [0], width = 4) {
  return {
    config: { codec: "hvc1.1.6.L30.90", codedWidth: width, codedHeight: 2,
      description: Uint8Array.of(1, width) },
    chunks: times.map((timestamp, i) => ({
      timestamp, duration: timestamp + 1, type: i ? "delta" : "key", data: Uint8Array.of(i),
    })),
  };
}

function replace(t, name, value) {
  const old = Object.getOwnPropertyDescriptor(globalThis, name);
  Object.defineProperty(globalThis, name, { configurable: true, value });
  t.after(() => {
    if (old) Object.defineProperty(globalThis, name, old);
    else delete globalThis[name];
  });
}

// By default all pictures are delayed until flush. Tests can override just
// the browser operation they want to stall or fail.
function browser(t, hooks = {}) {
  const decoders = [], frames = [];
  class Chunk {
    constructor(input) { Object.assign(this, input); }
  }
  class Decoder {
    static async isConfigSupported(config) {
      return hooks.support ? hooks.support(config) : { supported: true };
    }
    constructor(init) {
      hooks.construct?.();
      this.init = init;
      this.chunks = [];
      this.decodeQueueSize = 0;
      this.closed = 0;
      decoders.push(this);
    }
    configure(config) { hooks.configure?.(config); this.config = config; }
    decode(chunk) {
      assert.ok(chunk instanceof Chunk);
      this.chunks.push(chunk);
      hooks.submit?.(this, chunk);
    }
    emit(timestamp, overrides) {
      const width = this.config.codedWidth;
      const frame = {
        timestamp, format: "I420", displayWidth: width, displayHeight: 2,
        visibleRect: { x: 2, y: 0, width, height: 2 },
        colorSpace: { toJSON: () => ({ matrix: "bt709" }) },
        allocationSize: () => width * 3,
        async copyTo(target) {
          target.fill(timestamp);
          return [{ offset: 0, stride: width }, { offset: 2 * width, stride: width / 2 },
            { offset: 2.5 * width, stride: width / 2 }];
        },
        closed: 0,
        close() { this.closed++; },
        ...hooks.frame, ...overrides,
      };
      frames.push(frame);
      this.init.output(frame);
    }
    async flush() {
      if (hooks.flush) return hooks.flush(this);
      for (const { timestamp } of [...this.chunks].sort((a, b) => a.timestamp - b.timestamp)) {
        this.emit(timestamp);
      }
    }
    close() { this.closed++; this.state = "closed"; }
  }
  replace(t, "VideoDecoder", Decoder);
  replace(t, "EncodedVideoChunk", Chunk);
  t.after(() => {
    for (const resource of [...decoders, ...frames]) assert.equal(resource.closed, 1);
  });
  return { decoders, frames };
}

test("flush reorders B frames and finishes callbacks before a description change", async t => {
  const { decoders, frames } = browser(t);
  const delivered = [];
  const count = await decodeSegments([segment([0, 3, 1]), segment([7], 8)], {
    async onFrame(pixels, index) {
      assert.equal(frames[index].closed, 1);
      assert.equal(delivered.length, index);
      assert.equal(decoders.length, index < 3 ? 1 : 2);
      assert.equal(decoders[0].closed, index < 3 ? 0 : 1);
      await turn();
      assert.equal(pixels.format, "I420");
      assert.equal(pixels.colorSpace.matrix, "bt709");
      assert.equal(pixels.planes.length, 3);
      delivered.push([pixels.timestamp, pixels.duration, pixels.data[0], pixels.width]);
    },
  });
  assert.equal(count, 4);
  assert.deepEqual(decoders[0].chunks.map(c => c.timestamp), [0, 3, 1]);
  assert.deepEqual(delivered, [[0, 1, 0, 4], [1, 2, 1, 4], [3, 4, 3, 4], [7, 8, 7, 8]]);
});

test("submission resumes after dequeue and after a slow consumer", async t => {
  const hooks = {};
  const { decoders } = browser(t, hooks);
  let peak = 0;
  hooks.submit = d => {
    peak = Math.max(peak, ++d.decodeQueueSize);
    if (d.decodeQueueSize === 8) queueMicrotask(() => {
      d.decodeQueueSize = 0;
      d.ondequeue();
    });
  };
  const input = segment(range(17));
  assert.equal(await decodeSegments([input], { onFrame: noop, timeoutMs: 1000 }), 17);
  assert.equal(peak, 8);
  hooks.submit = (d, chunk) => d.emit(chunk.timestamp);
  hooks.flush = noop;
  const result = decodeSegments([input], { onFrame: () => turn(), timeoutMs: 1000 });
  await turn();
  assert.equal(decoders[1].chunks.length, 4);
  assert.equal(await result, 17);
});

test("native high-depth and NV12 copies keep their layout, BGRX requests sRGB RGBA", async t => {
  const input = { ...segment(), crop: { width: 2, height: 2 } };
  const rect = { x: 2, y: 0, ...input.crop };
  const hooks = {};
  browser(t, hooks);
  for (const [format, size, layout] of [
    ["I420P10", 12, [[0, 4], [8, 2], [10, 2]]],
    ["NV12", 6, [[0, 2], [4, 2]]],
    ["BGRX", 16, [[0, 8]]],
  ]) {
    const rgba = format === "BGRX";
    const planes = layout.map(([offset, stride]) => ({ offset, stride }));
    const options = rgba ? { rect, format: "RGBA", colorSpace: "srgb" } : { rect };
    hooks.frame = {
      format,
      allocationSize(opts) { assert.deepEqual(opts, options); return size; },
      async copyTo(target, opts) {
        assert.deepEqual(opts, options);
        assert.equal(target.length, size);
        return planes;
      },
    };
    await decodeSegments([input], { onFrame(pixels) {
      assert.equal(pixels.sourceFormat, format);
      assert.equal(pixels.format, rgba ? "RGBA" : format);
      assert.equal(pixels.width, 2);
      assert.equal(pixels.data.length, size);
      assert.deepEqual(pixels.planes, planes);
    } });
  }
});

test("opaque frames need a readable 2D canvas", async t => {
  browser(t, { frame: { format: null } });
  let readable = false;
  replace(t, "OffscreenCanvas", class {
    getContext() {
      if (!readable) return null;
      return { drawImage: noop, getImageData: () => ({ data: new Uint8ClampedArray(32) }) };
    }
  });
  await assert.rejects(decodeSegments([segment()], { onFrame: noop }), failure("surface"));
  readable = true;
  await decodeSegments([segment()], { onFrame(pixels) {
    assert.equal(pixels.format, "RGBA");
    assert.ok(pixels.data instanceof Uint8Array);
    assert.deepEqual(pixels.planes, [{ offset: 0, stride: 16 }]);
  } });
});

test("validate options and distinguish unavailable, unsupported and failed probes", async t => {
  await assert.rejects(decodeSegments([]), TypeError);
  for (const timeoutMs of [0, 1.5, 2 ** 31]) {
    await assert.rejects(decodeSegments([], { onFrame: noop, timeoutMs }), RangeError);
  }
  const hooks = { support: () => ({ supported: false }) };
  const { decoders } = browser(t, hooks);
  const run = () => decodeSegments([segment()], { onFrame: noop });
  await assert.rejects(run(), failure("unsupported"));
  const cause = new Error("capability query failed");
  hooks.support = () => { throw cause; };
  await assert.rejects(run(), { ...failure("config"), cause });
  delete globalThis.VideoDecoder;
  await assert.rejects(run(), failure("unavailable"));
  assert.equal(decoders.length, 0);
});

test("synchronous codec exceptions and flush rejection keep the original cause", async t => {
  const hooks = {};
  browser(t, hooks);
  for (const [stage, code] of [
    ["construct", "config"], ["configure", "config"], ["submit", "decode"], ["flush", "decode"],
  ]) {
    const cause = new DOMException(stage, "OperationError");
    hooks[stage] = () => { throw cause; };
    await assert.rejects(decodeSegments([segment()], { onFrame: noop }), { ...failure(code), cause });
    delete hooks[stage];
  }
});

test("reject missing, extra, mistimed and excessive buffered pictures", async t => {
  const hooks = {};
  browser(t, hooks);
  for (const [times, expected] of [[[], "missing"], [[0, 0], "timestamp"], [[1], "timestamp"]]) {
    hooks.flush = d => times.forEach(time => d.emit(time));
    await assert.rejects(decodeSegments([segment()], { onFrame: noop }), failure(expected));
  }
  delete hooks.flush;
  await assert.rejects(decodeSegments([segment(range(33))], { onFrame: noop }), failure("limit"));
});

test("failure releases queued frames and preserves consumer errors", async t => {
  const hooks = {};
  browser(t, hooks);
  const cause = new Error("failed");
  const run = (onFrame = noop) => decodeSegments([segment([0, 1])], { onFrame });
  let calls = 0;
  await assert.rejects(run(async () => { calls++; throw cause; }), e => e === cause);
  assert.equal(calls, 1);
  hooks.frame = { visibleRect: { width: 7, height: 2 } };
  await assert.rejects(run(), failure("dimensions"));
  hooks.frame = { allocationSize: () => 256 * 1024 ** 2 + 1 };
  await assert.rejects(run(), failure("limit"));
  hooks.frame = { copyTo: async () => { throw cause; } };
  await assert.rejects(run(), { ...failure("copy"), cause });
  hooks.flush = d => { d.init.error(cause); return blocked(); };
  await assert.rejects(run(), { ...failure("decode"), cause });
});

for (const [stage, hooks] of Object.entries({
  probe: { support: blocked },
  queue: { submit(d) { d.decodeQueueSize = 8; } },
  flush: { flush: blocked },
  copy: { frame: { copyTo: blocked } },
  callback: { onFrame: blocked },
})) {
  test("timeout while blocked in " + stage, async t => {
    browser(t, hooks);
    const options = { onFrame: hooks.onFrame ?? noop, timeoutMs: 20 };
    await assert.rejects(decodeSegments([segment([0, 1])], options), failure("timeout"));
  });
}

test("abort before the query or during copy, close late frames without delivery", async t => {
  const reason = new Error("cancel");
  const controller = new AbortController();
  const { decoders } = browser(t, {
    frame: { async copyTo() { controller.abort(reason); await turn(); return []; } },
  });
  let calls = 0;
  const run = signal => decodeSegments([segment([0, 1])], { signal, onFrame: () => calls++ });
  await assert.rejects(run(AbortSignal.abort(reason)), e => e === reason);
  assert.equal(decoders.length, 0);
  await assert.rejects(run(controller.signal), e => e === reason);
  decoders[0].emit(2);
  await turn();
  assert.equal(calls, 0);
});

test("real Wasm reader rejects invalid files before probing or decoding",
  { skip: !process.env.HEIC_WASM }, async t => {
    const wasm = await readFile(process.env.HEIC_WASM);
    replace(t, "fetch", async url => {
      assert.match(url.pathname, /\/heif_webcodecs\.wasm$/);
      return new Response(wasm);
    });
    const broken = Uint8Array.of(0, 0, 0, 24, 102, 116, 121, 112);
    for (const source of [undefined, wasm, await WebAssembly.compile(wasm)]) {
      const reader = await createHeicReader(source);
      assert.throws(() => reader.demux("not bytes"), TypeError);
      assert.throws(() => reader.demux(new Uint8Array()), failure("invalid"));
      assert.throws(() => reader.demux(broken), failure("invalid"));
      await assert.rejects(reader.probe(broken, { movie: true }), failure("invalid"));
      await assert.rejects(reader.probeDecode(broken), failure("invalid"));
      await assert.rejects(reader.decodeStill(broken, {
        softwareFallback: () => assert.fail("invalid input must not be retried"),
      }), failure("invalid"));
      await assert.rejects(reader.decode(broken, { onFrame: noop }), failure("invalid"));
    }
  });

if (process.env.HEIC_SOFTWARE_WASM) {
  test("software decoder validates the input without requiring VideoDecoder", async t => {
    const wasm = await readFile(process.env.HEIC_SOFTWARE_WASM);
    replace(t, "VideoDecoder", undefined);
    replace(t, "fetch", async url => {
      assert.match(url.pathname, /\/heif_software\.wasm$/);
      return new Response(wasm);
    });
    for (const source of [undefined, wasm, await WebAssembly.compile(wasm)]) {
      const decode = await createHeicStillDecoder(source);
      assert.throws(() => decode("not bytes"), TypeError);
      assert.throws(() => decode(new Uint8Array()), failure("invalid"));
      assert.throws(() => decode(Uint8Array.of(1, 2, 3)), failure("invalid"));
    }
  });

  if (process.env.HEIC_SOFTWARE_FIXTURE) {
    test("explicit software recovery also handles a shifted still crop",
      { skip: !process.env.HEIC_WASM }, async () => {
        const reader = await createHeicReader(await readFile(process.env.HEIC_WASM));
        const still = await createHeicStillDecoder(await readFile(process.env.HEIC_SOFTWARE_WASM));
        const input = await readFile(process.env.HEIC_SOFTWARE_FIXTURE);
        await assert.rejects(reader.decodeStill(input), failure("unsupported-container"));
        const frame = await reader.decodeStill(input, { softwareFallback: still });
        assert.equal(frame.nativeFailure, "unsupported-container");
        assert.deepEqual(frame.data, still(input).data);
        await assert.rejects(reader.decodeStill(input, {
          softwareFallback: still, maxOutputBytes: frame.data.length - 1,
        }), failure("limit"));
      });

    test("software decoder owns its RGBA after a crop, error and another decode", async () => {
      const decode = await createHeicStillDecoder(await readFile(process.env.HEIC_SOFTWARE_WASM));
      const file = await readFile(process.env.HEIC_SOFTWARE_FIXTURE); // upstream clap_cropped.heic
      const frame = decode(file);
      assert.equal(frame.backend, "wasm");
      assert.equal(frame.format, "RGBA");
      assert.deepEqual([frame.width, frame.height], [64, 64]);
      assert.deepEqual(frame.planes, [{ offset: 0, stride: 256 }]);
      assert.equal(frame.data.length, 64 * 256);
      const expected = frame.data.slice();
      assert.throws(() => decode(file.subarray(0, 8)), failure("invalid"));
      const again = decode(file);
      assert.deepEqual(again.data, expected);
      again.data.fill(0);
      file.fill(0);
      assert.deepEqual(frame.data, expected);
    });
  }
}

if (process.env.HEIC_SOFTWARE_WASM && process.env.HEIC_SOFTWARE_FIXTURE) {
  test("software decoder enforces separate output and linear-memory budgets", async () => {
    const decode = await createHeicStillDecoder(await readFile(process.env.HEIC_SOFTWARE_WASM));
    const file = await readFile(process.env.HEIC_SOFTWARE_FIXTURE);
    const maxMemoryBytes = 16 * 1024 ** 2;
    for (const maxOutputBytes of [-1, 0, 1.2, NaN, 2 ** 30]) {
      assert.throws(() => decode(file, { maxOutputBytes }), RangeError);
    }
    for (const size of [0, 2 ** 21, NaN, 2 ** 32]) {
      assert.throws(() => decode(file, { maxMemoryBytes: size }), RangeError);
    }
    assert.throws(() => decode(file, { colorSpace: "unknown" }), RangeError);
    assert.throws(() => decode(file, { maxOutputBytes: 16383 }), failure("limit"));
    assert.throws(() => decode(new Uint8Array(5 * 1024 ** 2), {
      maxMemoryBytes: 4 * 1024 ** 2,
    }), failure("limit"));
    const frame = decode(file, { maxMemoryBytes, maxOutputBytes: 16384 });
    assert.equal(frame.colorSpace, "source");
    assert.equal(frame.data.byteLength, 16384);
    assert.ok(frame.memoryBytes <= maxMemoryBytes);
    assert.equal(frame.memoryBytes % 65536, 0);
  });
}

if (process.env.HEIC_SOFTWARE_WASM && process.env.HEIC_SOFTWARE_ANIMATION) {
  const decoder = async () => createHeicAnimationDecoder(await readFile(process.env.HEIC_SOFTWARE_WASM));

  test("cancellation interrupts a stalled consumer, including synchronous abort", { timeout: 15000 }, async () => {
    const decode = await decoder();
    const bytes = await readFile(process.env.HEIC_SOFTWARE_ANIMATION);
    for (const synchronous of [true, false]) {
      let delivered = 0;
      const cancel = new AbortController();
      const stop = () => cancel.abort(new Error("display stopped"));
      await assert.rejects(decode(bytes, { signal: cancel.signal, onFrame() {
        delivered++;
        if (synchronous) stop();
        else setImmediate(stop);
        return blocked();
      } }), e => e === cancel.signal.reason);
      assert.equal(delivered, 1);
    }
  });

  test("software animation drains 24 frames in order and waits for its consumer", async t => {
    replace(t, "VideoDecoder", undefined);
    const decode = await decoder();
    const frames = [];
    let busy = false;
    const count = await decode(await readFile(process.env.HEIC_SOFTWARE_ANIMATION), {
      colorSpace: "srgb",
      maxMemoryBytes: 64 * 1024 ** 2,
      async onFrame(frame, i) {
        assert.ok(!busy);
        busy = true;
        await turn();
        const time = n => Math.round(n * 1e6 / 12);
        assert.equal(i, frames.length);
        assert.equal(frame.timestamp, time(i));
        assert.equal(frame.duration, time(i + 1) - time(i));
        assert.equal(frame.colorSpace, "srgb");
        assert.equal(frame.data.length, 640 * 480 * 4);
        assert.ok(frame.memoryBytes <= 64 * 1024 ** 2);
        frames.push(frame.data);
        busy = false;
      },
    });
    assert.equal(count, 24);
    assert.equal(new Set(frames.map(data => data.buffer)).size, 24);
    assert.notDeepEqual(frames[0], frames[23]);
  });

  test("software animation respects limits, consumer failure and cancellation", async () => {
    const decode = await decoder();
    const file = await readFile(process.env.HEIC_SOFTWARE_ANIMATION);
    await assert.rejects(decode(file), TypeError);
    await assert.rejects(decode(file.subarray(0, 5), { onFrame: noop }), failure("invalid"));
    await assert.rejects(decode(file, { maxOutputBytes: 1024, onFrame: noop }), failure("limit"));
    const cause = new Error("cancel");
    const controller = new AbortController();
    let calls = 0;
    const run = () => decode(file, {
      signal: controller.signal,
      onFrame() { calls++; controller.abort(cause); },
    });
    await assert.rejects(run(), e => e === cause);
    await assert.rejects(run(), e => e === cause);
    assert.equal(calls, 1);
    await assert.rejects(decode(file, { onFrame() { throw cause; } }), e => e === cause);
  });

  test("software track selection and total output preflight", async () => {
    const decode = await decoder();
    const input = await readFile(process.env.HEIC_SOFTWARE_ANIMATION);
    const tracks = decode.listTracks(input);
    assert.equal(tracks.length, 1);
    const [{ trackId, width, height, handler }] = tracks;
    assert.ok(trackId > 0 && ["pict", "vide"].includes(handler));
    assert.deepEqual([width, height], [640, 480]);
    const maxTotalOutputBytes = width * height * 4 * 24;
    for (const options of [{ trackId: -1 }, { trackId: 2 ** 32 }, { trackId: 1.1 },
      { maxFrames: 0 }, { maxFrames: 100001 }, { maxFrames: NaN },
      { maxPasses: 0 }, { maxPasses: 100001 }, { maxPasses: 1.5 },
      { maxInputBytes: 0 }, { maxInputBytes: 256 * 1024 ** 2 + 1 },
      { maxTotalOutputBytes: 2 ** 53 }, { maxTotalOutputBytes: 0 }]) {
      await assert.rejects(decode(input, { ...options, onFrame: noop }), RangeError);
    }
    await assert.rejects(decode(input, { reuseOutput: 1, onFrame: noop }), TypeError);
    await assert.rejects(decode(input, { trackId: 0xffffffff, onFrame: noop }), failure("invalid"));
    for (const options of [{ maxFrames: 23 }, { maxTotalOutputBytes: maxTotalOutputBytes - 1 }]) {
      await assert.rejects(decode(input, { ...options, onFrame() { assert.fail("early output"); } }),
        failure("limit"));
    }
    let previous;
    assert.equal(await decode(input, {
      trackId, maxTotalOutputBytes, maxFrames: 24, reuseOutput: true,
      onFrame(frame, i) {
        assert.equal(frame.trackId, trackId);
        if (i === 1) assert.notEqual(frame.data.buffer, previous);
        if (i > 1) assert.equal(frame.data.buffer, previous);
        previous = frame.data.buffer;
        if (!i) structuredClone(previous, { transfer: [previous] });
      },
    }), 24);
  });

  test("fragment input consumes independent chunks once and stops on abort", async () => {
    const decode = await decoder();
    const file = await readFile(process.env.HEIC_SOFTWARE_ANIMATION);
    const noFrame = () => assert.fail("no partial output");
    await assert.rejects(decode.decodeFragments([], { onFrame: noFrame }), failure("invalid"));
    await assert.rejects(decode.decodeFragments([file, {}], { onFrame: noFrame }), TypeError);
    await assert.rejects(decode.decodeFragments([file.subarray(0, -1), file.subarray(-1)], {
      maxInputBytes: file.length - 1, onFrame: noFrame,
    }), failure("limit"));
    const controller = new AbortController();
    const reason = new Error("cancelled while reading");
    let closed = false;
    async function* cancelled() {
      try {
        yield file.subarray(0, 17);
        controller.abort(reason);
        yield file.subarray(17);
        assert.fail("read after abort");
      } finally { closed = true; }
    }
    await assert.rejects(decode.decodeFragments(cancelled(), {
      signal: controller.signal, onFrame: noFrame,
    }), e => e === reason);
    assert.equal(closed, true);
    const stalled = new AbortController();
    let released = false;
    const pending = decode.decodeFragments({
      [Symbol.asyncIterator]() { return this; },
      next: blocked,
      return() { released = true; return blocked(); },
    }, { signal: stalled.signal, onFrame: noFrame });
    await turn();
    stalled.abort(reason);
    await assert.rejects(pending, e => e === reason);
    assert.equal(released, true);
    async function* pieces() {
      const data = new Uint8Array(71);
      yield new Uint8Array();
      for (let i = 0; i < file.length; i += data.length) {
        const part = file.subarray(i, i + data.length);
        data.set(part);
        yield data.subarray(0, part.length);
        data.fill(0);
      }
    }
    const actual = [];
    assert.equal(await decode.decodeFragments(pieces(), { maxInputBytes: file.length,
      onFrame(f) { actual.push([f.timestamp, f.duration, f.data]); },
    }), 24);
    await decode(file, { onFrame(f, i) {
      assert.deepEqual(actual[i], [f.timestamp, f.duration, f.data]);
    } });
  });
}

if (process.env.HEIC_WASM && process.env.HEIC_NATIVE_FIXTURE) {
  test("still fallback survives detached memory and reused Node buffers", async t => {
    browser(t, { support: () => ({ supported: false }) });
    const reader = await createHeicReader(await readFile(process.env.HEIC_WASM));
    const bytes = await readFile(process.env.HEIC_NATIVE_FIXTURE);
    const memory = new WebAssembly.Memory({ initial: Math.ceil(bytes.length / 65536) });
    for (const input of [new Uint8Array(memory.buffer, 0, bytes.length), Buffer.alloc(bytes.length)]) {
      input.set(bytes);
      const result = reader.decodeStill(input, { softwareFallback: async snapshot => {
        await turn();
        assert.deepEqual(Buffer.from(snapshot), bytes);
        return { backend: "software" };
      } });
      if (Buffer.isBuffer(input)) input.fill(0);
      else memory.grow(1);
      assert.deepEqual(await result, { backend: "software", nativeFailure: "unsupported" });
    }
  });

  test("cancellation interrupts an outstanding software still fallback", { timeout: 15000 }, async t => {
    browser(t, { support: () => ({ supported: false }) });
    const reader = await createHeicReader(await readFile(process.env.HEIC_WASM));
    const bytes = await readFile(process.env.HEIC_NATIVE_FIXTURE);
    const cancel = new AbortController();
    await assert.rejects(reader.decodeStill(bytes, {
      signal: cancel.signal, softwareFallback() {
        setImmediate(() => cancel.abort(new Error("stop")));
        return blocked();
      },
    }), e => e === cancel.signal.reason);
  });

  test("native still limits, timeout and cancellation never retry", async t => {
    const input = await readFile(process.env.HEIC_NATIVE_FIXTURE);
    const reader = await createHeicReader(await readFile(process.env.HEIC_WASM));
    const softwareFallback = () => assert.fail("unexpected retry");
    const hooks = { flush: blocked };
    browser(t, hooks);
    await assert.rejects(reader.decodeStill(input, {
      maxInputBytes: input.length - 1, softwareFallback,
    }), failure("limit"));
    await assert.rejects(reader.decodeStill(input, { timeoutMs: 5, softwareFallback }), failure("timeout"));
    const cancel = new AbortController();
    const pending = reader.decodeStill(input, { signal: cancel.signal, softwareFallback });
    await turn();
    cancel.abort(new Error("stop"));
    await assert.rejects(pending, e => e === cancel.signal.reason);
    hooks.flush = decoder => decoder.emit(0, {
      visibleRect: { x: 0, y: 0, width: decoder.config.codedWidth, height: decoder.config.codedHeight },
    });
    await assert.rejects(reader.decodeStill(input, { maxOutputBytes: 1, softwareFallback }), failure("limit"));
    const frame = await reader.decodeStill(input, { softwareFallback });
    assert.equal(frame.backend, "webcodecs");
    assert.equal(frame.format, "I420");
  });
}

if (process.env.HEIC_WASM && process.env.HEIC_SOFTWARE_ANIMATION) {
  test("the bitstream probe distinguishes configuration support from decoded output", async t => {
    const file = await readFile(process.env.HEIC_SOFTWARE_ANIMATION);
    const reader = await createHeicReader(await readFile(process.env.HEIC_WASM));
    const options = { movie: true, onFrame: () => assert.fail("probe must not publish frames") };
    browser(t, { submit() { throw new Error("unsupported picture"); } });
    assert.equal((await reader.probe(file, options))[0].status, "supported");
    assert.deepEqual(await reader.probeDecode(file, options), { status: "decode", frames: 0, formats: [] });
    const reason = new Error("cancelled");
    await assert.rejects(reader.probeDecode(file, { signal: AbortSignal.abort(reason) }), e => e === reason);
  });
}

if (process.env.HEIC_WASM && process.env.HEIC_MONO_FIXTURE && process.env.HEIC_NATIVE_FIXTURE) {
  test("monochrome preference skips native claims only for validated monochrome input", async t => {
    let claims = 0, calls = 0;
    const { decoders } = browser(t, { support() { claims++; return { supported: false }; } });
    const reader = await createHeicReader(await readFile(process.env.HEIC_WASM));
    const mono = await readFile(process.env.HEIC_MONO_FIXTURE);
    const color = await readFile(process.env.HEIC_NATIVE_FIXTURE);
    const preference = { preferSoftwareMonochrome: true, softwareFallback(input) {
      calls++;
      assert.notStrictEqual(input.buffer, mono.buffer);
      return { backend: "wasm" };
    } };
    assert.deepEqual(await reader.decodeStill(mono, preference), { backend: "wasm" });
    assert.equal(claims, 0);
    assert.equal(decoders.length, 0);
    for (const [bytes, options] of [[mono, { ...preference, preferSoftwareMonochrome: false }],
        [color, preference]]) {
      assert.equal((await reader.decodeStill(bytes, options)).nativeFailure, "unsupported");
    }
    assert.equal(claims, 2);
    for (const opts of [{ timeoutMs: 0 }, { maxOutputBytes: -1 }]) {
      await assert.rejects(reader.decodeStill(mono, { ...preference, ...opts }), RangeError);
    }
    await assert.rejects(reader.decodeStill(mono, { ...preference, maxInputBytes: 1 }), failure("limit"));
    await assert.rejects(reader.decodeStill(mono, { preferSoftwareMonochrome: true }), TypeError);
    await assert.rejects(reader.decodeStill(mono, { ...preference, preferSoftwareMonochrome: 1 }), TypeError);
    assert.equal(calls, 3);
    const abort = new AbortController();
    await assert.rejects(reader.decodeStill(mono, { ...preference, signal: abort.signal,
      softwareFallback() { calls++; abort.abort(); return blocked(); } }), { name: "AbortError" });
    assert.equal(calls, 4);
    assert.equal(claims, 2);
  });
}
