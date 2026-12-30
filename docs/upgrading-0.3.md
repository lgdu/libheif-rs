# Moving from v0.2.0 to the 0.3.0 candidate

[Release history](https://github.com/lgdu/libheif-rs/releases) · [Validation and remaining differences (中文)](p22.zh-CN.md)

The workspace version is **0.3.0**. This is a candidate. The published SDK links still point to v0.2.0. For a trial build, pin the [tested source](https://github.com/lgdu/libheif-rs/tree/d3047e1f6210119b9c3b6f85a1fbd1c08e5534c0) across the workspace. Keep the existing system installation while testing the application privately.

## Rust clients

The [downstream compile test](p22/enums.csv) uses Rust 1.85.0 and all features. It found no changed variant patterns across 141 public enum paths from v0.2.0, counting re-exports. This checks exhaustive matching. It cannot establish compatibility of every Rust signature, trait bound or serialized layout.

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
| Reading interlaced AVC | `decode_with_field_order` reports order for complete frames. Expect a field order swap after cropping an odd number of rows at the top. Separate coded fields remain unsupported. |
| Encoding a separate opacity grid | Supply straight base RGB and `IsoAlphaGrid` with its own size and transforms. Set `IsoGridOptions::alpha_tile_size`. Keep matching grid sizes for readers that require them. |
| Comparing HDR and ICC output | Choose the rendering intent explicitly. Absolute white can differ from macOS ColorSync. See the [same-vector Little CMS controls](p22/p223-lcms.csv) and [ColorSync results](p22/p223-colorsync-macos.csv). |

## C and C++ applications

The compatibility target stays at libheif 1.23.7, with 465 functions and the public data object `heif_error_success`. Test the exact [architecture and library form](p22/sdks.csv) used by the app. Native dependencies vary by package.

- Keep a custom reader, its user data and any borrowed input alive through the last retained handle. After reloading a context, request a new handle for the new file. A retained Rust-backed handle continues to point to its original image, even if the item ID is reused.
- A failed media read can be retried on the handle. Release unwanted output frames before retrying under a memory limit. Rust accounts for live plugin v5 planes too. A rejected allocation keeps the pending frame available.
- To remove a shared reference from one parent only, use `RegionWriter::write_without_image_reference` from Rust. A full C context write after reading a file can still return `4/0`.
- VVdeC 3.3.0 and 3.4.0-dev use the scalar decoder on ARM64. This preserves the tested output of nine encoder settings (eight distinct payloads) across both versions. The setting only applies to this optional VVC backend.

## Browser and mobile consumers

For monochrome HEIC on a browser with a failing native decoder, give `decodeStill` both `softwareFallback` and `preferSoftwareMonochrome: true`. The default routing remains available. A directly selected software decode reports no native failure.

Follow the [mobile build and cancellation guide](../tools/release/mobile/README.md). Use one cancellation token per decode and ignore late results after a newer request. A codec call already in progress can finish before cancellation is observed. Older Android AARs do not expose the two-argument Java method. Keep the v0.2.0 AAR's filename when testing the compatibility adapter.
