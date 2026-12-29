// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif::{
    DecodeError, Format, PlanarInfo, PlaneView, decode, decode_planar, decode_planar_into,
    decode_with_threads, with_decoded_planes,
};
use heif_core::{Nclx, PrimaryItem};
use std::borrow::Cow;

#[path = "../../native/item_planes_tests.rs"]
mod item_planes;

// Generated solely from run.py's 5x3 synthetic-v1 gradient, libheif
// v1.23.7, libaom 3.12.1 at quality 80. Expected pixels from the
// uninstrumented RGB8 reference worker with dav1d 1.5.1.
fn hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks_exact(2)
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect()
}

fn image() -> Vec<u8> {
    hex(concat!(
        "0000001c6674797061766966000000006d696631617669666d696166000000d6",
        "6d657461000000000000002168646c7200000000000000007069637400000000",
        "00000000000000000000000022696c6f63000000004440000100010000000000",
        "fa000100000000000000300000002369696e6600000000000100000015696e66",
        "65020000000001000061763031000000000e7069746d00000000000100000056",
        "69707270000000386970636f0000000c6176314381000c000000001469737065",
        "0000000000000005000000030000001070697869000000000308080800000016",
        "69706d610000000000000001000103810203000000386d64617412000a081808",
        "64c1010d0684322213400208208400ed9e997316f393b85bc33fb41b21298ca0",
        "cbec5a3a427f29c59540"
    ))
}

#[test]
fn decode_odd_size_and_release_input() {
    let input = image();
    let p = PrimaryItem::parse(&input).unwrap();
    assert!(matches!(p.data, Cow::Borrowed(_)));
    let first = decode(&input).unwrap();
    let planar = decode_planar(&input).unwrap();
    let threaded = decode_with_threads(&input, 2).unwrap();
    drop(input);
    assert_eq!((first.width, first.height), (5, 3));
    assert_eq!(
        first.source_color,
        Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true
        }
    );
    assert_eq!(first.rgb, threaded.rgb);
    assert_eq!(planar.format, Format::I420);
    assert_eq!(planar.source_color, first.source_color);
    assert_eq!(
        planar.bytes,
        hex("0417283b504f6273869b98abbdcfe477615036221174b2e3215f91")
    );
    assert_eq!(
        first.rgb,
        hex(
            "0010000623076e0f00812204db1a003e5b3f516e52b95a3ccc6d4fff654613f51526ff288ff516a1ff28fcfe1f"
        )
    );
}

fn field(data: &[u8], tag: &[u8; 4]) -> usize {
    data.windows(4).position(|s| s == tag).unwrap() + 4
}

#[test]
fn reject_invalid_dimensions_and_inconsistent_depth() {
    let mut data = image();
    let ispe = field(&data, b"ispe");
    data[ispe + 7] = 6;
    assert_eq!(
        decode(&data).unwrap_err(),
        DecodeError::Invalid("coded dimensions")
    );
    data[ispe + 4] = 0x40;
    assert_eq!(decode(&data).unwrap_err(), DecodeError::Limit);
    let mut data = image();
    let config = field(&data, b"av1C");
    data[config + 2] |= 0x40;
    assert!(matches!(decode(&data), Err(DecodeError::Unsupported(_))));
}

#[test]
fn reject_incomplete_input_and_recover_from_codec_errors() {
    let mut data = image();
    assert!(decode(&data[..data.len() - 1]).is_err());
    let start = field(&data, b"mdat");
    data[start..].fill(0);
    assert!(matches!(decode(&data), Err(DecodeError::Codec)));
    assert!(decode(&image()).is_ok());
}

// FFmpeg 7.1.5/libaom 3.12.1, RGB24 byte i = (i * 57) % 256, 5x3.
// -pix_fmt gray, gray10le, yuv420p10le, yuv422p, yuv422p10le, yuv444p
// or yuv444p10le -c:v libaom-av1 -cpu-used 6 -threads 1
// -still-picture 1. Reference RGB24 from libheif 1.23.7 + dav1d 1.5.1,
// visible raw YUV planes from FFmpeg without color conversion.
fn i400() -> Vec<u8> {
    hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413141",
        "000000f76d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "00011f000000260000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006869707270000000496970636f00",
        "000014697370650000000000000005000000030000000e706978690000000001",
        "080000000c6176314381001c0000000013636f6c726e636c7800020002000280",
        "0000001769706d610000000000000001000104010283040000002e6d6461740a",
        "05180864daa0321d1800000145c476fa3c6bc254b915ac6c051512444cc55474",
        "e9936f3c23"
    ))
}

fn i400p10() -> Vec<u8> {
    hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413141",
        "000000f76d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "00011f000000260000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006869707270000000496970636f00",
        "000014697370650000000000000005000000030000000e706978690000000001",
        "0a0000000c6176314381005c0000000013636f6c726e636c7800020002000280",
        "0000001769706d610000000000000001000104010283040000002e6d6461740a",
        "05180864dea0321d1800000145c476fa3c6bc254b915ac6c051512444cab6342",
        "33f6d7ff20"
    ))
}

fn i420p10() -> Vec<u8> {
    hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413142",
        "000000f96d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "0001210000002c0000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006a697072700000004b6970636f00",
        "0000146973706500000000000000050000000300000010706978690000000003",
        "0a0a0a0000000c6176314381004c0000000013636f6c726e636c780002000200",
        "02000000001769706d61000000000000000100010401028304000000346d6461",
        "740a05180864dc043223180000005175c04008772883018a4c87de68e0a1f6de",
        "20fffc2d8bc1ef2d34ea8e94ec"
    ))
}

fn i422() -> Vec<u8> {
    hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413142",
        "000000f96d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "000121000000310000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006a697072700000004b6970636f00",
        "0000146973706500000000000000050000000300000010706978690000000003",
        "0808080000000c617631438140080000000013636f6c726e636c780002000200",
        "02000000001769706d61000000000000000100010401028304000000396d6461",
        "740a05580864d8103228180000005175c04041fcc9ddd498180023b3b6fa0d3b",
        "7418b112ef46e2f60c5c0e27294b5283a308"
    ))
}

fn i422p10() -> Vec<u8> {
    hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413142",
        "000000f96d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "000121000000310000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006a697072700000004b6970636f00",
        "0000146973706500000000000000050000000300000010706978690000000003",
        "0a0a0a0000000c617631438140480000000013636f6c726e636c780002000200",
        "02000000001769706d61000000000000000100010401028304000000396d6461",
        "740a05580864dc083228180000005175c04041fcc9ddd498180023b3b6fa0d3b",
        "7418b112ef46e2f60c5c0e27294b5283a308"
    ))
}

fn i444() -> Vec<u8> {
    hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413141",
        "000000f96d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "000121000000410000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006a697072700000004b6970636f00",
        "0000146973706500000000000000050000000300000010706978690000000003",
        "0808080000000c617631438120000000000013636f6c726e636c780002000200",
        "02000000001769706d61000000000000000100010401028304000000496d6461",
        "740a05380864d8203238180000005175c04041ba0c90aa1d30a22edcc99e1a08",
        "40d5b0d22f6bcd9b3a28a69b62d3c3a3097dce285867e214a5a9e2f4f4770cae",
        "1842"
    ))
}

fn i444p10() -> Vec<u8> {
    hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413141",
        "000000f96d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "000121000000400000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006a697072700000004b6970636f00",
        "0000146973706500000000000000050000000300000010706978690000000003",
        "0a0a0a0000000c617631438120400000000013636f6c726e636c780002000200",
        "02000000001769706d61000000000000000100010401028304000000486d6461",
        "740a05380864dc203237180000005175804041b3eb04d0fc83cdee45ae6ac58b",
        "f7ecd6145446e8573b56b875c701ecd4b436161d452f9ab95c7af986b69b0d97",
        "40"
    ))
}

// Lossless 5x3 Professional profile AVIFs. For each plane p, sample
// (x,y) is given by samples_12bit below. YUV and mono use libheif
// 1.23.7 + libaom 3.12.1, speed 6, tune ssim, NCLX 1/13/6 full.
fn i400p12() -> Vec<u8> {
    hex(concat!(
        "0000001c6674797061766966000000006d696631617669666d696166000000e8",
        "6d657461000000000000002168646c7200000000000000007069637400000000",
        "00000000000000000000000022696c6f63000000004440000100010000000001",
        "0c0001000000000000004c0000002369696e6600000000000100000015696e66",
        "65020000000001000061763031000000000e7069746d00000000000100000068",
        "69707270000000496970636f0000000c6176314381407c0000000013636f6c72",
        "6e636c780001000d000680000000146973706500000000000000050000000300",
        "00000e7069786900000000010c0000001769706d610000000000000001000104",
        "81020304000000546d64617412000a08580864c780868350323e100046f3c7ff",
        "fffeb6d565d5515e6ef821018e7346b016d85761d116337279b53dd089bd9058",
        "ccd2eb2a1defd163371e24c6fcdabbd503508707eb370888"
    ))
}

fn i420p12() -> Vec<u8> {
    hex(concat!(
        "0000001c6674797061766966000000006d696631617669666d696166000000ea",
        "6d657461000000000000002168646c7200000000000000007069637400000000",
        "00000000000000000000000022696c6f63000000004440000100010000000001",
        "0e000100000000000000960000002369696e6600000000000100000015696e66",
        "65020000000001000061763031000000000e7069746d0000000000010000006a",
        "697072700000004b6970636f0000000c6176314381406c0000000013636f6c72",
        "6e636c780001000d000680000000146973706500000000000000050000000300",
        "0000107069786900000000030c0c0c0000001769706d61000000000000000100",
        "0104810203040000009e6d64617412000a09580864c680868370803286011000",
        "004741d9ffffffb9b5696fe6978e66876a4393f96bd658141f741634d99ecd1a",
        "0416726358d331b70a57dbf1634d97e77052c65f2ebc7c218769cd878b83d55c",
        "401fec2a7fff84670b99cc0218f091ef091bd4d194a197c99bd7a8a817848dea",
        "2b0b63068cd1707f2be0b16a6a9100231b9c3331acefd686d2f06a3d59d3ec19",
        "98d67510"
    ))
}

fn i422p12() -> Vec<u8> {
    hex(concat!(
        "0000001c6674797061766966000000006d696631617669666d696166000000ea",
        "6d657461000000000000002168646c7200000000000000007069637400000000",
        "00000000000000000000000022696c6f63000000004440000100010000000001",
        "0e000100000000000000940000002369696e6600000000000100000015696e66",
        "65020000000001000061763031000000000e7069746d0000000000010000006a",
        "697072700000004b6970636f0000000c6176314381406a0000000013636f6c72",
        "6e636c780001000d000680000000146973706500000000000000050000000300",
        "0000107069786900000000030c0c0c0000001769706d61000000000000000100",
        "0104810203040000009c6d64617412000a08580864c680868362328501100000",
        "47c692ffffffadb5597554579bbe0840639cd1ac05b615d874458cdc9e6d4f74",
        "226f64163334baca877bf458cdc78931bf36aef540d421c1facdc221e168e7bd",
        "2bfef83bffa2a93adfc2cfb6b3c657cf44ac69d2c6210778c01678cdde339ec5",
        "b0dac3c986ffca9fe9ae603eb8bf602a792b5e9ad2e3712e1c439c2f6555d6e7",
        "0d50"
    ))
}

fn i444p12() -> Vec<u8> {
    hex(concat!(
        "0000001c6674797061766966000000006d696631617669666d696166000000ea",
        "6d657461000000000000002168646c7200000000000000007069637400000000",
        "00000000000000000000000022696c6f63000000004440000100010000000001",
        "0e000100000000000000b90000002369696e6600000000000100000015696e66",
        "65020000000001000061763031000000000e7069746d0000000000010000006a",
        "697072700000004b6970636f0000000c617631438140620000000013636f6c72",
        "6e636c780001000d000680000000146973706500000000000000050000000300",
        "0000107069786900000000030c0c0c0000001769706d61000000000000000100",
        "010481020304000000c16d64617412000a08580864c68086834432aa01100000",
        "fb6704fffffe706cd4f3fbbdbaf629a60da565712342613db3227b835eb56668",
        "8d491083b4a4194c2bcfe20ed72c2ccb6601250fff5cbe1af09086ceac466581",
        "5b4ccba782a34b163f380f7e1ccba903e498967fffffffffd509545a61ca1fa2",
        "387c27810c17b386d65bc47386def28adfb62bca2acd6f359be2958af735bdd5",
        "81e889b0c7e2341df9845233f9d2366153747b5a094293e54ac75b5ba1547592",
        "5bdfb2a7596170"
    ))
}

// FFmpeg 7.1.5 with gbrp12le, libaom-av1 -crf 0 -still-picture 1
// -cpu-used 6 -color_range pc -colorspace rgb.
fn gbrp12() -> Vec<u8> {
    hex(concat!(
        "0000001c667479706176696600000000617669666d6966316d696166000000f9",
        "6d657461000000000000002f68646c7200000000000000007069637400000000",
        "00000000000000005069637475726548616e646c6572000000000e7069746d00",
        "00000000010000001e696c6f6300000000440000010001000000010000011d00",
        "0000b30000002869696e660000000000010000001a696e666502000000000100",
        "0061763031436f6c6f72000000006a697072700000004b6970636f0000001469",
        "737065000000000000000500000003000000107069786900000000030c0c0c00",
        "00000c617631438140600000000013636f6c726e636c78000200020000800000",
        "001769706d61000000000000000100010401028304000000bb6d6461740a0858",
        "0864de8086801032a6011000004952bffffffff631e3ee6965f2d7a6fe02f330",
        "127e7e5aa66286797b6fd2276d43be1079e5e6732c4eb3fe6797b6b58e3ea03a",
        "b360958434eb79b4f01277e6bf0303ffb54f03850d7dbbe6693adc0cdc0d39fa",
        "7a1b15d8cf9bac900d3aa6ed6f072e004835387673cd6a23023dffffffffff28",
        "30e8ad1da8e05fe8101e46bca029776613d3297791386d076904e1b0a27cec8b",
        "0bb397f289f8b37830ac3e2cce9b97be"
    ))
}

fn samples_12bit((cw, ch): (u16, u16)) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (p, w, h) in [(0, 5, 3), (1, cw, ch), (2, cw, ch)] {
        for y in 0..h {
            for x in 0..w {
                let sample = (4095 - p * 1109 + x * 797 + y * 1303 + x * y * 13) & 4095;
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
        }
    }
    bytes
}

#[test]
fn decode_12bit_professional_preserves_samples_and_matches_reference_rgb() {
    // RGB8 from libheif 1.23.7 + dav1d 1.5.1, with and without the
    // container full-range flag set. Neither case changes native samples.
    for (mut data, format, chroma, matrix, full, limited) in [
        (
            i400p12(),
            Format::I400p12,
            (0, 0),
            6,
            "ffffff313131636363959595c7c7c7515151848484b6b6b6e9e9e91b1b1ba2a2a2d6d6d60909093d3d3d707070",
            "ffffff313131636363959595c7c7c7515151848484b6b6b6e9e9e91b1b1ba2a2a2d6d6d60909093d3d3d707070",
        ),
        (
            i420p12(),
            Format::I420p12,
            (3, 2),
            6,
            "f0f3ff2225989a22ffcc54ffffaa194245b87578ebed75ffffa8ff960000ff9800ffcc08b30000e7000000b155",
            "ffffff16199ea017ffda51ffffb4103b3ec37679feff78ffffb3ff9c0000ff9f00ffdb00bb0000f7000000bb53",
        ),
        (
            i422p12(),
            Format::I422p12,
            (3, 3),
            6,
            "f0f3ff2225999a22ffcc54ffffa91ab44600e77900ff7642ffa975005c0111f86544ff99002927005c5b6f59e9",
            "ffffff16199ea017ffda51ffffb410bd4000f87b00ff793effb47900580005ff6541ffa1001c1a0058576f56fb",
        ),
        (
            i444p12(),
            Format::I444p12,
            (5, 3),
            6,
            "f0f3ff6800f1e0450000f94068f6cab44600ff431040f79cbaf4ff3400b511f8658cf5f40800828300ffff4400",
            "ffffff6600fff03f0000ff3a6affd9bd4000ff3e033cffa5c8ffff2900bd05ff6593ffff0000838500ffff3f00",
        ),
        (
            gbrp12(),
            Format::I444p12,
            (5, 3),
            0,
            "75ffbaa731ecd8631e0a95503cc781c6510cf9843e2cb6715ee9a3911bd618a25d4bd6907f09c4b23df7e5702b",
            "73ffc3ac27fbe56110009b4932d682d04c00ff873520c26f59fda9930de209ab5844e7937e00ceb934fff4701f",
        ),
    ] {
        let nclx = field(&data, b"nclx");
        for (full_range, rgb) in [(true, full), (false, limited)] {
            if !full_range {
                data[nclx + 6] = 0;
            }
            let planar = decode_planar(&data).unwrap();
            assert_eq!((planar.width, planar.height), (5, 3));
            assert_eq!(planar.source_color.matrix, matrix);
            assert_eq!(planar.source_color.full_range, full_range);
            assert_eq!(planar.format, format);
            assert_eq!(planar.bytes, samples_12bit(chroma));
            let image = decode(&data).unwrap();
            assert_eq!(image.source_color, planar.source_color);
            assert_eq!(
                image.rgb,
                hex(rgb),
                "{format:?} matrix {matrix} full {full_range}"
            );
            assert_eq!(decode_with_threads(&data, 2).unwrap().rgb, image.rgb);
        }
    }
}

#[test]
fn decode_extended_formats_at_odd_sizes() {
    for (data, format, yuv, rgb) in [
        (
            i400(),
            Format::I400,
            "2cbe882fbb7b2ebc833cc08f38c08b",
            "2c2c2cbebebe8888882f2f2fbbbbbb7b7b7b2e2e2ebcbcbc8383833c3c3cc0c0c08f8f8f383838c0c0c08b8b8b",
        ),
        (
            i400p10(),
            Format::I400p10,
            "b300f7022402c100ef02ed01bb00ec020802ee00fc023c02e500fc023102",
            "2c2c2cbdbdbd898989303030bbbbbb7b7b7b2e2e2ebbbbbb8282823b3b3bbfbfbf8f8f8f393939bfbfbf8c8c8c",
        ),
        (
            i420p10(),
            Format::I420p10,
            "f900d5020902ea00d0023102ed00e7020602fe00c0022c02e400a5023a02b901a202ce01a001ac014e02ba01ba01ba01ba01ba01ba01",
            "1a4b12a5d69d6984d7153083a3d3a675a66d16470eaac4ff6883d61b4a1e9fd28a73a75f14460597c988779abb",
        ),
        (
            i422(),
            Format::I422,
            "3eb68239b48c3bb9813fb18b39a98e75a76ea4696d6f6790686b70696b70696b70",
            "0f4e1f9cdaac6487d40e327fa6d49b6c96da0d377ba4e097629e561d4b1097d69a6ba96d0e4b0091ce807a9ab4",
        ),
        (
            i422p10(),
            Format::I422p10,
            concat!(
                "f900d5020902ea00d0023102ed00e7020602fe00c0022c02e400a5023a02",
                "d1019d02b8018e02a401b401be019e013c02a301ae01be01a401ae01be01",
                "a401ae01be01"
            ),
            "104d1e9cd8a96486d5103381a5d49b6c96d90d377aa5e097639e561d4c1196d4996ba96e0f4a0092cd81799bb2",
        ),
        (
            i444(),
            Format::I444,
            "3eb68239b48c3bb9813fb18b39a98eae369c9926a0a529a19f26a59c2e9c676c6b66686f626f6b5e7268646e65",
            "0e3893a2ef2c648bbe063b6399f7097692d2023c7daaf6156288c7004676a6eb066995db033c6996e20d689ecc",
        ),
        (
            i444p10(),
            Format::I444p10,
            concat!(
                "f900d5020902ea00d0023102ed00e7020602fe00c0022c02e400a5023a02",
                "b402ea008b026302c1009c02a502d00072028b02cc0066028902af008a02",
                "9401bf01a9018601af01b4019501ba01a5018701bf01b0018a01b001a101"
            ),
            "0a3a91a7e9346289cc0040639fef1e7291e0073886aaf22c608cbe07427ea1e61f6f96c3003a7593e4086d99d9",
        ),
    ] {
        let planar = decode_planar(&data).unwrap();
        let single = decode(&data).unwrap();
        let threaded = decode_with_threads(&data, 2).unwrap();
        drop(data);
        assert_eq!((planar.width, planar.height), (5, 3));
        assert_eq!(planar.format, format);
        assert_eq!(planar.bytes, hex(yuv));
        assert_eq!(
            planar.source_color,
            Nclx {
                primaries: 2,
                transfer: 2,
                matrix: 2,
                full_range: matches!(format, Format::I400 | Format::I400p10),
            }
        );
        assert_eq!(single.source_color, planar.source_color);
        assert_eq!(single.rgb, hex(rgb));
        assert_eq!(threaded.rgb, single.rgb);
    }
}

#[test]
fn decode_identity_matrix_10bit() {
    // Same 5x3 RGB source encoded as gbrp10le with -color_range pc
    // -color_primaries bt709 -color_trc iec61966-2-1 -colorspace rgb.
    let mut data = hex(concat!(
        "00000020667479706176696600000000617669666d6966316d6961664d413141",
        "000000f96d657461000000000000002f68646c72000000000000000070696374",
        "0000000000000000000000005069637475726548616e646c6572000000000e70",
        "69746d0000000000010000001e696c6f63000000004400000100010000000100",
        "000121000000520000002869696e660000000000010000001a696e6665020000",
        "000001000061763031436f6c6f72000000006a697072700000004b6970636f00",
        "0000146973706500000000000000050000000300000010706978690000000003",
        "0a0a0a0000000c617631438120400000000013636f6c726e636c780002000200",
        "00800000001769706d610000000000000001000104010283040000005a6d6461",
        "740a08380864de021a00403246180000005175c040803bc9f037d8fe2476fc1a",
        "069e57d0ac063e793ba13c19cc6695a40aeb713e9ec0a571d68e7437255967f6",
        "23e39e93bd62873e65cf634a48d4080c8550c0"
    ));
    let original = decode_planar(&data).unwrap();
    assert_eq!(original.format, Format::I444p10);
    assert_eq!(original.source_color.matrix, 0);
    assert!(original.source_color.full_range);
    // The raw planes remain G, B, R. Only RGB8 is reordered.
    assert_eq!(
        original.bytes,
        hex(concat!(
            "eb0088033b02fe0099032f02e300b8035a02f6008a032002f200a9035302",
            "cb016b000403e70178001003dc0170001103d2017c000503f00163003903",
            "0700a20256011900b4024a010200d40276011000a50239010d00c3026e01"
        ))
    );
    assert_eq!(
        decode(&data).unwrap().rgb,
        hex(
            "013a72a8e21a558ec1063f79ade61e528bc4003877b5ee1c5d96c4043d74a9e21f4e88c1033c7cb0ea185b94ce"
        )
    );

    // Override the container range, preserving the same coded picture.
    let nclx = field(&data, b"nclx");
    data[nclx + 6] = 0;
    let limited = decode_planar(&data).unwrap();
    assert!(!limited.source_color.full_range);
    assert_eq!(limited.bytes, original.bytes);
    assert_eq!(
        decode(&data).unwrap().rgb,
        hex(
            "003270aef50c4f94ca003778b3fa104c90cd002f75bcff0d589dce003572aff611478cca00347bb7ff0a569bd9"
        )
    );
}

#[test]
fn verify_pixel_depths_and_optional_pixi() {
    for (mut data, format) in [
        (i400p10(), Format::I400p10),
        (i420p10(), Format::I420p10),
        (i422p10(), Format::I422p10),
        (i444p10(), Format::I444p10),
        (i400p12(), Format::I400p12),
        (i420p12(), Format::I420p12),
        (i422p12(), Format::I422p12),
        (i444p12(), Format::I444p12),
    ] {
        let pixi = field(&data, b"pixi");
        data[pixi + 4 + format.plane_count()] = 8;
        assert_eq!(
            decode(&data).unwrap_err(),
            DecodeError::Unsupported("pixel depth")
        );
        data[pixi - 4..pixi].copy_from_slice(b"free");
        assert_eq!(decode_planar(&data).unwrap().format, format);
    }
}

#[test]
fn require_one_pixi_channel_for_monochrome_and_three_for_color() {
    for (mut data, profile, flags) in [
        (i400(), 2, 0x08),
        (i422(), 0, 0x1c),
        (i400p12(), 2, 0x68),
        (i422p12(), 2, 0x7c),
    ] {
        let config = field(&data, b"av1C");
        data[config + 1..config + 3].copy_from_slice(&[profile << 5, flags]);
        assert_eq!(
            decode_planar(&data).unwrap_err(),
            DecodeError::Unsupported("pixel depth")
        );
    }
}

#[test]
fn reject_unsupported_av1_configurations() {
    let mut data = i444();
    let config = field(&data, b"av1C");
    for (profile, flags) in [
        (0, 0),    // 4:4:4 in profile 0
        (1, 0x0c), // 4:2:0 in profile 1
        (0, 0x40), // 10-bit 4:4:4 in profile 0
        (1, 0x4c), // 10-bit 4:2:0 in profile 1
        (0, 0x08), // 4:2:2 in profile 0
        (1, 0x48), // 10-bit 4:2:2 in profile 1
        (1, 0x1c), // monochrome in profile 1
        (0, 0x10), // monochrome without the inferred subsampling flags
        (0, 0x7c), // 12-bit monochrome in profile 0
        (0, 0x6c), // 12-bit 4:2:0 in profile 0
        (1, 0x68), // 12-bit 4:2:2 in profile 1
        (1, 0x60), // 12-bit 4:4:4 in profile 1
        (2, 0x28), // twelve_bit without high_bitdepth
        (2, 0x70), // 12-bit monochrome without inferred subsampling
        (2, 0x64), // unsupported vertical-only subsampling
    ] {
        data[config + 1] = profile << 5;
        data[config + 2] = flags;
        assert_eq!(
            decode(&data).unwrap_err(),
            DecodeError::Unsupported("AV1 configuration")
        );
    }
}

#[test]
fn verify_coded_layout_depth_and_chroma_position() {
    // av1C and pixi agree with each other but differ from the coded frame
    // in either depth or sampling.
    for (mut data, profile, flags, depth) in [
        (i400(), 0, 0x5c, 10),
        (i400p10(), 0, 0x1c, 8),
        (i422(), 2, 0x48, 10),
        (i422p10(), 2, 0x08, 8),
        (i422p10(), 0, 0x4c, 10),
        (i420p10(), 2, 0x48, 10),
        (i420p10(), 0, 0x0c, 8),
        (i444(), 0, 0x0c, 8),
        (i444p10(), 0, 0x4c, 10),
        (i444p10(), 1, 0, 8),
        (i420p10(), 1, 0x40, 10),
        (i444(), 1, 0x40, 10),
        (i400p10(), 2, 0x7c, 12),
        (i420p10(), 2, 0x6c, 12),
        (i422p10(), 2, 0x68, 12),
        (i444p10(), 2, 0x60, 12),
        (i400p12(), 0, 0x5c, 10),
        (i420p12(), 0, 0x4c, 10),
        (i422p12(), 2, 0x48, 10),
        (i444p12(), 1, 0x40, 10),
        (i420p12(), 2, 0x68, 12),
        (i422p12(), 2, 0x60, 12),
        (i444p12(), 2, 0x6c, 12),
    ] {
        let config = field(&data, b"av1C");
        let pixi = field(&data, b"pixi");
        data[config + 1..config + 3].copy_from_slice(&[profile << 5, flags]);
        let channels = usize::from(data[pixi + 4]);
        data[pixi + 5..pixi + 5 + channels].fill(depth);
        let error = DecodeError::Invalid("av1C and coded format");
        assert_eq!(decode_planar(&data).unwrap_err(), error);
        assert_eq!(
            with_decoded_planes(&data, |_| panic!("invalid frame")),
            Err::<(), _>(error)
        );
        let mut output = [42; 128];
        assert_eq!(decode_planar_into(&data, &mut output), Err(error));
        assert_eq!(output, [42; 128]);
    }
    for mut data in [i420p10(), i420p12()] {
        let config = field(&data, b"av1C");
        data[config + 2] |= 1;
        assert_eq!(
            decode(&data).unwrap_err(),
            DecodeError::Invalid("av1C and coded format")
        );
        data[config + 2] |= 2;
        assert_eq!(
            decode(&data).unwrap_err(),
            DecodeError::Invalid("reserved chroma position")
        );
    }
}

#[test]
fn ignore_unused_chroma_positions_outside_420() {
    for mut data in [
        i400(),
        i400p10(),
        i400p12(),
        i422(),
        i422p10(),
        i422p12(),
        i444(),
        i444p10(),
        i444p12(),
    ] {
        let config = field(&data, b"av1C");
        let expected = decode_planar(&data).unwrap();
        let rgb = decode(&data).unwrap().rgb;
        let flags = data[config + 2] & !3;
        for position in 0..=3 {
            data[config + 2] = flags | position;
            let planar = decode_planar(&data).unwrap();
            assert_eq!(planar.format, expected.format);
            assert_eq!(planar.source_color, expected.source_color);
            assert_eq!(planar.bytes, expected.bytes);
            assert_eq!(decode(&data).unwrap().rgb, rgb);
        }
    }
}

#[test]
fn reject_inconsistent_coded_planes_despite_valid_444_metadata() {
    // The 4:4:4 metadata must never dictate how dav1d planes are read.
    for input in [i422p10(), i400p10()] {
        let packet = &input[field(&input, b"mdat")..];
        let mut data = i444p10();
        let extent_len = field(&data, b"iloc") + 18;
        let mdat = field(&data, b"mdat");
        let len = packet.len() as u32;
        data[extent_len..extent_len + 4].copy_from_slice(&len.to_be_bytes());
        data[mdat - 8..mdat - 4].copy_from_slice(&(len + 8).to_be_bytes());
        data.truncate(mdat);
        data.extend_from_slice(packet);
        assert_eq!(
            decode_planar(&data).unwrap_err(),
            DecodeError::Invalid("av1C and coded format")
        );
    }
}

fn all_layouts() -> impl Iterator<Item = Vec<u8>> {
    let twelve = [i400p12(), i420p12(), i422p12(), i444p12(), gbrp12()];
    [
        i400(),
        i400p10(),
        image(),
        i420p10(),
        i422(),
        i422p10(),
        i444(),
        i444p10(),
    ]
    .into_iter()
    .chain(twelve.into_iter().flat_map(|full| {
        let mut limited = full.clone();
        limited[field(&full, b"nclx") + 6] = 0;
        [full, limited]
    }))
}

#[test]
fn reusable_output_matches_owned_planes_and_preserves_unused_bytes() {
    let mut buffer = [0u8; 128];
    // The byte slice may begin on an odd address even for 16-bit words.
    let start = 1 + buffer.as_ptr().align_offset(2);
    for data in all_layouts() {
        let owned = decode_planar(&data).unwrap();
        let required = owned.bytes.len();
        let expected = PlanarInfo {
            width: owned.width,
            height: owned.height,
            format: owned.format,
            source_color: owned.source_color,
            byte_len: required,
        };
        assert_eq!(
            PlanarInfo::required_bytes(owned.width, owned.height, owned.format),
            Some(required)
        );
        let before = buffer;
        assert_eq!(
            decode_planar_into(&data, &mut buffer[..required - 1]),
            Err(DecodeError::OutputTooSmall { required })
        );
        assert_eq!(buffer, before);
        let info = decode_planar_into(&data, &mut buffer[start..]).unwrap();
        assert_eq!(info, expected);
        let end = start + info.byte_len;
        assert_eq!(&buffer[..start], &before[..start]);
        assert_eq!(&buffer[start..end], owned.bytes);
        assert_eq!(&buffer[end..], &before[end..]);
    }
}

#[cfg(feature = "bench")]
#[test]
fn reused_output_checks_threads_and_times_native_calls() {
    use heif_avif::bench;
    let data = i422p10();
    let mut buffer = [42; 66];
    let mut timing = bench::Timing::default();
    assert_eq!(
        bench::decode_planar_into(&data, &mut buffer, 0, Some(&mut timing)),
        Err(DecodeError::Invalid("thread count"))
    );
    assert_eq!(timing.calls, 0);
    assert_eq!(buffer, [42; 66]);
    let info = bench::decode_planar_into(&data, &mut buffer, 2, Some(&mut timing)).unwrap();
    assert!(timing.calls > 0);
    assert_eq!(info.byte_len, buffer.len());
    assert_eq!(buffer.as_slice(), decode_planar(&data).unwrap().bytes);
}

#[test]
fn borrowed_rows_match_packed_planes_for_all_layouts() {
    for data in all_layouts() {
        let packed = decode_planar(&data).unwrap();
        let mut visits = 0;
        let token = String::from("visited");
        let result = with_decoded_planes(&data, |view: PlaneView<'_>| {
            visits += 1;
            assert_eq!((view.width(), view.height()), (packed.width, packed.height));
            assert_eq!(view.format(), packed.format);
            assert_eq!(view.source_color(), packed.source_color);
            assert_eq!(view.byte_len(), packed.bytes.len());
            let count = view.format().plane_count();
            assert!(view.row(count, 0).is_none());
            assert!(view.row(usize::MAX, usize::MAX).is_none());
            let mut remaining = packed.bytes.as_slice();
            for p in 0..count {
                let (w, h) = view.dimensions(p).unwrap();
                assert!(view.row(p, h).is_none());
                for y in 0..h {
                    let row = view.row(p, y).unwrap();
                    let bytes = packed.format.bytes_per_sample();
                    assert_eq!(row.len(), w * bytes);
                    let (expected, rest) = remaining.split_at(row.len());
                    remaining = rest;
                    if bytes == 2 {
                        for (sample, le) in row.chunks_exact(2).zip(expected.chunks_exact(2)) {
                            assert_eq!(
                                u16::from_ne_bytes([sample[0], sample[1]]).to_le_bytes(),
                                le
                            );
                        }
                    } else {
                        assert_eq!(row, expected);
                    }
                }
            }
            assert!(remaining.is_empty());
            token
        })
        .unwrap();
        assert_eq!(visits, 1);
        assert_eq!(result, "visited");
    }
}

#[test]
fn errors_before_and_after_decoding_skip_the_visitor() {
    let mut wrong_size = i422p10();
    let ispe = field(&wrong_size, b"ispe");
    wrong_size[ispe + 7] += 1;
    let mut broken = i400();
    let mdat = field(&broken, b"mdat");
    broken[mdat..].fill(0);
    for (data, expected) in [
        (Vec::new(), DecodeError::Invalid("file type")),
        (broken, DecodeError::Codec),
        (wrong_size, DecodeError::Invalid("coded dimensions")),
    ] {
        let mut called = false;
        let result = with_decoded_planes(&data, |_| called = true);
        assert!(!called);
        assert_eq!(result.unwrap_err(), expected);
    }
}

#[test]
#[cfg(panic = "unwind")]
fn visitor_panic_preserves_payload_and_decoder_recovers() {
    let data = i422p10();
    let result =
        std::panic::catch_unwind(|| with_decoded_planes(&data, |_| std::panic::panic_any(42_u32)));
    assert_eq!(result.unwrap_err().downcast_ref::<u32>(), Some(&42));
    let first = with_decoded_planes(&data, |view| {
        let row = view.row(0, 0).unwrap();
        // A nested decode must not release or replace the outer picture.
        let _ = decode(&i400()).unwrap();
        row.to_vec()
    })
    .unwrap();
    assert_eq!(first, &decode_planar(&data).unwrap().bytes[..10]);
}

#[test]
#[cfg(all(feature = "bench", panic = "unwind"))]
fn visitor_panic_still_counts_native_cleanup() {
    use heif_avif::bench;
    let data = i400p10();
    let mut ok = bench::Timing::default();
    let len = bench::with_decoded_planes(&data, 1, Some(&mut ok), |v| v.byte_len()).unwrap();
    assert_eq!(len, 30);
    assert!(ok.calls > 0);
    let mut failed = bench::Timing::default();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        bench::with_decoded_planes(&data, 1, Some(&mut failed), |_| panic!("visitor failed"))
    }));
    assert!(result.is_err());
    assert_eq!(failed.calls, ok.calls);
}

#[test]
fn explicit_thread_budgets_preserve_native_and_wide_pixels() {
    use heif_avif::{
        WideFormat, decode_planar_into_with_threads, decode_planar_with_threads, decode_wide,
        decode_wide_with_threads, with_decoded_planes_with_threads,
    };
    let data = i420p12();
    let planar = decode_planar(&data).unwrap();
    let mut buf = vec![42; planar.bytes.len()];
    let format = WideFormat::RgbaBe;
    for threads in [0, 65] {
        let err = DecodeError::Invalid("thread count");
        assert_eq!(decode_planar_with_threads(&data, threads).unwrap_err(), err);
        assert_eq!(
            decode_planar_into_with_threads(&data, &mut buf, threads).unwrap_err(),
            err
        );
        assert_eq!(
            decode_wide_with_threads(&data, format, threads).unwrap_err(),
            err
        );
        assert_eq!(
            with_decoded_planes_with_threads(&data, threads, |_| panic!("invalid budget")),
            Err::<(), _>(err)
        );
        assert!(buf.iter().all(|&b| b == 42));
    }
    assert_eq!(
        decode_planar_with_threads(&data, 2).unwrap().bytes,
        planar.bytes
    );
    decode_planar_into_with_threads(&data, &mut buf, 2).unwrap();
    assert_eq!(buf, planar.bytes);
    let wide = decode_wide(&data, format).unwrap();
    assert_eq!(wide.bit_depth, 12);
    assert!(wide.bytes.chunks_exact(8).all(|p| p[6..] == [15, 255]));
    assert_eq!(
        decode_wide_with_threads(&data, format, 2).unwrap().bytes,
        wide.bytes
    );
    let mut dst = vec![0; wide.bytes.len()];
    let depth =
        with_decoded_planes_with_threads(&data, 2, |view| view.write_wide_rgb(format, &mut dst))
            .unwrap()
            .unwrap();
    assert_eq!(depth, 12);
    assert_eq!(dst, wide.bytes);
}

#[test]
fn explicit_selection_never_falls_back_to_primary() {
    use heif_avif::{decode_item, decode_item_planar};
    let data = i444p12();
    assert!(heif_avif::decode_rgba(&data).is_err());
    let id = PrimaryItem::parse(&data).unwrap().id;
    assert_eq!(
        decode_item(&data, id).unwrap().rgb,
        decode(&data).unwrap().rgb
    );
    assert_eq!(
        decode_item_planar(&data, id).unwrap().bytes,
        decode_planar(&data).unwrap().bytes
    );
    for missing in [0, id + 1] {
        assert!(decode_item(&data, missing).is_err());
        assert!(decode_item_planar(&data, missing).is_err());
    }
}

#[test]
fn avis_explicit_item_does_not_invent_a_primary() {
    use heif_avif::{decode_item, decode_item_planar, decode_item_planar_at_operating_point};
    use heif_core::ImageIndex;

    let mut input = image();
    let rgb = decode(&input).unwrap().rgb;
    let yuv = decode_planar(&input).unwrap().bytes;
    let pitm = field(&input, b"pitm");
    input[8..12].copy_from_slice(b"avis");
    assert!(PrimaryItem::avis_still(&input).unwrap().is_none());
    input[pitm - 4..pitm].copy_from_slice(b"free");
    let id = PrimaryItem::avis_still(&input).unwrap().unwrap().id;
    assert_eq!(id, 1);
    assert_eq!(decode_item(&input, id).unwrap().rgb, rgb);
    assert_eq!(decode_item_planar(&input, id).unwrap().bytes, yuv);
    assert_eq!(
        decode_item_planar_at_operating_point(&input, id, 0, 4)
            .unwrap()
            .bytes,
        yuv
    );
    assert!(ImageIndex::parse(&input).is_err());
    assert!(PrimaryItem::parse(&input).is_err());
    assert!(decode(&input).is_err());
    assert!(decode_planar(&input).is_err());
    for wrong in [0, 2, u32::MAX] {
        assert!(decode_item_planar(&input, wrong).is_err());
    }

    let infe = field(&input, b"infe");
    let ispe = field(&input, b"ispe");
    for (pos, bytes) in [
        (8, &b"avif"[..]), // A still file must have a primary.
        (pitm - 4, b"iref"),
        (infe + 3, &[1]), // hidden
        (infe + 5, &[0]), // zero ID
        (infe + 7, &[1]), // protected
        (infe + 8, b"hvc1"),
        (ispe + 7, &[6]), // declared and decoded widths differ
    ] {
        let mut invalid = input.clone();
        invalid[pos..pos + bytes.len()].copy_from_slice(bytes);
        assert!(decode_item_planar(&invalid, id).is_err());
    }
    input[pitm - 4..pitm].copy_from_slice(b"pitm");
    input[pitm + 5] = 0; // Existing but invalid pitm must never be ignored.
    assert!(decode_item(&input, id).is_err());
}

#[test]
fn avis_without_a_primary_never_guesses_among_multiple_items() {
    use heif_core::{ImageCollection, SingleImage};

    let original = image();
    let input = PrimaryItem::parse(&original).unwrap();
    let file = SingleImage::Avif {
        config: [0x81, 0, 0x0c, 0],
        packet: &input.data,
    }
    .mux_planar(input.width, input.height, 8, 1)
    .unwrap();
    let mut pair = ImageCollection::new(&[&file, &file], 1)
        .unwrap()
        .write()
        .unwrap();
    let pitm = field(&pair, b"pitm");
    pair[8..12].copy_from_slice(b"avis");
    assert!(heif_avif::decode_item_planar(&pair, 2).is_ok());
    pair[pitm - 4..pitm].copy_from_slice(b"free");
    assert!(PrimaryItem::avis_still(&pair).is_err());
    for id in [1, 2] {
        assert!(heif_avif::decode_item_planar(&pair, id).is_err());
    }
}
