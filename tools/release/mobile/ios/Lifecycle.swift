// SPDX-License-Identifier: LGPL-3.0-or-later
// Test-only UIKit host for the packaged Swift reader. Compiled with swiftc.
import UIKit

@main
final class Lifecycle: UIResponder, UIApplicationDelegate {
    var window: UIWindow?
    private let picture = UIImageView()
    private let status = UILabel()
    private let queue = DispatchQueue(label: "io.github.lgdu.heif.lifecycle")
    private let gate = DispatchSemaphore(value: 0)
    private let first = HeifReader.Cancellation()
    private enum Phase { case initial, waiting, background, checking, finished }
    private var phase = Phase.initial
    private let restart = CommandLine.arguments.contains("--restore-grid")
    private let simulatePressure = CommandLine.arguments.contains("--test-pressure")
    private let log = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("events.txt")
    private var events = ""

    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        let screen = UIWindow(frame: UIScreen.main.bounds)
        let root = UIViewController()
        root.view.backgroundColor = .systemBackground
        picture.frame = root.view.bounds
        picture.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        picture.contentMode = .scaleAspectFit
        status.frame = CGRect(x: 0, y: 72, width: screen.bounds.width, height: 48)
        status.textAlignment = .center
        root.view.addSubview(picture)
        root.view.addSubview(status)
        screen.rootViewController = root
        window = screen
        if restart {
            // A new process must reconstruct the view from the bundled input.
            // Never persist a bitmap, a file handle or a cancellation token.
            events = try! String(contentsOf: log, encoding: .utf8)
            precondition(events.hasSuffix("released preview\n"))
            record("cold start")
            phase = .background
        }
        screen.makeKeyAndVisible()
        return true
    }

    private func record(_ message: String) {
        events += message + "\n"
        status.text = message
        try! events.write(to: log, atomically: true, encoding: .utf8)
    }

    func applicationDidBecomeActive(_ application: UIApplication) {
        switch phase {
        case .initial:
            phase = .waiting
            // Keep the first request at a deterministic checkpoint until
            // UIKit has really backgrounded this instance.
            let latch = gate
            let token = first
            queue.async {
                let url = Bundle.main.url(forResource: "large", withExtension: "heic")!
                let bytes = try! Data(contentsOf: url)
                DispatchQueue.main.async { self.record("ready") }
                precondition(latch.wait(timeout: .now() + 120) == .success)
                do {
                    _ = try HeifReader.decode(bytes, cancellation: token)
                    fatalError("Published a cancelled image")
                } catch is CancellationError {
                    DispatchQueue.main.async { self.record("cancelled") }
                } catch {
                    fatalError("Wrong cancellation result: \(error)")
                }
            }
        case .background:
            phase = .checking
            // This job starts only after the old request has unwound.
            queue.async {
                let url = Bundle.main.url(forResource: "large", withExtension: "heic")!
                let bytes = try! Data(contentsOf: url)
                // Release each full-size native buffer before starting the next reader.
                if !self.restart {
                    url.path.withCString { path in
                        precondition(heif_probe_cancel(path) == 0)
                        precondition(heif_probe_cpp(path) == 0)
                    }
                    DispatchQueue.main.async { self.record("native 192 100fa22a39ccee22") }
                }
                let image = try! HeifReader.decode(bytes, cancellation: HeifReader.Cancellation())
                precondition(image.width == 8064 && image.height == 6048)
                let rgba = image.dataProvider!.data!
                precondition(CFDataGetLength(rgba) == 8064 * 6048 * 4)
                let buffer = UnsafeBufferPointer(start: CFDataGetBytePtr(rgba), count: CFDataGetLength(rgba))
                let hash = withExtendedLifetime(rgba) {
                    buffer.reduce(UInt64(14695981039346656037)) { ($0 ^ UInt64($1)) &* 1099511628211 }
                }
                precondition(hash == 0x100fa22a39ccee22)
                DispatchQueue.main.async {
                    let size = CGSize(width: 384, height: 288)
                    self.picture.image = UIGraphicsImageRenderer(size: size).image { _ in
                        UIImage(cgImage: image).draw(in: CGRect(origin: .zero, size: size))
                    }
                    self.phase = .finished
                    self.record((self.restart ? "restored" : "resumed") + " 8064x6048 100fa22a39ccee22")
                    if self.simulatePressure {
                        // Deterministic call to the delegate, not a system pressure event.
                        self.applicationDidReceiveMemoryWarning(UIApplication.shared)
                    }
                }
            }
        default:
            break
        }
    }

    func applicationDidReceiveMemoryWarning(_ application: UIApplication) {
        guard phase == .finished && picture.image != nil else { return }
        picture.image = nil
        record("released preview")
    }

    func applicationDidEnterBackground(_ application: UIApplication) {
        guard phase == .waiting else { return }
        phase = .background
        first.cancel()
        record("background")
        gate.signal()
    }
}
