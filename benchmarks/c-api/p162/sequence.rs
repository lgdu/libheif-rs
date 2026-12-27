// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

impl Context {
    fn track(&self) -> Track {
        // SAFETY: borrowed document. The returned track is released first.
        let t = unsafe {
            assert_eq!(heif_context_has_sequence(self.0), 1);
            heif_context_get_track(self.0, 0)
        };
        assert!(!t.is_null());
        Track(t)
    }
    pub(super) fn video(&self, w: u16, h: u16) -> Track {
        let mut t = null_mut();
        // SAFETY: caller keeps the context alive throughout the track operations.
        check(unsafe {
            heif_context_add_visual_sequence_track(
                self.0,
                w,
                h,
                heif_track_type_video,
                null(),
                null(),
                &mut t,
            )
        });
        assert!(!t.is_null());
        Track(t)
    }
}
impl Track {
    fn raw(&self) -> Result<Sample, heif_error> {
        let mut sample = null_mut();
        // SAFETY: writable local output slot.
        let e = unsafe { heif_track_get_next_raw_sequence_sample(self.0, &mut sample) };
        if e.code != 0 {
            assert!(sample.is_null());
            return Err(e);
        }
        assert!(!sample.is_null());
        Ok(Sample(sample))
    }
    fn next(&self, physical: bool) -> Result<Image, heif_error> {
        let mut image = null_mut();
        let options = Options::new();
        // SAFETY: uniquely owned options and output slot for this call.
        let e = unsafe {
            (*options.0).ignore_sequence_editlist = physical.into();
            heif_track_decode_next_image(
                self.0,
                &mut image,
                NATIVE.0,
                NATIVE.1,
                if physical { options.0 } else { null() },
            )
        };
        if e.code != 0 {
            assert!(image.is_null());
            return Err(e);
        }
        assert!(!image.is_null());
        Ok(Image(image))
    }
    fn append(&self, e: &Encoder, w: i32, h: i32, depth: i32, duration: u32) -> heif_error {
        let frame = Image::yuv(w, h, depth);
        // SAFETY: frame remains live through synchronous encoding.
        unsafe {
            heif_image_set_duration(frame.0, duration);
            heif_track_encode_sequence_image(self.0, frame.0, e.0, null())
        }
    }
}

fn invalid(line: i32) {
    let c = Context::from(&fixture("raw", &[line]));
    let t = c.track();
    for _ in 0..20 {
        assert_eq!(t.raw().unwrap_err().code, heif_error_Invalid_input);
    }
}
#[test]
fn sequence_raw_sample_errors_120_unterminated() {
    invalid(120)
}
#[test]
fn sequence_raw_sample_errors_131_nul() {
    invalid(131)
}
#[test]
fn sequence_raw_sample_errors_142_offset() {
    invalid(142)
}
#[test]
fn sequence_raw_sample_errors_157_tai_length() {
    invalid(157)
}
#[test]
fn sequence_raw_sample_errors_168_metadata() {
    let c = Context::from(&fixture("raw", &[168]));
    let t = c.track();
    let s = t.raw().unwrap();
    // SAFETY: returned data and timestamp remain valid while the sample is alive.
    unsafe {
        let mut n = 0;
        let p = heif_raw_sequence_sample_get_data(s.0, &mut n);
        assert!(!p.is_null());
        assert_eq!(n, 64);
        for (i, &b) in slice::from_raw_parts(p, n).iter().enumerate() {
            assert_eq!(b, 0xa0 + (i & 15) as u8)
        }
        assert_eq!(heif_raw_sequence_sample_get_duration(s.0), 10);
        let id = heif_raw_sequence_sample_get_gimi_sample_content_id(s.0);
        assert_eq!(string(id), "urn:x");
        heif_string_release(id);
        assert_eq!(heif_raw_sequence_sample_has_tai_timestamp(s.0), 1);
        let tai = heif_raw_sequence_sample_get_tai_timestamp(s.0);
        assert!(!tai.is_null());
        assert_eq!((*tai).tai_timestamp, 0x12345678);
    }
    drop(s);
    assert_eq!(t.raw().unwrap_err().code, heif_error_End_of_sequence);
}
#[test]
fn sequence_urim_missing_uri_106_output() {
    let c = Context::from(&fixture("uri", &[]));
    let t = c.track();
    let mut value = c"initial".as_ptr();
    // SAFETY: one valid output slot, then the optional null output.
    unsafe {
        assert_eq!(
            heif_track_get_urim_sample_entry_uri_of_first_cluster(t.0, &mut value).code,
            heif_error_Invalid_input
        );
        assert!(value.is_null());
        heif_string_release(value);
        assert_eq!(
            heif_track_get_urim_sample_entry_uri_of_first_cluster(t.0, null_mut()).code,
            heif_error_Invalid_input
        );
    }
}
fn timeline(line: i32, count: u32) {
    let c = Context::new();
    // SAFETY: set the limit before reading.
    unsafe {
        (*heif_context_get_security_limits(c.0)).max_sequence_frames = count;
    }
    check(c.read(&fixture("timing", &[line])));
    let t = c.track();
    if line == 53 {
        // SAFETY: borrowed live track.
        assert_eq!(
            unsafe { heif_track_get_number_of_repetitions(t.0) },
            heif_sequence_track_number_of_repetitions_infinite
        );
    }
    for _ in 0..count {
        t.raw().unwrap();
    }
    assert_eq!(t.raw().unwrap_err().code, heif_error_End_of_sequence);
}
#[test]
fn sequence_timing_overflow_53_indefinite() {
    timeline(53, 100)
}
#[test]
fn sequence_timing_overflow_116_large() {
    timeline(116, 50)
}
#[test]
fn sequence_timing_overflow_166_durations() {
    let c = Context::from(&fixture("timing", &[166]));
    let t = c.track();
    for expected in [10, 10, 20, 30, 30, 30] {
        let sample = t.raw().unwrap();
        // SAFETY: sample remains live.
        assert_eq!(
            unsafe { heif_raw_sequence_sample_get_duration(sample.0) },
            expected
        );
    }
    assert_eq!(t.raw().unwrap_err().code, heif_error_End_of_sequence);
}
#[test]
fn sequence_timing_overflow_212_budget() {
    let input = fixture("timing", &[212]);
    Context::from(&input);
    let c = Context::new();
    // SAFETY: exclusive use before opening.
    unsafe {
        (*heif_context_get_security_limits(c.0)).max_total_memory = 4 * 1024 * 1024;
    }
    let e = c.read(&input);
    assert_eq!(
        (e.code, e.subcode),
        (
            heif_error_Memory_allocation_error,
            heif_suberror_Security_limit_exceeded
        )
    );
}

fn delayed(samples: i32, latency: i32, divisor: i32, multiplier: i32) -> Context {
    let c = Context::new();
    // SAFETY: each Rust test runs in its own process with one mock instance.
    unsafe {
        mock_start(latency, divisor, multiplier);
        (*heif_context_get_security_limits(c.0)).max_sequence_frames = 100000;
    }
    check(c.read(&fixture("endless", &[samples])));
    c
}
fn pushed() -> i32 {
    // SAFETY: queried after synchronous calls in a single isolated process.
    unsafe { mock_count() }
}
fn exceeded(e: heif_error) {
    assert_eq!(
        (e.code, e.subcode),
        (
            heif_error_Invalid_input,
            heif_suberror_Security_limit_exceeded
        )
    );
}
#[test]
fn sequence_no_decoder_output_277_no_output() {
    let c = delayed(3, -1, 1, 1);
    let t = c.track();
    // SAFETY: track remains live.
    assert_eq!(
        unsafe { heif_track_get_number_of_repetitions(t.0) },
        heif_sequence_track_number_of_repetitions_infinite
    );
    for _ in 0..2 {
        exceeded(t.next(false).unwrap_err());
        assert_eq!(pushed(), 32);
    }
}
#[test]
fn sequence_no_decoder_output_371_latency() {
    let c = delayed(1, 24, 1, 1);
    let t = c.track();
    for _ in 0..200 {
        t.next(false).unwrap();
    }
}
#[test]
fn sequence_no_decoder_output_401_every_two() {
    let c = delayed(1, 0, 2, 1);
    let t = c.track();
    for _ in 0..300 {
        t.next(false).unwrap();
    }
    assert_eq!(pushed(), 600);
}
#[test]
fn sequence_no_decoder_output_427_two_per_push() {
    let c = delayed(1, 0, 1, 2);
    let t = c.track();
    for _ in 0..200 {
        t.next(false).unwrap();
    }
    assert_eq!(pushed(), 100);
}
#[test]
fn sequence_no_decoder_output_453_every_three() {
    let c = delayed(1, 0, 3, 1);
    let t = c.track();
    for i in 0..300 {
        if let Err(e) = t.next(false) {
            exceeded(e);
            let n = pushed();
            assert!(n <= 2 * i + 32);
            assert_eq!(t.next(false).unwrap_err().code, heif_error_Invalid_input);
            assert_eq!(pushed(), n);
            return;
        }
    }
    panic!("decoder work limit was not applied");
}
#[test]
fn sequence_no_decoder_output_493_physical() {
    let c = delayed(3, -1, 1, 1);
    let t = c.track();
    assert_eq!(
        t.next(true).unwrap_err().code,
        heif_error_Decoder_plugin_error
    );
    assert_eq!(pushed(), 3);
}

#[test]
fn sequence_mixed_bit_depth_189_unequal() {
    for (line, format) in [(191, heif_compression_AV1), (206, heif_compression_HEVC)] {
        for (a, b) in [(8, 10), (10, 8)] {
            let c = Context::new();
            let enc = c.encoder(format);
            let t = c.video(512, 512);
            check(t.append(&enc, 512, 512, a, 1));
            let e = t.append(&enc, 512, 512, b, 1);
            assert_ne!(e.code, 0);
            if e.code == heif_error_Encoder_plugin_error {
                assert_eq!(e.subcode, heif_suberror_Unsupported_bit_depth);
            }
            detail(line, format_args!("{a}-to-{b}"));
        }
    }
}
#[test]
fn sequence_mixed_frame_size_70_restore() {
    let selected = std::env::var("P162_ENCODER").ok();
    if selected.is_some() {
        plugins();
    }
    let mut count = 0;
    for (fmt, name) in [
        (heif_compression_AVC, c"x264"),
        (heif_compression_HEVC, c"x265"),
        (heif_compression_HEVC, c"kvazaar"),
        (heif_compression_VVC, c"uvg266"),
        (heif_compression_VVC, c"vvenc"),
        (heif_compression_AV1, c"aom"),
        (heif_compression_AV1, c"rav1e"),
        (heif_compression_AV1, c"svt"),
    ] {
        if selected
            .as_ref()
            .is_some_and(|id| id.as_bytes() != name.to_bytes())
        {
            continue;
        }
        let c = Context::new();
        let mut d = null();
        let mut p = null_mut();
        // SAFETY: request at most one descriptor and acquire a matching encoder.
        unsafe {
            if heif_get_encoder_descriptors(fmt, name.as_ptr(), &mut d, 1) == 0 {
                continue;
            }
            check(heif_context_get_encoder(c.0, d, &mut p));
        }
        eprintln!("encoder {name:?}");
        assert!(!p.is_null());
        let enc = Encoder(p);
        let t = c.video(128, 64);
        check(t.append(&enc, 128, 64, 8, 1000));
        for (w, h) in [(64, 64), (128, 128), (64, 128)] {
            let e = t.append(&enc, w, h, 8, 1000);
            assert_eq!(e.code, heif_error_Invalid_input);
            assert!(message(e).contains("size of the first frame"));
        }
        check(t.append(&enc, 128, 64, 8, 1000));
        // SAFETY: finalizing the active track with its original encoder.
        check(unsafe { heif_track_encode_end_of_sequence(t.0, enc.0) });
        if std::env::var_os("P162_CHECK_MUX").is_some() {
            // SAFETY: writing within the private test directory.
            check(unsafe { heif_context_write_to_file(c.0, c"out.heif".as_ptr()) });
        }
        count += 1;
    }
    assert_eq!(count, if selected.is_some() { 1 } else { 2 });
}
