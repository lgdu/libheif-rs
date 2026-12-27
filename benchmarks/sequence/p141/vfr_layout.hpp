// SPDX-License-Identifier: LGPL-3.0-or-later
// Test-only adapter for libheif 1.23.7's sequence_vfr_durations.cc. Let
// the upstream fixture builder run unchanged once its input is one chunk.
#define rewrite_moov_keeping_offsets rewrite_single_chunk_moov
#include "sequence_file_builder.h"
#undef rewrite_moov_keeping_offsets

#include <fstream>
#include <stdexcept>
#include <string_view>

namespace seqfile {
namespace vfr_layout {
using Bytes = std::vector<uint8_t>;
struct Box {
    size_t offset;
    size_t end;
};

inline void check(bool ok) {
    if (!ok) throw std::runtime_error("unexpected three-sample VFR fixture layout");
}

inline Box find(const Bytes& file, Box parent, std::string_view type) {
    Box found{};
    for (auto p = parent.offset; p < parent.end;) {
        check(parent.end - p >= 8);
        const auto size = get32(file, p);
        check(size >= 8 && size <= parent.end - p);
        if (std::equal(type.begin(), type.end(), file.begin() + p + 4)) {
            check(!found.end);
            found = {p, p + size};
        }
        p += size;
    }
    check(found.end != 0);
    return found;
}

inline uint32_t coalesce(Bytes& file) {
    const Box root{0, file.size()};
    Box table = root;
    for (auto type : {"moov", "trak", "mdia", "minf", "stbl"}) {
        table = find(file, table, type);
        table.offset += 8;
    }
    const auto sd = find(file, table, "stsd");
    const auto sc = find(file, table, "stsc");
    const auto co = find(file, table, "stco");
    const auto sz = find(file, table, "stsz");
    check(sd.end - sd.offset >= 16 && get32(file, sd.offset + 12) == 1);
    check(co.end - co.offset >= 20);
    const auto chunks = get32(file, co.offset + 12);
    if (chunks == 1) return chunks; // Native upstream form, no changes.
    check(chunks == 3 && co.end - co.offset == 28);
    check(sc.end - sc.offset == 28);
    for (size_t i = 12; i < 28; i += 4) check(get32(file, sc.offset + i) == 1);
    check(sz.end - sz.offset == 32 && get32(file, sz.offset + 12) == 0 &&
          get32(file, sz.offset + 16) == 3);
    const auto media = find(file, root, "mdat");
    size_t next = get32(file, co.offset + 16);
    check(next >= media.offset + 8);
    for (size_t i = 0; i < 3; ++i) {
        const auto size = get32(file, sz.offset + 20 + i * 4);
        check(size > 0 && next <= media.end && size <= media.end - next);
        check(next == get32(file, co.offset + 16 + i * 4));
        next += size;
    }
    // Keep all media offsets fixed. Replace two redundant offset words
    // with an empty free box. The samples, times and descriptions stay intact.
    file[sc.offset + 23] = 3;
    file[co.offset + 3] = 20;
    file[co.offset + 15] = 1;
    constexpr uint8_t padding[] = {0, 0, 0, 8, 'f', 'r', 'e', 'e'};
    std::copy_n(padding, 8, file.begin() + co.offset + 20);
    return chunks;
}
} // namespace vfr_layout

template<class Rewrite>
bool rewrite_moov_keeping_offsets(std::vector<uint8_t>& file, Rewrite rewrite) {
    const auto chunks = vfr_layout::coalesce(file);
    if (!rewrite_single_chunk_moov(file, rewrite)) return false;
    std::ofstream audit("vfr-chunks.log", std::ios::app);
    audit << chunks << '\n';
    return audit.good();
}
} // namespace seqfile
