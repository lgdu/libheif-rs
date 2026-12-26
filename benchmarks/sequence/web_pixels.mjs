// SPDX-License-Identifier: LGPL-3.0-or-later
// Compare each display frame with the corresponding native libheif planes.
// A zero sample count is an explicit exclusion, never a pixel match.
function excluded(reason) {
  return { samples: 0, absolute: 0, max: 0, metric: 'not-comparable-' + reason };
}

function colorModel(actual, source) {
  // RGB output labels describe the result, not the YUV input to the conversion.
  const tags = actual.matrix === 'rgb' ? {} : actual;
  let matrix = tags.matrix;
  let full = tags.fullRange;
  let suffix = '';
  if (!matrix) {
    matrix = source.matrix || 'bt709';
    suffix += source.matrix ? '-source-matrix' : '-assumed-matrix';
  }
  if (typeof full !== 'boolean') {
    full = source.fullRange ?? false;
    suffix += typeof source.fullRange === 'boolean' ? '-source-range' : '-assumed-range';
  }
  let kr, kb;
  switch (matrix) {
    case 'smpte170m':
    case 'bt470bg':
    case 'bt601':
      matrix = 'bt601';
      kr = 0.299;
      kb = 0.114;
      break;
    case 'bt709':
      kr = 0.2126;
      kb = 0.0722;
      break;
    case 'bt2020-ncl':
      kr = 0.2627;
      kb = 0.0593;
      break;
    default:
      return null;
  }
  const metric = 'rgb-' + matrix + (full ? '-full' : '-limited') + suffix;
  return { kr, kb, full, metric };
}

function channel(value) {
  return Math.min(255, Math.max(0, Math.round(value * 255)));
}

export function compare(frame, reference, fixture, index) {
  const { width, height, format, data, planes } = frame;
  const { depth, chroma, frames } = fixture;
  if (width !== fixture.width || height !== fixture.height || chroma !== 420 ||
      ![8, 10].includes(depth) || !Number.isInteger(index) || index < 0 || index >= frames.length) {
    throw new Error('Unexpected frame size, native format or frame index');
  }
  const bytes = depth === 8 ? 1 : 2;
  const cw = Math.ceil(width / 2), ch = Math.ceil(height / 2);
  const luma = width * height, chromaSize = cw * ch;
  const count = luma + 2 * chromaSize;
  if (reference.length !== count * bytes * frames.length) throw new Error('Invalid YUV size');
  const start = index * count * bytes;
  const sample = bytes === 1 ? i => reference[start + i] :
    i => reference[start + 2 * i] | (reference[start + 2 * i + 1] << 8);
  function layout(i, rowBytes, rows) {
    const { offset, stride } = planes[i];
    if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(stride) ||
        offset < 0 || stride < rowBytes || offset + (rows - 1) * stride + rowBytes > data.length) {
      throw new Error('Invalid browser plane layout');
    }
    return planes[i];
  }
  let absolute = 0, max = 0;
  function diff(a, b) {
    const error = Math.abs(a - b);
    absolute += error;
    max = Math.max(max, error);
  }
  if (['I420', 'I420P10', 'NV12'].includes(format)) {
    if ((format === 'I420P10') !== (depth === 10)) return excluded('depth');
    let n = 0;
    for (let c = 0; c < 3; ++c) {
      const interleaved = format === 'NV12' && c > 0;
      const cols = c ? cw : width, rows = c ? ch : height;
      const step = interleaved ? 2 : bytes;
      const { offset, stride } = layout(interleaved ? 1 : c, cols * step, rows);
      for (let y = 0; y < rows; ++y) {
        let p = offset + y * stride + (interleaved ? c - 1 : 0);
        for (let x = 0; x < cols; ++x, p += step) {
          diff(bytes === 1 ? data[p] : data[p] | (data[p + 1] << 8), sample(n++));
        }
      }
    }
    return { samples: n, absolute, max, metric: 'native' };
  }
  if (!['RGBA', 'RGBX', 'BGRA', 'BGRX'].includes(format)) return excluded('format');
  const { offset, stride } = layout(0, width * 4, height);
  const actual = frame.colorSpace ?? {}, source = fixture.sourceColorSpace ?? {};
  const hdr = ['pq', 'hlg', 'smpte2084', 'arib-std-b67'];
  if (hdr.includes(actual.transfer) || hdr.includes(source.transfer)) return excluded('hdr-rgb');
  const model = colorModel(actual, source);
  if (!model) return excluded('matrix');
  // SDR diagnostic only. Nearest chroma, encoded-domain RGB, no gamut or
  // transfer conversion. Browser chroma filters and rounding may differ.
  const { kr, kb, full, metric } = model;
  const scale = 1 << (depth - 8);
  const y0 = full ? 0 : 16 * scale, center = 128 * scale;
  const yRange = full ? (1 << depth) - 1 : 219 * scale;
  const cRange = full ? (1 << depth) - 1 : 224 * scale;
  const r = format[0] === 'R' ? 0 : 2;
  for (let y = 0; y < height; ++y) {
    let p = offset + y * stride;
    for (let x = 0; x < width; ++x, p += 4) {
      const i = luma + (y >> 1) * cw + (x >> 1);
      const yv = (sample(y * width + x) - y0) / yRange;
      const rb = (sample(i + chromaSize) - center) * 2 * (1 - kr) / cRange;
      const bb = (sample(i) - center) * 2 * (1 - kb) / cRange;
      diff(data[p + r], channel(yv + rb));
      diff(data[p + 1], channel(yv - (kr * rb + kb * bb) / (1 - kr - kb)));
      diff(data[p + 2 - r], channel(yv + bb));
    }
  }
  return { samples: luma * 3, absolute, max, metric };
}
