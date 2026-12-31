# HEIC and AVIF animation

[Guide](README.md) · [Project home](../../README.md)

[AVIF playback](#decode-an-avif-animation) · [HEIC playback](#decode-a-heic-animation) · [Playback and export](#playback-and-export) · [Encoding](#encode-a-heic-or-avif-animation)

## Decode an AVIF animation

To read an AVIF animation explicitly, use `heif_core::AvifTrack::parse(data)` for the
borrowed sample index or iterate `heif_avif::SequenceDecoder::new(data)?`.
Each frame owns its native-depth color image and optional monochrome `alpha`
and `depth` planes. Alpha retains its coded range. Call
`frame.expand_alpha_to_full_range()?` for libavif-style coverage.
The decoder plays one pass by default. Use
`SequenceDecoder::with_playback(data, threads, max_plays)?` to repeat the
edited timeline up to a positive limit. Edits can trim frames, change speed,
hold one picture, reorder segments or leave gaps. A partial final pass counts
toward the playback limit. The zero-based `frame.index` restarts each
pass. `frame.sample_index` identifies the physical sample. PTS accumulates
across passes in `decoder.timescale()` ticks per second. A seek into a
gap leaves the cursor in place and returns an error.

`SequenceDecoder::with_options` accepts `SequenceOptions`. Set `threads` and
`frame_delay` to 4 for frame-parallel color decoding, or `ignore_edit_list`
to true for a single physical pass after validating the edits. The default
frame delay is 1. Each segment drains before the next starts.
The default parser selects a unique non-fragmented AV1 picture or video track, matches auxiliary
tracks by reference and timing, and reports coexisting audio track IDs.
For random access, convert the decoder with `let mut cursor = decoder.into_cursor();`.
Both `cursor.seek_frame(number)?` and `cursor.seek_timestamp(pts)?` return the
requested frame and leave `next()` at its successor. Numbering starts at zero
across all configured passes. Timestamp intervals include the first presentation tick
and exclude the end. `cursor.last_seek_start()` reports the actual pass-local
start shared by color, alpha and depth after any fallback.
See [the eleven official inputs and remaining limits](../avif-sequence.zh-CN.md).

## Decode a HEIC animation

For HEIC animations, `heif_core::HeicTrack::parse(data)?` indexes the
compressed samples independently of the still cover. Use
`heif_heic::SequenceDecoder::new(data)?` for one pass or
`heif_heic::SequenceDecoder::with_playback(data, threads, max_plays)?`
for bounded playback. Each frame owns its native color and optional
monochrome alpha and depth planes. Divide `frame.pts` and `frame.duration`
by `decoder.timescale()` to convert presentation ticks to seconds.
The decoder keeps HEVC references across pictures and drains each edit.
Use `decoder.into_cursor()` with `seek_frame` or `seek_timestamp` as for AVIF.
HEIC checks the restart sample on every synchronized track and falls back
to an earlier sample when a sync flag is insufficient. An aligned `thmb`
track is indexed separately. The default decoder requires a unique non-fragmented
`hvc1` main picture or video track. `samples()` keeps decode order and exposes `dts`
and `decode_duration`. `composition_time` applies `ctts` before edits.
The iterator returns frames in display order, including reordered B pictures.
See [the 24-frame comparison](../heic-sequence.zh-CN.md),
[eight public seek tests](../heic-seek.zh-CN.md) and
[the reorder and drain checks](../heic-reorder.zh-CN.md) for open GOPs,
clipped edits, independent track order and differences from libheif.

## Playback and export

For both formats, `track.timescale` describes the original sample table.
`track.presentation_timescale()` also represents fractional cuts and rate
changes exactly. Use `pass_frame_count(pass)`, `pass_frame_timing(pass, index)`
and `pass_frame_at_pts(pass, ticks)` for pass-local queries, including a clipped
last pass. Read `track.sample_entry(frame.sample_index)` and
`track.sample_color(frame.sample_index)` for the current configuration.
A clean sync boundary can change bit depth and native dimensions.
Read `track.sample_dimensions(frame.sample_index)` for the active size.
For [AV1 and HEVC in one track](../sequence-dynamic.zh-CN.md), use
`heif_sequence::SequenceDecoder::with_track(&file, id, threads, max_plays)`.
It dispatches each run to dav1d or libde265 and supports `seek_frame` and
`seek_timestamp` directly. Use `SequenceEdit::reverse(duration, media_end, 65536)`
for 1× reverse playback from an exclusive media boundary. [Playback tests](../sequence-timeline.zh-CN.md)
compare original media and presentation results independently.

[External playback tests](../sequence-players.zh-CN.md) cover 12 public
animations and 28 two-track remuxes. FFplay 7.1.5 played only the first pass
of a repeated edit. GStreamer 1.26.2 `playbin` required a `vide` track in
this set. Storing two six-frame runs explicitly delivered 12 color frames
in both players. libheif 1.23.7 returned no Alpha on these `vide` tracks.
The default reader rejects one legacy AVIF with an untyped auxiliary track.

For [older AVIF animations](../sequence-legacy-alpha.zh-CN.md), opt in with
`heif_avif::SequenceDecoder::with_legacy_alpha(&file, Default::default())`.
The two `pict` tracks must share their initial samples with the primary
image and its explicitly typed Alpha item. A monochrome track alone cannot
establish transparency. All five masks in the Chromium fixture matched
libavif and Chromium. libheif returned only color.

For [player export](../sequence-export.zh-CN.md), call
`track.export_for_player(Default::default())` on an AVIF or HEIC track.
This copies compressed samples into a single `pict` pass. Set
`PlayerExportOptions.handler` to `VisualHandler::Video` for GStreamer
`playbin` and cap infinite playback with `max_plays: Some(2)`.
A cut requiring preroll or empty time fails unless `allow_edits` is set.
Players that ignore edits may show hidden frames. With `encode` enabled,
`SequenceEncoder::export_lossless_for_player` writes only the visible
frames of a gapless cut. It preserves native Alpha and can increase file size.

[Joint export](../sequence-joint.zh-CN.md) also preserves depth, fixed
calibration and local `mp4a` audio. Audio keeps its own clock and
plays once. HEVC B pictures retain decode order. Independent AV1 key frames
can move to display order without re-encoding. Use
`heif_sequence::SequenceDecoder::into_rgba8` for automatic straight Alpha.
For players that ignore auxiliary tracks, the [alpha_playback example](../../crates/heif-sequence/examples/alpha_playback.rs)
writes a visual-only PNG/MOV or APNG preview via FFmpeg, including variable frame rates.

[AV1 tile boundaries and HEVC non-output samples](../sequence-remux.zh-CN.md)
are handled during export, including resolution changes at independent
description boundaries. Some players still display HEVC reference pictures
marked as non-output. For gapless picture and Alpha tracks, the explicit
lossless export above retains each frame's native size and removes those
pictures. See the [player results](../sequence-remux.csv).

If a player keeps the old dimensions across a `tfhd` description switch,
try `HeicTrack::export_for_player_in_band` with `VisualHandler::Video`.
This writes a single `hev1` description and repeats VPS, SPS and PPS at each
independent IDR. Keep the NAL length width, profile, chroma and depth constant.
Auxiliary tracks retain their own descriptions. In the [playback checks](../p23/p232-switch.csv),
FFmpeg and GStreamer each matched all 48 `hev1` frames. Keep the original
export for readers such as libheif 1.23.7 that reject these `hev1` inputs.
For an empty interval, [check the first visible frame after a seek](../p23/p232-entry.csv).

[Audio edits](../sequence-audio.zh-CN.md) support encoder priming, gaps and
multiple `mp4a` descriptions. `SequenceMuxer::copy_audio_clip` trims the
existing presentation. Set `allow_edits` when re-exporting it. This preserves
all source packets, including audio outside the selected range.
`SequenceMovie::audio_windows` gives the audible sample intervals for a
decoder returning untrimmed PCM.

For [multiple tracks](../sequence-tracks.zh-CN.md), enumerate
`heif_core::SequenceMovie::parse(&file)?.tracks()` in file order.
Use `SequenceDecoder::with_track(&file, id, threads, max_plays)` with the
track ID. ID 0 selects the first enabled main `pict` or `vide` track.
`movie.samples(id)` returns physical packets, including binary `meta/urim`
samples. Use `track.targets(*b"cdsc")` and `movie.referring_tracks(id, *b"cdsc")`
to follow metadata references in either direction.

For sequence writing, see [Encode a HEIC or AVIF animation](#encode-a-heic-or-avif-animation).

## Encode a HEIC or AVIF animation

To combine several tracks of the same codec, call
`encoder.finish_into(&mut mux, VisualHandler::Video)` or use
`VisualHandler::Picture` for an image sequence. Each call returns a track ID.
`SequenceMuxer::add_uri_track` adds timed binary data with its own clock.
The [multi-track example](../sequence-tracks.zh-CN.md) links one metadata
track to two visual tracks before calling `mux.finish()`.

Use `encoder.set_edits(list)?` before the first frame to set a separate
movie clock. For example, a 1,000 Hz source played at 1.5× for 100 movie ticks
at 600 Hz consumes 250 source ticks. With `SequencePlays::Finite(3)`, the
following list plays two full passes and 29 movie ticks of the last pass.

```rust
use heif_core::{SequenceEdit, SequenceEditList};

let list = SequenceEditList::new(600, &[SequenceEdit {
    duration: 100,
    media_time: Some(0),
    rate: 98_304, // signed 16.16, 1.5 times normal speed
}], Some(29)).unwrap();
```

`rate: 0` holds one picture. `media_time: None` inserts a gap. Use
`SequenceWriter::finish_with_descriptions` for separately encoded segments.
Supply one-based configuration indices in physical sample order per track.
The pixel encoder still uses a fixed layout. For readers with limited edit
support, write continuous playback directly into the frame durations.

Enable the `encode` feature on `heif_avif` or `heif_heic`. Each track keeps
its own codec state. Submit `PlanarImage` frames in display order and call
`finish` to drain delayed frames and write the movie index.

```rust
use heif_avif::{EncodeError, PlanarImage, SequenceEncoder, SequenceEncodingOptions, SequencePlays};

fn animation(a: &PlanarImage, b: &PlanarImage) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = SequenceEncoder::new(SequenceEncodingOptions {
        timescale: 1_000,
        plays: SequencePlays::Finite(2),
        keyframe_interval: 12,
        ..Default::default()
    })?;
    encoder.push_frame(a, None, 40)?;
    encoder.push_frame(b, None, 80)?;
    encoder.finish()
}
```

For HEIC, change the import to `heif_heic`. With this clock the two frames
last 40 and 80 ms and the full animation plays twice. Pass `Some(&mask)`
on every frame for straight, monochrome alpha. Its bit depth may differ
from the picture's. Each encoder instance takes a fixed native layout.
To join closed GOPs, use `SequenceWriter::finish_with_descriptions` and
`SequenceConfig::with_dimensions`. The writer uses `msf1` for mixed codecs.
FFmpeg 7.1.5 skips samples of the second codec in these files.
Use `keyframe_interval: 1` for independent frames. Add a still before
the first frame via `set_cover`, `set_cover_with_alpha` or `set_encoded_cover`.
The last method accepts a same-codec `ImageCollection` or an individual
still, including a Grid, identity or overlay graph. The visible stills
retain their own IDs, primary selection, dimensions and depth metadata.
Read them through `ImageIndex::top_level_images()` and the item APIs.
See [144 album and depth comparisons](../sequence-depth.zh-CN.md).

For already premultiplied frames, call `set_premultiplied(true)` before
the first frame. Pass a matching monochrome mask on every frame. The
encoder preserves the supplied samples. `push_frame_with_depth` adds
an optional lossless monochrome plane of the same size, even without
alpha. Color, alpha and depth may each have a different bit depth.

```rust
use heif_avif::{AlphaImage, EncodeError, PlanarImage, EncodeMode, SequenceEncoder};

fn animation(
    poster: &AlphaImage,
    frames: &[(PlanarImage, PlanarImage, PlanarImage, u32)],
) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = SequenceEncoder::new(Default::default())?;
    encoder.set_cover_with_alpha(poster, EncodeMode::Lossless)?;
    encoder.set_premultiplied(true)?;
    for (color, alpha, depth, ticks) in frames {
        encoder.push_frame_with_depth(color, Some(alpha), Some(depth), *ticks)?;
    }
    encoder.finish()
}
```

Read `SequenceFrame.premultiplied` and `SequenceFrame.depth` on playback.
For fixed calibration, use `finish_into` followed by
`SequenceMuxer::add_depth_calibration(depth_id, &calibration)`. Read it
through `SequenceMovie::depth_calibration(depth_id)`. The URI metadata
payload is a [project extension](../sequence-depth.zh-CN.md#calibration-v1).
libheif 1.23.7 reads the raw bytes. It does not interpret this convention.

In [160 two-way tests](../sequence-auxiliary.zh-CN.md) both readers
returned the same cover pixels, frame samples and durations. libheif
1.23.7 exposes `prem` as a track reference but leaves the decoded frame
flag unset. Its public API can read depth tracks but cannot create them
directly. Eight upstream HEIC encodes changed some 10-bit alpha samples.

For HEIC with B pictures, keep calling `push_frame` in display order.
The encoder writes the actual decode order and signed `ctts` offsets.

```rust
use heif_heic::{EncodeError, EncodeMode, PlanarImage, SequenceEncoder, SequenceEncodingOptions};

fn heic_with_cover(
    cover: &PlanarImage,
    frames: &[(PlanarImage, u32)],
) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = SequenceEncoder::with_b_frames(SequenceEncodingOptions::default(), 2)?;
    encoder.set_cover(cover, EncodeMode::Lossless)?;
    for (image, millis) in frames {
        encoder.push_frame(image, None, *millis)?;
    }
    encoder.finish()
}
```

The default constructor keeps low-delay encoding. `with_b_frames` uses
closed GOPs and flat B pictures. To choose the GOP structure and composition
timing independently, use `with_gop`.

```rust
use heif_heic::{CttsVersion, EncodeError, HevcGopOptions, SequenceEncoder};

fn open_gop_encoder() -> Result<SequenceEncoder, EncodeError> {
    SequenceEncoder::with_gop(Default::default(), HevcGopOptions {
        b_frames: 3,
        open_gop: true,
        b_pyramid: true,
        ctts_version: CttsVersion::V0,
    })
}
```

Allow up to 16 consecutive B pictures and reserve two reference slots in
the keyframe interval. The x265 B pyramid needs at least two B slots.
Open GOPs start with an IDR and use CRA pictures at later boundaries.
Unsigned `ctts` v0 uses an edit to keep the first presentation at zero.

**For playback with libheif 1.23.7 and libde265 1.1.3**, keep
`b_pyramid: false` and use the default signed `ctts` v1 for loops.
In the [open GOP tests](../sequence-open-gop.zh-CN.md), Rust and FFmpeg
reproduced all 1,416 frames in 80 files. The upstream reader completed all
40 flat files and dropped 60 frames across the 40 B-pyramid files.
It also played the two v0 loop controls only once.

[Two-way libheif checks](../sequence-encode.zh-CN.md) cover 96 files,
including variable durations and loops. [Public re-encodes](../sequence-reencode.csv)
also reproduce 167 source frames losslessly. In a [separate test of B pictures
and covers](../sequence-composition.zh-CN.md), libheif read all 48 Rust files.
Six of the 48 files written by libheif 1.23.7 had duplicate composition
timestamps. Rust rejected those tracks and still read their primary images.

## Streaming and audio

Use `FragmentWindow::with_storage_budget` to cap compressed input and the
delivery queue together. The budget counts reserved capacity. Allow separate
space for track descriptions, bookmarks, temporary parsing, decoders and output.

- To resume visual decoding, save `visual_checkpoint(track_id)` on a complete
  group. Call `restore_visual` on the same window and immutable seekable source.
  If a read fails, retry with the original checkpoint. Pass the original
  presentation timestamp to `SequenceDecoder::from_window_at` and keep its
  returned group time origin. [The replay example](../../benchmarks/sequence/p232/ranges.rs)
  checks colour, alpha and depth against sequential output.
- To continue reading compressed packets, save `packet_checkpoint()` and
  call the checkpoint's `reopen` method. The next packet can depend on earlier
  samples for decoding. Use the visual checkpoint when that preroll matters.

[Bounded window decoding](../p141e.zh-CN.md) · [Independent playback and audio preroll](../p141-fragments.zh-CN.md) · [Capture metadata and image coordinates](../p141-capture.zh-CN.md)

[Fragmented sequences and audio](../p141.zh-CN.md) · [Read packets incrementally or cut at common visual sync points](../p141c.zh-CN.md). [Bound compressed input with `FragmentWindow` or encode separate Alpha tracks with external plugins](../p141d.zh-CN.md). Mux PCM or pre-encoded audio. Export a flat movie for libheif 1.23.7 readers.
