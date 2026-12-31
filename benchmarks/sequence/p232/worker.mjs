// SPDX-License-Identifier: LGPL-3.0-or-later
// Each worker runs two streams against one compiled module. Abort one
// pending consumer and force memory growth in the other input owner.
import { lifetime } from "./lifetime.mjs";
import { createHeicAnimationDecoder, createHeicReader, decodeSegments } from "./webcodecs.mjs";

const hex = async data => Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", data)),
  v => v.toString(16).padStart(2, "0")).join("");

async function check({cases, hashes}) {
  const read = await createHeicReader();
  const decode = await createHeicAnimationDecoder();
  const results = [], reference = [], native = [];
  for (let i = 0; i < 4; i++)
    reference.push(new Uint8Array(await (await fetch("base-" + i + ".rgba")).arrayBuffer()));
  // Feed the exact pre-conversion I420 reference to the browser's own
  // canvas. This isolates matrix/range, chroma upsampling and rounding
  // from decoder or demuxer differences. Compare only matching sizes.
  const browserRgb = new Map();
  async function control(id, frame) {
    if (!browserRgb.has(id)) {
      const raw = new Uint8Array(await (await fetch("base-" + id + ".yuv")).arrayBuffer());
      const ctx = new OffscreenCanvas(frame.width,frame.height).getContext("2d", {willReadFrequently:true});
      const tests = [];
      for (const matrix of ["smpte170m","bt709"]) for (const fullRange of [false,true]) {
        const colorSpace = { matrix, fullRange, transfer:"bt709", primaries:"bt709" };
        const test = new VideoFrame(raw,{ format:"I420", timestamp:0,
          codedWidth:frame.width, codedHeight:frame.height, colorSpace });
        try {
          ctx.drawImage(test, 0, 0);
          tests.push([matrix + (fullRange ? "-full" : "-limited"),
            await hex(ctx.getImageData(0,0,frame.width,frame.height).data)]);
        } finally { test.close(); }
      }
      browserRgb.set(id, tests);
    }
    return browserRgb.get(id);
  }
  // Independent consumers use separate visible surfaces in the same worker.
  function renderer() {
    const surface = new OffscreenCanvas(1, 1);
    const ctx = surface.getContext("2d", {willReadFrequently: true});
    return async (frame, i) => {
      surface.width = frame.width;
      surface.height = frame.height;
      ctx.putImageData(new ImageData(new Uint8ClampedArray(frame.data), frame.width, frame.height), 0, 0);
      if (await hex(ctx.getImageData(0, 0, frame.width, frame.height).data) !== hashes[i % 4])
        throw new Error("wrong canvas " + i);
    };
  }
  for (const {name, count} of cases) {
    self.postMessage({progress:name});
    const input = new Uint8Array(await (await fetch(name)).arrayBuffer());
    const options = { movie: true, hardwareAcceleration: "no-preference", timeoutMs: 5000 };
    const segments = read.demux(input, options);
    const tracks = decode.listTracks(input);
    if (segments.length * 2 !== count || tracks.length !== 1 || tracks[0].handler !== "vide")
      throw new Error("unexpected configuration count " + name);
    const configs = [], packets = [];
    for (const {config, chunks} of segments) {
      if (!config.codec.startsWith("hvc1.") || chunks.length !== 2 ||
          chunks[0].type !== "key" || chunks[1].type !== "delta")
        throw new Error("invalid segment " + name);
      configs.push(await hex(config.description));
      for (const chunk of chunks) packets.push(await hex(chunk.data));
    }

    const claim = await read.probe(input, options);
    const result = await read.probeDecode(input, options);
    if (result.status === "decoded" && result.frames !== count)
      throw new Error("wrong native output count " + name);
    let compared = 0, different = 0, maxDelta = 0;
    const surfaces = new Set(), matrices = new Set(), ranges = new Set(), matches = new Set();
    if (result.status === "decoded") {
      await decodeSegments(segments, { ...options, async onFrame(frame) {
        const i = compared++;
        if (frame.timestamp !== i * 40000 || frame.duration !== 40000 ||
            frame.width !== segments[i >> 1].config.codedWidth ||
            frame.height !== segments[i >> 1].config.codedHeight)
          throw new Error("native timeline " + i);
        const id = i % 4, hash = await hex(frame.data);
        if (native[id] === undefined) native[id] = hash;
        if (hash !== native[id]) throw new Error("native remux changed pixels " + name);
        // VideoFrame.copyTo can return planar surfaces on other hosts.
        if (frame.format !== "RGBA") return;
        surfaces.add(frame.sourceFormat ?? "opaque");
        matrices.add(frame.colorSpace?.matrix ?? "unknown");
        ranges.add(String(frame.colorSpace?.fullRange ?? "unknown"));
        const tests = await control(id,frame);
        matches.add(tests.filter(([,digest])=>digest===hash).map(([name])=>name).join("/") || "different");
        if (frame.data.length !== reference[id].length) throw new Error("native RGBA size");
        for (let k = 0; k < frame.data.length; k++) {
          const delta = Math.abs(frame.data[k] - reference[id][k]);
          different += Number(delta !== 0);
          maxDelta = Math.max(maxDelta, delta);
        }
      }});
      if (compared !== count) throw new Error("native replay " + name);
    }
    const ctrl = new AbortController();
    const left = renderer(), right = renderer();
    const copy = new WebAssembly.Memory({initial: 1, maximum: 3});
    const source = new Uint8Array(copy.buffer, 0, input.byteLength);
    source.set(input);
    let pending = 0, memory = 0;
    let ready;
    const waiting = new Promise(resolve => { ready = resolve; });
    const cancelled = decode.decodeFragments(split(), {
      signal: ctrl.signal, async onFrame(frame, i) {
        await left(frame, i);
        pending++;
        if (i === 1) {
          ready();
          return new Promise(() => {});
        }
      },
    }).then(() => { throw new Error("cancelled stream completed"); },
            e => { if (e !== ctrl.signal.reason) throw e; });
    const onFrame = async (f, i) => {
      if (f.timestamp !== i * 40000 || f.duration !== 40000 ||
          f.backend !== "wasm" || f.format !== "RGBA" || f.trackId !== tracks[0].trackId ||
          f.width !== segments[i >> 1].config.codedWidth ||
          f.height !== segments[i >> 1].config.codedHeight ||
          await hex(f.data) !== hashes[i % 4]) {
        throw new Error("wrong software output " + name + " " + i + " " + await hex(f.data));
      }
      await right(f, i);
      memory = Math.max(memory, f.memoryBytes);
    };
    const whole = await decode(source, {onFrame: async (frame, i) => {
      if (i === 0) copy.grow(1);
      if (i === 2) {
        await Promise.race([waiting, cancelled]);
        ctrl.abort(new Error("aborted by owner"));
      }
      await onFrame(frame, i);
    }});
    await cancelled;
    async function* split() {
      for (let p = 0; p < input.length; p += 137)
        yield input.subarray(p, p + 137);
    }
    const chunks = await decode.decodeFragments(split(), {onFrame, reuseOutput: true});
    if (whole !== count || chunks !== count || pending !== 2)
      throw new Error("software frame count " + name);
    results.push([name, segments.length, configs.join(" "), packets.join(" "),
      [...new Set(claim.map(c => c.status))].join(" "), result.status, result.frames,
      result.formats.join(" "), whole, chunks, pending, memory, compared,
      result.formats.join() === "RGBA" ? different : "",
      result.formats.join() === "RGBA" ? maxDelta : "",
      ...[surfaces, matrices, ranges, matches].map(s => [...s].join(" "))]);
  }
  return [results, await lifetime(decode, renderer)];
}

self.onmessage = e => check(e.data).then(rows => self.postMessage({rows}),
  error => self.postMessage({error: String(error) + "\n" + error.stack}));
