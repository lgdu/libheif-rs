// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <vector>

namespace {
using Bytes = std::vector<uint8_t>;
using Clock = std::chrono::steady_clock;
struct BenchError : std::runtime_error {
    using std::runtime_error::runtime_error;
};

constexpr auto preset = "medium";
constexpr int av1_speed = 6;

template<class T, class Release>
auto own(T* ptr, Release release) {
    if (!ptr) throw BenchError("allocation failed");
    return std::unique_ptr<T, Release>(ptr, release);
}

Bytes read_input() {
    struct stat st{};
    if (fstat(STDIN_FILENO, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size <= 0) {
        throw BenchError("expected nonempty regular input");
    }
    Bytes data(static_cast<size_t>(st.st_size));
    if (std::fread(data.data(), 1, data.size(), stdin) != data.size()) {
        throw BenchError("failed to read full input");
    }
    return data;
}

// Only the untimed preparation pass exports pixels or an encoded fixture.
void emit(int fd, const uint8_t* data, size_t size) {
    while (size) {
        auto n = write(fd, data, size);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) throw BenchError("failed to write temporary fixture");
        data += n;
        size -= static_cast<size_t>(n);
    }
}

struct PluginStats {
    Clock::duration elapsed{};
    long entry_kib = 0;
    long exit_kib = 0;
};

struct BenchResult {
    int width;
    int height;
    size_t output_bytes;
    Clock::duration time;
    PluginStats plugin{};
};

struct Task {
    std::string name;
    int threads, quality, width, height, fd;
    std::string mode;

    explicit Task(char** argv)
        : name(argv[1]), threads(std::stoi(argv[2])), quality(std::stoi(argv[3])),
          width(std::stoi(argv[4])), height(std::stoi(argv[5])), fd(std::stoi(argv[6])),
          mode(argv[7] ? argv[7] : "rgb") {
        if (threads < 1 || threads > 64 || quality < 0 || quality > 100 ||
            (name != "heic-encode" && name != "heic-decode" &&
             name != "avif-encode" && name != "avif-decode")) {
            throw BenchError("invalid worker arguments");
        }
        if (wide_rgb()) {
            if (encoding() || width <= 0 || height <= 0 ||
                static_cast<uint64_t>(width) * height > 142606336) {
                throw BenchError("invalid wide RGB decode request");
            }
        } else if (mode == "verify420" || mode == "verify-native" || planar_output()) {
            if (encoding() || (!planar_output() && fd < 0) || width <= 0 || height <= 0 ||
                static_cast<uint64_t>(width) * height > 142606336) {
                throw BenchError("invalid planar decode request");
            }
        } else if (rgba8() && !encoding()) {
            // An untimed probe may discover the dimensions from the file.
            if (lossless() || ((width || height) && (width <= 0 || height <= 0 ||
                static_cast<uint64_t>(width) * height > 142606336))) {
                throw BenchError("invalid RGBA decode request");
            }
        } else if (!native_format().empty() || mode == "rgb-lossless" || rgba8()) {
            if (!encoding() || width <= 0 || height <= 0 ||
                static_cast<uint64_t>(width) * height > 142606336) {
                throw BenchError("invalid encode request");
            }
        } else if (heic_fixture()) {
            if (name != "heic-encode" || fd < 0 || width <= 0 || height <= 0 ||
                static_cast<uint64_t>(width) * height > 142606336) {
                throw BenchError("invalid HEIC fixture request");
            }
        } else if (mode == "limited") {
            if (!encoding() || fd < 0 || width <= 0 || height <= 0 ||
                static_cast<uint64_t>(width) * height > 142606336) {
                throw BenchError("invalid limited-range fixture request");
            }
        } else if (mode != "rgb" && (width < 64 || height < 64 || width % 2 || height % 2 ||
                             static_cast<uint64_t>(width) * height > 142606336)) {
            throw BenchError("diagnostics require even dimensions of at least 64 and at most 142606336 pixels");
        }
    }

    bool planar_output() const { return mode == "planar" || mode == "alpha-planar"; }
    bool planar_alpha() const { return mode.compare(0, 6, "alpha-") == 0; }
    bool rgba8() const { return mode == "rgba" || mode == "rgba-lossless"; }
    bool wide_rgb() const {
        return mode == "rgb-le" || mode == "rgb-be" || mode == "rgba-le" || mode == "rgba-be";
    }
    std::string_view native_format() const {
        std::string_view fmt(mode);
        // Keep the original unprefixed 420 requests. Prefix all new modes
        // to distinguish measured encodes from HEIC fixture generation.
        const bool prefixed = fmt.substr(0, 7) == "native-" || planar_alpha();
        if (prefixed) fmt.remove_prefix(planar_alpha() ? 6 : 7);
        constexpr std::string_view suffix = "-lossless";
        if (fmt.size() >= suffix.size() && fmt.substr(fmt.size() - suffix.size()) == suffix) {
            fmt.remove_suffix(suffix.size());
        }
        if (!prefixed && fmt != "yuv420p" && fmt != "yuv420p10le") return {};
        if (fmt == "gray" || fmt == "gray10le" || fmt == "gray12le" ||
            fmt == "yuv420p" || fmt == "yuv420p10le" || fmt == "yuv420p12le" ||
            fmt == "yuv422p" || fmt == "yuv422p10le" || fmt == "yuv422p12le" ||
            fmt == "yuv444p" || fmt == "yuv444p10le" || fmt == "yuv444p12le") {
            return fmt;
        }
        return {};
    }
    bool lossless() const {
        return mode.find("-lossless") != std::string::npos;
    }
    bool heic_fixture() const {
        return mode == "main10" || mode == "main10-limited" ||
               mode == "420" || mode == "420-limited" ||
               mode == "gray" || mode == "gray-limited" ||
               mode == "gray10" || mode == "gray10-limited" ||
               mode == "422" || mode == "422-limited" ||
               mode == "422p10" || mode == "422p10-limited" ||
               mode == "444" || mode == "444-limited" ||
               mode == "444p10" || mode == "444p10-limited" ||
               mode == "gray12" || mode == "gray12-limited" ||
               mode == "420p12" || mode == "420p12-limited" ||
               mode == "422p12" || mode == "422p12-limited" ||
               mode == "444p12" || mode == "444p12-limited";
    }
    bool hevc() const { return name.compare(0, 4, "heic") == 0; }
    bool encoding() const { return name.compare(5, 6, "encode") == 0; }
    size_t i420_size() const { return static_cast<size_t>(width) * height * 3 / 2; }
};

int launch(int argc, char** argv, BenchResult (*operation)(const Task&), void (*info)() = nullptr) try {
    if (info && argc == 2 && std::string(argv[1]) == "info") {
        info();
        return 0;
    }
    if (argc != 7 && argc != 8) throw BenchError("use run.py to invoke the worker");
    // Fork from a small, single-threaded native launcher before loading any
    // input. The Python controller's RSS and preparation jobs never count.
    const auto pid = fork();
    if (pid < 0) throw BenchError("fork failed");
    if (pid == 0) {
        const auto result = operation(Task(argv));
        const auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(result.time).count();
        const auto plugin_ns = std::chrono::duration_cast<std::chrono::nanoseconds>(
            result.plugin.elapsed).count();
        std::cout << result.width << ' ' << result.height << ' ' << result.output_bytes
                  << ' ' << ns << ' ' << plugin_ns << ' ' << result.plugin.entry_kib
                  << ' ' << result.plugin.exit_kib << std::endl;
        return 0;
    }
    rusage usage{};
    int status = 0;
    while (wait4(pid, &status, 0, &usage) < 0) {
        if (errno != EINTR) throw BenchError("wait4 failed");
    }
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        if (WIFSIGNALED(status)) throw BenchError("worker signal " + std::to_string(WTERMSIG(status)));
        return 1;
    }
    std::cout << usage.ru_maxrss << '\n';
    return 0;
} catch (const BenchError& ex) {
    // Only our own fixed messages and error codes belong on the control channel.
    std::cout << "error\t" << ex.what() << '\n';
    return 1;
} catch (const std::exception&) {
    std::cout << "error\tworker exception\n";
    return 1;
}
} // namespace
