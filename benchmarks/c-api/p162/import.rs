// SPDX-License-Identifier: LGPL-3.0-or-later
//! Independent import of the small, pinned test images only. Deliberately
//! rejects layouts outside the fixture set. Not a general-purpose decoder.
use super::*;
use std::collections::BTreeSet;

fn plane(img: &Image, chan: heif_channel, depth: usize, packed: &[u8]) {
    let (w, h) = img.size();
    let bytes_per_pixel = if chan == heif_channel_interleaved {
        // All pinned interleaved inputs are RGB or RGBA in 8/16-bit words.
        // SAFETY: img owns a live image.
        match unsafe { heif_image_get_chroma_format(img.0) } {
            heif_chroma_interleaved_RGB => 3,
            heif_chroma_interleaved_RGBA => 4,
            heif_chroma_interleaved_RRGGBBAA_LE => 8,
            _ => panic!("unexpected packed layout"),
        }
    } else {
        depth.div_ceil(8)
    };
    let bytes = w as usize * bytes_per_pixel;
    assert_eq!(bytes * h as usize, packed.len());
    let mut stride = 0;
    // SAFETY: the channel is newly allocated with the requested layout.
    // Its visible row must fit the supplied stride, and all rows are in bounds.
    unsafe {
        check(heif_image_add_plane(img.0, chan, w, h, depth as i32));
        let base = heif_image_get_plane2(img.0, chan, &mut stride);
        assert!(!base.is_null() && stride >= bytes);
        for (i, row) in packed.chunks_exact(bytes).enumerate() {
            std::ptr::copy_nonoverlapping(row.as_ptr(), base.add(i * stride), bytes);
        }
    }
}

#[link(name = "z")]
unsafe extern "C" {
    fn uncompress(
        dst: *mut u8,
        n: *mut std::ffi::c_ulong,
        src: *const u8,
        len: std::ffi::c_ulong,
    ) -> i32;
}

// 8x4, filter None, noninterlaced, with explicit alpha or a tRNS key.
pub(super) fn png(data: &[u8], depth: i32) -> Image {
    assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
    let mut chunks = std::collections::BTreeMap::new();
    let mut input = &data[8..];
    while !input.is_empty() {
        let n = u32::from_be_bytes(input[..4].try_into().unwrap()) as usize;
        assert!(chunks.insert(&input[4..8], &input[8..8 + n]).is_none());
        input = &input[12 + n..];
    }
    let header = chunks[b"IHDR".as_slice()];
    assert_eq!(&header[..8], &[0, 0, 0, 8, 0, 0, 0, 4]);
    assert_eq!(header[8] as i32, depth);
    assert_eq!(&header[10..], &[0, 0, 0]);
    let bytes = match depth {
        8 => 1,
        16 => 2,
        _ => panic!(),
    };
    let color = header[9];
    let components = match color {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        _ => panic!(),
    };
    let row = 1 + 8 * bytes * components;
    let mut raw = vec![0; row * 4];
    let mut size = raw.len() as std::ffi::c_ulong;
    let idat = chunks[b"IDAT".as_slice()];
    // SAFETY: input and output are distinct live allocations with the
    // exact lengths passed. zlib only expands the filtered scanlines.
    unsafe {
        assert_eq!(
            uncompress(raw.as_mut_ptr(), &mut size, idat.as_ptr(), idat.len() as _),
            0
        );
    }
    assert_eq!(size as usize, raw.len());
    let gray = matches!(color, 0 | 4);
    let img = Image::new(
        8,
        4,
        if gray {
            MONO
        } else {
            (
                heif_colorspace_RGB,
                if bytes == 1 {
                    heif_chroma_interleaved_RGBA
                } else {
                    heif_chroma_interleaved_RRGGBBAA_LE
                },
            )
        },
    );
    let mut main = Vec::new();
    let mut alpha = Vec::new();
    let word = |p: &[u8]| {
        if bytes == 1 {
            p[0] as u16
        } else {
            u16::from_be_bytes([p[0], p[1]])
        }
    };
    let key = chunks.get(b"tRNS".as_slice()).copied().unwrap_or_default();
    for scan in raw.chunks_exact(row) {
        assert_eq!(scan[0], 0);
        for px in scan[1..].chunks_exact(bytes * components) {
            if color == 3 {
                assert_eq!(bytes, 1);
                let i = usize::from(px[0]);
                main.extend(&chunks[b"PLTE".as_slice()][3 * i..3 * i + 3]);
                main.push(key.get(i).copied().unwrap_or(255));
                continue;
            }
            let a = if color == 4 {
                word(&px[bytes..])
            } else {
                assert_eq!(key.len(), 2 * components);
                let hit = px
                    .chunks_exact(bytes)
                    .zip(key.chunks_exact(2))
                    .all(|(p, k)| word(p) == u16::from_be_bytes([k[0], k[1]]));
                if hit {
                    0
                } else if bytes == 1 {
                    255
                } else {
                    65535
                }
            };
            if gray {
                if bytes == 1 {
                    main.push(px[0]);
                    alpha.push(a as u8);
                } else {
                    main.extend(word(px).to_ne_bytes());
                    alpha.extend(a.to_ne_bytes());
                }
            } else if bytes == 1 {
                main.extend(px);
                main.push(a as u8);
            } else {
                for component in px.chunks_exact(2) {
                    main.extend(word(component).to_le_bytes());
                }
                main.extend(a.to_le_bytes());
            }
        }
    }
    if gray {
        plane(&img, heif_channel_Y, depth as usize, &main);
        plane(&img, heif_channel_Alpha, depth as usize, &alpha);
    } else {
        plane(&img, heif_channel_interleaved, depth as usize, &main);
    }
    img
}

struct Directory<'a> {
    b: &'a [u8],
    little: bool,
}

impl<'a> Directory<'a> {
    fn new(b: &'a [u8]) -> Self {
        assert!(matches!(&b[..4], b"II*\0" | b"MM\0*"));
        Self {
            b,
            little: b[0] == b'I',
        }
    }
    fn short(&self, p: usize) -> u16 {
        let v = self.b[p..p + 2].try_into().unwrap();
        if self.little {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        }
    }
    fn long(&self, p: usize) -> usize {
        let v = self.b[p..p + 4].try_into().unwrap();
        (if self.little {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        }) as usize
    }
    fn tag(&self, id: u16) -> Option<usize> {
        // Iterative traversal, nested Exif pointers before the next directory.
        // The tests include repeated references and empty-directory cycles.
        let mut seen = BTreeSet::new();
        let mut todo = vec![self.long(4)];
        while let Some(head) = todo.pop() {
            if head == 0 || !seen.insert(head) {
                continue;
            }
            let n = usize::from(self.short(head));
            let mut children = Vec::new();
            for i in 0..n {
                let p = head + 2 + i * 12;
                let tag = self.short(p);
                if tag == id {
                    return Some(p);
                }
                if tag == 0x8769 {
                    children.push(self.long(p + 8));
                }
            }
            todo.push(self.long(head + 2 + n * 12));
            todo.extend(children.into_iter().rev());
        }
        None
    }
    fn values(&self, id: u16) -> Vec<usize> {
        let p = self.tag(id).unwrap();
        let n = self.long(p + 4);
        let width = match self.short(p + 2) {
            3 => 2,
            4 => 4,
            _ => panic!(),
        };
        let base = if width * n <= 4 {
            p + 8
        } else {
            self.long(p + 8)
        };
        (0..n)
            .map(|i| {
                if width == 2 {
                    usize::from(self.short(base + i * 2))
                } else {
                    self.long(base + i * 4)
                }
            })
            .collect()
    }
    fn orientation(&self) -> Option<usize> {
        let p = self.tag(0x112)?;
        (self.short(p + 2) == 3 && self.long(p + 4) == 1).then_some(p + 8)
    }
}

pub(super) fn orientation(data: &[u8]) -> i32 {
    let dir = Directory::new(data);
    dir.orientation().map_or(1, |p| i32::from(dir.short(p)))
}

pub(super) fn edit(data: &mut [u8], value: u16, resize: bool) {
    let dir = Directory::new(data);
    let le = dir.little;
    if let Some(p) = dir.orientation() {
        let out = if le {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        data[p..p + 2].copy_from_slice(&out);
    }
    if resize {
        for (id, v) in [(0x100, 100u32), (0x101, 200), (0xa002, 100), (0xa003, 200)] {
            if let Some(p) = Directory::new(data).tag(id) {
                let out = if le { v.to_le_bytes() } else { v.to_be_bytes() };
                let kind = if le {
                    [4, 0, 1, 0, 0, 0]
                } else {
                    [0, 4, 0, 0, 0, 1]
                };
                data[p + 2..p + 8].copy_from_slice(&kind);
                data[p + 8..p + 12].copy_from_slice(&out);
            }
        }
    }
}

// Uncompressed, one strip per plane. Mono, RGB and unassociated RGBA.
pub(super) fn tiff(data: &[u8]) -> Image {
    let dir = Directory::new(data);
    let one = |tag| {
        let v = dir.values(tag);
        assert_eq!(v.len(), 1);
        v[0]
    };
    let (w, h, c) = (one(256), one(257), one(277));
    assert!(matches!((w, h, c), (128, 64, 1) | (32, 10, 3 | 4)));
    assert_eq!(one(259), 1);
    assert_eq!(dir.values(258), vec![8; c]);
    assert_eq!(one(262), if c == 1 { 1 } else { 2 });
    if c == 4 {
        assert_eq!(one(338), 2);
    }
    assert!(one(278) >= h);
    let planar = match one(284) {
        1 => false,
        2 => true,
        _ => panic!(),
    };
    let strip_offsets = dir.values(273);
    let count = if planar { c } else { 1 };
    assert_eq!(strip_offsets.len(), count);
    assert_eq!(dir.values(279), vec![w * h * c / count; count]);
    let packed = if planar {
        (0..w * h * c)
            .map(|i| data[strip_offsets[i % c] + i / c])
            .collect()
    } else {
        data[strip_offsets[0]..strip_offsets[0] + w * h * c].to_vec()
    };
    let layout = match c {
        1 => MONO,
        3 => RGB,
        _ => (heif_colorspace_RGB, heif_chroma_interleaved_RGBA),
    };
    let img = Image::new(w as i32, h as i32, layout);
    plane(
        &img,
        if c == 1 {
            heif_channel_Y
        } else {
            heif_channel_interleaved
        },
        8,
        &packed,
    );
    img
}
