import AppKit
import CoreImage
import CoreMedia
import ImageIO
import Network
import ScreenCaptureKit

private let maxFrameBytes = 4_000_000
private let port: NWEndpoint.Port = 47835

private final class SwapViewer: NSWindow {
    override var canBecomeKey: Bool { false }
}

private final class FrameOutput: NSObject, SCStreamOutput {
    let context = CIContext()
    let color = CGColorSpace(name: CGColorSpace.sRGB)!
    let output: (Data) -> Void
    private let arrow: CIImage?
    private let hotspot: CGPoint
    private let pointerLock = NSLock()
    private var pointer: CGPoint?

    init(output: @escaping (Data) -> Void) {
        self.output = output
        let cursor = NSCursor.arrow
        hotspot = cursor.hotSpot
        arrow = cursor.image.cgImage(forProposedRect: nil, context: nil, hints: nil).map(CIImage.init(cgImage:))
    }

    func setPointer(_ position: CGPoint?) {
        pointerLock.lock()
        pointer = position
        pointerLock.unlock()
    }

    private func addPointer(to image: CIImage) -> CIImage {
        pointerLock.lock()
        let position = pointer
        pointerLock.unlock()
        guard let position, let arrow else { return image }
        let scale = 20 / max(arrow.extent.width, arrow.extent.height)
        let icon = arrow.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let x = image.extent.width * position.x - hotspot.x
        let y = image.extent.height * position.y - icon.extent.height + hotspot.y
        return icon.transformed(by: CGAffineTransform(translationX: x, y: y))
            .composited(over: image).cropped(to: image.extent)
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
                of type: SCStreamOutputType) {
        guard type == .screen, let pixelBuffer = sampleBuffer.imageBuffer else { return }
        let image = addPointer(to: CIImage(cvPixelBuffer: pixelBuffer))
        let quality = CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String)
        guard let jpeg = context.jpegRepresentation(of: image, colorSpace: color, options: [quality: 0.90]),
              !jpeg.isEmpty, jpeg.count <= maxFrameBytes else { return }
        output(jpeg)
    }
}

@MainActor
private final class SwapApp: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private struct Request: Decodable, Equatable {
        let peer: String
        let display: String
        let show_cursor: Bool
    }

    private let picker = NSPopUpButton()
    private let status = NSTextField(wrappingLabelWithString: "Select the Mac display you want to swap.")
    private let start = NSButton(title: "Start Swap", target: nil, action: nil)
    private let stopButton = NSButton(title: "Stop", target: nil, action: nil)
    private let view = NSImageView()
    private let captureQueue = DispatchQueue(label: "okom.capture", qos: .userInteractive)
    private let decodeQueue = DispatchQueue(label: "okom.decode", qos: .userInteractive)
    private var pendingDecode: Data?
    private var decoding = false
    private var chooser: NSWindow?
    private var viewer: SwapViewer?
    private var listener: NWListener?
    private var connection: NWConnection?
    private var stream: SCStream?
    private var frameOutput: FrameOutput?
    private var displays: [(id: CGDirectDisplayID, screen: NSScreen)] = []
    private var latest: Data?
    private var sending = false
    private var session = UUID()
    private var displayLease: Timer?
    private var requestTimer: Timer?
    private var request: Request?
    private var managedSession = CommandLine.arguments.contains("--managed")
    private var lastPermissionAttempt: Request?
    private var capturedArea: [String: Int]?
    private var incomingVideoSize: (width: Int, height: Int)?
    private var nextInputLease = Date.distantPast
    private var cursorTimer: Timer?
    private var cursorHidden = false
    private var pointerOnVideo = false
    private var commandReleased = Date.distantPast
    private let state = ProcessInfo.processInfo.environment["OKOM_STATE"].map {
        URL(fileURLWithPath: $0, isDirectory: true)
    } ?? FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/one-keyboard-one-mouse", isDirectory: true)
    private var leaseURL: URL { state.appendingPathComponent("screen-swap-target.json") }
    private var inputURL: URL { state.appendingPathComponent("screen-swap-input.json") }

    func applicationDidFinishLaunching(_ notification: Notification) {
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
        requestTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.pollRequest() }
        }
    }

    private func reloadDisplays() {
        displays = NSScreen.screens.compactMap { screen in
            guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber,
                  CGDisplayIsInMirrorSet(number.uint32Value) == 0 else { return nil }
            return (number.uint32Value, screen)
        }
        picker.removeAllItems()
        picker.addItems(withTitles: displays.map { "\($0.screen.localizedName) · \(Int($0.screen.frame.width)) × \(Int($0.screen.frame.height))" })
        start.isEnabled = !displays.isEmpty
        if displays.isEmpty { status.stringValue = "Turn off display mirroring to select a Mac display." }
    }

    @objc private func begin() {
        guard displays.indices.contains(picker.indexOfSelectedItem) else { return }
        startSharing(display: displays[picker.indexOfSelectedItem].id, prompt: true)
    }

    private func pollRequest() {
        let path = state.appendingPathComponent("screen-swap-command.json")
        try? Data().write(to: state.appendingPathComponent("screen-swap-helper.txt"))
        let modified = (try? path.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
        let current: Request? = {
            guard let modified, Date().timeIntervalSince(modified) < 4,
                  let data = try? Data(contentsOf: path) else { return nil }
            return try? JSONDecoder().decode(Request.self, from: data)
        }()
        if current != request {
            let wasManaged = request != nil
            if current != nil { managedSession = true }
            request = current
            if wasManaged || current != nil { end("Display swap settings updated.") }
            lastPermissionAttempt = nil
        }
        guard let current, listener == nil, connection == nil else { return }
        guard let display = UInt32(current.display),
              NSScreen.screens.contains(where: { screen in
                  (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value == display
              }) else {
            status.stringValue = "The selected Mac display is disconnected."
            return
        }
        let prompt = lastPermissionAttempt != current
        lastPermissionAttempt = current
        startSharing(display: display, prompt: prompt)
    }

    private func startSharing(display selected: CGDirectDisplayID, prompt: Bool) {
        guard listener == nil, connection == nil else { return }
        guard CGPreflightScreenCaptureAccess() || (prompt && CGRequestScreenCaptureAccess()) else {
            status.stringValue = "Allow OKOM Display Swap in Screen & System Audio Recording, then reopen it."
            if prompt {
                if !managedSession { chooser?.makeKeyAndOrderFront(nil) }
                NSApp.activate(ignoringOtherApps: true)
            }
            return
        }
        let config = state.appendingPathComponent("screen-swap-token")
        guard let token = try? String(contentsOf: config, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines),
              token.utf8.count == 32 else {
            status.stringValue = "The display swap pairing file is missing."
            return
        }
        do {
            let parameters = NWParameters.tcp
            (parameters.defaultProtocolStack.transportProtocol as? NWProtocolTCP.Options)?.noDelay = true
            parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: port)
            let listener = try NWListener(using: parameters)
            self.listener = listener
            listener.newConnectionHandler = { [weak self] incoming in
                Task { @MainActor in self?.accept(incoming, token: Data(token.utf8), display: selected) }
            }
            listener.stateUpdateHandler = { [weak self] state in
                if case let .failed(error) = state {
                    Task { @MainActor in self?.end("Could not open the local connection: \(error.localizedDescription)") }
                }
            }
            listener.start(queue: .main)
            start.isEnabled = false
            picker.isEnabled = false
            stopButton.isEnabled = true
            status.stringValue = "Waiting for Windows. Open Experimental Display Swap on BRICK."
        } catch {
            end(error.localizedDescription)
        }
    }

    private func accept(_ incoming: NWConnection, token: Data, display: CGDirectDisplayID) {
        guard connection == nil else { incoming.cancel(); return }
        connection = incoming
        let current = session
        incoming.stateUpdateHandler = { [weak self] state in
            if case .failed = state { Task { @MainActor in self?.peerEnded(current) } }
        }
        incoming.start(queue: .main)
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in
            guard let self, self.session == current, self.connection === incoming, self.stream == nil else { return }
            self.end("Windows did not complete pairing. Try starting the swap again.")
        }
        incoming.receive(minimumIncompleteLength: token.count, maximumLength: token.count) { [weak self] data, _, _, _ in
            Task { @MainActor in
                guard let self, self.session == current, self.connection === incoming else { return }
                guard data == token else { self.end("The paired Windows connection could not be verified."); return }
                self.listener?.cancel()
                self.listener = nil
                await self.share(display, current: current, connection: incoming)
            }
        }
    }

    private func share(_ selected: CGDirectDisplayID, current: UUID, connection: NWConnection) async {
        do {
            let sources = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
            guard session == current else { return }
            guard let display = sources.displays.first(where: { $0.displayID == selected }),
                  let app = sources.applications.first(where: { $0.processID == ProcessInfo.processInfo.processIdentifier }) else {
                end("The selected display or this app’s capture exclusion is unavailable.")
                return
            }
            let filter = SCContentFilter(display: display, excludingApplications: [app], exceptingWindows: [])
            let config = SCStreamConfiguration()
            let scale = min(1, 1920.0 / Double(display.width), 1080.0 / Double(display.height))
            config.width = Int(Double(display.width) * scale)
            config.height = Int(Double(display.height) * scale)
            config.minimumFrameInterval = CMTime(value: 1, timescale: 60)
            config.queueDepth = 3
            config.pixelFormat = kCVPixelFormatType_32BGRA
            config.showsCursor = false
            let output = FrameOutput { [weak self] frame in
                Task { @MainActor in self?.offer(frame, current: current) }
            }
            let stream = SCStream(filter: filter, configuration: config, delegate: nil)
            try stream.addStreamOutput(output, type: .screen, sampleHandlerQueue: captureQueue)
            self.frameOutput = output
            self.stream = stream
            try await stream.startCapture()
            guard session == current else { try? await stream.stopCapture(); return }
            try startDisplayLease(selected)
            connection.send(content: Data([0x79]), completion: .contentProcessed { [weak self] error in
                Task { @MainActor in
                    guard let self, self.session == current else { return }
                    if error != nil { self.peerEnded(current); return }
                    guard let screen = NSScreen.screens.first(where: {
                        ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value == selected
                    }) else { self.end("The selected display was disconnected."); return }
                    self.show(on: screen)
                    self.readHeader(current)
                    self.sendLatest(current)
                }
            })
        } catch {
            if session == current { end(error.localizedDescription) }
        }
    }

    private func show(on screen: NSScreen) {
        let window = SwapViewer(contentRect: screen.frame, styleMask: .borderless, backing: .buffered, defer: false, screen: screen)
        window.setFrame(screen.frame, display: false)
        window.backgroundColor = .black
        window.level = request != nil ? .popUpMenu : .floating
        window.collectionBehavior = [.fullScreenAuxiliary, .moveToActiveSpace]
        window.isReleasedWhenClosed = false
        window.ignoresMouseEvents = true
        view.imageScaling = .scaleProportionallyUpOrDown
        window.contentView = view
        viewer = window
        chooser?.orderOut(nil)
        window.orderFrontRegardless()
        if request != nil {
            let frame = screen.frame
            cursorTimer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.updateCursor(in: frame) }
            }
        }
        status.stringValue = "Swap running. Use F12 on BRICK to switch control, or Esc to stop."
    }

    private func updateCursor(in frame: CGRect) {
        guard let request, let viewer else { return }
        // The host's chooser is part of the Mac video, so shield the local
        // Windows picture while the native chooser is visible or fading out.
        let commandHeld = CGEventSource.flagsState(.combinedSessionState).contains(.maskCommand)
        if commandHeld { commandReleased = Date().addingTimeInterval(0.25) }
        let level: NSWindow.Level = commandHeld || Date() < commandReleased ? .screenSaver : .popUpMenu
        if viewer.level != level {
            viewer.level = level
            viewer.orderFrontRegardless()
        }
        let position = NSEvent.mouseLocation
        let onDisplay = frame.contains(position)
        if request.show_cursor,
           let mode = try? String(contentsOf: state.appendingPathComponent("screen-swap-cursor"), encoding: .utf8) {
            pointerOnVideo = mode == "video"
        }
        let onVideo = request.show_cursor && onDisplay && pointerOnVideo
        frameOutput?.setPointer(onVideo ? CGPoint(
            x: (position.x - frame.minX) / frame.width,
            y: (position.y - frame.minY) / frame.height
        ) : nil)
        setCursorHidden(onDisplay && (!request.show_cursor || onVideo))
    }

    private func setCursorHidden(_ hidden: Bool) {
        guard cursorHidden != hidden else { return }
        if hidden { NSCursor.hide() } else { NSCursor.unhide() }
        cursorHidden = hidden
    }

    private func startDisplayLease(_ display: CGDirectDisplayID) throws {
        let area = CGDisplayBounds(display)
        let coordinates = ["x": Int(area.minX), "y": Int(area.minY),
                           "width": Int(area.width), "height": Int(area.height)]
        capturedArea = coordinates
        nextInputLease = .distantPast
        let data = try JSONSerialization.data(withJSONObject: coordinates)
        try data.write(to: leaseURL, options: .atomic)
        displayLease = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self, self.displayLease != nil else { return }
                do {
                    try data.write(to: self.leaseURL, options: .atomic)
                    try self.renewInputMapping()
                }
                catch { self.end("Could not update the selected display for mouse input.") }
            }
        }
    }

    private func releaseDisplayLease() {
        cursorTimer?.invalidate()
        cursorTimer = nil
        setCursorHidden(false)
        pointerOnVideo = false
        guard let displayLease else { return }
        displayLease.invalidate()
        self.displayLease = nil
        capturedArea = nil
        incomingVideoSize = nil
        try? FileManager.default.removeItem(at: leaseURL)
        try? FileManager.default.removeItem(at: inputURL)
    }

    private func offer(_ frame: Data, current: UUID) {
        guard session == current else { return }
        latest = frame
        if viewer != nil { sendLatest(current) }
    }

    private func sendLatest(_ current: UUID) {
        guard session == current, !sending, let connection, let frame = latest else { return }
        latest = nil
        sending = true
        var length = UInt32(frame.count).bigEndian
        var packet = withUnsafeBytes(of: &length) { Data($0) }
        packet.append(frame)
        connection.send(content: packet, completion: .contentProcessed { [weak self] error in
            Task { @MainActor in
                guard let self, self.session == current else { return }
                self.sending = false
                if error != nil { self.peerEnded(current) } else { self.sendLatest(current) }
            }
        })
    }

    private func readHeader(_ current: UUID) {
        connection?.receive(minimumIncompleteLength: 4, maximumLength: 4) { [weak self] data, _, _, _ in
            Task { @MainActor in
                guard let self, self.session == current else { return }
                guard let data, data.count == 4 else { self.peerEnded(current); return }
                let count = data.reduce(0) { ($0 << 8) | Int($1) }
                guard (1...maxFrameBytes).contains(count) else { self.end("Received an invalid video frame."); return }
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
                self.readHeader(current)
                self.decodeLatest(current)
            }
        }
    }

    // Keep draining the socket while ImageIO decodes. A newer complete JPEG
    // replaces the waiting one, so slow painting cannot build a decode queue.
    private func decodeLatest(_ current: UUID) {
        guard !decoding, let data = pendingDecode else { return }
        pendingDecode = nil
        decoding = true
        decodeQueue.async { [weak self] in
            let image: CGImage? = autoreleasepool {
                guard let source = CGImageSourceCreateWithData(data as CFData, nil),
                      let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                      let width = info[kCGImagePropertyPixelWidth] as? Int, (1...1920).contains(width),
                      let height = info[kCGImagePropertyPixelHeight] as? Int, (1...1080).contains(height)
                else { return nil }
                let options = [kCGImageSourceShouldCacheImmediately: true] as CFDictionary
                return CGImageSourceCreateImageAtIndex(source, 0, options)
            }
            DispatchQueue.main.async {
                guard let self, self.session == current else { return }
                self.decoding = false
                guard let image else { self.end("Received an invalid display image."); return }
                self.decodeLatest(current)
                let frame = NSImage(cgImage: image, size: .zero)
                self.view.image = frame
                self.updateInputMapping(frame)
            }
        }
    }

    private func updateInputMapping(_ image: NSImage) {
        guard request != nil, let pixels = image.representations.first else { return }
        let width = pixels.pixelsWide, height = pixels.pixelsHigh
        if incomingVideoSize?.width != width || incomingVideoSize?.height != height {
            incomingVideoSize = (width, height)
            nextInputLease = .distantPast
        }
        do { try renewInputMapping() }
        catch { end("Could not update the input mapping.") }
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
        session = UUID()
        releaseDisplayLease()
        listener?.cancel()
        listener = nil
        connection?.cancel()
        connection = nil
        if let stream { Task { try? await stream.stopCapture() } }
        stream = nil
        frameOutput = nil
        latest = nil
        sending = false
        pendingDecode = nil
        decoding = false
        viewer?.orderOut(nil)
        viewer = nil
        view.image = nil
        picker.isEnabled = true
        start.isEnabled = !displays.isEmpty
        stopButton.isEnabled = false
        status.stringValue = message
        if request == nil && !managedSession { chooser?.makeKeyAndOrderFront(nil) }
    }

    func windowWillClose(_ notification: Notification) { NSApp.terminate(nil) }
    func applicationWillTerminate(_ notification: Notification) {
        requestTimer?.invalidate()
        releaseDisplayLease()
    }
}

@main
private struct DisplaySwapMain {
    @MainActor
    static func main() {
        let app = NSApplication.shared
        let delegate = SwapApp()
        app.delegate = delegate
        app.setActivationPolicy(.regular)
        app.run()
    }
}
