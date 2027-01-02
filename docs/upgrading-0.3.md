# Moving from v0.2.0 to v0.3.0

[Release history](https://github.com/lgdu/libheif-rs/releases) · [Validation and remaining differences (中文)](p25.zh-CN.md)

Use [v0.3.0](https://github.com/lgdu/libheif-rs/releases/tag/v0.3.0) across the workspace. This release updates the [P25 candidate](https://github.com/lgdu/libheif-rs/tree/c6ac5f5449944a5230dc76594b4face38568dc34) to [sharpyuv-rs v0.1.0](https://github.com/lgdu/sharpyuv-rs/tree/c76d2898ac275b73dda87be421ed7607d877a7f1). The crate version stayed at 0.1.0, so check the Git revision when reusing a lockfile. The new code runs when you request SharpYUV downsampling for RGB to 4:2:0 conversion.

The [P22](https://github.com/lgdu/libheif-rs/tree/d3047e1f6210119b9c3b6f85a1fbd1c08e5534c0), [P23](https://github.com/lgdu/libheif-rs/tree/99eba5b91e3748f9fa1f19fd0a80ee5184701a42), [P24](https://github.com/lgdu/libheif-rs/tree/af08c1bc66abec3081b9e13d38e18ea8042cc210) and P25 builds all report 0.3.0. Compare the commit in the SDK inventory before using a cached package.

## Rust clients

The [downstream enum test](p25/enums.csv) uses Rust 1.85.0 and all features. Of 141 public enum paths in v0.2.0, one exhaustive match now reports `E0004`. Handle `heif_core::uncompressed::Interleave::MultiY` explicitly. In packed UYVY, two samples share the same Y plane. Pass component **kinds** to the constructor in their order on the wire.

```rust
use heif_core::uncompressed::{Layout, Sampling, kind};

fn uyvy() -> Result<Layout, heif_core::ItemError> {
    Layout::multi_y(8, Sampling::Yuv422, &[kind::CB, kind::Y, kind::CR, kind::Y])
}
```

The [struct checks](p25/records.csv) cover 329 public paths from v0.2.0, 339 from P22, 358 from P23 and 359 in both P24 and P25, counting re-exports. All 152 enum paths and 359 struct paths retained their P24 status. Four paths from v0.2.0 (three types) and three from P23 gained a required field. An exhaustive pattern can give `E0027` and a literal can give `E0063`. The test compiles the old clients against both versions and recompiles the updated clients. Opaque types have only their public paths checked. These checks leave other signatures, trait bounds and serialized layout outside their scope.

| Struct | Updating a literal | Reading a value |
| --- | --- | --- |
| `heif_core::TiledLayout` | For a two-dimensional layout, add `extra_dimensions: Vec::new()`. Preserve the extra dimensions when copying a parsed layout. | Use `tile_count()` for the total across all axes and `tiled_item_at` for an explicit slice. |
| `heif_core::jpeg2000::Codestream`, also exported as `heif_j2k::Codestream` | Set `quality_layers` to the main COD marker's layer count. Use `1` for a known single-layer stream. | Prefer `Codestream::parse` for direct unsigned components. The `layers` argument to `decode_resolution_layers` accepts `0` to request all layers. |
| `heif_core::uncompressed::Layout` | Add `multi_y_order: Vec::new()` for the existing layouts. Use `Layout::multi_y` for packed groups. | The stored order contains indices into `components`. Preserve it when rewriting a packed image. |
| `heif_core::HevcSps` (since P22) | Use `separate_colour_plane: false` for ordinary streams. | Keep the signalled bit for 4:4:4. Parsing a separate-plane SPS does not guarantee decoder support. |
| `heif_avif::TemporalFrame` (since P23) | Use `spatial_id: 0` for the base layer. | Keep both spatial and temporal IDs when filtering a scalable stream. |

Add `..` to patterns that only need selected fields. Recompile every workspace crate together. The Rust checks use the same compiler and features on both sides.

**If you tracked development builds through P21.4**, update exhaustive matches on both `heif_heic::IccIntent` and `heif_avif::IccIntent`. They now include the fourth ICC rendering intent. Map the value deliberately. For example, a client converting intents to ICC header values can use this function.

```rust
use heif_heic::IccIntent;

fn icc_number(intent: IccIntent) -> u32 {
    match intent {
        IccIntent::Perceptual => 0,
        IccIntent::RelativeColorimetric => 1,
        IccIntent::Saturation => 2,
        IccIntent::AbsoluteColorimetric => 3,
    }
}
```

Keep a wildcard arm for the new non-exhaustive `heif_avc::FieldOrder` and `heif_jpeg::ColorModel`. Handle unknown cases explicitly. An unrecognized layout should never silently produce an opaque image or a progressive frame.

| When changing a client | What to use |
| --- | --- |
| Finishing a finite fragmented stream | Signal `finish()`, then drain remaining packets. An initial movie can hold samples even if no following fragment arrived. |
| Replaying HEVC video with multiple sample descriptions | Use `export_for_player` with `VisualHandler::Video` when a downstream reader keeps an old size across fragments. Explicitly fill gaps if the player repeats the previous frame. |
| Reading indexed JPEG 2000 with opacity | Use `heif_j2k::decode_indexed_with_backend` and inspect `IndexedImage::premultiplied`. The fourth channel can have a different precision. |
| Reading HTJ2K with a nonzero chroma phase | Even dimensions can still place the first chroma sample between sampling boundaries. Use `heif_j2k::decode_resolution(file, 0, limits)` for full resolution and inspect `GridComponents::component` for each plane. Treat `UnverifiedReconstruction` from an explicitly selected FFmpeg backend as a failed lossless check. See the [per-plane results](p25/p25-phase.csv). |
| Reading interlaced AVC | `decode_with_field_order` reports order for complete frames. Expect a field order swap after cropping an odd number of rows at the top. `SequenceDecoder::last_field()` identifies separately timed top or bottom fields. These have half-height component planes. Check the returned field before presenting it. |
| Encoding a separate opacity grid | Supply straight base RGB and `IsoAlphaGrid` with its own size and transforms. Set `IsoGridOptions::alpha_tile_size`. Keep matching grid sizes for readers that require them. |
| Writing fragments for playback | `SequenceMovie::to_player_fragmented` and `write_player_fragmented` shift signed composition offsets into the nonnegative range and compensate the edit start on each track. Use `to_sync_fragmented` to preserve signed offsets or HEVC decode-only markers. Discard any partial output on write failure. Check [per-frame results](p25/p25-player.csv) before relying on a player's variable frame durations. |
| Matching the original RGB conversion | Use `ColorState::convert_libheif_fma` for the tested ARM64 reference with floating-point contraction, or `convert_libheif` for the separate-operation reference. For a single quantization step and independent bit depths, choose `rgb_to_ycbcr_exact`. Its subsampling modes are nearest and average. |
| Mapping region coordinates | Choose `region_pixel_center_transform` to map pixel centers in a scaled reference image. Choose `region_transform` for continuous coordinates at the reference origin. Use `libheif_region_transform` to reproduce 1.23.7 values including its behavior when swapping axes. |
| Reopening a fragmented movie | Use `visual_checkpoint` and `restore_visual` with the same immutable source. Keep the returned time origin when using `from_window_at`. For raw samples use `packet_checkpoint`. |
| Bounding the input queue | `FragmentWindow::with_storage_budget` counts buffered input and pending ranges together. Track decoder allocations and caller-owned output separately. |
| Playing HEVC description switches | For players that ignore `tfhd` changes, try `export_for_player_in_band` at independent IDRs. It emits `hev1`, which libheif 1.23.7 can reject. Retain the original export when targeting that reader. |
| Decoding four inks | `heif_jpeg::decode_cmyk` accepts a polarity policy. Choose `RequireAdobe` when the convention is unknown. Use `Coverage` only when the producer documents it. Check the profile and intent before calling `to_srgb`. |
| Comparing HDR and ICC output | Choose the rendering intent explicitly. Absolute white can differ from macOS ColorSync. See the [same-vector Little CMS controls](p23/p233-white-lcms.csv) and [ColorSync results](p23/p233-white-macos.csv). |

## C and C++ applications

The compatibility target stays at libheif 1.23.7, with 465 functions and the public data object `heif_error_success`. Test the exact [architecture and library form](p25/sdks.csv) used by the app. Native dependencies vary by package.

- Keep a custom reader, its user data and any borrowed input alive through the last retained handle. After reloading a context, request a new handle for the new file. A retained Rust-backed handle continues to point to its original image, even if the item ID is reused.
- The [historical client panel](p23/p235-history.csv) exercises headers from 1.15.2 through 1.23.7 on Linux, macOS and MinGW. Allocate options with the matching API and set the documented version when passing an older struct. The probes use the same calls for all ten header versions, with each version’s own option size and decoder plugin layout.
- A failed media read can be retried on the handle. Release unwanted output frames before retrying under a memory limit. Rust accounts for live plugin v5 planes too. A rejected allocation keeps the pending frame available.
- To remove a shared reference from one parent only, use `RegionWriter::write_without_image_reference` from Rust. The default C build preserves libheif 1.23.7's `4/0` for writing a loaded context. To save edits, build `heif-capi` with `--features imported-writeback` or set `-DWITH_IMPORTED_WRITEBACK=ON` in CMake. Check the result before replacing the original file. [The public write-back replay](p24/p24-public-write.csv) covers unchanged copies and compatible brand edits. The editor preserves local data references and properties attached to stereo groups. It rejects external references and ambiguous changes to entity IDs.
- For multidimensional image tiles, configure the library with `-DWITH_EXPERIMENTAL_IMAGE_API=ON`. Compile the client with `-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1` to expose the upstream tile creation declaration, then include [heif_rs_tiling.h](../crates/heif-capi/include/heif_rs_tiling.h). The ordinary XY calls select slice zero. Use the two `_at` extension functions to address a specific slice.
- To detach an Exif, XMP, MIME or URI block in a write-back build, include `<libheif/heif_rs_edit.h>` and use `heif_rs_context_remove_metadata`. Get a fresh owner handle after each edit. An earlier handle for the same loaded image can still append XMP. It cannot remove a [reused metadata ID](p25/reused-ids.csv). A reload invalidates both operations on older handles. Rust callers can reopen the result of `RegionWriter::write_without_metadata_block`. Other owners retain the original block. Unreferenced bytes can remain in `mdat`, so use a separate sanitization step when privacy matters.
- The experimental C intrinsic-matrix setter in 1.23.7 normalizes an explicit vertical focal length by the image width. The getter scales it by height. For a 128 × 96 image, an input of 192 becomes 144. Rust's native model keeps the two axes independent. See the [cross-reader cases](p25/p25-camera.csv).
- [Experimental symbols](p25/p25-headers.csv) depend on the build. Desktop static libraries also carry the three writable `heif_plugin.h` error objects. A C client using these objects must select the appropriate linkage.
- Release sessions before an explicit module update. The [unload tests](p23/p235-reload-rust-1.csv) include automatic discovery and explicit opens of the same path. A third-party plugin that owns internal scratch space must report it through the supported allocation callbacks for that space to count against the limit.
- VVdeC 3.3.0 and 3.4.0-dev use the scalar decoder on ARM64. This preserves the tested output of nine encoder settings (eight distinct payloads) across both versions. The setting only applies to this optional VVC backend.

## Browser and mobile consumers

The [Embind build](../bindings/browser/README.md) loads the familiar libheif JavaScript interface. Deploy its JS and Wasm together. Choose `fast` for the upstream browser filtering policy or `full` for the desktop HEVC filters. Both target HEIC. Use a separate AV1 decoder for AVIF.

For monochrome HEIC on a browser with a failing native decoder, give `decodeStill` both `softwareFallback` and `preferSoftwareMonochrome: true`. The default routing remains available. A directly selected software decode reports no native failure.

A positive WebCodecs configuration probe does not guarantee successful decoding or identify the hardware. The [still-image checks](p23/p232-surfaces.csv) distinguish a decoded browser surface from the software fallback. If exact RGBA values matter, use the tested software path.

Follow the [mobile build and cancellation guide](../tools/release/mobile/README.md). Use one cancellation token per decode and ignore late results after a newer request. A codec call already in progress can finish before cancellation is observed. Older Android AARs do not expose the two-argument Java method. Keep the v0.2.0 AAR's filename when testing the compatibility adapter.
