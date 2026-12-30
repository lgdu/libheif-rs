// SPDX-License-Identifier: LGPL-3.0-or-later
import CoreGraphics
import Foundation
import libheif

/// Returns the primary image as 8-bit RGBA. Call on a background thread.
/// The returned image owns its pixels independently of the input and decoder.
public enum HeifReader {
    public enum Failure: Error { case invalidInput, unavailable, decode, output }

    /// One token per decode. Calling cancel from another thread never
    /// blocks on codec work. Callbacks may run on native grid workers.
    public final class Cancellation: @unchecked Sendable {
        private let lock = NSLock()
        private var stopped = false

        public init() {}
        public func cancel() {
            lock.lock()
            stopped = true
            lock.unlock()
        }

        public var isCancelled: Bool {
            lock.lock()
            defer { lock.unlock() }
            return stopped
        }
    }

    public static func decode(_ data: Data) throws -> CGImage {
        try decode(data, cancellation: nil)
    }

    /// Throws CancellationError before publishing partial pixels. Individual
    /// codec calls may finish before the next cancellation check.
    public static func decode(_ data: Data, cancellation: Cancellation?) throws -> CGImage {
        func check() throws {
            if cancellation?.isCancelled == true { throw CancellationError() }
        }
        try check()
        guard !data.isEmpty, data.count <= 128 * 1024 * 1024 else { throw Failure.invalidInput }
        guard heif_init(nil).code == heif_error_Ok else { throw Failure.unavailable }
        defer { heif_deinit() }
        return try data.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) -> CGImage in
            guard let context = heif_context_alloc() else { throw Failure.unavailable }
            defer { heif_context_free(context) }
            guard heif_context_read_from_memory_without_copy(context, bytes.baseAddress,
                                                             bytes.count, nil).code == heif_error_Ok
            else { throw Failure.invalidInput }
            var rawHandle: OpaquePointer?
            guard heif_context_get_primary_image_handle(context, &rawHandle).code == heif_error_Ok,
                  let handle = rawHandle else { throw Failure.invalidInput }
            defer { heif_image_handle_release(handle) }
            func fits(_ w: Int32, _ h: Int32) -> Bool {
                w > 0 && h > 0 && Int64(w) * Int64(h) <= 64_000_000
            }
            guard fits(heif_image_handle_get_width(handle), heif_image_handle_get_height(handle))
            else { throw Failure.invalidInput }
            try check()
            let options = cancellation == nil ? nil : heif_decoding_options_alloc()
            defer { if let options { heif_decoding_options_free(options) } }
            if let cancellation {
                guard let options else { throw Failure.unavailable }
                options.pointee.progress_user_data = Unmanaged.passUnretained(cancellation).toOpaque()
                options.pointee.cancel_decoding = { raw in
                    guard let raw else { return 0 }
                    return Unmanaged<Cancellation>.fromOpaque(raw).takeUnretainedValue().isCancelled ? 1 : 0
                }
            }
            var rawImage: OpaquePointer?
            let resultCode = withExtendedLifetime(cancellation) {
                heif_decode_image(handle, &rawImage, heif_colorspace_RGB,
                                  heif_chroma_interleaved_RGBA, options).code
            }
            defer { if let rawImage { heif_image_release(rawImage) } }
            try check()
            guard resultCode == heif_error_Ok, let image = rawImage else { throw Failure.decode }
            var stride: Int32 = 0
            let w = heif_image_get_primary_width(image)
            let h = heif_image_get_primary_height(image)
            guard fits(w, h),
                  let src = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride),
                  stride >= w * 4 else { throw Failure.output }
            let width = Int(w), height = Int(h), rowBytes = width * 4
            var pixels = Data(count: rowBytes * height)
            try pixels.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) in
                for y in 0..<height {
                    if y % 32 == 0 { try check() }
                    buffer.baseAddress!.advanced(by: y * rowBytes).copyMemory(
                        from: src.advanced(by: y * Int(stride)), byteCount: rowBytes)
                }
            }
            let alpha: CGImageAlphaInfo = heif_image_is_premultiplied_alpha(image) != 0
                ? .premultipliedLast : .last
            guard let source = CGDataProvider(data: pixels as CFData),
                  let result = CGImage(width: width, height: height, bitsPerComponent: 8,
                                       bitsPerPixel: 32, bytesPerRow: rowBytes,
                                       space: CGColorSpaceCreateDeviceRGB(),
                                       bitmapInfo: CGBitmapInfo(rawValue: alpha.rawValue),
                                       provider: source, decode: nil, shouldInterpolate: true,
                                       intent: .defaultIntent) else { throw Failure.output }
            try check()
            return result
        }
    }
}
