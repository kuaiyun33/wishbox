import AppKit
import CoreGraphics
import Foundation

let executable = "/Applications/随心百宝.app/Contents/MacOS/wishbox"
let deadline = Date().addingTimeInterval(20)
let quitting = CommandLine.arguments.contains("--quit")
var requested = false
while Date() < deadline {
    let apps = NSWorkspace.shared.runningApplications.filter { $0.executableURL?.path == executable }
    if quitting {
        if apps.isEmpty {
            print("Installed Wishbox is stopped")
            exit(0)
        }
        if !requested {
            for app in apps {
                print("Requesting installed Wishbox to quit, PID:", app.processIdentifier)
                app.terminate()
            }
            requested = true
        }
    } else if let app = apps.first(where: { $0.bundleIdentifier == "app.wishbox.desktop" }) {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        if let window = windows.first(where: {
            ($0[kCGWindowOwnerPID as String] as? Int32) == app.processIdentifier &&
            ($0[kCGWindowLayer as String] as? Int) == 0 &&
            (($0[kCGWindowBounds as String] as? [String: Double])?["Width"] ?? 0) >= 840
        }) {
            print("Bundle:", app.bundleIdentifier ?? "-", "PID:", app.processIdentifier, "window:", window[kCGWindowBounds as String] ?? "-")
            exit(0)
        }
    }
    Thread.sleep(forTimeInterval: 0.5)
}
fputs(quitting ? "Installed Wishbox did not exit\n" : "No visible installed Wishbox window\n", stderr)
exit(1)
