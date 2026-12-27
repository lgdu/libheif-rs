// SPDX-License-Identifier: LGPL-3.0-or-later
// Test-only linker wrapper. Capture the software renderer after SDL_RenderCopy
// and before SDL_RenderPresent invalidates the backbuffer.
#include <SDL.h>
#include <array>
#include <cstdio>
#include <cstdlib>

extern "C" void __real_SDL_RenderPresent(SDL_Renderer* renderer);
extern "C" void __wrap_SDL_RenderPresent(SDL_Renderer* renderer) {
    constexpr int width = 96, height = 64;
    std::array<unsigned char, width * height * 3> rgb;
    int w, h;
    if (SDL_GetRendererOutputSize(renderer, &w, &h) || w != width || h != height ||
        SDL_RenderReadPixels(renderer, nullptr, SDL_PIXELFORMAT_RGB24, rgb.data(), width * 3)) {
        std::fprintf(stderr, "SDL output capture failed: %s\n", SDL_GetError());
        std::exit(11);
    }
    auto out = std::fopen("frames.rgb", "ab");
    if (!out || std::fwrite(rgb.data(), 1, rgb.size(), out) != rgb.size() || std::fclose(out)) {
        std::exit(12);
    }
    __real_SDL_RenderPresent(renderer);
}
