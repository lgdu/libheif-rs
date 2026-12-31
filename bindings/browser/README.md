# Browser and Node WebAssembly

Load a single-threaded HEIC library using the libheif 1.23.7 Embind API. The
C ABI comes from `heif-capi`, with the released libde265-rs 0.1.2 decoder.
The build reuses the original `heif_emscripten.h` registrations and `post.js`.
Node-API clients linking a system library can use [the native bridge](../node).
[WebCodecs](../../crates/heif-webcodecs) is a separate asynchronous API.

## Build

On Debian 13 with Emscripten 3.1.69, Rust 1.85, CMake, Python 3, Node 20+
and curl, run these commands from the repository root.

```sh
rustup target add wasm32-unknown-emscripten
bash bindings/browser/build.sh fast
```

Serve `target/embind/fast/libheif.js` and `libheif.wasm` together. Use the
`full` target to keep HEVC deblocking and sample adaptive offset enabled,
matching desktop output. The default `fast` target follows the original JS
plugin, which turns off both filters and can produce different pixels.

```html
<script src="libheif.js"></script>
<canvas id="output"></canvas>
<script type="module">
const wasmBinary = await (await fetch("libheif.wasm")).arrayBuffer()
const heif = libheif({ wasmBinary })
const reader = new heif.HeifDecoder()
const bytes = new Uint8Array(await (await fetch("photo.heic")).arrayBuffer())
const images = reader.decode(bytes)
try {
  const image = images.find(item => item.is_primary())
  if (!image) throw new Error("Missing primary image")
  const canvas = document.getElementById("output")
  canvas.width = image.get_width()
  canvas.height = image.get_height()
  const ctx = canvas.getContext("2d")
  const output = ctx.createImageData(canvas.width, canvas.height)
  const pixels = await new Promise(resolve => image.display(output, resolve))
  if (!pixels) throw new Error("Decoding failed")
  ctx.putImageData(pixels, 0, 0)
} finally {
  for (const image of images) image.free()
  heif.heif_context_free(reader.decoder)
}
</script>
```

The module factory is synchronous after fetching the Wasm bytes. For large
photos, move decoding to a Worker. A handle can outlive its parent context.
Release a direct `heif_js_decode_image2` result with `heif_image_release(result.image)`.
Plane views are borrowed. Copy visible bytes by row before releasing the image
or calling other Wasm operations which may grow memory. Chroma views use the
channel's height. Clones and explicit releases share Embind's reference count.

The supported surface is the typed JavaScript API, its legacy aliases, version
helpers and selected raw queries. It follows the upstream default HEVC profile.
AV1 decoding reports `11/6003`. Encoding and the complete desktop C symbol set
are outside this browser profile.

## Verify

Install Playwright for Python, Chromium and Firefox, then run
`bash bindings/browser/build.sh --check`. This also builds libheif 1.23.7 with
libde265 1.1.3, runs its unchanged JavaScript test, and compares all three
builds through the [same client](client.js) in Node and both browsers.
The report is `target/embind/p24-browser.csv`. The native client in the Linux
workflow provides the desktop reference for `full`.

Set `BROWSER_CACHE` to an offline directory containing the release archives
named in [build.sh](build.sh). SHA-256 checks are mandatory. When distributing
the linked modules, include the applicable licenses and provide source and
relinking instructions, including changes to the upstream binding.
