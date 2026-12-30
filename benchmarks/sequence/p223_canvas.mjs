// SPDX-License-Identifier: LGPL-3.0-or-later
import {createHeicStillDecoder} from "./webcodecs.mjs";

async function load(file) {
  return new Uint8Array(await (await fetch(file)).arrayBuffer());
}

// Canvas stores associated colours. Compare visible values on black as
// well as alpha, so invisible RGB and low-alpha rounding do not dominate.
function compare(pixels, reference, visible) {
  if (pixels.length !== reference.length || pixels.length % 4) throw Error("length");
  let changed = 0, peak = 0, total = 0;
  for (let i = 0; i < pixels.length; i += 4) {
    if (pixels[i+3] !== reference[i+3]) throw Error("opacity changed");
    const weight = visible ? pixels[i+3]/255 : 1;
    for (let c = i; c < i + 3; c++) {
      const diff = Math.abs(Math.round(pixels[c]*weight) - Math.round(reference[c]*weight));
      changed += Number(diff !== 0);
      total += diff;
      peak = Math.max(diff, peak);
    }
  }
  return [changed, peak, total];
}

export async function run(cases) {
  const decoder = await createHeicStillDecoder(await load("heif_software.wasm"));
  const rows = [];
  for (const [name, w, h] of cases) {
    const src = decoder(await load(name + ".heic"), {colorSpace: "srgb"});
    if (src.width !== w || src.height !== h || src.format !== "RGBA") throw Error("shape");
    const reference = await load(name + ".srgb");
    const wide = await load(name + ".p3");
    rows.push([name, w*h, "decoder", "srgb", ...compare(src.data, reference, false)]);
    const image = new ImageData(new Uint8ClampedArray(src.data), w, h, {colorSpace: "srgb"});
    for (const request of ["srgb", "display-p3"]) {
      const canvas = document.createElement("canvas");
      canvas.width = w;
      canvas.height = h;
      let ctx;
      try {
        ctx = canvas.getContext("2d", {colorSpace: request, willReadFrequently: true});
      } catch (e) {
        if (request === "srgb" || !(e instanceof TypeError)) throw e;
      }
      if (!ctx) {
        rows.push([name,w*h,request,"unavailable",null,null,null]);
        continue;
      }
      ctx.putImageData(image, 0, 0);
      const output = ctx.getImageData(0, 0, w, h, {colorSpace: request});
      const actual = output.colorSpace || ctx.getContextAttributes?.().colorSpace || "unspecified";
      if (!["srgb","display-p3","unspecified"].includes(actual)) throw Error("unknown canvas");
      const target = actual === "display-p3" ? wide : reference;
      rows.push([name, w*h, request, actual, ...compare(output.data, target, true)]);
    }
  }
  return rows;
}
