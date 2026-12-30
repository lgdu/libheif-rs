// SPDX-License-Identifier: LGPL-3.0-or-later
import Foundation
import CoreGraphics

@main enum Smoke {
    static func main() throws {
        let inputs: [(Int, Int, UInt64)] = [
            (1280, 854, 0x9563ad71245621e0), (64, 64, 0x9a67e30862ebb142),
            (512, 512, 0xd89e046c853540e3)
        ]
        precondition(CommandLine.arguments.count == inputs.count + 1)
        for (i, path) in CommandLine.arguments.dropFirst().enumerated() {
            let data = try Data(contentsOf: URL(fileURLWithPath: path))
            let cancelled = HeifReader.Cancellation()
            cancelled.cancel()
            do {
                _ = try HeifReader.decode(data, cancellation: cancelled)
                fatalError("Cancelled output")
            } catch is CancellationError {}
            let image = try HeifReader.decode(data, cancellation: HeifReader.Cancellation())
            precondition(image.width == inputs[i].0 && image.height == inputs[i].1)
            let rgba = image.dataProvider!.data! as Data
            let hash = rgba.reduce(UInt64(14695981039346656037)) { ($0 ^ UInt64($1)) &* 1099511628211 }
            precondition(hash == inputs[i].2)
            print("Swift", image.width, image.height, String(hash, radix: 16))
        }
        for bad in [Data(), Data([1, 2, 3])] {
            do {
                _ = try HeifReader.decode(bad)
                fatalError("Invalid data decoded")
            } catch HeifReader.Failure.invalidInput {}
        }
        print("Swift reader passed")
    }
}
