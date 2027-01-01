// SPDX-License-Identifier: LGPL-3.0-or-later
//! Per-encoder state shared by the convenience, typed and generic setters.
use super::*;
use heif_core::parameters as parse;
use parameters::{BOOLEAN, INTEGER, STRING};

// Container-only C extension. Keep the original codec parameter lists and
// ABI unchanged and never forward this switch to a third-party plugin.
const CAPTURE: &str = "libheif-rs:preserve-capture";

impl Encoder {
    fn capture_option(&self, name: &str) -> bool {
        name == CAPTURE && matches!(self.format, HEVC | AV1 | 8)
    }

    fn kind(&self, name: &str) -> Result<i32, Error> {
        if self.capture_option(name) {
            return Ok(BOOLEAN);
        }
        Ok(self.parameter(name).ok_or(UNKNOWN)?.kind)
    }

    fn set_integer(&mut self, name: &str, value: i32) -> Result<(), Error> {
        if self.capture_option(name) {
            return Err(UNKNOWN);
        }
        if let Some(s) = &self.session {
            self.check_integer(name, value)?;
            return s.set_number(name, value, false);
        }
        let (min, max) = self.table().find(name).ok_or(UNKNOWN)?.range()?;
        if !(min..=max).contains(&value) {
            return Err(INVALID);
        }
        let n = value as u32;
        match name {
            "quality" => {
                self.quality = n as u8;
                self.quality_after_crf = true;
            }
            "tu-intra-depth" => self.tu_intra_depth = n,
            "complexity" => {
                self.complexity = n;
                self.complexity_set = true;
                self.complexity_after_rd = true;
            }
            "threads" => self.threads = n,
            "speed" => self.speed = n,
            "min-q" => self.min_q = n,
            "max-q" => self.max_q = n,
            "alpha-quality" => self.alpha_quality = Some(n as u8),
            "alpha-min-q" => self.alpha_min_q = Some(n),
            "alpha-max-q" => self.alpha_max_q = Some(n),
            _ => return Err(UNKNOWN),
        }
        Ok(())
    }

    fn set_boolean(&mut self, name: &str, n: i32) -> Result<(), Error> {
        if self.capture_option(name) {
            self.preserve_capture = n != 0;
            return Ok(());
        }
        if let Some(s) = &self.session {
            return s.set_number(name, n, true);
        }
        // The x265 plugin uses its integer callback as the boolean setter.
        if self.format == HEVC && name != "lossless" {
            return self.set_integer(name, n);
        }
        if self.kind(name)? != BOOLEAN {
            return Err(UNKNOWN);
        }
        let enabled = n != 0;
        match name {
            "lossless" => self.lossless = enabled,
            "lossless-alpha" => self.lossless_alpha = enabled,
            "realtime" => self.realtime = enabled,
            "auto-tiles" => self.auto_tiles = enabled,
            "enable-intrabc" => self.enable_intrabc = enabled,
            _ => return Err(UNKNOWN),
        }
        // As in the AOM plugin, enabling lossless fixes the quantizers.
        // Disabling it later does not restore their previous values.
        if self.format == AV1 && enabled && matches!(name, "lossless" | "lossless-alpha") {
            if name == "lossless" {
                self.min_q = 0;
                self.max_q = 0;
            }
            self.alpha_min_q = Some(0);
            self.alpha_max_q = Some(0);
        }
        Ok(())
    }

    fn set_string(&mut self, name: &str, value: &str) -> Result<(), Error> {
        if self.capture_option(name) {
            return Err(UNKNOWN);
        }
        if let Some(s) = &self.session {
            return s.set_string(name, value);
        }
        if !matches!(self.format, HEVC | AV1) {
            return Err(UNKNOWN);
        }
        let prefix = if self.format == AV1 { "aom:" } else { "x265:" };
        if let Some(key) = name.strip_prefix(prefix) {
            // The native bridge validates backend options at encode time.
            let entry = (key.to_owned(), value.to_owned());
            self.custom.retain(|(k, _)| k != key);
            self.custom.push(entry);
            match key {
                "crf" => self.quality_after_crf = false,
                "rd" => self.complexity_after_rd = false,
                _ => {}
            }
            return Ok(());
        }
        let choice = self.table().find(name).ok_or(UNKNOWN)?.choice(value)?;
        match name {
            "chroma" => self.chroma = choice,
            "preset" => self.preset = choice,
            "tune" => {
                // SAFETY: this reports a compile-time libaom feature, no arguments.
                if choice == "iq" && unsafe { heif_rs_aom_has_iq() } == 0 {
                    return Err(INVALID);
                }
                self.tune = choice;
            }
            _ => return Err(UNKNOWN),
        }
        Ok(())
    }

    fn get_number(&self, name: &str, kind: i32) -> Result<i32, Error> {
        if self.capture_option(name) {
            return (kind == BOOLEAN)
                .then_some(i32::from(self.preserve_capture))
                .ok_or(UNKNOWN);
        }
        if let Some(s) = &self.session {
            return s.get_number(name, kind == BOOLEAN);
        }
        let actual = self.kind(name)?;
        // Both plugins can read lossless via the integer callback.
        // x265 also aliases the boolean callback to the integer one.
        if actual != kind && name != "lossless" && !(self.format == HEVC && kind == BOOLEAN) {
            return Err(UNKNOWN);
        }
        Ok(match name {
            "quality" => i32::from(self.quality),
            "tu-intra-depth" => self.tu_intra_depth as i32,
            "complexity" => self.complexity as i32,
            "threads" => self.threads as i32,
            "speed" => self.speed as i32,
            "min-q" => self.min_q as i32,
            "max-q" => self.max_q as i32,
            "alpha-quality" => i32::from(self.alpha_quality.unwrap_or(self.quality)),
            "alpha-min-q" => self.alpha_min_q.unwrap_or(self.min_q) as i32,
            "alpha-max-q" => self.alpha_max_q.unwrap_or(self.max_q) as i32,
            "lossless" => i32::from(self.lossless),
            "lossless-alpha" => i32::from(self.lossless_alpha),
            "realtime" => i32::from(self.realtime),
            "auto-tiles" => i32::from(self.auto_tiles),
            "enable-intrabc" => i32::from(self.enable_intrabc),
            _ => return Err(UNKNOWN),
        })
    }

    fn get_string(&self, name: &str) -> Result<&'static str, Error> {
        if !matches!(self.format, HEVC | AV1) {
            return Err(UNKNOWN);
        }
        match name {
            "chroma" => Ok(self.chroma),
            "preset" if self.format == HEVC => Ok(self.preset),
            "tune" => Ok(self.tune),
            _ => Err(UNKNOWN),
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_set_lossy_quality(e: Option<&mut Encoder>, quality: i32) -> Error {
    guarded(|| {
        let e = e.ok_or(NULL)?;
        if let Some(s) = &e.session {
            return s.set("quality", quality);
        }
        // The storage-only unci and mask plugins accept the dedicated
        // controls without advertising a named encoder parameter.
        if matches!(e.format, 8 | 9) {
            return Ok(());
        }
        e.set_integer("quality", quality)
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_set_lossless(e: Option<&mut Encoder>, enabled: i32) -> Error {
    guarded(|| {
        let e = e.ok_or(NULL)?;
        if let Some(s) = &e.session {
            return s.set("lossless", enabled);
        }
        // The storage-only unci and mask plugins accept the dedicated
        // controls without advertising a named encoder parameter.
        if matches!(e.format, 8 | 9) {
            return Ok(());
        }
        e.set_boolean("lossless", enabled)
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_encoder_set_logging_level(e: Option<&mut Encoder>, level: i32) -> Error {
    guarded(|| {
        let e = e.ok_or(NULL)?;
        if let Some(s) = &e.session {
            return s.set("logging", level);
        }
        if e.format == HEVC {
            if !(0..=4).contains(&level) {
                return Err(INVALID);
            }
            e.logging = level;
        }
        // AOM accepts and ignores the level.
        Ok(())
    })
}

macro_rules! numeric {
    ($setter:ident,$getter:ident,$method:ident,$kind:ident) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $setter(
            e: Option<&mut Encoder>,
            name: *const c_char,
            value: i32,
        ) -> Error {
            // SAFETY: caller supplies a terminated parameter name or null.
            guarded(|| e.ok_or(NULL)?.$method(unsafe { text(name) }?, value))
        }

        #[unsafe(no_mangle)]
        unsafe extern "C" fn $getter(
            e: Option<&Encoder>,
            name: *const c_char,
            out: *mut i32,
        ) -> Error {
            guarded(|| {
                if out.is_null() {
                    return Err(NULL);
                }
                // SAFETY: caller supplies a terminated parameter name or null.
                let value = e.ok_or(NULL)?.get_number(unsafe { text(name) }?, $kind)?;
                // SAFETY: the caller supplies one writable integer slot.
                unsafe { out.write(value) };
                Ok(())
            })
        }
    };
}
numeric!(
    heif_encoder_set_parameter_integer,
    heif_encoder_get_parameter_integer,
    set_integer,
    INTEGER
);
numeric!(
    heif_encoder_set_parameter_boolean,
    heif_encoder_get_parameter_boolean,
    set_boolean,
    BOOLEAN
);

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_set_parameter_string(
    e: Option<&mut Encoder>,
    name: *const c_char,
    value: *const c_char,
) -> Error {
    guarded(|| {
        // SAFETY: both inputs are terminated for this call or null.
        let (name, value) = unsafe { (text(name)?, text(value)?) };
        e.ok_or(NULL)?.set_string(name, value)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_set_parameter(
    e: Option<&mut Encoder>,
    name: *const c_char,
    value: *const c_char,
) -> Error {
    guarded(|| {
        let e = e.ok_or(NULL)?;
        // SAFETY: both inputs are terminated for this call or null.
        let (name, value) = unsafe { (text(name)?, text(value)?) };
        if e.capture_option(name) && !matches!(value, "true" | "1" | "false" | "0") {
            return Err(INVALID);
        }
        match e.kind(name) {
            Ok(INTEGER) => e.set_integer(name, parse::integer(value).ok_or(INVALID)?),
            Ok(BOOLEAN) => e.set_boolean(name, i32::from(parse::boolean(value))),
            _ => e.set_string(name, value),
        }
    })
}

// The typed string callback pads the entire buffer (strncpy). Generic
// numeric results use snprintf, leaving bytes after the terminator intact.
unsafe fn copy_value(value: &str, out: *mut c_char, size: i32, pad: bool) -> Result<(), Error> {
    let capacity = usize::try_from(size).map_err(|_| INVALID)?;
    if capacity == 0 {
        return Ok(());
    }
    if out.is_null() {
        return Err(NULL);
    }
    let n = value.len().min(capacity - 1);
    // SAFETY: caller provides capacity bytes. Source is either a static
    // choice or a local decimal string. At least one byte remains for NUL.
    unsafe {
        ptr::copy_nonoverlapping(value.as_ptr(), out.cast(), n);
        out.add(n)
            .write_bytes(0, if pad { capacity - n } else { 1 });
    }
    Ok(())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_get_parameter_string(
    e: Option<&Encoder>,
    name: *const c_char,
    out: *mut c_char,
    size: i32,
) -> Error {
    guarded(|| {
        // SAFETY: name is terminated or null and out has size writable bytes.
        unsafe {
            let e = e.ok_or(NULL)?;
            let name = text(name)?;
            if e.capture_option(name) {
                return Err(UNKNOWN);
            }
            if let Some(s) = &e.session {
                return s.get_string(name, out, size);
            }
            copy_value(e.get_string(name)?, out, size, true)
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_encoder_get_parameter(
    e: Option<&Encoder>,
    name: *const c_char,
    out: *mut c_char,
    size: i32,
) -> Error {
    guarded(|| {
        let e = e.ok_or(NULL)?;
        // SAFETY: caller supplies a terminated parameter name or null.
        let name = unsafe { text(name) }?;
        let kind = e.kind(name)?;
        // SAFETY: out has size writable bytes or is null.
        unsafe {
            if kind == STRING {
                if let Some(s) = &e.session {
                    return s.get_string(name, out, size);
                }
                copy_value(e.get_string(name)?, out, size, true)
            } else {
                copy_value(&e.get_number(name, kind)?.to_string(), out, size, false)
            }
        }
    })
}

#[test]
fn independent_alpha_overrides_and_lossless_reset() {
    let mut a = Encoder::new(AV1);
    let b = Encoder::new(AV1);
    let read = |e: &Encoder, name: &str| {
        e.get_number(name, INTEGER)
            .unwrap_or_else(|_| panic!("missing {name}"))
    };
    assert!(a.set_integer("quality", 81).is_ok());
    assert_eq!(read(&a, "alpha-quality"), 81);
    assert_eq!(read(&b, "alpha-quality"), 50);
    assert!(a.set_integer("alpha-quality", 93).is_ok());
    assert!(a.set_integer("quality", 51).is_ok());
    assert_eq!(read(&a, "alpha-quality"), 93);
    assert!(a.set_integer("max-q", 56).is_ok());
    assert_eq!(read(&a, "alpha-max-q"), 56);
    assert!(a.set_boolean("lossless-alpha", 1).is_ok());
    assert_eq!(read(&a, "alpha-max-q"), 0);
    assert_eq!(read(&a, "max-q"), 56);
    assert!(a.set_boolean("lossless", 1).is_ok());
    assert!(a.set_boolean("lossless", 0).is_ok());
    assert_eq!(read(&a, "max-q"), 0);
    assert_eq!(read(&b, "max-q"), 63);
}

#[test]
fn x265_repeated_keys_and_failed_writes_preserve_precedence() {
    let mut e = Encoder::new(HEVC);
    assert!(e.set_string("x265:crf", "23").is_ok());
    assert!(e.set_string("x265:rd", "2").is_ok());
    assert!(e.set_integer("quality", 101).is_err());
    assert!(e.set_integer("complexity", -1).is_err());
    assert!(!e.quality_after_crf && !e.complexity_after_rd);
    assert!(e.set_integer("quality", 42).is_ok());
    assert!(e.set_integer("complexity", 90).is_ok());
    assert!(e.quality_after_crf && e.complexity_after_rd);
    assert!(e.set_string("x265:crf", "18").is_ok());
    assert!(!e.quality_after_crf && e.complexity_after_rd);
    assert_eq!(
        e.custom,
        [("rd".into(), "2".into()), ("crf".into(), "18".into())]
    );
}

#[test]
fn storage_controls_do_not_create_codec_parameters() {
    for format in [8, 9] {
        let mut encoder = Encoder::new(format);
        assert!(matches!(encoder.kind("interleave"), Ok(STRING)));
        assert!(encoder.set_string("interleave", "planar").is_err());
        assert!(encoder.get_string("interleave").is_err());
        assert!(encoder.set_string("x265:crf", "20").is_err());
        assert!(encoder.get_string("chroma").is_err());
        assert!(encoder.custom.is_empty());
        for enabled in [1, 0, 1] {
            assert_eq!(
                heif_encoder_set_lossless(Some(&mut encoder), enabled).code,
                0
            );
            assert_eq!(
                heif_encoder_set_lossy_quality(Some(&mut encoder), 71).code,
                0
            );
            assert!(encoder.kind("lossless").is_err());
            assert!(encoder.kind("quality").is_err());
        }
    }
}
