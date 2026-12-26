// SPDX-License-Identifier: LGPL-3.0-or-later
/// A decoder request. Auto preserves the crate's original default even when
/// additional libraries are linked. Explicit requests never fall back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DecoderBackend {
    #[default]
    Auto,
    Dav1d,
    Libde265,
    LibjpegTurbo,
    OpenJpeg,
    OpenH264,
    Vvdec,
    Libaom,
    Ffmpeg,
}

/// The resolved decoder. For FFmpeg, `implementation` identifies the actual
/// libavcodec implementation, which may itself wrap another library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderInfo {
    pub backend: DecoderBackend,
    pub implementation: &'static str,
    pub version: &'static str,
}
