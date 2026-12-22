import AppKit
import AVFoundation
import CoreImage
import CoreMedia
import ImageIO
import Network
import ScreenCaptureKit

private let port: NWEndpoint.Port = 47835

// Destinations are physical Mac panels. A source can occur in any number of
// routes, but a destination must have exactly one source.
private struct DisplayPlan: Decodable, Equatable {
    let from_windows: [String]
    let to_windows: String?
    let local: [String: String]

    var macSources: Set<String> {
        var result = Set(local.values)
        if let to_windows { result.insert(to_windows) }
        return result
    }

    var destinations: [String] { from_windows + Array(local.keys) }
    var requiresVirtual: Bool { macSources.contains("@virtual") }
    var localOnly: Bool { from_windows.isEmpty && to_windows == nil }

    var reply: UInt8 {
        if from_windows.isEmpty { return 0x76 } // Mac sends
        if to_windows == nil { return 0x77 }   // Mac receives
        return 0x79
    }

    var valid: Bool {
        func physical(_ id: String) -> Bool {
            guard let number = UInt32(id) else { return false }
            return number > 0 && String(number) == id
        }
        return (!localOnly || !local.isEmpty)
            && Set(destinations).count == destinations.count
            && destinations.allSatisfy(physical)
            && macSources.allSatisfy { $0 == "@virtual" || physical($0) }
            && local.allSatisfy { $0.key != $0.value }
    }

    static func legacy(display: String, output: String?, localOnly: Bool) -> DisplayPlan? {
        if localOnly {
            guard let output, output != display else { return nil }
            return DisplayPlan(from_windows: [], to_windows: nil, local: [display: output, output: display])
        }
        if display == "@virtual" {
            return DisplayPlan(from_windows: [], to_windows: display, local: [:])
        }
        return DisplayPlan(from_windows: [output ?? display], to_windows: display,
                           local: output.map { [display: $0] } ?? [:])
    }
}

private extension NSScreen {
    var quartzID: CGDirectDisplayID? {
        (deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value
    }
    var quartzBounds: CGRect { quartzID.map(CGDisplayBounds) ?? .null }
}

private final class SwapViewer: NSPanel {
    override var canBecomeKey: Bool { false }
    private(set) var panelBounds = CGRect.null
    private var video: AVSampleBufferDisplayLayer?
    private var jpeg: NSImageView?

    convenience init(on screen: NSScreen, managed: Bool) {
        self.init(contentRect: screen.frame, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered,
                  defer: false, screen: screen)
        hidesOnDeactivate = false
        becomesKeyOnlyIfNeeded = true
        panelBounds = screen.quartzBounds
        setFrame(screen.frame, display: false)
        backgroundColor = .black
        // A later menu at the same level appears above us on the Mac and
        // also in the captured desktop. Keep managed panels above menus
        // and the Dock, while leaving the real apps focused underneath.
        level = managed ? .screenSaver : .floating
        if managed {
            canHide = false
            animationBehavior = .none
            hasShadow = false
            // Fullscreen video creates a new Space. Moving on activation
            // leaves this non-key viewer on the previous desktop. Keep its
            // frame on the assigned panel across other apps' Spaces instead.
            var behavior: NSWindow.CollectionBehavior = [
                .canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle
            ]
            if #available(macOS 13.0, *) { behavior.insert(.canJoinAllApplications) }
            collectionBehavior = behavior
        } else {
            collectionBehavior = [.fullScreenAuxiliary, .moveToActiveSpace]
        }
        isReleasedWhenClosed = false
        ignoresMouseEvents = true
    }

    func display(_ sample: CMSampleBuffer) {
        if video == nil {
            let layer = AVSampleBufferDisplayLayer()
            layer.videoGravity = .resizeAspect
            let view = NSView(frame: CGRect(origin: .zero, size: frame.size))
            view.layer = layer
            view.wantsLayer = true
            contentView = view
            video = layer
        }
        video?.displayLatest(sample)
    }

    func display(_ image: NSImage) {
        if jpeg == nil {
            let view = NSImageView()
            view.imageScaling = .scaleProportionallyUpOrDown
            contentView = view
            jpeg = view
        }
        jpeg?.image = image
    }
}

private extension AVSampleBufferDisplayLayer {
    func displayLatest(_ sample: CMSampleBuffer) {
        if #available(macOS 14.0, *) {
            let renderer = sampleBufferRenderer
            if renderer.status == .failed { renderer.flush() }
            if renderer.isReadyForMoreMediaData { renderer.enqueue(sample) }
        } else {
            if status == .failed { flush() }
            if isReadyForMoreMediaData { enqueue(sample) }
        }
    }
}

// One capture per source. Each local clone consumes the same GPU buffer and
// only the optional Windows output incurs encoding or network traffic.
private final class ScreenFrames: NSObject, SCStreamOutput {
    let layers: [AVSampleBufferDisplayLayer]
    let network: FrameOutput?

    init(layers: [AVSampleBufferDisplayLayer], network: FrameOutput?) {
        self.layers = layers
        self.network = network
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
                of type: SCStreamOutputType) {
        guard type == .screen, let buffer = sampleBuffer.imageBuffer else { return }
        for layer in layers { layer.displayLatest(sampleBuffer) }
        network?.offer(buffer)
    }
}

@MainActor
private final class LocalPanel {
    let source: CGRect
    let window: SwapViewer
    let layer = AVSampleBufferDisplayLayer()
    let captureScale: CGFloat
    private let pointer = NSImageView(image: NSCursor.arrow.image)
    private let image: CGRect

    init(from screen: NSScreen, to output: NSScreen) {
        source = screen.quartzBounds
        let rect = output.frame
        let scale = min(rect.width / source.width, rect.height / source.height)
        captureScale = min(screen.backingScaleFactor, max(1, scale * output.backingScaleFactor))
        image = CGRect(x: (rect.width - source.width * scale) / 2,
                       y: (rect.height - source.height * scale) / 2,
                       width: source.width * scale, height: source.height * scale)
        window = SwapViewer(on: output, managed: true)
        let content = NSView(frame: CGRect(origin: .zero, size: rect.size))
        let video = NSView(frame: content.bounds)
        layer.videoGravity = .resizeAspect
        video.layer = layer
        video.wantsLayer = true
        content.addSubview(video)
        pointer.isHidden = true
        content.addSubview(pointer)
        window.contentView = content
    }

    func movePointer(_ point: CGPoint?) {
        guard let p = point, source.contains(p) else { pointer.isHidden = true; return }
        let hot = NSCursor.arrow.hotSpot
        pointer.setFrameOrigin(CGPoint(
            x: image.minX + (p.x - source.minX) * image.width / source.width - hot.x,
            y: image.maxY - (p.y - source.minY) * image.height / source.height - pointer.frame.height + hot.y))
        pointer.isHidden = false
    }
}

// A background viewer must leave keyboard focus with the application being
// controlled. Opt only our own WindowServer connection into cursor control.
private func backgroundCursor(_ enable: Bool) -> Bool {
    typealias Current = @convention(c) () -> Int32
    typealias SetProperty = @convention(c) (Int32, Int32, CFString, CFBoolean) -> Int32
    typealias DockOverride = @convention(c) (Int32, Int32) -> Void
    let global = UnsafeMutableRawPointer(bitPattern: -2)
    guard let get = dlsym(global, "CGSMainConnectionID") ?? dlsym(global, "_CGSDefaultConnection"),
          let set = dlsym(global, "CGSSetConnectionProperty") else { return false }
    let id = unsafeBitCast(get, to: Current.self)()
    guard id != 0 else { return false }
    // The Dock can make the native pointer visible over icons while the
    // Quartz hide count is nonzero. Scope this optional, private override
    // to our connection, from just before a hide until its matching show.
    let dock = (dlsym(global, "CGSSetDockCursorOverride") ?? dlsym(global, "SLSSetDockCursorOverride"))
        .map { unsafeBitCast($0, to: DockOverride.self) }
    if !enable { dock?(id, 0) }
    let permitted = unsafeBitCast(set, to: SetProperty.self)(
        id, id, "SetsCursorInBackground" as CFString, enable ? kCFBooleanTrue : kCFBooleanFalse) == 0
    if enable && permitted { dock?(id, 1) }
    return permitted
}

// CGDisplayHideCursor is session-wide and reference counted. Keep one owner
// for our hide and always balance it, including on profile changes and stop.
// The receiver posts top-down Quartz events. A Cocoa frame hit test reverses
// which side owns the exact seam between two vertically stacked displays.
private final class NativeCursor {
    private let queue = DispatchQueue(label: "okom.cursor", qos: .userInteractive)
    private var timer: DispatchSourceTimer?
    private var areas: [CGRect] = []
    private var everywhere = false
    private var hidden = false

    // This historical visibility query is optional. It can detect when the
    // system has made the pointer visible again while our hide is outstanding.
    private static let visible = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGCursorIsVisible")
        .map { unsafeBitCast($0, to: (@convention(c) () -> Int32).self) }

    func watch(_ covered: [CGRect], everywhere: Bool) {
        queue.sync {
            self.areas = covered
            self.everywhere = everywhere
            refresh()
            if covered.isEmpty && !everywhere && !hidden {
                timer?.cancel()
                timer = nil
            } else if timer == nil {
                // Don't wait for AppKit's drawing, event tracking or video
                // decoding to finish before hiding at a monitor crossing.
                let source = DispatchSource.makeTimerSource(queue: queue)
                source.schedule(deadline: .now() + .milliseconds(6), repeating: .milliseconds(6),
                                leeway: .milliseconds(1))
                source.setEventHandler { [weak self] in
                    guard let self else { return }
                    self.refresh()
                    if self.areas.isEmpty && !self.everywhere && !self.hidden {
                        self.timer?.cancel()
                        self.timer = nil
                    }
                }
                timer = source
                source.resume()
            }
        }
    }

    private func refresh() {
        var shouldHide = everywhere
        if !shouldHide && !areas.isEmpty {
            guard let position = CGEvent(source: nil)?.location else { return }
            shouldHide = areas.contains { $0.contains(position) }
        }
        if shouldHide && hidden {
            // WindowServer can restore a hidden pointer during rapid motion.
            // Check on each sample so a transient restoration cannot persist
            // for several video frames. Never stack hide counts.
            guard let visible = Self.visible, visible() != 0 else { return }
        }
        if hidden {
            guard CGDisplayShowCursor(CGMainDisplayID()) == .success else { return }
            hidden = false
            if !shouldHide { _ = backgroundCursor(false) }
        }
        if shouldHide {
            _ = backgroundCursor(true)
            hidden = CGDisplayHideCursor(CGMainDisplayID()) == .success
            if !hidden { _ = backgroundCursor(false) }
        }
    }
}

// Coordinates refer to the Mac image in the remote viewer. The capture
// source excludes all OKOM windows and has no cursor or selection overlay.
private struct RegionCapture: Decodable {
    struct Corner: Decodable { let x: UInt16; let y: UInt16 }
    let session: UUID
    let start: Corner
    let end: Corner
    let clipboard: Bool

    func crop(width: Int, height: Int) -> CGRect? {
        guard width > 0, height > 0 else { return nil }
        func pixel(_ value: UInt16, _ length: Int) -> Int {
            (Int(value) * (length - 1) + 32767) / 65535
        }
        let left = pixel(min(start.x, end.x), width)
        let right = pixel(max(start.x, end.x), width)
        let top = pixel(min(start.y, end.y), height)
        let bottom = pixel(max(start.y, end.y), height)
        guard right > left, bottom > top else { return nil }
        // Core Image's origin is at the lower left.
        return CGRect(x: left, y: height - 1 - bottom,
                      width: right - left + 1, height: bottom - top + 1)
    }
}

private final class FrameOutput {
    let context = CIContext()
    let color = CGColorSpace(name: CGColorSpace.sRGB)!
    private let output: (Data?, Double) -> Void
    private let encoder: HardwareEncoder?
    private let arrow: CIImage?
    private let hotspot: CGPoint
    private let lock = NSLock()
    private let queue = DispatchQueue(label: "okom.encode", qos: .userInteractive)
    private var latest: CVPixelBuffer?
    private var dirty = false
    private var ready = false
    private var pointer: CGPoint?

    init(encoder: HardwareEncoder?, output: @escaping (Data?, Double) -> Void) {
        self.encoder = encoder
        self.output = output
        let cursor = NSCursor.arrow
        hotspot = cursor.hotSpot
        arrow = cursor.image.cgImage(forProposedRect: nil, context: nil, hints: nil).map(CIImage.init(cgImage:))
    }

    // Never queue a buffer per viewer or per mouse sample. One last buffer
    // lets a software cursor move even while the source desktop is static.
    func setPointer(_ position: CGPoint?) {
        lock.lock()
        defer { lock.unlock() }
        guard position != pointer else { return }
        pointer = position
        dirty = true
        schedule()
    }

    func offer(_ buffer: CVPixelBuffer) {
        lock.lock()
        defer { lock.unlock() }
        latest = buffer
        dirty = true
        schedule()
    }

    func capture(_ region: RegionCapture, completion: @escaping (Data?) -> Void) {
        lock.lock()
        let buffer = latest
        lock.unlock()
        guard let buffer, let crop = region.crop(width: CVPixelBufferGetWidth(buffer),
                                                height: CVPixelBufferGetHeight(buffer)) else {
            completion(nil)
            return
        }
        DispatchQueue.global(qos: .userInitiated).async { [context, color] in
            let picture = CIImage(cvPixelBuffer: buffer).cropped(to: crop)
            let png = context.pngRepresentation(of: picture, format: .RGBA8, colorSpace: color)
            DispatchQueue.main.async { completion(png) }
        }
    }

    // Do not discard compressed P-frames. Credit returns after the socket
    // accepts the last access unit, so only raw captures can be coalesced.
    func readyForNextFrame() {
        lock.lock()
        defer { lock.unlock() }
        ready = true
        schedule()
    }

    private func schedule() {
        guard ready, dirty, let current = latest else { return }
        ready = false
        dirty = false
        let position = pointer
        queue.async { [weak self] in
            guard let self else { return }
            let start = ProcessInfo.processInfo.systemUptime
            let data = autoreleasepool { self.encode(current, pointer: position) }
            self.output(data, ProcessInfo.processInfo.systemUptime - start)
        }
    }

    private func addPointer(to image: CIImage, at position: CGPoint?) -> CIImage {
        guard let position, let arrow else { return image }
        let scale = 20 / max(arrow.extent.width, arrow.extent.height)
        let icon = arrow.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let x = image.extent.width * position.x - hotspot.x
        let y = image.extent.height * position.y - icon.extent.height + hotspot.y
        return icon.transformed(by: CGAffineTransform(translationX: x, y: y))
            .composited(over: image).cropped(to: image.extent)
    }

    private func encode(_ pixelBuffer: CVPixelBuffer, pointer: CGPoint?) -> Data? {
        if let encoder, pointer == nil,
           CVPixelBufferGetWidth(pixelBuffer) == encoder.width,
           CVPixelBufferGetHeight(pixelBuffer) == encoder.height {
            return encoder.encode(pixelBuffer)
        }
        var picture = CIImage(cvPixelBuffer: pixelBuffer)
        if let encoder {
            guard let target = encoder.newBuffer() else { return nil }
            let scaled = picture.transformed(by: CGAffineTransform(
                scaleX: CGFloat(encoder.width) / picture.extent.width,
                y: CGFloat(encoder.height) / picture.extent.height))
            context.render(addPointer(to: scaled, at: pointer), to: target,
                           bounds: CGRect(x: 0, y: 0, width: encoder.width, height: encoder.height),
                           colorSpace: color)
            return encoder.encode(target)
        }
        // A Retina clone may need higher resolution than the wire format.
        let scale = min(1, 1920 / picture.extent.width, 1080 / picture.extent.height)
        if scale < 1 {
            picture = picture.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
            picture = picture.cropped(to: CGRect(x: 0, y: 0, width: floor(picture.extent.width),
                                                  height: floor(picture.extent.height)))
        }
        let image = addPointer(to: picture, at: pointer)
        let quality = CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String)
        guard let jpeg = context.jpegRepresentation(of: image, colorSpace: color, options: [quality: 0.90]),
              !jpeg.isEmpty, jpeg.count <= maxFrameBytes else { return nil }
        return jpeg
    }
}

private struct VideoStats {
    var frames = 0
    var bytes = 0
    var seconds = 0.0

    mutating func add(_ data: Data, seconds: Double) {
        frames += 1
        bytes += data.count
        self.seconds += seconds
    }

    var milliseconds: Double { frames == 0 ? 0 : seconds * 1000 / Double(frames) }
}

private enum DecodedFrame {
    case jpeg(CGImage)
    case video(CMSampleBuffer, Int, Int)

    static func decode(_ data: Data, using decoder: HardwareDecoder?) -> DecodedFrame? {
        if let decoder {
            guard let pixel = decoder.decode(data) else { return nil }
            var format: CMVideoFormatDescription?
            var sample: CMSampleBuffer?
            var timing = CMSampleTimingInfo(duration: .invalid,
                presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
            guard CMVideoFormatDescriptionCreateForImageBuffer(allocator: nil, imageBuffer: pixel,
                      formatDescriptionOut: &format) == noErr, let format,
                  CMSampleBufferCreateReadyWithImageBuffer(allocator: nil, imageBuffer: pixel,
                      formatDescription: format, sampleTiming: &timing, sampleBufferOut: &sample) == noErr,
                  let sample else { return nil }
            // Display IOSurfaces directly, without a CPU RGB conversion or
            // a playback clock accumulating presentation delay.
            if let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
               let entry = CFArrayGetValueAtIndex(attachments, 0) {
                CFDictionarySetValue(unsafeBitCast(entry, to: CFMutableDictionary.self),
                    Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                    Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
            }
            return .video(sample, CVPixelBufferGetWidth(pixel), CVPixelBufferGetHeight(pixel))
        }
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = info[kCGImagePropertyPixelWidth] as? Int, (1...1920).contains(width),
              let height = info[kCGImagePropertyPixelHeight] as? Int, (1...1080).contains(height)
        else { return nil }
        let options = [kCGImageSourceShouldCacheImmediately: true] as CFDictionary
        return CGImageSourceCreateImageAtIndex(source, 0, options).map(DecodedFrame.jpeg)
    }
}

@MainActor
private final class SwapApp: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private struct Request: Decodable, Equatable {
        let peer: String
        let codec: String?
        let display: String?
        let show_cursor: Bool
        let output: String?
        let local_only: Bool?
        let virtual_size: [UInt32]?
        let plan: DisplayPlan?

        var routes: DisplayPlan? {
            if let plan { return plan }
            guard let display else { return nil }
            return DisplayPlan.legacy(display: display, output: output, localOnly: local_only == true)
        }
    }

    private let picker = NSPopUpButton()
    private let status = NSTextField(wrappingLabelWithString: "Select the Mac display you want to swap.")
    private let start = NSButton(title: "Start Swap", target: nil, action: nil)
    private let stopButton = NSButton(title: "Stop", target: nil, action: nil)
    private let decodeQueue = DispatchQueue(label: "okom.decode", qos: .userInteractive)
    private var pendingDecode: Data?
    private var decoding = false
    private var decoder: HardwareDecoder?
    private var codec = WireCodec.jpeg
    private var retryWithJPEG = false
    private var videoFailed = false
    private var extendedHandshake: Bool {
        guard let name = request?.codec else { return false }
        return ["auto", "h264", "hevc"].contains(name)
    }
    private var sendStats = VideoStats()
    private var receiveStats = VideoStats()
    private var statsStart: TimeInterval = 0
    private var chooser: NSWindow?
    private var viewers: [SwapViewer] = []
    private var panels: [LocalPanel] = []
    private var starting = false
    private var virtualID: CGDirectDisplayID = 0
    private var streaming = false
    private var sourceFrame: CGRect?
    private var listener: NWListener?
    private var connection: NWConnection?
    private var streams: [(stream: SCStream, frames: ScreenFrames)] = []
    private var frameOutput: FrameOutput?
    private var displays: [(id: CGDirectDisplayID, screen: NSScreen)] = []
    private var session = UUID()
    private var displayLease: Timer?
    private var requestTimer: Timer?
    private var nextHeartbeat = TimeInterval.zero
    private var progress: NSPanel?
    private var request: Request?
    private var managedSession = CommandLine.arguments.contains("--managed")
    private var lastPermissionAttempt: Request?
    private var capturedArea: [String: Int]?
    private var incomingVideoSize: (width: Int, height: Int)?
    private var nextInputLease = Date.distantPast
    private var cursorTimer: Timer?
    private var nextRegionCheck = TimeInterval.zero
    private var capturingRegion = false
    private var regionURL: URL { state.appendingPathComponent("screen-swap-region.json") }
    private let nativeCursor = NativeCursor()
    private var pointerMode = "local"
    private let state = ProcessInfo.processInfo.environment["OKOM_STATE"].map {
        URL(fileURLWithPath: $0, isDirectory: true)
    } ?? FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/one-keyboard-one-mouse", isDirectory: true)
    private var leaseURL: URL { state.appendingPathComponent("screen-swap-target.json") }
    private var inputURL: URL { state.appendingPathComponent("screen-swap-input.json") }
    private var localURL: URL { state.appendingPathComponent("screen-swap-local.json") }
    private var codecURL: URL { state.appendingPathComponent("screen-swap-codec.json") }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(spaceChanged(_:)),
            name: NSWorkspace.activeSpaceDidChangeNotification, object: nil)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 460, height: 232),
                              styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = "OKOM Display Swap"
        window.delegate = self
        let title = NSTextField(labelWithString: "Swap one display")
        title.font = .systemFont(ofSize: 23, weight: .semibold)
        let label = NSTextField(labelWithString: "Mac display")
        label.font = .systemFont(ofSize: 13, weight: .medium)
        start.target = self
        start.action = #selector(begin)
        stopButton.target = self
        stopButton.action = #selector(stop)
        start.keyEquivalent = "\r"
        stopButton.isEnabled = false
        let buttons = NSStackView(views: [start, stopButton])
        buttons.orientation = .horizontal
        let content = NSStackView(views: [title, label, picker, status, buttons])
        content.orientation = .vertical
        content.alignment = .leading
        content.spacing = 12
        content.edgeInsets = NSEdgeInsets(top: 24, left: 24, bottom: 20, right: 24)
        window.contentView = content
        picker.widthAnchor.constraint(greaterThanOrEqualToConstant: 280).isActive = true
        status.preferredMaxLayoutWidth = 405
        reloadDisplays()
        chooser = window
        window.center()
        pollRequest()
        if request == nil && !managedSession {
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
        requestTimer = Timer.scheduledTimer(withTimeInterval: 0.15, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.pollRequest() }
        }
    }

    private func reloadDisplays() {
        displays = NSScreen.screens.compactMap { screen in
            guard let number = screen.quartzID, CGDisplayIsActive(number) != 0,
                  CGDisplayMirrorsDisplay(number) == 0 else { return nil }
            return (number, screen)
        }
        picker.removeAllItems()
        picker.addItems(withTitles: displays.map { "\($0.screen.localizedName) · \(Int($0.screen.frame.width)) × \(Int($0.screen.frame.height))" })
        start.isEnabled = !displays.isEmpty
        if displays.isEmpty { status.stringValue = "Connect or wake a display to start sharing." }
    }

    @objc private func begin() {
        guard displays.indices.contains(picker.indexOfSelectedItem) else { return }
        let id = String(displays[picker.indexOfSelectedItem].id)
        startSharing(DisplayPlan(from_windows: [id], to_windows: id, local: [:]), prompt: true)
    }

    private func showProgress(_ plan: DisplayPlan) {
        guard let screen = plan.destinations.compactMap({ id in
            NSScreen.screens.first { $0.quartzID == UInt32(id) }
        }).first ?? NSScreen.main else { return }
        dismissProgress()
        let area = screen.visibleFrame
        let rect = NSRect(x: area.midX - 148, y: area.midY - 44, width: 296, height: 88)
        let panel = NSPanel(contentRect: rect, styleMask: [.borderless, .nonactivatingPanel],
                            backing: .buffered, defer: false)
        panel.hidesOnDeactivate = false
        panel.ignoresMouseEvents = true
        panel.level = .floating
        panel.animationBehavior = .none
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        let hud = NSVisualEffectView(frame: NSRect(origin: .zero, size: rect.size))
        hud.material = .hudWindow
        hud.state = .active
        hud.appearance = NSAppearance(named: .darkAqua)
        hud.wantsLayer = true
        hud.layer?.cornerRadius = 16
        hud.layer?.masksToBounds = true
        let spinner = NSProgressIndicator(frame: NSRect(x: 26, y: 28, width: 32, height: 32))
        spinner.style = .spinning
        spinner.controlSize = .regular
        spinner.isIndeterminate = true
        hud.addSubview(spinner)
        let title = NSTextField(labelWithString: "Switching displays…")
        title.font = .systemFont(ofSize: 16, weight: .semibold)
        title.frame = NSRect(x: 76, y: 44, width: 210, height: 22)
        hud.addSubview(title)
        let hint = NSTextField(labelWithString: "Hold Esc to cancel")
        hint.textColor = .secondaryLabelColor
        hint.frame = NSRect(x: 76, y: 22, width: 210, height: 18)
        hud.addSubview(hint)
        panel.contentView = hud
        progress = panel
        panel.orderFrontRegardless()
        spinner.startAnimation(nil)
        DispatchQueue.main.asyncAfter(deadline: .now() + 20) { [weak self, weak panel] in
            guard let self, let panel, self.progress === panel else { return }
            self.dismissProgress()
        }
    }

    private func dismissProgress() {
        progress?.orderOut(nil)
        progress = nil
    }

    private func pollRequest() {
        let path = state.appendingPathComponent("screen-swap-command.json")
        let now = ProcessInfo.processInfo.systemUptime
        if now >= nextHeartbeat {
            try? Data().write(to: state.appendingPathComponent("screen-swap-helper.txt"))
            nextHeartbeat = now + 1
        }
        let modified = (try? path.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
        let current: Request? = {
            guard let modified, Date().timeIntervalSince(modified) < 4,
                  let data = try? Data(contentsOf: path) else { return nil }
            return try? JSONDecoder().decode(Request.self, from: data)
        }()
        if current != request {
            let wasManaged = request != nil
            if current != nil {
                managedSession = true
                // A manual launch or a relaunch after granting capture
                // permission can enter managed mode without --managed.
                if NSApp.activationPolicy() != .accessory { NSApp.setActivationPolicy(.accessory) }
            }
            request = current
            retryWithJPEG = false
            videoFailed = false
            if wasManaged || current != nil { end("Display swap settings updated.") }
            if let plan = current?.routes, plan.valid { showProgress(plan) }
            lastPermissionAttempt = nil
        }
        guard let current, !videoFailed, listener == nil, connection == nil, !starting, displayLease == nil else { return }
        guard let plan = current.routes, plan.valid else {
            status.stringValue = "The selected display mapping is invalid."
            return
        }
        let prompt = lastPermissionAttempt != current
        lastPermissionAttempt = current
        startSharing(plan, prompt: prompt)
    }

    private func startSharing(_ plan: DisplayPlan, prompt: Bool) {
        guard listener == nil, connection == nil, !starting, displayLease == nil else { return }
        if !plan.macSources.isEmpty && !CGPreflightScreenCaptureAccess() && !(prompt && CGRequestScreenCaptureAccess()) {
            dismissProgress()
            status.stringValue = "Allow OKOM Display Swap in Screen & System Audio Recording, then reopen it."
            try? Data("permission".utf8).write(to: state.appendingPathComponent("screen-swap-status"), options: .atomic)
            if prompt {
                if !managedSession { chooser?.makeKeyAndOrderFront(nil) }
                NSApp.activate(ignoringOtherApps: true)
            }
            return
        }
        try? Data("starting".utf8).write(to: state.appendingPathComponent("screen-swap-status"), options: .atomic)
        if plan.localOnly {
            starting = true
            let current = session
            Task { await self.share(plan, current: current, connection: nil) }
            return
        }
        let config = state.appendingPathComponent("screen-swap-token")
        guard let token = try? String(contentsOf: config, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines),
              token.utf8.count == 32 else {
            status.stringValue = "The display swap pairing file is missing."
            dismissProgress()
            return
        }
        do {
            let parameters = NWParameters.tcp
            (parameters.defaultProtocolStack.transportProtocol as? NWProtocolTCP.Options)?.noDelay = true
            parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: port)
            let listener = try NWListener(using: parameters)
            self.listener = listener
            let current = session
            listener.newConnectionHandler = { [weak self] incoming in
                Task { @MainActor in
                    guard let self, self.session == current else { incoming.cancel(); return }
                    self.accept(incoming, token: Data(token.utf8), plan: plan)
                }
            }
            listener.stateUpdateHandler = { [weak self] state in
                if case let .failed(error) = state {
                    Task { @MainActor in
                        guard let self, self.session == current, self.listener != nil else { return }
                        self.end("Could not open the local connection: \(error.localizedDescription)")
                    }
                }
            }
            listener.start(queue: .main)
            start.isEnabled = false
            picker.isEnabled = false
            stopButton.isEnabled = true
            status.stringValue = "Waiting for the Windows display connection."
        } catch {
            end(error.localizedDescription)
        }
    }

    private func accept(_ incoming: NWConnection, token: Data, plan: DisplayPlan) {
        guard connection == nil else { incoming.cancel(); return }
        connection = incoming
        let current = session
        incoming.stateUpdateHandler = { [weak self] state in
            if case .failed = state { Task { @MainActor in self?.peerEnded(current) } }
        }
        incoming.start(queue: .main)
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in
            guard let self, self.session == current, self.connection === incoming else { return }
            if self.displayLease == nil {
                self.end("Windows did not complete pairing. Try starting the swap again.")
            } else if !self.viewers.isEmpty && self.incomingVideoSize == nil {
                self.streamFailed("Windows did not send a display image.")
            }
        }
        let length = token.count + (extendedHandshake ? 4 : 0)
        incoming.receive(minimumIncompleteLength: length, maximumLength: length) { [weak self] data, _, _, _ in
            Task { @MainActor in
                guard let self, self.session == current, self.connection === incoming else { return }
                guard let data, data.count == length, data.starts(with: token) else {
                    self.end("The paired Windows connection could not be verified."); return
                }
                if self.extendedHandshake {
                    guard data.dropFirst(token.count).starts(with: "OKV".utf8),
                          let mask = data.last, mask <= 3 else {
                        self.end("The Windows video handshake is invalid."); return
                    }
                    self.codec = WireCodec.negotiate(self.request?.codec, mask: self.retryWithJPEG ? 0 : mask,
                                                     receiving: !plan.from_windows.isEmpty)
                }
                self.listener?.cancel()
                self.listener = nil
                self.starting = true
                await self.share(plan, current: current, connection: incoming)
            }
        }
    }

    private func screen(_ id: CGDirectDisplayID) -> NSScreen? {
        NSScreen.screens.first { $0.quartzID == id }
    }

    private func createDesktop(current: UUID) async throws -> Bool {
        guard let size = request?.virtual_size, size.count == 2 else { return false }
        virtualID = OKOMCreateDesktop(size[0], size[1])
        guard virtualID != 0 else { return false }
        // A newly registered display can initially be in a mirror set. Wait
        // until it really is a separate desktop before capturing anything.
        for attempt in 0..<24 {
            try await Task.sleep(nanoseconds: 100_000_000)
            guard session == current else { return false }
            if CGDisplayIsInMirrorSet(virtualID) != 0 {
                if attempt % 5 == 0 && !OKOMExtendDesktop(virtualID) { return false }
            } else if CGDisplayIsActive(virtualID) != 0 && screen(virtualID) != nil {
                return true
            }
        }
        return false
    }

    private func share(_ plan: DisplayPlan, current: UUID, connection: NWConnection?) async {
        guard session == current else { return }
        do {
            if plan.requiresVirtual {
                let ready = try await createDesktop(current: current)
                guard session == current else { return }
                guard ready else { end("Could not extend the Mac desktop."); return }
            }
            let sources: SCShareableContent?
            if plan.macSources.isEmpty {
                sources = nil
            } else {
                sources = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
                guard session == current else { return }
            }

            var screens: [String: NSScreen] = [:]
            var ids: [String: CGDirectDisplayID] = [:]
            for id in plan.macSources.union(plan.destinations) {
                let number = id == "@virtual" ? virtualID : UInt32(id) ?? 0
                guard number != 0, let screen = screen(number), CGDisplayIsActive(number) != 0,
                      CGDisplayMirrorsDisplay(number) == 0,
                      !ids.values.contains(number) else {
                    end("A selected Mac display is unavailable."); return
                }
                ids[id] = number
                screens[id] = screen
            }
            let outgoing = plan.to_windows.flatMap { ids[$0] }
            let incoming = plan.from_windows.first.flatMap { ids[$0] }
            sourceFrame = outgoing.map(CGDisplayBounds)
            for destination in plan.from_windows {
                guard let screen = screens[destination] else { end("A viewer display disconnected."); return }
                viewers.append(SwapViewer(on: screen, managed: request != nil))
            }
            if let sources {
                guard let app = sources.applications.first(where: {
                    $0.processID == ProcessInfo.processInfo.processIdentifier
                }) else {
                    end("The viewer capture exclusion is unavailable."); return
                }
                for sourceID in plan.macSources {
                    guard let source = screens[sourceID],
                          let display = sources.displays.first(where: { $0.displayID == ids[sourceID] }) else {
                        end("A selected desktop is unavailable for capture."); return
                    }
                    let clones = plan.local.compactMap { destination, id -> LocalPanel? in
                        guard id == sourceID, let target = screens[destination] else { return nil }
                        return LocalPanel(from: source, to: target)
                    }
                    panels.append(contentsOf: clones)
                    let config = SCStreamConfiguration()
                    let scale = clones.map { $0.captureScale }.max()
                        ?? min(1, 1920 / source.frame.width, 1080 / source.frame.height)
                    config.width = Int(source.frame.width * scale)
                    config.height = Int(source.frame.height * scale)
                    let network: FrameOutput?
                    if plan.to_windows == sourceID {
                        let ratio = min(1, 1920 / Double(config.width), 1080 / Double(config.height))
                        let encoder = HardwareEncoder(codec, width: Int(Double(config.width) * ratio),
                                                      height: Int(Double(config.height) * ratio))
                        if encoder == nil { codec = .jpeg }
                        network = FrameOutput(encoder: encoder) { [weak self] frame, seconds in
                            Task { @MainActor in self?.send(frame, seconds: seconds, current: current) }
                        }
                        frameOutput = network
                    } else {
                        network = nil
                    }
                    let output = ScreenFrames(layers: clones.map { $0.layer }, network: network)
                    config.minimumFrameInterval = CMTime(value: 1, timescale: 60)
                    config.queueDepth = network == nil ? 3 : 4
                    config.pixelFormat = kCVPixelFormatType_32BGRA
                    config.showsCursor = false
                    let filter = SCContentFilter(display: display, excludingApplications: [app], exceptingWindows: [])
                    let stream = SCStream(filter: filter, configuration: config, delegate: nil)
                    try stream.addStreamOutput(output, type: .screen, sampleHandlerQueue: .main)
                    streams.append((stream, output))
                    try await stream.startCapture()
                    guard session == current else { try? await stream.stopCapture(); return }
                }
            }
            let geometries = Dictionary(uniqueKeysWithValues: ids.values.map { ($0, CGDisplayBounds($0)) })
            guard let connection else {
                try present(outgoing: outgoing, incoming: incoming, screens: geometries)
                return
            }
            if incoming != nil && codec != .jpeg { decoder = HardwareDecoder(codec) }
            // A peer using the original JPEG protocol expects only the direction.
            let reply = extendedHandshake ? [plan.reply, codec.rawValue] : [plan.reply]
            connection.send(content: Data(reply), completion: .contentProcessed { [weak self] error in
                Task { @MainActor in
                    guard let self, self.session == current else { return }
                    if error != nil { self.peerEnded(current); return }
                    do {
                        try self.present(outgoing: outgoing, incoming: incoming, screens: geometries)
                    } catch {
                        self.end(error.localizedDescription)
                        return
                    }
                    if incoming == nil {
                        // A one-way Mac stream still observes socket closure.
                        connection.receive(minimumIncompleteLength: 1, maximumLength: 1) { [weak self] _, _, _, _ in
                            Task { @MainActor in self?.peerEnded(current) }
                        }
                    } else {
                        self.readHeader(current)
                    }
                    self.frameOutput?.readyForNextFrame()
                }
            })
        } catch {
            if session == current { end(error.localizedDescription) }
        }
    }

    private func present(outgoing: CGDirectDisplayID?, incoming: CGDirectDisplayID?,
                         screens: [CGDirectDisplayID: CGRect]) throws {
        try startDisplayLease(outgoing, output: incoming, screens: screens)
        starting = false
        streaming = true
        chooser?.orderOut(nil)
        // Wait for a decoded Windows frame before covering a native desktop.
        if request != nil {
            updateCoverage()
            updateCursor()
            let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.updateCursor() }
            }
            cursorTimer = timer
            RunLoop.main.add(timer, forMode: .common)
        }
        for panel in panels { panel.window.orderFrontRegardless() }
        if viewers.isEmpty && frameOutput == nil { dismissProgress() }
        status.stringValue = "Sharing displays. Hold Esc to restore."
    }

    @objc private func spaceChanged(_ notification: Notification) {
        guard streaming, request != nil else { return }
        let current = session
        // A fullscreen transition can temporarily order a browser surface
        // ahead of the non-activating viewer. Reassert it without taking
        // focus, once on notification and once after the Space settles.
        restoreCoverage(current)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { [weak self] in
            self?.restoreCoverage(current)
        }
    }

    private func restoreCoverage(_ current: UUID) {
        guard current == session, streaming, request != nil else { return }
        for panel in panels { panel.window.orderFrontRegardless() }
        if incomingVideoSize != nil {
            for viewer in viewers { viewer.orderFrontRegardless() }
        }
        updateCoverage()
    }

    private func updateCoverage() {
        guard let request, streaming else { return }
        var covered = panels.map { $0.window.panelBounds }
        // With the Mac in control, Windows video on a Mac panel uses the
        // native pointer. When Windows leads, the real Mac cursor under
        // those same panels must stay hidden even during remote movement.
        if incomingVideoSize != nil && (!request.show_cursor || pointerMode != "local") {
            covered += viewers.map { $0.panelBounds }
        }
        nativeCursor.watch(covered, everywhere: request.show_cursor && pointerMode == "away")
    }

    private func updateCursor() {
        guard let request, streaming else { return }
        if !request.show_cursor, let frameOutput { pollCapture(frameOutput) }
        guard request.show_cursor || !panels.isEmpty,
              let position = CGEvent(source: nil)?.location else { return }
        let overWindows = incomingVideoSize != nil && viewers.contains { $0.panelBounds.contains(position) }
        let macActive: Bool
        if request.show_cursor {
            let mode = (try? String(contentsOf: state.appendingPathComponent("screen-swap-cursor"),
                                    encoding: .utf8)) ?? "local"
            if mode != pointerMode {
                pointerMode = mode
                updateCoverage()
            }
            macActive = pointerMode == "video" || pointerMode == "projected"
                || (pointerMode == "local" && !overWindows)
        } else {
            macActive = !panels.isEmpty && FileManager.default.fileExists(
                atPath: state.appendingPathComponent("screen-swap-peer-active").path)
        }
        if let frame = sourceFrame, request.show_cursor, macActive, frame.contains(position) {
            frameOutput?.setPointer(CGPoint(x: (position.x - frame.minX) / frame.width,
                                            y: (frame.maxY - position.y) / frame.height))
        } else {
            frameOutput?.setPointer(nil)
        }
        for panel in panels { panel.movePointer(macActive ? position : nil) }
    }

    private func pollCapture(_ output: FrameOutput) {
        let now = ProcessInfo.processInfo.systemUptime
        guard now >= nextRegionCheck, !capturingRegion else { return }
        nextRegionCheck = now + 0.08
        guard FileManager.default.fileExists(atPath: regionURL.path),
              let bytes = try? Data(contentsOf: regionURL) else { return }
        try? FileManager.default.removeItem(at: regionURL)
        guard let region = try? JSONDecoder().decode(RegionCapture.self, from: bytes),
              region.session == session else { return }
        capturingRegion = true
        output.capture(region) { [weak self] data in
            guard let self else { return }
            self.capturingRegion = false
            guard self.streaming, self.session == region.session, let data else { return }
            self.saveCapture(data, clipboard: region.clipboard)
        }
    }

    private func saveCapture(_ data: Data, clipboard: Bool) {
        let preferences = UserDefaults.standard.persistentDomain(forName: "com.apple.screencapture")
        if !clipboard, preferences?["target"] as? String != "clipboard" {
            let destination = (preferences?["location"] as? String).map {
                URL(fileURLWithPath: ($0 as NSString).expandingTildeInPath, isDirectory: true)
            } ?? FileManager.default.urls(for: .desktopDirectory, in: .userDomainMask).first
            let formatter = DateFormatter()
            formatter.dateFormat = "yyyy-MM-dd 'at' HH.mm.ss.SSS"
            let name = "Screenshot " + formatter.string(from: Date()) + ".png"
            if let url = destination?.appendingPathComponent(name) {
                do {
                    try data.write(to: url, options: .withoutOverwriting)
                    return
                } catch {
                    NSLog("OKOM could not save screenshot, using clipboard. %@", error.localizedDescription)
                }
            }
        }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        if !pasteboard.setData(data, forType: .png) { NSSound.beep() }
    }

    private func startDisplayLease(_ display: CGDirectDisplayID?, output: CGDirectDisplayID?,
                                   screens: [CGDirectDisplayID: CGRect]) throws {
        func coordinates(_ id: CGDirectDisplayID) -> [String: Int] {
            let rect = CGDisplayBounds(id)
            return ["x": Int(rect.minX), "y": Int(rect.minY),
                    "width": Int(rect.width), "height": Int(rect.height)]
        }
        let data = try display.map { id -> Data in
            var target: [String: Any] = coordinates(id)
            target["session"] = session.uuidString
            return try JSONSerialization.data(withJSONObject: target)
        }
        capturedArea = output.map(coordinates)
        nextInputLease = .distantPast
        let current = session
        try renewDisplayLease(data)
        displayLease = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self, self.session == current else { return }
                guard screens.allSatisfy({ CGDisplayIsActive($0.key) != 0 &&
                    CGDisplayMirrorsDisplay($0.key) == 0 && CGDisplayBounds($0.key) == $0.value }) else {
                    self.end("The Mac display arrangement changed."); return
                }
                do { try self.renewDisplayLease(data) }
                catch { self.end("Could not update the selected display for mouse input.") }
            }
        }
    }

    private func renewDisplayLease(_ target: Data?) throws {
        if let target { try target.write(to: leaseURL, options: .atomic) }
        if request?.plan != nil || request?.local_only == true || virtualID != 0 {
            try (target ?? Data("{}".utf8)).write(to: localURL, options: .atomic)
        }
        try renewInputMapping()
        guard connection != nil else { return }
        let now = ProcessInfo.processInfo.systemUptime
        let elapsed = statsStart == 0 ? 1 : max(0.001, now - statsStart)
        let report: [String: Any] = [
            "codec": codec.name, "encode_ms": sendStats.milliseconds, "decode_ms": receiveStats.milliseconds,
            "send_fps": Double(sendStats.frames) / elapsed, "receive_fps": Double(receiveStats.frames) / elapsed,
            "send_mbps": Double(sendStats.bytes) * 8e-6 / elapsed,
            "receive_mbps": Double(receiveStats.bytes) * 8e-6 / elapsed,
            "fallback": retryWithJPEG
        ]
        try? JSONSerialization.data(withJSONObject: report).write(to: codecURL, options: .atomic)
        statsStart = now
        sendStats = VideoStats()
        receiveStats = VideoStats()
    }

    private func releaseDisplayLease() {
        cursorTimer?.invalidate()
        cursorTimer = nil
        nativeCursor.watch([], everywhere: false)
        pointerMode = "local"
        displayLease?.invalidate()
        displayLease = nil
        capturedArea = nil
        incomingVideoSize = nil
        for url in [localURL, leaseURL, inputURL, codecURL, regionURL] {
            try? FileManager.default.removeItem(at: url)
        }
    }

    private func streamFailed(_ message: String) {
        // Retry a broken video path at most once, with the original JPEG
        // protocol payload. A new settings request resets this decision.
        if codec != .jpeg {
            retryWithJPEG = true
            end(message + " Retrying with JPEG.")
        } else {
            // JPEG is the last compatible format, including when the peer
            // already selected it following its own decoder failure.
            videoFailed = true
            end(message)
        }
    }

    private func send(_ frame: Data?, seconds: Double, current: UUID) {
        guard session == current, streaming, let connection else { return }
        guard let frame else { streamFailed("The Mac video encoder failed."); return }
        sendStats.add(frame, seconds: seconds)
        var length = UInt32(frame.count).bigEndian
        var packet = withUnsafeBytes(of: &length) { Data($0) }
        packet.append(frame)
        connection.send(content: packet, completion: .contentProcessed { [weak self] error in
            Task { @MainActor in
                guard let self, self.session == current else { return }
                if error != nil { self.peerEnded(current) }
                else {
                    if self.viewers.isEmpty && self.progress != nil { self.dismissProgress() }
                    self.frameOutput?.readyForNextFrame()
                }
            }
        })
    }

    private func readHeader(_ current: UUID) {
        connection?.receive(minimumIncompleteLength: 4, maximumLength: 4) { [weak self] data, _, _, _ in
            Task { @MainActor in
                guard let self, self.session == current else { return }
                guard let data, data.count == 4 else { self.peerEnded(current); return }
                let count = data.reduce(0) { ($0 << 8) | Int($1) }
                guard (1...maxFrameBytes).contains(count) else { self.streamFailed("Received an invalid video frame."); return }
                self.readFrame(count, current: current)
            }
        }
    }

    private func readFrame(_ count: Int, current: UUID) {
        connection?.receive(minimumIncompleteLength: count, maximumLength: count) { [weak self] data, _, _, _ in
            Task { @MainActor in
                guard let self, self.session == current else { return }
                guard let data, data.count == count else { self.peerEnded(current); return }
                self.pendingDecode = data
                if self.decoder == nil { self.readHeader(current) }
                self.decodeLatest(current)
            }
        }
    }

    // Keep at most one access unit waiting behind the decoder. JPEGs can
    // replace stale images immediately. Predictive streams apply backpressure
    // instead, so a newer P-frame can never erase its own reference.
    private func decodeLatest(_ current: UUID) {
        guard !decoding, let data = pendingDecode else { return }
        pendingDecode = nil
        decoding = true
        let decoder = self.decoder
        if decoder != nil { readHeader(current) }
        decodeQueue.async { [weak self] in
            let start = ProcessInfo.processInfo.systemUptime
            let frame = autoreleasepool { DecodedFrame.decode(data, using: decoder) }
            let seconds = ProcessInfo.processInfo.systemUptime - start
            DispatchQueue.main.async {
                guard let self, self.session == current else { return }
                self.decoding = false
                guard let frame else { self.streamFailed("Received an invalid display image."); return }
                self.receiveStats.add(data, seconds: seconds)
                self.decodeLatest(current)
                let size: (width: Int, height: Int)
                switch frame {
                case .jpeg(let image):
                    let picture = NSImage(cgImage: image, size: .zero)
                    for viewer in self.viewers { viewer.display(picture) }
                    size = (image.width, image.height)
                case .video(let sample, let width, let height):
                    for viewer in self.viewers { viewer.display(sample) }
                    size = (width, height)
                }
                let first = self.incomingVideoSize == nil
                if self.incomingVideoSize?.width != size.width || self.incomingVideoSize?.height != size.height {
                    self.incomingVideoSize = size
                    self.nextInputLease = .distantPast
                }
                if first {
                    self.dismissProgress()
                    self.updateCoverage()
                    for viewer in self.viewers { viewer.orderFrontRegardless() }
                }
                do { try self.renewInputMapping() }
                catch { self.end("Could not update the input mapping.") }
            }
        }
    }

    private func renewInputMapping() throws {
        guard let request, let area = capturedArea, let size = incomingVideoSize,
              Date() >= nextInputLease else { return }
        let mapping: [String: Any] = [
            "peer": request.peer, "display": area, "integrated": true,
            "image_width": size.width, "image_height": size.height,
        ]
        try JSONSerialization.data(withJSONObject: mapping).write(to: inputURL, options: .atomic)
        nextInputLease = Date().addingTimeInterval(0.8)
    }

    private func peerEnded(_ current: UUID) {
        if session == current { end("Windows stopped the swap.") }
    }

    @objc private func stop() { end("Swap stopped.") }

    private func end(_ message: String) {
        dismissProgress()
        session = UUID()
        releaseDisplayLease()
        starting = false
        sourceFrame = nil
        for panel in panels { panel.window.orderOut(nil) }
        panels.removeAll()
        listener?.cancel()
        listener = nil
        connection?.cancel()
        connection = nil
        for (stream, _) in streams { Task { try? await stream.stopCapture() } }
        streams.removeAll()
        frameOutput = nil
        streaming = false
        if virtualID != 0 {
            virtualID = 0
            OKOMReleaseDesktop()
        }
        decoder = nil
        codec = .jpeg
        statsStart = 0
        sendStats = VideoStats()
        receiveStats = VideoStats()
        pendingDecode = nil
        decoding = false
        for viewer in viewers { viewer.orderOut(nil) }
        viewers.removeAll()
        picker.isEnabled = true
        start.isEnabled = !displays.isEmpty
        stopButton.isEnabled = false
        status.stringValue = message
        if managedSession {
            try? Data(message.utf8).write(to: state.appendingPathComponent("screen-swap-status"), options: .atomic)
        }
        if request == nil && !managedSession { chooser?.makeKeyAndOrderFront(nil) }
    }

    func windowWillClose(_ notification: Notification) { NSApp.terminate(nil) }
    func applicationWillTerminate(_ notification: Notification) {
        requestTimer?.invalidate()
        try? FileManager.default.removeItem(at: state.appendingPathComponent("screen-swap-helper.txt"))
        end("Swap stopped.")
    }
}

@main
private struct DisplaySwapMain {
    @MainActor
    static func main() {
        let app = NSApplication.shared
        let delegate = SwapApp()
        app.delegate = delegate
        // A regular application can be left outside another app's
        // fullscreen Space even when the viewer has canJoinAllSpaces.
        app.setActivationPolicy(CommandLine.arguments.contains("--managed") ? .accessory : .regular)
        app.run()
    }
}
