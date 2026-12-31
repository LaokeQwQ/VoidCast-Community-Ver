// Check only the app launched from the copied bundle on the CI runner.
import AppKit
import Metal

guard CommandLine.arguments.count == 3 else { exit(2) }
guard MTLCreateSystemDefaultDevice() != nil else {
    print("NO_METAL")
    exit(0)
}
let app = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let home = CommandLine.arguments[2]
let config = NSWorkspace.OpenConfiguration()
config.createsNewApplicationInstance = true
config.activates = false
config.environment = ["VOIDCAST_STUDIO_HOME": home, "PATH": "/usr/bin:/bin:/usr/sbin:/sbin"]
var launched: NSRunningApplication?
var error: Error?
NSWorkspace.shared.openApplication(at: app, configuration: config) { value, failure in
    launched = value
    error = failure
}
func tick() {
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.1))
}
let deadline = Date(timeIntervalSinceNow: 40)
while launched == nil && error == nil && Date() < deadline { tick() }
guard let target = launched, target.bundleURL?.standardizedFileURL == app.standardizedFileURL else {
    print("Cannot launch the copied app: \(String(describing: error))")
    exit(3)
}
func hasStudioWindow(_ owner: pid_t) -> Bool {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], 0) as? [[String:Any]] ?? []
    for entry in list {
        guard let pid = entry[kCGWindowOwnerPID as String] as? Int32,
              pid == owner,
              let bounds = entry[kCGWindowBounds as String] as? [String:Any],
              let width = bounds["Width"] as? Double,
              let height = bounds["Height"] as? Double else { continue }
        if width >= 900 && height >= 520 { return true }
    }
    return false
}
var frames = 0
while !target.isTerminated && Date() < deadline && frames < 30 {
    tick()
    frames = target.isFinishedLaunching && hasStudioWindow(target.processIdentifier) ? frames + 1 : 0
}
let ok = frames == 30 && !target.isTerminated

// Follow the native Practice menu's child path too. The operator's window
// must stay open while each lesson launches and closes in its own process.
let contents = app.appendingPathComponent("Contents")
let lessons = contents.appendingPathComponent("Resources/Lessons")
let studio = contents.appendingPathComponent("MacOS/voidcast-studio")
func checkLesson(_ name: String, parent: NSRunningApplication) throws -> Bool {
    let file = lessons.appendingPathComponent(name).appendingPathComponent(name + ".voidshow")
    guard FileManager.default.fileExists(atPath: file.path) else { return false }
    let lesson = Process()
    lesson.executableURL = studio
    lesson.arguments = ["--practice=" + file.path]
    lesson.environment = ["VOIDCAST_STUDIO_HOME": home, "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
                          "HOME": NSHomeDirectory(), "TMPDIR": NSTemporaryDirectory()]
    lesson.standardInput = FileHandle.nullDevice
    lesson.standardOutput = FileHandle.nullDevice
    lesson.standardError = FileHandle.standardError
    try lesson.run()
    let pid = lesson.processIdentifier
    defer { if lesson.isRunning { lesson.terminate() } }
    var stable = 0
    let until = Date(timeIntervalSinceNow: 40)
    while lesson.isRunning && !parent.isTerminated && Date() < until && stable < 20 {
        tick()
        stable = hasStudioWindow(pid) ? stable + 1 : 0
    }
    guard stable == 20 && lesson.isRunning && !parent.isTerminated,
          let copy = NSRunningApplication(processIdentifier: pid) else { return false }
    copy.terminate()
    let closeBy = Date(timeIntervalSinceNow: 8)
    while lesson.isRunning && Date() < closeBy { tick() }
    guard !lesson.isRunning && !parent.isTerminated else { return false }
    return true
}
var practiceOK = false
if ok {
    do {
        practiceOK = try checkLesson("随拍光球", parent: target) && checkLesson("潮汐练习室", parent: target)
    } catch {
        print("Cannot launch a practice copy: \(error)")
    }
}
if !target.isTerminated {
    target.terminate()
    let until = Date(timeIntervalSinceNow: 4)
    while !target.isTerminated && Date() < until { tick() }
    if !target.isTerminated { target.forceTerminate() }
}
guard ok else { print("Expected a stable Studio window"); exit(4) }
guard practiceOK else { print("Could not verify both practice windows"); exit(5) }
print("WINDOW_OPEN")
