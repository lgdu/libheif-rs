// SPDX-License-Identifier: LGPL-3.0-or-later
// Ask macOS to convert floating-point RGB without a window or an attached panel.
// argv: ICC path, named profile or "file", intent, direction. Binary triples in/out.
#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

static CGColorSpaceRef space(const char *path, const char *name) {
    if (strcmp(name, "file") == 0) {
        FILE *f = fopen(path, "rb");
        assert(f && fseek(f, 0, SEEK_END) == 0);
        long n = ftell(f);
        assert(n > 0 && n <= 4194304);
        rewind(f);
        CFMutableDataRef data = CFDataCreateMutable(NULL, n);
        CFDataSetLength(data, n);
        assert(fread(CFDataGetMutableBytePtr(data), 1, n, f) == (size_t)n);
        fclose(f);
        CGColorSpaceRef profile = CGColorSpaceCreateWithICCData(data);
        CFRelease(data);
        return profile;
    }
    CFStringRef label = strcmp(name, "sRGB") == 0 ? kCGColorSpaceSRGB : kCGColorSpaceDisplayP3;
    CGColorSpaceRef profile = CGColorSpaceCreateWithName(label);
    assert(profile);
    CFDataRef data = CGColorSpaceCopyICCData(profile);
    assert(data);
    FILE *f = fopen(path, "wb");
    size_t n = (size_t)CFDataGetLength(data);
    assert(f && n && fwrite(CFDataGetBytePtr(data), 1, n, f) == n);
    assert(fclose(f) == 0);
    CFRelease(data);
    return profile;
}

int main(int argc, char **argv) {
    assert(argc == 5 && sizeof(CGFloat) == sizeof(double));
    CGColorSpaceRef linear = CGColorSpaceCreateWithName(kCGColorSpaceExtendedLinearITUR_2020);
    CGColorSpaceRef device = space(argv[1], argv[2]);
    assert(linear);
    if (!device) {
        // Distinguish a system refusal to import ICC data from a conversion error.
        CGColorSpaceRelease(linear);
        return 77;
    }
    assert(CGColorSpaceGetNumberOfComponents(device) == 3);
    CGColorRenderingIntent intent = strcmp(argv[3], "1") == 0 ? kCGRenderingIntentRelativeColorimetric
                                                              : kCGRenderingIntentAbsoluteColorimetric;
    int from = strcmp(argv[4], "source") == 0;
    CGFloat rgb[4] = {0, 0, 0, 1};
    while (fread(rgb, sizeof(CGFloat), 3, stdin) == 3) {
        CGColorRef color = CGColorCreate(from ? device : linear, rgb);
        assert(color);
        CGColorRef converted =
            CGColorCreateCopyByMatchingToColorSpace(from ? linear : device, intent, color, NULL);
        assert(converted && CGColorGetNumberOfComponents(converted) == 4);
        const CGFloat *p = CGColorGetComponents(converted);
        for (int i = 0; i < 3; ++i)
            assert(isfinite(p[i]));
        if (fwrite(p, sizeof(CGFloat), 3, stdout) != 3)
            return 1;
        CGColorRelease(converted);
        CGColorRelease(color);
    }
    CGColorSpaceRelease(linear);
    CGColorSpaceRelease(device);
    return ferror(stdin) || ferror(stdout);
}
