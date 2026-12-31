// SPDX-License-Identifier: LGPL-3.0-or-later
// Independent reference using OpenJPH's own reconstruction dimensions.
#include <cstdio>
#include <algorithm>
#include <cstdlib>
#include <fstream>
#include <vector>
#include <iterator>
#include <openjph/ojph_mem.h>
#include <openjph/ojph_file.h>
#include <openjph/ojph_codestream.h>
#include <openjph/ojph_params.h>

int main(int argc, char **argv) try {
    if (argc != 3)
        return 2;
    std::ifstream raw(argv[1], std::ios::binary);
    std::vector<ojph::ui8> bytes{std::istreambuf_iterator<char>(raw), std::istreambuf_iterator<char>()};
    if (bytes.empty())
        return 3;
    const unsigned d = std::atoi(argv[2]);
    ojph::mem_infile src;
    src.open(bytes.data(), bytes.size());
    ojph::codestream cs;
    cs.read_headers(&src);
    const auto cod = cs.access_cod();
    if (cod.get_num_decompositions() != 3 || d > 3)
        return 4;
    cs.restrict_input_resolution(d, d);
    cs.set_planar(true);
    cs.create();
    const auto siz = cs.access_siz();
    const auto origin = siz.get_image_offset();
    unsigned below = 0, above = 0;
    for (unsigned i = 0; i < siz.get_num_components(); ++i) {
        const unsigned w = siz.get_recon_width(i), h = siz.get_recon_height(i);
        const unsigned depth = siz.get_bit_depth(i);
        const auto sep = siz.get_downsampling(i);
        auto first = [d](unsigned start, unsigned step) { return (start + (step << d) - 1) / (step << d); };
        std::fprintf(stderr, "%s%u+%u:%ux%u.%u", i ? "," : "", first(origin.x, sep.x),
                     first(origin.y, sep.y), w, h, depth);
        for (unsigned row = 0; row < h; ++row) {
            ojph::ui32 comp;
            auto line = cs.pull(comp);
            if (!line || !line->i32 || comp != i || line->size != w)
                return 5;
            for (unsigned col = 0; col < w; ++col) {
                // At reduced resolutions the reversible low-pass coefficients
                // can exceed the final unsigned sample range. Keep both counts.
                const int sample = line->i32[col], max = (1 << depth) - 1;
                below += sample < 0;
                above += sample > max;
                const int v = std::clamp(sample, 0, max);
                std::putchar(v & 255);
                if (depth > 8)
                    std::putchar(v >> 8);
            }
        }
    }
    std::fprintf(stderr, " %u %u", below, above);
    cs.close();
    return std::ferror(stdout) ? 7 : 0;
} catch (...) {
    return 8;
}
