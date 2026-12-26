# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run libheif 1.23.7's original HEVC EM_JS body on a prepared still.

This compares the browser portion only. The caller supplies the codec string,
hvcC and length-prefixed access unit, and receives the bytes before the C++
plugin copies planes or normalizes limited-range YUV.
"""
from hashlib import sha256
from pathlib import Path


SOURCE_SHA256 = '5e9dbcd27bb8f9c3684c8cc575af5c6fe4dc0ed3828762624a126a82e21b32d8'


def oracle_js(path: Path) -> str:
    """Build an ES module from the pinned source file or its release tree."""
    if path.is_dir():
        path = path / 'libheif/plugins/decoder_webcodecs.cc'
    source = path.read_bytes()
    if sha256(source).hexdigest() != SOURCE_SHA256:
        raise ValueError(f'expected unmodified libheif 1.23.7 decoder_webcodecs.cc at {path}')
    text = source.decode('utf-8')
    start = text.index('EM_JS(emscripten::EM_VAL, decode_with_browser_hevc,')
    start = text.index('), {', start) + len('), {')
    end = text.index('\n});', start)
    return _MODULE.replace('/* EM_JS */', text[start:end])


_MODULE = """
function bytes(value) {
  return ArrayBuffer.isView(value)
    ? new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
    : new Uint8Array(value);
}

export async function upstream(config, data) {
  const description = bytes(config.description);
  const sample = bytes(data);
  if (!description.length || !sample.length) throw new Error("Expected hvcC and a still sample");
  const HEAPU8 = new Uint8Array(description.length + sample.length);
  HEAPU8.set(description);
  HEAPU8.set(sample, description.length);
  const UTF8ToString = () => config.codec;
  const Emval = {toHandle: value => value};
  const Asyncify = {handleSleep: start => new Promise(resolve => start(resolve))};

  // The plugin logs the exception but sends only its stack across the bridge.
  // Preserve the actual DOMException even on browsers with empty stacks.
  let cause, decoder, frame, timer, rejectDecode;
  const console = {error: error => { cause = error; }};
  const failure = new Promise((_, reject) => {
    rejectDecode = reject;
    timer = setTimeout(() => reject(new DOMException("libheif HEVC still", "TimeoutError")), 10000);
  });

  // Observe the otherwise discarded flush promise without changing the
  // plugin's decoder configuration or its choice of copyTo / canvas.
  let drain;
  const VideoDecoder = globalThis.VideoDecoder && function(init) {
    decoder = new globalThis.VideoDecoder({
      error: init.error,
      output(decoded) {
        if (frame) {
          decoded.close();
          rejectDecode(new Error("Expected one HEVC still frame"));
          return;
        }
        frame = decoded;
        try { init.output(decoded); } catch (error) { rejectDecode(error); }
      },
    });
    return {
      configure: options => decoder.configure(options),
      decode: chunk => decoder.decode(chunk),
      flush() {
        drain = decoder.flush().then(() => {
          if (!frame) throw new Error("libheif HEVC flush produced no frame");
        });
        return drain;
      },
    };
  };

  function decode(codec_ptr, hvcc_record_ptr, hvcc_record_size, data_ptr, data_size) {
    /* EM_JS */
  }

  try {
    const copy = decode(0, 0, description.length, description.length, sample.length).then(result => {
      if ("error" in result) throw cause || new Error(result.error || "libheif HEVC error");
      return result;
    });
    const [result] = await Promise.race([Promise.all([copy, drain]), failure]);
    const {format, width, height, buffer} = result;
    return {format, width, height, data: bytes(buffer)};
  } finally {
    clearTimeout(timer);
    if (decoder && decoder.state !== "closed") decoder.close();
    frame?.close();
  }
}
"""
