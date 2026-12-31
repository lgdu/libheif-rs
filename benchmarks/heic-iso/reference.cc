// SPDX-License-Identifier: LGPL-3.0-or-later
// libheif 1.23.7 reads the item graph, raw tmap payload and image pixels.
// This worker independently implements full-headroom ISO 21496-1 composition.
// The huawei- prefix opts into a non-standard, assumed-parameter experiment.
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <algorithm>
#include <array>
#include <chrono>
#ifdef WITH_OPPO
#include <charconv>
#include <turbojpeg.h>
#endif
#include <cmath>
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <iostream>
#include <iterator>
#include <memory>
#include <stdexcept>
#include <string_view>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {
using Clock = std::chrono::steady_clock;
using Error = std::runtime_error;
using Image = std::unique_ptr<heif_image, decltype(&heif_image_release)>;

void check(heif_error e) {
    if (e.code != heif_error_Ok) throw Error(e.message);
}

template<class T, class F>
auto own(T* data, F release) {
    if (!data) throw Error("allocation failed");
    return std::unique_ptr<T, F>(data, release);
}

std::vector<uint8_t> input_file() {
    struct stat st{};
    if (fstat(STDIN_FILENO, &st) || !S_ISREG(st.st_mode) ||
        st.st_size <= 0 || st.st_size > 256 * 1024 * 1024) {
        throw Error("expected nonempty regular input up to 256 MiB");
    }
    std::vector<uint8_t> data(static_cast<size_t>(st.st_size));
    if (std::fread(data.data(), 1, data.size(), stdin) != data.size())
        throw Error("incomplete input");
    return data;
}

// Version 0 tmap with ordered dimg inputs. No auxiliary labels or XMP
// are used to select the gain map or infer its transfer characteristics.
struct Gain {
    double minimum, maximum, gamma, base_offset, alt_offset;
};

enum class Luma420 { Standard, Mate80, Pura, HuaweiTrial };

using Matrix = std::array<float, 9>;

struct Tmap {
    heif_item_id base, id, gain;
    double base_stops, alt_stops;
    int sets;
    std::array<Gain, 3> gain_params;
    Luma420 luma = Luma420::Standard;
    const Matrix* matrix = nullptr;
    bool use_base = true;
    int alternate = 2, source = 2, transfer = 13, depth = 8;
    std::vector<uint16_t> icc_curve;
};

uint32_t big32(const uint8_t* p) {
    return uint32_t(p[0]) << 24 | uint32_t(p[1]) << 16 | uint32_t(p[2]) << 8 | p[3];
}

// Views borrow the worker's private input, including 64-bit mdat boxes.
struct Cursor {
    uint8_t* p = nullptr;
    size_t left = 0;

    uint8_t* take(size_t n) {
        if (n > left) throw Error("truncated metadata");
        auto start = p;
        left -= n;
        p += n;
        return start;
    }
    uint16_t u16() {
        auto b = take(2);
        return uint16_t(b[0]) << 8 | b[1];
    }
    Cursor next(std::string_view& kind) {
        size_t n = big32(take(4));
        kind = {reinterpret_cast<const char*>(take(4)), 4};
        if (n == 1) {
            const auto wide = take(8);
            const auto length = uint64_t(big32(wide)) << 32 | big32(wide + 4);
            if (length < 16 || length - 16 > left) throw Error("invalid large box");
            n = size_t(length - 16);
            return {take(n), n};
        }
        if (n < 8) throw Error("unsupported box size");
        return {take(n - 8), n - 8};
    }
    Cursor child(std::string_view name) const {
        Cursor result;
        auto scan = *this;
        while (scan.left) {
            std::string_view kind;
            auto box = scan.next(kind);
            if (kind == name) {
                if (result.p) throw Error("duplicate box");
                result = box;
            }
        }
        if (!result.p) throw Error("missing box");
        return result;
    }
    void version_zero() {
        if (big32(take(4))) throw Error("unsupported full box");
    }
};

// libheif 1.23.7 does not expose a tmap image handle or the raw bytes
// of a known colr property. Follow only the tmap's own ipma associations.
int alternate_primaries(std::vector<uint8_t>& input, heif_item_id id) {
    Cursor file{input.data(), input.size()};
    auto meta = file.child("meta");
    meta.version_zero();
    auto iprp = meta.child("iprp");
    auto ipco = iprp.child("ipco");
    std::vector<Cursor> props(1);
    while (ipco.left) {
        if (props.size() > 32767) throw Error("too many properties");
        std::string_view kind;
        const auto value = ipco.next(kind);
        props.push_back(kind == "colr" ? value : Cursor{});
    }
    auto ipma = iprp.child("ipma");
    const auto flags = big32(ipma.take(4));
    const auto count = big32(ipma.take(4));
    if ((flags & ~0x01000001u) || count > 1000) throw Error("unsupported ipma");
    Cursor colour;
    for (uint32_t i = 0; i < count; ++i) {
        const auto item = flags >> 24 ? big32(ipma.take(4)) : ipma.u16();
        const auto n = *ipma.take(1);
        for (int j = 0; j < n; ++j) {
            const size_t k = flags & 1 ? ipma.u16() & 32767 : *ipma.take(1) & 127;
            if (k >= props.size()) throw Error("invalid property index");
            if (item != id || !props[k].p) continue;
            if (colour.p) throw Error("ambiguous tmap colour profile");
            colour = props[k];
        }
    }
    if (ipma.left || colour.left != 11 || std::memcmp(colour.take(4), "nclx", 4))
        throw Error("expected tmap NCLX profile");
    const int primaries = colour.u16();
    if (primaries != 1 && primaries != 9 && primaries != 12)
        throw Error("unsupported tmap primaries");
    return primaries;
}

// libheif 1.23.7 rejects an essential relative location on a vendor
// fragment. Verify that it is unrelated to both dimg inputs before
// clearing only that association's essential bit. Keep the full file.
void adapt_huawei(std::vector<uint8_t>& input) {
    Cursor file{input.data(), input.size()};
    std::string_view kind;
    file.next(kind);
    if (kind != "ftyp") throw Error("expected Huawei ftyp");
    auto meta = file.next(kind);
    if (kind != "meta") throw Error("expected Huawei meta");
    file.next(kind);
    if (kind != "mdat") throw Error("expected Huawei mdat");
    meta.version_zero();
    auto iprp = meta.child("iprp");
    auto ipco = iprp.child("ipco");
    constexpr char fragment[] = "urn:com:huawei:photo:5:0:0:aux:fragmentmap";
    enum Property { Other, Fragment, Location };
    std::vector<Property> props{Other};
    while (ipco.left) {
        auto value = ipco.next(kind);
        if (props.size() >= 128) throw Error("too many Huawei properties");
        Property property = Other;
        if (kind == "auxC" && value.left == 4 + sizeof fragment &&
            !big32(value.p) && !std::memcmp(value.p + 4, fragment, sizeof fragment))
            property = Fragment;
        if (kind == "rloc" && value.left == 12 && !big32(value.p))
            property = Location;
        props.push_back(property);
    }
    auto ipma = iprp.child("ipma");
    ipma.version_zero();
    uint32_t entries = big32(ipma.take(4));
    if (entries > 1000) throw Error("too many Huawei associations");
    uint16_t id = 0, previous = 0;
    uint8_t* bit = nullptr;
    for (uint32_t i = 0; i < entries; ++i) {
        auto item = ipma.u16();
        if (item <= previous) throw Error("unordered Huawei associations");
        previous = item;
        uint8_t* location = nullptr;
        unsigned fragments = 0;
        for (int count = *ipma.take(1); count; --count) {
            auto field = ipma.take(1);
            size_t index = *field & 127;
            if (!index || index >= props.size()) throw Error("invalid Huawei property index");
            if (props[index] == Fragment) ++fragments;
            if (props[index] == Location) {
                if (location) throw Error("duplicate Huawei rloc");
                location = field;
            }
        }
        if (fragments) {
            if (id || fragments != 1 || !location || !(*location & 128))
                throw Error("ambiguous Huawei fragment");
            id = item;
            bit = location;
        }
    }
    auto pitm = meta.child("pitm");
    pitm.version_zero();
    const auto primary = pitm.u16();
    if (ipma.left || pitm.left || !primary || !bit || id == primary)
        throw Error("invalid Huawei fragment");
    auto refs = meta.child("iref");
    refs.version_zero();
    bool linked = false;
    while (refs.left) {
        auto ref = refs.next(kind);
        auto from = ref.u16(), n = ref.u16();
        if (!n || ref.left != 2u * n) throw Error("invalid Huawei reference");
        for (int j = 0; j < n; ++j) {
            auto to = ref.u16();
            if (to != id && from != id) continue;
            if (linked || kind != "auxl" || from != id || n != 1 || to != primary)
                throw Error("unexpected Huawei fragment reference");
            linked = true;
        }
    }
    if (!linked) throw Error("unlinked Huawei fragment");
    *bit &= 127;
}

template<class F>
void references(heif_context* ctx, heif_item_id id, uint32_t type, F visit) {
    for (int i = 0; i <= 1000; ++i) {
        uint32_t kind = 0;
        heif_item_id* raw = nullptr;
        size_t n = heif_context_get_item_references(ctx, id, i, &kind, &raw);
        auto release = [ctx](heif_item_id* p) { heif_release_item_references(ctx, &p); };
        std::unique_ptr<heif_item_id, decltype(release)> refs(raw, release);
        if (!n) return;
        if (!raw) throw Error("missing item references");
        if (kind == type) visit(raw, n);
    }
    throw Error("too many item references");
}

// The observed Vivid files use one ISO gain set with a 4:2:0 image
// and no Samsung auxiliary label. Require a unique it35 for this tmap.
Luma420 vivid_layout(heif_context* ctx, const std::vector<heif_item_id>& items,
                     const Tmap& m, const uint8_t* parameters) {
    const auto kind = heif_item_get_item_type(ctx, m.gain);
    if (m.sets != 1 || heif_item_get_item_type(ctx, m.base) != heif_item_type_grid ||
        (kind != heif_item_type_grid && kind != heif_item_type_hvc1))
        return Luma420::Standard;
    heif_item_id vivid = 0;
    for (auto id : items) {
        if (heif_item_get_item_type(ctx, id) != heif_fourcc('i','t','3','5')) continue;
        references(ctx, id, heif_fourcc('c','d','s','c'), [&](const heif_item_id* to, size_t n) {
            if (std::find(to, to + n, m.id) == to + n) return;
            if (vivid || n != 1) throw Error("ambiguous Vivid association");
            vivid = id;
        });
    }
    if (!vivid) return Luma420::Standard;
    uint8_t* data = nullptr;
    size_t size = 0;
    check(heif_item_get_item_data(ctx, vivid, nullptr, &data, &size));
    auto bytes = own(data, [ctx](uint8_t* p) { heif_release_item_data(ctx, &p); });
    constexpr uint8_t header[]{0x26, 0, 4, 0, 7, 2, 2, 1};
    Cursor payload{data, size};
    if (std::memcmp(payload.take(sizeof header), header, sizeof header)) return Luma420::Standard;
    const auto extension = payload.u16();
    const auto length = payload.u16();
    Cursor info{payload.take(length), length};
    if (info.u16() != 28) return Luma420::Standard;
    info.take(28);
    const auto dynamic = info.u16();
    if (!dynamic || dynamic != info.left) return Luma420::Standard;

    // Mate 80 Pro repeats the five ISO rationals in a 61-byte extension.
    if (kind == heif_item_type_grid && extension == 0x0100 &&
        payload.left == 63 && payload.u16() == 61 && *payload.take(1) == 1 &&
        !std::memcmp(payload.take(40), parameters, 40))
        return Luma420::Mate80;

    // Pura 70 Pro+ carries no extension and either a grid or a coded gain image.
    const auto& g = m.gain_params[0];
    if (extension == 0 && !payload.left &&
        g.minimum == 0 && g.maximum == 2 && g.gamma == 1 && g.base_offset == 0 && g.alt_offset == 0)
        return Luma420::Pura;
    return Luma420::Standard;
}

Tmap tone_map(heif_context* ctx, bool huawei) {
    heif_item_id primary = 0;
    check(heif_context_get_primary_image_ID(ctx, &primary));
    const int count = heif_context_get_number_of_items(ctx);
    if (count < 1 || count > 1000) throw Error("unexpected item count");
    std::vector<heif_item_id> items(count);
    if (heif_context_get_list_of_item_IDs(ctx, items.data(), count) != count)
        throw Error("inconsistent item count");
    Tmap result{};
    for (auto id : items) {
        if (heif_item_get_item_type(ctx, id) != heif_fourcc('t','m','a','p')) continue;
        bool seen = false;
        references(ctx, id, heif_fourcc('d','i','m','g'), [&](const heif_item_id* raw, size_t n) {
            if (seen || n != 2 || raw[0] == raw[1] ||
                id == raw[0] || id == raw[1] || !raw[0] || !raw[1])
                throw Error("invalid tmap dimg pair");
            seen = true;
            if (raw[0] != primary) return;
            if (result.id) throw Error("ambiguous tmap for primary");
            result.base = primary;
            result.id = id;
            result.gain = raw[1];
        });
    }
    if (!result.id) throw Error("missing tmap for primary");

    uint8_t* bytes = nullptr;
    size_t size = 0;
    check(heif_item_get_item_data(ctx, result.id, nullptr, &bytes, &size));
    auto release = [ctx](uint8_t* p) { heif_release_item_data(ctx, &p); };
    auto metadata = own(bytes, release);
    // AVIF permits a newer writer with a complete reader-v0 prefix.
#ifdef AVIF_GAIN_REFERENCE
    constexpr uint8_t versions[3]{};
#else
    constexpr uint8_t versions[5]{};
#endif
    if (size < 6 || std::memcmp(bytes, versions, sizeof(versions)) || (bytes[5] & 0x3f))
        throw Error("unsupported tmap payload");
    result.sets = bytes[5] & 0x80 ? 3 : 1;
    result.use_base = bytes[5] & 0x40;
    const size_t prefix = 6 + 8 * (2 + 5 * size_t(result.sets));
#ifdef AVIF_GAIN_REFERENCE
    if (size < prefix || size > 65536 || (size != prefix && !bytes[3] && !bytes[4]))
#else
    if (size != prefix)
#endif
        throw Error("invalid tmap length");
    auto fraction = [&](size_t k, bool is_signed) {
        auto p = bytes + 6 + 8 * k;
        uint32_t n = big32(p), d = big32(p + 4);
        if (!d) throw Error("invalid tmap denominator");
        double numerator = (is_signed && (n >> 31)) ? double(n) - 4294967296.0 : double(n);
        return numerator / d;
    };
    result.base_stops = fraction(0, false);
    result.alt_stops = fraction(1, false);
    if (result.base_stops == result.alt_stops || std::max(result.base_stops, result.alt_stops) > 7 ||
        (huawei && (!result.use_base || result.base_stops != 0)))
        throw Error("unsupported tmap headroom");
    if (huawei) {
        // Experiment only. Inspect the original five broken rationals
        // byte-for-byte and supply an explicit hypothesis, never a repair.
        if (result.sets != 1 || heif_item_get_item_type(ctx, result.base) != heif_item_type_grid ||
            heif_item_get_item_type(ctx, result.gain) != heif_item_type_hvc1)
            throw Error("unexpected Huawei tmap");
        constexpr uint32_t numerators[] = {0, 2, 1, 0, 0};
        for (size_t i = 0; i < 5; ++i) {
            auto field = bytes + 22 + i * 8;
            if (big32(field) != numerators[i] || big32(field + 4) != 0)
                throw Error("unexpected Huawei gain parameters");
        }
        // Borrowed from Pura 70 Pro+ files, not native Mate 70 Pro metadata.
        result.gain_params[0] = {0, 2, 1, 0, 0};
        result.luma = Luma420::HuaweiTrial;
        return result;
    }
    for (int c = 0; c < result.sets; ++c) {
        const size_t k = 2 + 5*c;
        Gain& g = result.gain_params[c];
        g = {fraction(k, true), fraction(k+1, true), fraction(k+2, false),
             fraction(k+3, true), fraction(k+4, true)};
        if (g.minimum > g.maximum || g.minimum < -32 || g.maximum > 32 || g.gamma <= 0)
            throw Error("unsupported tmap parameters");
    }
    result.luma = vivid_layout(ctx, items, result, bytes + 22);
    return result;
}

struct Plane {
    Image image;
    const uint8_t* bytes;
    int w, h, components;
    size_t stride;
    int depth = 8;
    const uint8_t* row(int y) const { return bytes + stride * y; }
};

// The single ISO parameter set describes gain in the Y plane of these
// Samsung 4:2:0 grids. The decoded Cb/Cr planes may have small coding
// errors around neutral. They carry no per-channel gain information.
bool samsung_grid(heif_context* ctx, heif_image_handle* handle) {
    if (heif_item_get_item_type(ctx, heif_image_handle_get_item_id(handle)) != heif_item_type_grid)
        return false;
    const char* type = nullptr;
    check(heif_image_handle_get_auxiliary_type(handle, &type));
    const bool match = type && !std::strcmp(type, "urn:com:samsung:photo:2024:aux:hdrgainmap");
    heif_image_handle_release_auxiliary_type(handle, &type);
    return match;
}

Plane decode(heif_image_handle* handle, heif_context* map_context = nullptr,
             Luma420 luma = Luma420::Standard, bool rgba = false) {
    const bool map = map_context != nullptr;
    const int depth = heif_image_handle_get_luma_bits_per_pixel(handle);
    if (depth != 8 && (map || depth != 10)) throw Error("unexpected image depth");
    if (rgba && (map || depth != 10)) throw Error("expected 10-bit RGBA");
    const auto packed = rgba ? heif_chroma_interleaved_RRGGBBAA_LE :
                        depth == 10 ? heif_chroma_interleaved_RRGGBB_LE
                                    : heif_chroma_interleaved_RGB;
    const int bytes = map ? 1 : rgba ? 8 : depth == 10 ? 6 : 3;
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = "libde265";
    opts->num_codec_threads = 1;
    opts->ignore_transformations = 0;
    opts->strict_decoding = 1;
    if (map) opts->output_image_nclx_profile_passthrough = 1;
    heif_image* decoded = nullptr;
    check(heif_decode_image(handle, &decoded,
                            map ? heif_colorspace_undefined : heif_colorspace_RGB,
                            map ? heif_chroma_undefined : packed, opts.get()));
    auto image = own(decoded, heif_image_release);
    auto channel = map ? heif_channel_Y : heif_channel_interleaved;
    int w = heif_image_get_width(decoded, channel);
    int h = heif_image_get_height(decoded, channel);
    size_t stride = 0;
    auto pixels = heif_image_get_plane_readonly2(decoded, channel, &stride);
    const auto chroma = heif_image_get_chroma_format(decoded);
    const bool check_chroma = luma != Luma420::Standard;
    const bool layout = map
        ? (!check_chroma && chroma == heif_chroma_monochrome) ||
          (chroma == heif_chroma_420 && (check_chroma || samsung_grid(map_context, handle)))
        : chroma == packed;
    if (!pixels || w <= 0 || h <= 0 || uint64_t(w) * h > 142606336 ||
        stride < size_t(w) * bytes || !layout ||
        heif_image_get_bits_per_pixel(decoded, channel) != 8 * bytes ||
        heif_image_get_bits_per_pixel_range(decoded, channel) != depth)
        throw Error("unexpected decoded layout");
    if (check_chroma) {
        const int tolerance = luma == Luma420::Mate80 ? 1 : 0;
        for (auto c : {heif_channel_Cb, heif_channel_Cr}) {
            size_t pitch = 0;
            auto p = heif_image_get_plane_readonly2(decoded, c, &pitch);
            int cw = (w + 1) / 2, ch = (h + 1) / 2;
            if (!p || pitch < size_t(cw) || heif_image_get_width(decoded, c) != cw ||
                heif_image_get_height(decoded, c) != ch ||
                heif_image_get_bits_per_pixel(decoded, c) != 8 ||
                heif_image_get_bits_per_pixel_range(decoded, c) != 8)
                throw Error("invalid Huawei gain chroma");
            for (int y = 0; y < ch; ++y) {
                auto row = p + pitch * y;
                if (!std::all_of(row, row + cw, [=](uint8_t v) { return std::abs(v - 128) <= tolerance; }))
                    throw Error("non-neutral Huawei gain chroma");
            }
        }
    }
    return {std::move(image), pixels, w, h, map ? 1 : rgba ? 4 : 3, stride, depth};
}

// The number of parameter sets is independent of the number of coded
// planes. A monochrome input shares its unmodified sample across R,G,B.
Plane gain_plane(heif_image_handle* image, heif_context* ctx, const Tmap& m) {
    const int depth = heif_image_handle_get_luma_bits_per_pixel(image);
#ifdef AVIF_GAIN_REFERENCE
    if (depth == 10 && m.depth == 10 && m.sets == 3 && m.base_stops == 0 &&
        heif_item_get_item_type(ctx, m.gain) == heif_item_type_av01) {
        heif_colorspace space{};
        heif_chroma chroma{};
        check(heif_image_handle_get_preferred_decoding_colorspace(image, &space, &chroma));
        if (chroma == heif_chroma_monochrome) throw Error("expected RGB gain samples");
        return decode(image);
    }
#endif
    if (depth != 8)
        throw Error("expected an 8-bit gain image");
    if (m.sets == 1) return decode(image, ctx, m.luma);
    heif_colorspace space{};
    heif_chroma chroma{};
    check(heif_image_handle_get_preferred_decoding_colorspace(image, &space, &chroma));
    if (chroma == heif_chroma_monochrome) return decode(image, ctx);
    return decode(image);
}

#ifdef WITH_OPPO
// The OPPO samples use a compact, ordered-key JSON index terminating
// in NUL + jxrs + a little-endian size. Only the two *local* blocks
// belong to the displayed HEIC. src.image can contain a different JPEG.
struct LocalGain {
    size_t heif_size;
    const uint8_t* jpeg;
    size_t jpeg_size;
    Tmap metadata;
};

LocalGain local_gain(const std::vector<uint8_t>& b) {
    if (b.size() < 9 || std::memcmp(b.data() + b.size() - 9, "\0jxrs", 5))
        throw Error("missing OPPO index");
    uint32_t size;
    std::memcpy(&size, b.data() + b.size() - 4, sizeof(size)); // worker requires LE
    if (size < 11 || size > 65536 || size > b.size())
        throw Error("invalid OPPO index size");
    const auto index = b.size() - size;
    std::string_view json(reinterpret_cast<const char*>(b.data() + index), size - 9);
    auto expect = [&](std::string_view s) {
        if (json.substr(0, s.size()) != s) throw Error("unexpected OPPO index syntax");
        json.remove_prefix(s.size());
    };
    auto number = [&]() {
        uint32_t n = 0;
        auto r = std::from_chars(json.data(), json.data() + json.size(), n);
        if (r.ec != std::errc{} || n == 0) throw Error("invalid OPPO length or offset");
        json.remove_prefix(size_t(r.ptr - json.data()));
        return size_t(n);
    };
    struct Block { size_t start, end; std::string_view name; };
    std::vector<Block> blocks;
    expect("[");
    while (true) {
        if (blocks.size() >= 128) throw Error("too many OPPO blocks");
        expect("{\"length\":");
        const size_t length = number();
        expect(",\"name\":\"");
        const auto split = json.find('"');
        if (!split || split > 128) throw Error("invalid OPPO name");
        const auto name = json.substr(0, split);
        json.remove_prefix(split);
        expect("\",\"offset\":");
        const size_t offset = number();
        expect(",\"version\":1}");
        if (offset > index || length > offset ||
            std::any_of(blocks.begin(), blocks.end(), [=](Block v) { return v.name == name; }))
            throw Error("invalid or duplicate OPPO block");
        blocks.push_back({index - offset, index - offset + length, name});
        if (json == "]") break;
        expect(",");
    }
    std::sort(blocks.begin(), blocks.end(), [](Block a, Block b) { return a.start < b.start; });
    auto first = blocks.front().start;
    if (blocks.front().name != "private.emptyspace" || blocks.front().end - first != 4 ||
        big32(b.data() + first) != b.size() - first)
        throw Error("invalid OPPO trailer extent");

    size_t cursor = 0;
    bool found = false;
    for (int i = 0; i < 64 && first - cursor >= 8; ++i) {
        const auto box = b.data() + cursor;
        uint64_t len = big32(box);
        const bool large = len == 1;
        if (large) {
            if (first - cursor < 16) throw Error("truncated HEIF box");
            len = (uint64_t(big32(box + 8)) << 32) | big32(box + 12);
        }
        if (len < (large ? 16u : 8u) || len > first - cursor)
            throw Error("invalid HEIF extent");
        cursor += len;
        if (std::memcmp(box + 4, "mdat", 4) == 0) { found = true; break; }
    }
    // The indexed private data starts immediately after mdat on some
    // cameras. Otherwise the entire gap must be one sized QTI block.
    if (!found || (first != cursor &&
                   (first - cursor < 22 || big32(b.data() + cursor) != first - cursor ||
                    std::memcmp(b.data() + cursor + 4, "QTI Debug Metadata", 18))))
        throw Error("invalid OPPO HEIF boundary");
    LocalGain result{};
    result.heif_size = cursor;
    const uint8_t* info = nullptr;
    for (const auto& block : blocks) {
        if (block.start != first) throw Error("gap or overlap in OPPO index");
        first = block.end;
        if (block.name == "local.uhdr.gainmap.info") {
            if (block.end - block.start != 80) throw Error("unexpected OPPO info size");
            info = b.data() + block.start;
        } else if (block.name == "local.uhdr.gainmap.data") {
            result.jpeg = b.data() + block.start;
            result.jpeg_size = block.end - block.start;
        }
    }
    if (first != index || !info || result.jpeg_size < 4 ||
        std::memcmp(result.jpeg, "\xff\xd8", 2) ||
        std::memcmp(result.jpeg + result.jpeg_size - 2, "\xff\xd9", 2))
        throw Error("incomplete OPPO local gain map");

    // Only the layout verified in these captures is used. The 80-byte
    // block contains linear gain ratios rather than log2 fractions.
    float v[20];
    std::memcpy(v, info, sizeof(v));
    if (v[0] != 1 || v[16] != 1 || !(v[17] > 1 && v[17] <= 128) ||
        v[18] != v[17] || v[19] != 0)
        throw Error("unsupported OPPO capacity");
    result.metadata.alt_stops = std::log2(double(v[17]));
    result.metadata.sets = 3;
    for (int c = 0; c < 3; ++c) {
        if (v[1+c] != 1 || v[4+c] != v[17] || v[7+c] != 1 ||
            v[10+c] != 0 || v[13+c] != 0)
            throw Error("unsupported OPPO channel parameters");
        result.metadata.gain_params[c] = {0, result.metadata.alt_stops, 1, 0, 0};
    }
    return result;
}

Plane jpeg_plane(const LocalGain& gain, heif_image_handle* base, std::unique_ptr<uint8_t[]>& data) {
    auto decoder = own(tjInitDecompress(), tjDestroy);
    int w, h, sampling, color;
    if (tjDecompressHeader3(decoder.get(), gain.jpeg, gain.jpeg_size,
                            &w, &h, &sampling, &color) ||
        sampling != TJSAMP_444 || color != TJCS_YCbCr ||
        w <= 0 || h <= 0 || uint64_t(w) * h > 142606336 / 4 ||
        2*w != heif_image_handle_get_width(base) || 2*h != heif_image_handle_get_height(base))
        throw Error("unexpected OPPO gain layout");
    data.reset(new uint8_t[size_t(w) * h * 3]);
    if (tjDecompress2(decoder.get(), gain.jpeg, gain.jpeg_size, data.get(),
                      w, 0, h, TJPF_RGB, TJFLAG_STOPONWARNING))
        throw Error("local JPEG decode failed");
    return {Image(nullptr, heif_image_release), data.get(), w, h, 3, size_t(w) * 3};
}
#endif

// Identify display primaries by D50 PCS colourants. In addition to sRGB,
// the controls use identical ICC curveType tags for all three channels.
int icc_primaries(const std::vector<uint8_t>& data, std::vector<uint16_t>& curve) {
    const auto p = data.data();
    if (data.size() < 132 || big32(p) != data.size() ||
        std::memcmp(p + 12, "mntrRGB XYZ ", 12) || std::memcmp(p + 36, "acsp", 4))
        throw Error("expected matrix RGB display profile");
    const size_t n = big32(p + 128);
    if (n > 1024 || n > (data.size() - 132) / 12) throw Error("invalid ICC directory");
    constexpr std::string_view tags[]{"rXYZ", "gXYZ", "bXYZ", "wtpt", "rTRC", "gTRC", "bTRC"};
    double xyz[12]{};
    unsigned seen = 0;
    int curves = 0;
    bool chad = false;
    for (size_t i = 0; i < n; ++i) {
        auto entry = p + 132 + 12*i;
        std::string_view name(reinterpret_cast<const char*>(entry), 4);
        if (name == "chad") chad = true;
        if (name.substr(0, 3) == "A2B" || name.substr(0, 3) == "D2B")
            throw Error("unsupported ICC transform");
        auto it = std::find(std::begin(tags), std::end(tags), name);
        if (it == std::end(tags)) continue;
        const unsigned k = unsigned(it - tags);
        const size_t pos = big32(entry + 4), len = big32(entry + 8);
        if ((seen & (1u << k)) || pos < 132 + 12*n || pos % 4 || pos > data.size() ||
            len > data.size() - pos || (k < 4 ? len != 20 : len < 12))
            throw Error("invalid ICC tag");
        seen |= 1u << k;
        auto value = p + pos;
        if (k < 4) {
            if (std::memcmp(value, "XYZ \0\0\0\0", 8)) throw Error("invalid ICC colourant");
            for (int c = 0; c < 3; ++c)
                xyz[3*k+c] = int32_t(big32(value + 8 + 4*c)) / 65536.0;
        } else if (!std::memcmp(value, "curv", 4)) {
            const size_t count = big32(value + 8);
            if (big32(value + 4) || (count != 1 && count != 257 && count != 1024) || len != 12 + 2*count)
                throw Error("unsupported ICC curveType");
            std::vector<uint16_t> knots(count);
            for (size_t j = 0; j < count; ++j)
                knots[j] = uint16_t(value[12 + 2*j]) << 8 | value[13 + 2*j];
            if (count == 1 ? !knots[0] : !std::is_sorted(knots.begin(), knots.end()))
                throw Error("invalid ICC curve");
            if (curves++ && knots != curve) throw Error("different ICC channel curves");
            curve = std::move(knots);
        } else {
            constexpr double params[]{2.4, 1 / 1.055, 0.055 / 1.055, 1 / 12.92, 0.04045};
            // Type 4 must have both extra offsets zero to match type 3.
            const bool srgb = (len == 32 && value[9] == 3) ||
                (len == 40 && value[9] == 4 && !big32(value + 32) && !big32(value + 36));
            if (std::memcmp(value, "para", 4) || value[8] || !srgb)
                throw Error("unsupported ICC transfer curve");
            for (int j = 0; j < 5; ++j)
                if (std::abs(big32(value + 12 + 4*j) - params[j] * 65536) > 1)
                    throw Error("expected sRGB transfer");
        }
    }
    if (curves && curves != 3) throw Error("mixed ICC channel curves");
    constexpr double d50[]{0.9642, 1, 0.8249};
    constexpr double reference[][9]{
        {0.436041,0.222485,0.013920, 0.385113,0.716905,0.097067, 0.143046,0.060610,0.713913},
        {0.515119,0.241189,-0.001050, 0.291978,0.692244,0.041879, 0.157103,0.066567,0.784071},
        {0.673480,0.279043,-0.001933, 0.165671,0.675344,0.029983, 0.125049,0.045613,0.796851}
    };
    constexpr int codes[]{1,12,9};
    auto close = [](double a, double b) { return std::abs(a-b) < 0.0006; };
    if (seen == 127 && std::equal(xyz + 9, xyz + 12, d50, close)) {
        for (int i = 0; i < 3; ++i)
            if (std::equal(xyz, xyz + 9, reference[i], close)) return codes[i];
    }
    constexpr double d65[]{0.95046, 1., 1.08906};
    if (seen == 127 && p[8] == 2 && !chad &&
        std::equal(xyz + 9, xyz + 12, d65, close) &&
        std::equal(xyz, xyz + 9, reference[0], close)) {
        for (int i = 0; i < 3; ++i)
            if (!close(int32_t(big32(p + 68 + i * 4)) / 65536., d50[i]))
                throw Error("unexpected PCS illuminant");
        return 1;
    }
    throw Error("unknown ICC primaries");
}

void source_profile(heif_image_handle* handle, Tmap& m) {
    heif_color_profile_nclx* raw = nullptr;
    const auto status = heif_image_handle_get_nclx_color_profile(handle, &raw);
    if (status.code != heif_error_Color_profile_does_not_exist) check(status);
    std::unique_ptr<heif_color_profile_nclx, decltype(&heif_nclx_color_profile_free)>
        profile(raw, heif_nclx_color_profile_free);
    m.source = raw ? int(raw->color_primaries) : 2;
    if (const auto size = heif_image_handle_get_raw_color_profile_size(handle)) {
        if (size > 1u << 20) throw Error("ICC profile too large");
        std::vector<uint8_t> data(size);
        check(heif_image_handle_get_raw_color_profile(handle, data.data()));
        int icc = icc_primaries(data, m.icc_curve);
        if (m.source != 2 && m.source != icc) throw Error("conflicting colour primaries");
        if (!m.icc_curve.empty() && raw && raw->transfer_characteristics != 2)
            throw Error("conflicting ICC transfer");
        m.source = icc;
        m.transfer = m.icc_curve.empty() ? 13 : 2;
    } else {
        if (!raw || (raw->transfer_characteristics != 13 && raw->transfer_characteristics != 16 &&
                     !(raw->transfer_characteristics == 18 && m.source == 9)))
            throw Error("expected sRGB, PQ or BT.2100 HLG transfer");
        m.transfer = raw->transfer_characteristics;
#ifdef AVIF_GAIN_REFERENCE
        if (m.source == 2 && m.transfer == 16) m.source = 1;
#endif
    }
}

// D65 transforms in row-major order (BT.709=1, BT.2020=9, Display P3=12).
using Matrix64 = std::array<double, 9>;
// Use Cramer's rule and the published xy coordinates, independently of
// the implementation's precomputed coefficients. The last few digits can
// change RGB16 at a rounding boundary.
using Tristimulus = std::array<long double, 3>;
using Basis = std::array<Tristimulus, 3>;  // columns
Tristimulus coordinates(const Basis& basis, const Tristimulus& color) {
    auto det = [](const Tristimulus& a, const Tristimulus& b, const Tristimulus& c) {
        return a[0] * (b[1]*c[2] - b[2]*c[1]) - a[1] * (b[0]*c[2] - b[2]*c[0])
             + a[2] * (b[0]*c[1] - b[1]*c[0]);
    };
    const auto& [r, g, b] = basis;
    const auto d = det(r, g, b);
    return {det(color, g, b)/d, det(r, color, b)/d, det(r, g, color)/d};
}
Basis rgb_basis(int id) {
    auto xy = [](long double x, long double y) -> Tristimulus { return {x, y, 1-x-y}; };
    Basis basis;
    switch (id) {
    case 1:  basis = {xy(.640L, .330L), xy(.300L, .600L), xy(.150L, .060L)}; break;
    case 9:  basis = {xy(.708L, .292L), xy(.170L, .797L), xy(.131L, .046L)}; break;
    case 12: basis = {xy(.680L, .320L), xy(.265L, .690L), xy(.150L, .060L)}; break;
    default: throw Error("unknown NCLX primaries");
    }
    const auto scale = coordinates(basis, {.3127L/.3290L, 1, .3583L/.3290L});
    for (int c = 0; c < 3; ++c)
        for (auto& v : basis[c]) v *= scale[c];
    return basis;
}
Matrix64 rgb_transform(int source, int output) {
    const auto from = rgb_basis(source), to = rgb_basis(output);
    Matrix64 result{};
    for (int c = 0; c < 3; ++c) {
        const auto column = coordinates(to, from[c]);
        for (int r = 0; r < 3; ++r) result[r*3+c] = double(column[r]);
    }
    return result;
}
const Matrix64* conversion(int source, int output) {
    struct Pair { int from, to; Matrix64 transform; };
    static const Pair pairs[]{
        {1, 9, rgb_transform(1, 9)}, {12, 9, rgb_transform(12, 9)},
        {1, 12, rgb_transform(1, 12)}, {12, 1, rgb_transform(12, 1)},
        {9, 1, rgb_transform(9, 1)}, {9, 12, rgb_transform(9, 12)},
    };
    if (source == output) return nullptr;
    for (const auto& p : pairs)
        if (p.from == source && p.to == output) return &p.transform;
    throw Error("unknown NCLX primaries");
}

// Legacy forward path. Weight log-gain endpoints once for a one-stop display.
void prepare_display(Tmap& m, Matrix& output) {
    if (const auto matrix = conversion(m.source, 9)) {
        std::copy(matrix->begin(), matrix->end(), output.begin());
        m.matrix = &output;
    }
    const double weight = std::min(1.0, 1.0 / m.alt_stops);
    for (int c = 0; c < m.sets; ++c) {
        m.gain_params[c].minimum *= weight;
        m.gain_params[c].maximum *= weight;
    }
    m.alt_stops = std::min(1.0, m.alt_stops);
}

inline void pack(uint16_t* dst, const float rgb[3], const Matrix* matrix) {
    for (int c = 0; c < 3; ++c) {
        float code = rgb[c];
        if (matrix) {
            const auto row = matrix->data() + 3*c;
            code = row[0]*rgb[0] + row[1]*rgb[1] + row[2]*rgb[2] + 0.5f;
        }
        dst[c] = static_cast<uint16_t>(std::clamp(code, 0.0f, 65535.0f));
    }
}

template<int Denominator>
struct Tables {
    std::array<float, 256> rgb;
    std::array<float, 255 * Denominator + 1> multiplier;
    float bias;
    const Matrix* matrix;

    explicit Tables(const Tmap& metadata, int c = 0) : matrix(metadata.matrix) {
        const Gain& m = metadata.gain_params[c];
        const double scale = 65535.0 / std::exp2(metadata.alt_stops);
        bias = float(0.5 - m.alt_offset * scale);
        if (matrix) bias -= 0.5f; // Round after converting all three linear channels.
        for (size_t i = 0; i < rgb.size(); ++i) {
            double x = i / 255.0;
            double linear = x <= 0.04045 ? x / 12.92 : std::pow((x + .055) / 1.055, 2.4);
            rgb[i] = float(linear + m.base_offset);
        }
        for (size_t i = 0; i < multiplier.size(); ++i) {
            double x = i / (255.0 * Denominator);
            // At the alternate image's full headroom, the ISO weight is 1.
            double stops = m.minimum + (m.maximum - m.minimum) * std::pow(x, 1.0 / m.gamma);
            multiplier[i] = float(std::exp2(stops) * scale);
        }
    }
    float interpolate(double index) const {
        const size_t i = size_t(index);
        const float lo = multiplier[i], hi = multiplier[std::min(i + 1, multiplier.size() - 1)];
        return lo + (hi - lo) * float(index - i);
    }
    void pixel(const uint8_t* src, uint16_t* dst, int index) const {
        scaled(src, dst, multiplier[index]);
    }
    void scaled(const uint8_t* src, uint16_t* dst, float factor) const {
        float value[3];
        for (int c = 0; c < 3; ++c) value[c] = rgb[src[c]] * factor + bias;
        pack(dst, value, matrix);
    }
};

template<class Job>
void run_workers(int workers, Job run) {
    std::vector<std::thread> pool;
    pool.reserve(workers - 1);
    try {
        for (int i = 1; i < workers; ++i) pool.emplace_back(run, i);
    } catch (...) {
        for (auto& t : pool) t.join();
        throw;
    }
    run(0);
    for (auto& t : pool) t.join();
}

// Project a display coordinate to its two nearest source centres in
// units of 1/(2*Scale), replicating the border at the ends of the row.
template<int Scale>
struct Taps {
    static constexpr int denominator = Scale == 1 ? 1 : 2*Scale;
    int center, side, other;
    Taps(int pos, int size) : center(pos / Scale) {
        const int delta = 2*(pos % Scale) + 1 - Scale;
        side = std::clamp(center + (delta < 0 ? -1 : 1), 0, size - 1);
        other = std::abs(delta);
    }
    int blend(int mid, int next) const {
        return (denominator - other) * mid + other * next;
    }
};

template<int Scale, int Planes>
std::unique_ptr<uint16_t[]> render_colour(const Plane& rgb, const Plane& map,
                                          const Tmap& m, int workers) {
    using Axis = Taps<Scale>;
    using Table = Tables<Axis::denominator * Axis::denominator>;
    const Table lut[] = {Table(m, 0), Table(m, 1), Table(m, 2)};
    auto result = std::unique_ptr<uint16_t[]>(new uint16_t[size_t(rgb.w) * rgb.h * 3]);
    run_workers(workers, [&](int job) {
        for (int y = rgb.h * job / workers; y < rgb.h * (job + 1) / workers; ++y) {
            const Axis sy(y, map.h);
            const auto mid = map.row(sy.center);
            const auto side = map.row(sy.side);
            const auto base = rgb.row(y);
            auto dst = result.get() + size_t(y) * rgb.w * 3;
            for (int x = 0; x < rgb.w; ++x) {
                const Axis sx(x, map.w);
                float value[3];
                for (int c = 0; c < 3; ++c) {
                    const int component = Planes == 1 ? 0 : c;
                    const int u = Planes*sx.center + component;
                    const int v = Planes*sx.side + component;
                    const int i = sy.blend(sx.blend(mid[u], mid[v]), sx.blend(side[u], side[v]));
                    value[c] = lut[c].rgb[base[3*x+c]] * lut[c].multiplier[i] + lut[c].bias;
                }
                pack(dst + 3*x, value, m.matrix);
            }
        }
    });
    return result;
}

template<int Planes>
std::unique_ptr<uint16_t[]> composite_colour(const Plane& rgb, const Plane& map,
                                             const Tmap& m, int workers) {
    if (rgb.w == map.w && rgb.h == map.h)
        return render_colour<1, Planes>(rgb, map, m, workers);
    if (rgb.w == 2 * map.w && rgb.h == 2 * map.h)
        return render_colour<2, Planes>(rgb, map, m, workers);
    if (rgb.w == 4 * map.w && rgb.h == 4 * map.h)
        return render_colour<4, Planes>(rgb, map, m, workers);
    throw Error("expected full-, half- or quarter-size RGB gain map");
}

// Full headroom linear RGB16, one unit encoded as 65535 / headroom.
// Interpolate Y8 in its encoded space at pixel centres. For 2x in each
// axis, weights of (1,3) and (3,1) keep an exact integer LUT index.
template<int Denominator, bool Padded = false>
std::unique_ptr<uint16_t[]> render(const Plane& rgb, const Plane& map,
                                   const Tmap& metadata, int workers) {
    const bool equal = rgb.w == map.w && rgb.h == map.h;
    Tables<Denominator> lut(metadata);
    auto result = std::unique_ptr<uint16_t[]>(new uint16_t[size_t(rgb.w) * rgb.h * 3]);
    auto run = [&](int job) {
        for (int y = rgb.h * job / workers; y < rgb.h * (job + 1) / workers; ++y) {
            auto dst = result.get() + size_t(y) * rgb.w * 3;
            const auto src = rgb.row(y);
            if constexpr (Padded) {
                // A 4:2:0 grid may round the quarter-height auxiliary up
                // by one row. Sample the actual displayed map height.
                const int64_t den = int64_t(2) * rgb.h;
                const int64_t q = std::clamp<int64_t>((2LL * y + 1) * map.h - rgb.h,
                                                      0, (map.h - 1) * den);
                const int j = int(q / den);
                const int64_t r = q % den;
                const auto top = map.row(j);
                const auto bottom = map.row(std::min(j + 1, map.h - 1));
                for (int x = 0; x < map.w; ++x) {
                    auto blend = [&](int offset, int neighbor, int weight) {
                        const int a = (8 - weight) * top[x] + weight * top[neighbor];
                        const int b = (8 - weight) * bottom[x] + weight * bottom[neighbor];
                        const double idx = double(8 * (a * (den - r) + b * r)) / double(den);
                        lut.scaled(src + 12*x + offset, dst + 12*x + offset, lut.interpolate(idx));
                    };
                    const int left = std::max(x - 1, 0);
                    const int right = std::min(x + 1, map.w - 1);
                    blend(0, left, 3);
                    blend(3, left, 1);
                    blend(6, right, 1);
                    blend(9, right, 3);
                }
                continue;
            }
            if constexpr (Denominator == 64) {
                // Pixel centres at 4x project to offsets -3/8,-1/8,1/8,3/8.
                // Combine the two axes before rounding or applying gamma.
                int dy = 2 * (y % 4) - 3;
                auto mid = map.row(y / 4);
                auto side = map.row(std::clamp(y / 4 + (dy < 0 ? -1 : 1), 0, map.h - 1));
                int weight = std::abs(dy);
                auto vertical = [&](int x) { return (8 - weight) * mid[x] + weight * side[x]; };
                int center = vertical(0), left = center;
                for (int x = 0; x < map.w; ++x) {
                    int right = x + 1 < map.w ? vertical(x + 1) : center;
                    lut.pixel(src + 12*x,     dst + 12*x,     5 * center + 3 * left);
                    lut.pixel(src + 12*x + 3, dst + 12*x + 3, 7 * center + left);
                    lut.pixel(src + 12*x + 6, dst + 12*x + 6, 7 * center + right);
                    lut.pixel(src + 12*x + 9, dst + 12*x + 9, 5 * center + 3 * right);
                    left = center;
                    center = right;
                }
                continue;
            }
            if (equal) {
                const auto gray = map.row(y);
                for (int x = 0; x < map.w; ++x)
                    lut.pixel(src + 3*x, dst + 3*x, int(gray[x]) * 16);
                continue;
            }
            const auto mid = map.row(y / 2);
            const auto side = map.row(std::clamp(y / 2 + (y % 2 ? 1 : -1), 0, map.h - 1));
            auto vertical = [&](int x) { return 3 * mid[x] + side[x]; };
            int center = vertical(0), left = center;
            for (int x = 0; x < map.w; ++x) {
                int right = x + 1 < map.w ? vertical(x + 1) : center;
                lut.pixel(src + 6*x,     dst + 6*x,     3 * center + left);
                lut.pixel(src + 6*x + 3, dst + 6*x + 3, 3 * center + right);
                left = center;
                center = right;
            }
        }
    };
    run_workers(workers, run);
    return result;
}

// Project at clamped pixel centres. The fraction is in units of 1/(2*full).
// At 1x, 2x, 4x we can reduce numerator and denominator exactly.
struct Projection {
    int a, b;
    uint64_t fraction;
    Projection(int i, int full, int small, int divisor = 1) {
        const int64_t den = 2LL * full;
        const int64_t q = std::clamp<int64_t>((2LL * i + 1) * small - full,
                                              0, (small - 1) * den);
        a = int(q / den);
        b = std::min(a + 1, small - 1);
        fraction = (q % den) / divisor;
    }
};

// Unextended Vivid captures can have a non-integer reduction.
std::unique_ptr<uint16_t[]> render_fractional(const Plane& rgb, const Plane& map,
                                             const Tmap& metadata, int workers) {
    const uint64_t dx = 2u * rgb.w, dy = 2u * rgb.h;
    const Tables<64> lut(metadata);
    std::vector<Projection> columns;
    columns.reserve(rgb.w);
    for (int x = 0; x < rgb.w; ++x) columns.emplace_back(x, rgb.w, map.w);
    auto result = std::unique_ptr<uint16_t[]>(new uint16_t[size_t(rgb.w) * rgb.h * 3]);
    run_workers(workers, [&](int job) {
        for (int y = rgb.h * job / workers; y < rgb.h * (job + 1) / workers; ++y) {
            const Projection v(y, rgb.h, map.h);
            const auto top = map.row(v.a), bottom = map.row(v.b);
            const auto src = rgb.row(y);
            auto dst = result.get() + size_t(y) * rgb.w * 3;
            for (int x = 0; x < rgb.w; ++x) {
                const auto& u = columns[x];
                auto horizontal = [&](const uint8_t* p) {
                    return (dx - u.fraction) * p[u.a] + u.fraction * p[u.b];
                };
                const uint64_t total = (dy - v.fraction) * horizontal(top) + v.fraction * horizontal(bottom);
                const double pos = double(64 * total) / double(dx * dy);
                lut.scaled(src + 3*x, dst + 3*x, lut.interpolate(pos));
            }
        }
    });
    return result;
}

using Linear = std::array<double, 3>;

inline Linear convert(Linear rgb, const Matrix64* matrix) {
    if (!matrix) return rgb;
    Linear out;
    for (int c = 0; c < 3; ++c) {
        const auto row = matrix->data() + 3*c;
        out[c] = row[0]*rgb[0] + row[1]*rgb[1] + row[2]*rgb[2];
    }
    return out;
}

// ST 2084, with linear 1.0 at 203 cd/m².
double pq_linear(double value) {
    const double p = std::pow(value, 32.0 / 2523);
    const double x = std::max(0.0, p - 3424.0 / 4096) / (2413.0 / 128 - (2392.0 / 128) * p);
    return std::pow(x, 16384.0 / 2610) * (10000.0 / 203);
}

// BT.2100 HLG inverse OETF. The display OOTF depends on all three scene
// components and must precede any change of primaries.
double hlg_scene(double value) {
    constexpr double a = 0.17883277, b = 0.28466892, c = 0.55991073;
    return value <= 0.5 ? value * value / 3. : (std::exp((value - c) / a) + b) / 12.;
}

double icc_linear(double x, const std::vector<uint16_t>& curve) {
    if (curve.size() == 1) return std::pow(x, curve[0] / 256.);
    const double pos = x * (curve.size() - 1);
    const size_t i = std::min(size_t(pos), curve.size() - 2);
    return (curve[i] + (curve[i+1] - curve[i]) * (pos - i)) / 65535.;
}

// Use double precision across both matrices and the signed gain. For
// fractional scaling retain exact bilinear weights through both axes.
template<int Depth, int GainDepth = 8, int Components = 3>
std::unique_ptr<uint16_t[]> render_linear(const Plane& rgb, const Plane& map,
                                          const Tmap& m, int workers, bool display, int scale) {
    const double low = std::min(m.base_stops, m.alt_stops);
    const double high = std::max(m.base_stops, m.alt_stops);
    const double stops = display ? std::clamp(1., low, high) : m.alt_stops;
    const double weight = (stops - m.base_stops) / (high - low);
    const double quant = 65535. / std::exp2(stops);
    const int space = m.use_base || !weight ? m.source : m.alternate;
    const auto before = conversion(m.source, space);
    const auto after = conversion(space, display ? 9 : m.source);
    std::array<double, 1 << Depth> linear;
    for (size_t i = 0; i < linear.size(); ++i) {
        const double x = double(i) / (linear.size() - 1);
        linear[i] = m.transfer == 2 ? icc_linear(x, m.icc_curve) :
                    m.transfer == 16 ? pq_linear(x) :
                    m.transfer == 18 ? hlg_scene(x) :
                    x <= 0.04045 ? x / 12.92 : std::pow((x + .055) / 1.055, 2.4);
    }

    const int divx = scale == 1 ? 2 * rgb.w : scale ? map.w : 1;
    const int divy = scale == 1 ? 2 * rgb.h : scale ? map.h : 1;
    const uint64_t dx = 2u * rgb.w / divx, dy = 2u * rgb.h / divy;
    const size_t last = scale ? ((1u << GainDepth) - 1) * dx * dy : 0;
    auto factor = [weight](const Gain& g, double x) {
        const double t = g.gamma == 1 ? x : std::pow(x, 1.0 / g.gamma);
        return std::exp2((g.minimum + (g.maximum - g.minimum) * t) * weight);
    };
    std::array<std::vector<double>, 3> factors;
    // Integer scales admit an exact table. Evaluate fractional positions
    // directly to avoid interpolating an exponential on a second grid.
    if (scale) for (int c = 0; c < m.sets; ++c) {
        factors[c].reserve(last + 1);
        for (size_t i = 0; i <= last; ++i)
            factors[c].push_back(factor(m.gain_params[c], double(i) / last));
    }
    std::vector<Projection> columns;
    if (rgb.w <= 65536) {
        columns.reserve(rgb.w);
        for (int x = 0; x < rgb.w; ++x) columns.emplace_back(x, rgb.w, map.w, divx);
    }
    auto result = std::unique_ptr<uint16_t[]>(new uint16_t[size_t(rgb.w) * rgb.h * Components]);
    run_workers(workers, [&](int job) {
        for (int y = rgb.h * job / workers; y < rgb.h * (job + 1) / workers; ++y) {
            const Projection v(y, rgb.h, map.h, divy);
            const auto top = map.row(v.a), bottom = map.row(v.b);
            const auto src = rgb.row(y);
            auto dst = result.get() + size_t(y) * rgb.w * Components;
            for (int x = 0; x < rgb.w; ++x) {
                const auto u = columns.empty() ? Projection(x, rgb.w, map.w, divx) : columns[x];
                auto sample = [&](int i) {
                    if constexpr (Depth == 8) return linear[src[i]];
                    // RRGGBB_LE stores a 10-bit code in each LE word.
                    return linear[src[2*i] | ((src[2*i+1] & 3) << 8)];
                };
                Linear value{sample(Components*x), sample(Components*x+1), sample(Components*x+2)};
                if (m.transfer == 18) {
                    const double luminance = 0.2627*value[0] + 0.6780*value[1] + 0.0593*value[2];
                    const double ootf = (1000. / 203.) * std::pow(luminance, 0.2);
                    for (double& v : value) v *= ootf;
                }
                value = convert(value, before);
                if (weight) for (int c = 0; c < 3; ++c) {
                    if constexpr (GainDepth == 10) {
                        // Equal-sized RGB10 maps have one code per component,
                        // so each factor uses exactly code / 1023, with no resampling.
                        const int pos = 2 * (3*x + c);
                        const int code = top[pos] | ((top[pos+1] & 3) << 8);
                        const auto& g = m.gain_params[c];
                        value[c] = (value[c] + g.base_offset) * factors[c][code] - g.alt_offset;
                        continue;
                    }
                    const int k = m.sets == 1 ? 0 : c;
                    const int component = map.components == 1 ? 0 : c;
                    const int a = map.components * u.a + component;
                    const int b = map.components * u.b + component;
                    const auto t = (dx - u.fraction) * top[a] + u.fraction * top[b];
                    const auto s = (dx - u.fraction) * bottom[a] + u.fraction * bottom[b];
                    const auto sum = (dy - v.fraction) * t + v.fraction * s;
                    const auto& g = m.gain_params[k];
                    const double gain = scale ? factors[k][sum] :
                        factor(g, double(sum) / double(255 * dx * dy));
                    value[c] = (value[c] + g.base_offset) * gain - g.alt_offset;
                }
                value = convert(value, after);
                for (int c = 0; c < 3; ++c)
                    dst[Components*x+c] = uint16_t(std::clamp(value[c] * quant + 0.5, 0., 65535.));
                if constexpr (Components == 4) {
                    const auto a = src[8*x+6] | (src[8*x+7] << 8);
                    dst[4*x+3] = uint16_t((a * 65535u + 511u) / 1023u);
                }
            }
        }
    });
    return result;
}

std::unique_ptr<uint16_t[]> composite(const Plane& rgb, const Plane& map,
                                      Tmap metadata, int workers, bool display) {
    int scale = 0;
    for (int ratio : {1, 2, 4})
        if (rgb.w == ratio * map.w && rgb.h == ratio * map.h) scale = ratio;
#ifdef AVIF_GAIN_REFERENCE
    if (rgb.components == 4) {
        if (!display || map.depth != 8 || metadata.depth != 10 || metadata.sets != 3 ||
            map.components != 3 || 2 * rgb.w < map.w || 2 * rgb.h < map.h ||
            rgb.w > 8 * map.w || rgb.h > 8 * map.h)
            throw Error("expected PQ RGBA with RGB8 gain");
        return render_linear<10, 8, 4>(rgb, map, metadata, workers, true, scale);
    }
    if (map.depth == 10) {
        if (scale != 1 || metadata.depth != 10 || metadata.sets != 3 || map.components != 3)
            throw Error("expected equal-sized 10-bit base and RGB gain");
        return render_linear<10, 10>(rgb, map, metadata, workers, display, 1);
    }
#endif
    if (!metadata.use_base || metadata.base_stops != 0 || metadata.transfer != 13 ||
        metadata.depth == 10 || (!scale && metadata.sets == 3)) {
        // Fractional projection also handles AVIF gain textures sampled
        // more densely than the base. Keep the HEIC input contract.
#ifdef AVIF_GAIN_REFERENCE
        if (!scale && (metadata.sets != 3 || 2 * rgb.w < map.w || 2 * rgb.h < map.h ||
                       rgb.w > 8 * map.w || rgb.h > 8 * map.h))
#else
        constexpr int max_ratio = 1;
        if (!scale && (metadata.sets != 3 || max_ratio * rgb.w < map.w || max_ratio * rgb.h < map.h ||
                       rgb.w > 4 * map.w || rgb.h > 4 * map.h ||
                       int64_t(rgb.w) * map.h != int64_t(rgb.h) * map.w))
#endif
            throw Error("unsupported gain map ratio");
        return metadata.depth == 10 ? render_linear<10>(rgb, map, metadata, workers, display, scale)
                                    : render_linear<8>(rgb, map, metadata, workers, display, scale);
    }
    Matrix output;
    if (display) prepare_display(metadata, output);
    if (metadata.sets == 3)
        return map.components == 3 ? composite_colour<3>(rgb, map, metadata, workers)
                                   : composite_colour<1>(rgb, map, metadata, workers);
    if (rgb.w == 4 * map.w && rgb.h == 4 * map.h)
        return render<64>(rgb, map, metadata, workers);
    if (rgb.w == 4 * map.w && rgb.h % 4 == 0 && rgb.h + 4 == 4 * map.h &&
        map.h % 2 == 0 && metadata.gain_params[0].gamma == 1)
        return render<64, true>(rgb, map, metadata, workers);
    if ((rgb.w == map.w && rgb.h == map.h) || (rgb.w == 2 * map.w && rgb.h == 2 * map.h))
        return render<16>(rgb, map, metadata, workers);
    if (metadata.luma == Luma420::Pura) {
        const int64_t error = std::abs(int64_t(rgb.w) * map.h - int64_t(rgb.h) * map.w);
        if (metadata.gain_params[0].gamma != 1 || rgb.w < 2 * map.w || rgb.w > 4 * map.w ||
            rgb.h < 2 * map.h || rgb.h > 4 * map.h || 2 * error > 3LL * std::max(rgb.w, rgb.h))
            throw Error("unsupported Vivid map ratio");
        return render_fractional(rgb, map, metadata, workers);
    }
    throw Error("expected full-, half- or quarter-size gain map");
}

// Encode the final, clipped BT.2020 RGB16 raster in place. The output
// consists of little-endian words carrying full-range 10-bit code values.
void encode_signal(uint16_t* pixels, size_t count, double headroom, int transfer, int workers) {
    auto code = [](double v) { return uint16_t(std::clamp(1023. * v + .5, 0., 1023.)); };
    if (transfer == 16) {
        // ST 2084 is component-wise. All 65536 possible input codes fit
        // in a shared 128 KiB table, built inside the measured operation.
        std::vector<uint16_t> lut(65536);
        for (size_t i = 0; i < lut.size(); ++i) {
            const double x = i * headroom / 65535.;
            const double p = std::pow(x * 203. / 10000., 2610. / 16384.);
            const double q = (3424./4096. + (2413./128.)*p) / (1. + (2392./128.)*p);
            lut[i] = code(std::pow(q, 2523. / 32.));
        }
        run_workers(workers, [&](int job) {
            for (size_t i = 3*count*job/workers; i < 3*count*(job+1)/workers; ++i)
                pixels[i] = lut[pixels[i]];
        });
    } else {
        // Inverse HLG OOTF at 1000 cd/m², then the BT.2100 OETF.
        run_workers(workers, [&](int job) {
            for (size_t i = count*job/workers; i < count*(job+1)/workers; ++i) {
                auto rgb = pixels + 3*i;
                Linear d;
                for (int c = 0; c < 3; ++c) d[c] = rgb[c] * headroom / 65535. * 203. / 1000.;
                const double y = 0.2627*d[0] + 0.6780*d[1] + 0.0593*d[2];
                const double scale = y > 0 ? std::pow(y, -1./6.) : 0.;
                for (int c = 0; c < 3; ++c) {
                    const double s = d[c] * scale;
                    rgb[c] = code(s <= 1./12. ? std::sqrt(3.*s)
                                  : 0.17883277 * std::log(12.*s - 0.28466892) + 0.55991073);
                }
            }
        });
    }
}

void emit(const void* data, size_t bytes) {
    if (std::fwrite(data, 1, bytes, stdout) != bytes) throw Error("output failed");
}

#include "../avif-gain/alpha-hdr.inc"

void run(int workers, std::string_view mode, bool oppo, bool huawei, bool display, int signal, bool grid_check) {
    auto input = input_file();
    const auto start = Clock::now();
    if (huawei) adapt_huawei(input);
    size_t input_length = input.size();
#ifdef WITH_OPPO
    LocalGain local{};
    std::unique_ptr<uint8_t[]> jpeg;
    if (oppo) {
        local = local_gain(input);
        input_length = local.heif_size;
    }
#else
    if (oppo) throw Error("build with OPPO=1");
#endif
    auto context = own(heif_context_alloc(), heif_context_free);
    if (workers == 1) heif_context_set_max_decoding_threads(context.get(), 0);
    if (workers == 2) heif_context_set_max_decoding_threads(context.get(), 2);
    if (workers == 4 && (mode == "verify-alpha" || grid_check)) heif_context_set_max_decoding_threads(context.get(), 4);
    check(heif_context_read_from_memory_without_copy(context.get(), input.data(),
                                                     input_length, nullptr));
    heif_image_handle* raw = nullptr;
    check(heif_context_get_primary_image_handle(context.get(), &raw));
    auto base = own(raw, heif_image_handle_release);
    const int depth = heif_image_handle_get_luma_bits_per_pixel(raw);
#ifdef AVIF_GAIN_REFERENCE
    if (mode != "native-alpha" && mode != "verify-alpha" && heif_image_handle_is_premultiplied_alpha(raw))
        throw Error("expected straight colour");
#else
    if (mode != "verify-alpha" && heif_image_handle_has_alpha_channel(raw))
        throw Error("expected opaque source");
#endif
    if (depth != 8 && (oppo || huawei || depth != 10))
        throw Error("expected 8- or 10-bit source");
    if (mode == "rgb") {
        if (huawei) tone_map(context.get(), true);
        auto rgb = decode(raw);
        const size_t bytes = size_t(rgb.w) * (depth == 10 ? 6 : 3);
        for (int y = 0; y < rgb.h; ++y) {
            const auto row = rgb.row(y);
            if (depth == 10) {
                for (size_t i = 1; i < bytes; i += 2)
                    if (row[i] > 3) throw Error("RGB code exceeds 10 bits");
            }
            emit(row, bytes);
        }
        return;
    }

    Tmap m;
#ifdef WITH_OPPO
    if (oppo) {
        m = local.metadata;
        m.base = heif_image_handle_get_item_id(raw);
    } else
#endif
    {
        m = tone_map(context.get(), huawei);
    }
    m.depth = depth;
    if (!m.use_base) m.alternate = alternate_primaries(input, m.id);
    if (!huawei && !oppo && mode != "map") source_profile(raw, m);
    if (mode == "meta") {
        std::printf("%u %u %u %.17g %.17g", unsigned(m.base), unsigned(m.id), unsigned(m.gain),
                    m.base_stops, m.alt_stops);
        for (int c = 0; c < m.sets; ++c) {
            const auto& g = m.gain_params[c];
            std::printf(" %.17g %.17g %.17g %.17g %.17g",
                        g.minimum, g.maximum, g.gamma, g.base_offset, g.alt_offset);
        }
        if (!oppo && !huawei)
            std::printf(" %d %d %d %d", int(m.use_base), m.alternate, m.transfer, m.depth);
        std::putchar('\n');
        return;
    }
    heif_image_handle* second = nullptr;
    if (!oppo) check(heif_context_get_image_handle(context.get(), m.gain, &second));
    std::unique_ptr<heif_image_handle, decltype(&heif_image_handle_release)>
        aux(second, heif_image_handle_release);
    auto decode_map = [&] {
#ifdef WITH_OPPO
        if (oppo) return jpeg_plane(local, raw, jpeg);
#endif
        if (!aux) throw Error("missing gain handle");
        auto plane = gain_plane(aux.get(), context.get(), m);
        if (plane.depth == 10 && (plane.w != heif_image_handle_get_width(raw) ||
                                  plane.h != heif_image_handle_get_height(raw)))
            throw Error("expected full-size 10-bit RGB gain map");
        if (huawei && (2 * plane.w != heif_image_handle_get_width(raw) ||
                       2 * plane.h != heif_image_handle_get_height(raw)))
            throw Error("expected half-resolution Huawei gain map");
        return plane;
    };
    if (mode == "map") {
        auto map = decode_map();
        std::fprintf(stderr, "%d %d %.9g\n", map.w, map.h, double(float(std::exp2(m.alt_stops))));
        if (map.components == m.sets) {
            const size_t bytes = size_t(map.w) * m.sets * (map.depth == 10 ? 2 : 1);
            for (int y = 0; y < map.h; ++y) {
                const auto row = map.row(y);
                if (map.depth == 10)
                    for (size_t i = 1; i < bytes; i += 2)
                        if (row[i] > 3) throw Error("gain code exceeds 10 bits");
                emit(row, bytes);
            }
        } else {
            std::vector<uint8_t> row(size_t(map.w) * 3);
            for (int y = 0; y < map.h; ++y) {
                for (int x = 0; x < map.w; ++x)
                    std::fill_n(row.data() + 3*x, 3, map.row(y)[x]);
                emit(row.data(), row.size());
            }
        }
        return;
    }
    if (mode == "native-alpha" || mode == "verify-alpha") {
        check_alpha_hdr(raw, decode_map(), m, workers, mode == "verify-alpha");
        return;
    }
    const bool rgba = mode == "rgba" || mode == "rgba-time";
    auto rgb = decode(raw, nullptr, Luma420::Standard, rgba);
    auto map = decode_map();
    auto hdr = composite(rgb, map, m, workers, display);
    if (signal) {
        const auto range = std::minmax(m.base_stops, m.alt_stops);
        const double headroom = std::exp2(std::clamp(1., range.first, range.second));
        encode_signal(hdr.get(), size_t(rgb.w) * rgb.h, headroom, signal, workers);
    }
    const auto stop = Clock::now();
    auto bytes = size_t(rgb.w) * rgb.h * (rgba ? 8 : 6);
    if (mode == "hdr" || mode == "rgba") {
        emit(hdr.get(), bytes);
    } else {
        auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(stop - start).count();
        std::cout << rgb.w << ' ' << rgb.h << ' ' << bytes << ' ' << ns << '\n';
    }
}
} // namespace

int main(int argc, char** argv) try {
    const uint16_t test = 1;
    if (*reinterpret_cast<const uint8_t*>(&test) != 1) throw Error("little endian required");
    if (argc != 3) throw Error("expected 1|2|4 [oppo-|huawei-]time|rgb|map|hdr|meta or [display-|pq-|hlg-]time|hdr");
    std::string_view n(argv[1]), mode(argv[2]);
    // Grid correctness checks request an explicit worker count, including
    // opaque map and display reads. Keep timing modes on their existing path.
    const bool grid_check = mode == "grid-map" || mode == "grid-display-hdr";
    if (grid_check) mode.remove_prefix(5);
    bool display = mode == "display-hdr" || mode == "display-time";
#ifdef AVIF_GAIN_REFERENCE
    const bool rgba = mode == "display-rgba" || mode == "display-rgba-time" ||
                      mode == "display-native-alpha";
    display |= rgba;
#else
    constexpr bool rgba = false;
#endif
    const bool verify = mode == "display-verify-alpha";
    display |= verify;
    if (display) mode.remove_prefix(8);
    const int signal = mode == "pq-hdr" || mode == "pq-time" ? 16 :
                       mode == "hlg-hdr" || mode == "hlg-time" ? 18 : 0;
    if (signal) mode.remove_prefix(signal == 16 ? 3 : 4);
    bool oppo = mode.substr(0, 5) == "oppo-";
    bool huawei = mode.substr(0, 7) == "huawei-";
    if (oppo) mode.remove_prefix(5);
    if (huawei) mode.remove_prefix(7);
    if ((n != "1" && n != "2" && n != "4") ||
        (!verify && !rgba && mode != "time" && mode != "hdr" && mode != "map" && mode != "rgb" && mode != "meta"))
        throw Error("invalid argument");
    if (verify && (std::strcmp(heif_get_version(), "1.23.7") || heif_get_version_number() != LIBHEIF_NUMERIC_VERSION))
        throw Error("expected libheif 1.23.7");
    check(heif_init(nullptr));
#ifndef AVIF_GAIN_REFERENCE
    if (verify) {
        const heif_decoder_descriptor* codecs[16];
        const int count = heif_get_decoder_descriptors(heif_compression_HEVC, codecs, 16);
        bool found = false;
        for (int i = 0; i < count; ++i) {
            const char* id = heif_decoder_descriptor_get_id_name(codecs[i]);
            if (id && !std::strcmp(id, "libde265")) found = true;
        }
        if (!found) throw Error("missing libde265 decoder");
    }
#endif
    run(n.front() - '0', mode, oppo, huawei, display || signal, signal, grid_check);
    heif_deinit();
    if (std::fflush(stdout)) throw Error("flush failed");
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
