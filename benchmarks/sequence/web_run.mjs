// SPDX-License-Identifier: LGPL-3.0-or-later
import { createHeicReader } from "./webcodecs.mjs";
import { upstream } from "./oracle.mjs";
import { compare } from "./web_pixels.mjs";

async function load(file) {
  const response = await fetch(file);
  if (!response.ok) throw new Error(file);
  return new Uint8Array(await response.arrayBuffer());
}

export async function run(fixture) {
  const reader = await createHeicReader();
  const input = await load(fixture.file);
  const reference = await load(fixture.reference);
  const movie = fixture.kind === "movie";
  const plan = reader.demux(input, { movie });
  const clock = plan.flatMap(s => [...s.chunks].sort((a, b) => a.timestamp - b.timestamp));
  if (clock.length !== fixture.frames.length || !clock.every((c, i) =>
    c.timestamp === fixture.frames[i].timestamp && c.duration === fixture.frames[i].duration)) {
    throw new Error("Unexpected Wasm presentation clock");
  }

  const rows = [];
  let original, oracle = "n/a";
  if (!movie) {
    try {
      original = await upstream(plan[0].config, plan[0].chunks[0].data);
      oracle = "decoded";
    } catch (err) {
      oracle = err.name;
    }
  }
  for (const hardwareAcceleration of ["prefer-hardware", "no-preference", "prefer-software"]) {
    const opts = { movie, hardwareAcceleration };
    const [{ codec, status }] = await reader.probe(input, opts);
    const result = {
      hardwareAcceleration, codec, status, outcome: "decoded", frames: 0, source: "", format: "",
      oracle: hardwareAcceleration === "prefer-hardware" ? oracle : "n/a",
      metric: "", samples: 0, absolute: 0, max: 0,
      inputMetric: "", inputAbsolute: 0, inputMax: 0,
    };
    const onFrame = (frame, index) => {
      const tick = fixture.frames[index];
      if (frame.timestamp !== tick.timestamp || frame.duration !== tick.duration ||
          frame.width !== fixture.width || frame.height !== fixture.height) {
        throw new Error("Output size or clock mismatch");
      }
      const { samples, absolute, max, metric } = compare(frame, reference, fixture, index);
      if (index && (result.metric !== metric || result.format !== frame.format))
        throw new Error("Output format changed");
      const tagged = compare({ ...frame, colorSpace: fixture.sourceColorSpace }, reference, fixture, index);
      if (tagged.samples !== samples) throw new Error("Unequal sample counts");
      result.inputMetric = tagged.metric;
      result.inputAbsolute += tagged.absolute;
      result.inputMax = Math.max(result.inputMax, tagged.max);
      result.metric = metric;
      result.samples += samples;
      result.absolute += absolute;
      result.max = Math.max(result.max, max);
      result.source = frame.sourceFormat;
      result.format = frame.format;
      result.frames++;
      if (result.oracle === "decoded") {
        const { format, width, height, data } = original;
        result.oracle = format === frame.format && width === frame.width && height === frame.height &&
          data.length === frame.data.length && data.every((x, i) => frame.data[i] === x)
          ? "exact" : "different";
      }
    };
    try {
      const n = await reader.decode(input, { ...opts, onFrame });
      if (n !== clock.length || n !== result.frames) throw new Error("Frame count");
    } catch (err) {
      if (err.name === "Error") throw err;
      result.outcome = err.name === "HeicError" ? err.code : err.name;
      if (status === "supported") console.warn(fixture.name, hardwareAcceleration, String(err));
    }
    rows.push(result);
  }
  return rows;
}

const reader = createHeicReader();
export async function publicFile({ file, movie, width, height, chunks }) {
  const input = await load(file);
  const heic = await reader;
  const [segment] = heic.demux(input, { movie });
  const [{ status }] = await heic.probe(input, { movie });
  let oracle = "n/a", original;
  if (!movie) {
    try {
      original = await upstream(segment.config, segment.chunks[0].data);
      oracle = "decoded";
    } catch (err) {
      oracle = err.name;
    }
  }
  let frames = 0, format = "", outcome = "decoded";
  function onFrame(frame) {
    if (frame.width !== width || frame.height !== height) throw new Error("Size mismatch");
    frames++;
    format = frame.format;
    if (original) {
      if (format !== "RGBA" || original.format !== format) {
        oracle = "other-layout";
      } else {
        const { offset, stride } = frame.planes[0];
        if (original.width < width || original.height < height) throw new Error("Short oracle frame");
        oracle = "exact";
        // The plugin JS copies the HEVC surface before libheif applies clap.
        for (let y = 0; y < height; ++y) {
          const a = offset + y * stride, b = y * original.width * 4;
          for (let x = 0; x < width * 4; ++x) {
            if (frame.data[a + x] !== original.data[b + x]) {
              oracle = "different";
              return;
            }
          }
        }
      }
    }
  }
  try {
    await heic.decode(input, { movie, onFrame });
    if (frames !== chunks) throw new Error("Frame count mismatch");
  } catch (err) {
    if (err.name !== "HeicError") throw err;
    outcome = err.code;
  }
  return [status, outcome, frames, format, oracle];
}
