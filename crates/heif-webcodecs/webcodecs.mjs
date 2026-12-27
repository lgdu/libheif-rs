// SPDX-License-Identifier: LGPL-3.0-or-later
// The module is reusable. Every file gets a fresh linear memory, including
// concurrent requests and calls made recursively by an onFrame callback.
export class HeicError extends Error {
  constructor(code, message, cause) {
    super(message, { cause });
    this.name = "HeicError";
    this.code = code;
  }
}

const text = new TextDecoder();
const limit = 256 * 1024 * 1024;
const error = (code, message, cause) => new HeicError(code, message, cause);

function demux(module, input, { movie = false, hardwareAcceleration = "prefer-hardware" } = {}) {
  if (!(input instanceof Uint8Array)) throw new TypeError("Expected a Uint8Array");
  if (!input.length) throw error("invalid", "Empty HEIC file");
  if (input.length > limit) throw error("limit", "File exceeds 256 MiB");
  const wasm = new WebAssembly.Instance(module).exports;
  const ptr = wasm.heif_input(input.length);
  if (!ptr) throw error("limit", "Could not reserve HEIC input");
  new Uint8Array(wasm.memory.buffer, ptr, input.length).set(input);
  const status = wasm.heif_prepare(Number(movie));
  const offset = wasm.heif_result();
  const size = wasm.heif_result_size();
  const buffer = wasm.memory.buffer; // prepare can grow and replace this buffer
  if (status) {
    const code = ["", "invalid", "unsupported-container", "limit"][status];
    throw error(code, text.decode(new Uint8Array(buffer, offset, size)));
  }
  const view = new DataView(buffer, offset, size);
  let pos = 0;
  const word = () => view.getUint32((pos += 4) - 4, true);
  const time = () => Number(view.getBigInt64((pos += 8) - 8, true));
  const bytes = () => new Uint8Array(buffer, word(), word());
  const segments = Array.from({ length: word() }, () => {
    const config = {
      codec: text.decode(bytes()), description: bytes(),
      codedWidth: word(), codedHeight: word(), hardwareAcceleration,
    };
    const width = word(), height = word();
    const chunks = Array.from({ length: word() }, () => ({
      data: bytes(), type: word() ? "key" : "delta", timestamp: time(), duration: time(),
    }));
    return { config, crop: width ? { width, height } : null, chunks };
  });
  if (pos !== size) throw error("invalid", "WebAssembly index size mismatch");
  return segments;
}

async function check(config) {
  if (typeof globalThis.VideoDecoder?.isConfigSupported !== "function" ||
      typeof globalThis.EncodedVideoChunk !== "function") return "unavailable";
  try {
    return (await VideoDecoder.isConfigSupported(config)).supported ? "supported" : "unsupported";
  } catch (cause) {
    throw error("config", "HEVC capability query failed", cause);
  }
}

export async function createHeicReader(source) {
  if (source === undefined) {
    const response = await fetch(new URL("./heif_webcodecs.wasm", import.meta.url));
    if (!response.ok) throw error("load", "Unable to fetch HEIC WebAssembly module");
    source = await response.arrayBuffer();
  }
  const module = source instanceof WebAssembly.Module ? source : await WebAssembly.compile(source);
  const parse = (input, options) => demux(module, input, options);
  return {
    demux: parse,
    async probe(input, options) {
      const results = [];
      for (const { config } of parse(input, options)) {
        results.push({ codec: config.codec, status: await check(config) });
      }
      return results;
    },
    async decode(input, options) {
      options?.signal?.throwIfAborted();
      return decodeSegments(parse(input, options), options);
    },
  };
}

const nativeYuv = /^(I4(20|22|44)(P10|P12)?|NV12)$/;

async function copyFrame(frame, segment, duration) {
  const { config, crop } = segment;
  const { x, y, width, height } = frame.visibleRect;
  if (width !== config.codedWidth || height !== config.codedHeight) {
    throw error("dimensions", "HEVC visible size differs from the container");
  }
  const rect = { x, y, width, height, ...crop };
  const info = {
    width: rect.width, height: rect.height, timestamp: frame.timestamp, duration,
    sourceFormat: frame.format, colorSpace: frame.colorSpace?.toJSON() ?? {},
  };
  if (!frame.format) {
    // An opaque GPU surface may only support drawing to a canvas.
    if (!globalThis.OffscreenCanvas || rect.width * rect.height > limit / 4) {
      throw error("surface", "Cannot read opaque video surface");
    }
    const ctx = new OffscreenCanvas(rect.width, rect.height).getContext("2d");
    if (!ctx) throw error("surface", "Missing OffscreenCanvas 2D context");
    ctx.drawImage(frame, 0, 0, frame.displayWidth, frame.displayHeight, 0, 0, width, height);
    const pixels = ctx.getImageData(0, 0, rect.width, rect.height);
    return { ...info, format: "RGBA", planes: [{ offset: 0, stride: rect.width * 4 }],
      data: new Uint8Array(pixels.data.buffer) };
  }
  const planar = nativeYuv.test(frame.format);
  const format = planar ? frame.format : "RGBA";
  const options = planar ? { rect } : { rect, format, colorSpace: "srgb" };
  const size = frame.allocationSize(options);
  if (size <= 0 || size > limit) throw error("limit", "Invalid WebCodecs frame size");
  const data = new Uint8Array(size);
  const planes = await frame.copyTo(data, options);
  return { ...info, format, data, planes };
}

// Consume a demuxed file in display order. A fresh decoder for each description
// also isolates delayed pictures at a parameter-set or resolution change.
export async function decodeSegments(segments, { onFrame, signal, timeoutMs = 30000 } = {}) {
  if (typeof onFrame !== "function") throw new TypeError("Expected onFrame");
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 2147483647)
    throw new RangeError("Invalid decode timeout");
  signal?.throwIfAborted();
  let stopped = false, decoder, reject, wake, count = 0;
  const failure = new Promise((_, fail) => { reject = fail; });
  const fail = cause => {
    if (!stopped) {
      stopped = true;
      reject(cause);
      wake?.();
    }
  };
  const abort = () => fail(signal.reason);
  const timer = setTimeout(() => fail(error("timeout", "HEVC decode timed out")), timeoutMs);
  signal?.addEventListener("abort", abort, { once: true });
  const frames = new Set();
  function release(frame) {
    if (frames.delete(frame)) frame.close();
  }

  async function run() {
    for (const segment of segments) {
      const { config, chunks } = segment;
      const status = await check(config);
      if (stopped) return;
      if (status !== "supported") throw error(status, 'WebCodecs HEVC ' + status);
      const display = [...chunks].sort((a, b) => a.timestamp - b.timestamp);
      let next = 0, pending = 0, delivery = Promise.resolve();
      function output(frame) {
        if (stopped) return frame.close();
        const expected = display[next++];
        if (!expected || frame.timestamp !== expected.timestamp || pending >= 32) {
          frame.close();
          fail(error(pending >= 32 ? "limit" : "timestamp", "Unexpected HEVC output"));
          return;
        }
        frames.add(frame);
        pending++;
        // Serialize delivery and do not retain VideoFrames in user code.
        delivery = delivery.then(async () => {
          if (stopped) return;
          let pixels;
          try {
            pixels = await copyFrame(frame, segment, expected.duration);
          } catch (cause) {
            throw cause instanceof HeicError ? cause : error("copy", "VideoFrame read failed", cause);
          } finally {
            release(frame);
          }
          if (!stopped) await onFrame(pixels, count++);
          pending--;
          wake?.();
        }).catch(fail);
      }
      try {
        decoder = new VideoDecoder({
          output, error: cause => fail(error("decode", "HEVC decoder failed", cause)),
        });
        decoder.ondequeue = () => wake?.();
        decoder.configure(config);
      } catch (cause) {
        throw error("config", "Could not configure HEVC decoder", cause);
      }
      for (const chunk of chunks) {
        while (!stopped && (decoder.decodeQueueSize >= 8 || pending >= 4)) {
          await new Promise(resolve => { wake = resolve; });
          wake = undefined;
        }
        if (stopped) return;
        try {
          decoder.decode(new EncodedVideoChunk(chunk));
        } catch (cause) {
          throw error("decode", "Could not submit HEVC sample", cause);
        }
      }
      try {
        await decoder.flush();
      } catch (cause) {
        throw error("decode", "Could not drain HEVC decoder", cause);
      }
      await delivery;
      if (stopped) return;
      if (next !== display.length) throw error("missing", "Decoder omitted HEVC pictures");
      decoder.close();
      decoder = undefined;
    }
    return count;
  }

  try {
    return await Promise.race([failure, run()]);
  } finally {
    stopped = true;
    clearTimeout(timer);
    signal?.removeEventListener("abort", abort);
    if (decoder && decoder.state !== "closed") decoder.close();
    for (const frame of frames) release(frame);
  }
}

// Optional standalone CPU backend. Instantiate it explicitly in a Worker.
// Memory belongs to one file. The caller determines the hard linear-memory
// ceiling in Wasm pages and the maximum number of bytes copied out per frame.
async function softwareModule(source) {
  if (source === undefined) {
    const response = await fetch(new URL("./heif_software.wasm", import.meta.url));
    if (!response.ok) throw error("load", "Unable to fetch the HEIC software decoder");
    source = await response.arrayBuffer();
  }
  const module = source instanceof WebAssembly.Module ? source : await WebAssembly.compile(source);
  if (!WebAssembly.Module.imports(module).some(i => i.module === "env" && i.name === "memory" &&
      i.kind === "memory") || !WebAssembly.Module.exports(module).some(i =>
      i.name === "heif_movie_tracks" && i.kind === "function"))
    throw error("load", "Use the matching HEIC software module");
  return module;
}

function softwareFile(module, input, {
  maxMemoryBytes = 1024 ** 3, maxOutputBytes = limit, colorSpace = "source",
  trackId = 0, maxFrames = 100000, maxTotalOutputBytes = Number.MAX_SAFE_INTEGER, reuseOutput = false,
} = {}) {
  if (!(input instanceof Uint8Array)) throw new TypeError("Expected a Uint8Array");
  if (!input.length) throw error("invalid", "Empty HEIC file");
  if (!Number.isSafeInteger(maxMemoryBytes) || maxMemoryBytes < 4 * 1024 ** 2 ||
      maxMemoryBytes > 2 * 1024 ** 3) throw new RangeError("Invalid Wasm memory budget");
  if (!Number.isSafeInteger(maxOutputBytes) || maxOutputBytes < 1 || maxOutputBytes > limit)
    throw new RangeError("Invalid frame byte budget");
  if (!["source", "srgb"].includes(colorSpace)) throw new RangeError("Invalid output color space");
  if (!Number.isSafeInteger(trackId) || trackId < 0 || trackId > 0xffffffff)
    throw new RangeError("Invalid HEVC track ID");
  if (!Number.isSafeInteger(maxFrames) || maxFrames < 1 || maxFrames > 100000)
    throw new RangeError("Invalid HEVC frame count budget");
  if (!Number.isSafeInteger(maxTotalOutputBytes) || maxTotalOutputBytes < 1)
    throw new RangeError("Invalid HEVC total output budget");
  if (typeof reuseOutput !== "boolean") throw new TypeError("Expected boolean reuseOutput");
  // Leave room for the Rust stack and the static data segment.
  const maximum = Math.floor(maxMemoryBytes / 65536);
  if (input.length > limit || input.length > (maximum - 32) * 65536)
    throw error("limit", "File exceeds HEIC input budget");
  const memory = new WebAssembly.Memory({ initial: 64, maximum });
  const wasm = new WebAssembly.Instance(module, { env: { memory } }).exports;
  const ptr = wasm.heif_input(input.length);
  if (!ptr) throw error("limit", "Could not reserve HEIC input");
  new Uint8Array(memory.buffer, ptr, input.length).set(input);

  function call(fn, ...args) {
    let status;
    try {
      status = fn(...args);
    } catch (cause) {
      // A trap can have other causes than the configured allocator limit.
      throw error("decode", "HEVC software decoder stopped", cause);
    }
    if (status && status !== 4) {
      const bytes = new Uint8Array(memory.buffer, wasm.heif_result(), wasm.heif_result_size());
      throw error(["", "invalid", "unsupported-container", "limit"][status], text.decode(bytes));
    }
    return status;
  }

  let reusable;
  function frame() {
    const length = wasm.heif_result_size();
    const width = wasm.heif_width(), height = wasm.heif_height();
    if (!width || !height || width * height * 4 !== length || length > maxOutputBytes)
      throw error("dimensions", "Unexpected HEVC software output size");
    const bytes = new Uint8Array(memory.buffer, wasm.heif_result(), length);
    // A transferred buffer becomes detached between callbacks.
    if (reuseOutput && reusable?.byteLength !== length) reusable = new Uint8Array(length);
    if (reuseOutput) reusable.set(bytes);
    return { width, height, trackId: wasm.heif_movie_track_id(), timestamp: Number(wasm.heif_timestamp()),
      duration: Number(wasm.heif_duration()), format: "RGBA", colorSpace,
      sourceFormat: "HEVC", backend: "wasm", data: reusable ?? bytes.slice(),
      memoryBytes: memory.buffer.byteLength, planes: [{ offset: 0, stride: width * 4 }] };
  }

  // The JS copy is outside the Wasm memory budget. Check the Wasm-side
  // visible image size before ever entering the HEVC decoder.
  const args = [Number(colorSpace === "srgb"), Math.min(maxOutputBytes, maximum * 65536 - input.length)];
  return {
    still() { call(wasm.heif_decode_still, ...args); return frame(); },
    tracks() {
      call(wasm.heif_movie_tracks);
      const view = new DataView(memory.buffer, wasm.heif_result(), wasm.heif_result_size());
      return Array.from({length: view.byteLength / 16}, (_, i) => ({
        trackId: view.getUint32(16 * i, true), width: view.getUint32(16 * i + 4, true),
        height: view.getUint32(16 * i + 8, true), handler: view.getUint32(16 * i + 12, true) ? "vide" : "pict",
      }));
    },
    begin() { call(wasm.heif_begin_movie, ...args, trackId, maxFrames, BigInt(maxTotalOutputBytes)); },
    next() { return call(wasm.heif_next_frame) === 4 ? null : frame(); },
  };
}

export async function createHeicStillDecoder(source) {
  const module = await softwareModule(source);
  return (input, options) => softwareFile(module, input, options).still();
}

// Decode one presentation pass. Awaiting each callback puts the consumer in
// control of pacing and avoids accumulating decoded surfaces in JS.
export async function createHeicAnimationDecoder(source) {
  const module = await softwareModule(source);
  async function decodeAnimation(input, { onFrame, signal, ...options } = {}) {
    if (typeof onFrame !== "function") throw new TypeError("Expected onFrame");
    signal?.throwIfAborted();
    const file = softwareFile(module, input, options);
    file.begin();
    for (let count = 0; ; count++) {
      signal?.throwIfAborted();
      const frame = file.next();
      if (!frame) return count;
      await onFrame(frame, count);
    }
  }
  decodeAnimation.listTracks = (input, options) => softwareFile(module, input, options).tracks();
  return decodeAnimation;
}
