import Foundation
import VideoToolbox

let maxFrameBytes = 4_000_000

enum WireCodec: UInt8 {
    case jpeg = 0, h264 = 1, hevc = 2

    var name: String {
        switch self {
        case .jpeg: return "jpeg"
        case .h264: return "h264"
        case .hevc: return "hevc"
        }
    }

    var type: CMVideoCodecType {
        switch self {
        case .jpeg: return kCMVideoCodecType_JPEG
        case .h264: return kCMVideoCodecType_H264
        case .hevc: return kCMVideoCodecType_HEVC
        }
    }

    static func negotiate(_ request: String?, mask: UInt8, receiving: Bool) -> WireCodec {
        let candidates: [WireCodec]
        switch request {
        case "auto": candidates = [.h264, .hevc]
        case "h264": candidates = [.h264]
        case "hevc": candidates = [.hevc]
        default: return .jpeg
        }
        return candidates.first { mask & $0.rawValue != 0 &&
            (!receiving || VTIsHardwareDecodeSupported($0.type)) } ?? .jpeg
    }
}

// VideoToolbox outputs length-prefixed NALs. The wire carries one complete
// Annex B access unit, including the codec parameter sets at every sync frame.
private func accessUnit(_ sample: CMSampleBuffer, codec: WireCodec) -> Data? {
    guard let block = sample.dataBuffer, let format = sample.formatDescription else { return nil }
    let bytes = CMBlockBufferGetDataLength(block)
    guard (5...maxFrameBytes).contains(bytes) else { return nil }
    var data = Data()
    data.reserveCapacity(bytes + 256)
    let flags = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[CFString: Any]]
    if flags?.first?[kCMSampleAttachmentKey_NotSync] as? Bool != true {
        for index in 0..<(codec == .hevc ? 3 : 2) {
            var pointer: UnsafePointer<UInt8>?
            var size = 0
            var header: Int32 = 0
            let status: OSStatus
            if codec == .hevc {
                status = CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(format,
                    parameterSetIndex: index, parameterSetPointerOut: &pointer, parameterSetSizeOut: &size,
                    parameterSetCountOut: nil, nalUnitHeaderLengthOut: &header)
            } else {
                status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format,
                    parameterSetIndex: index, parameterSetPointerOut: &pointer, parameterSetSizeOut: &size,
                    parameterSetCountOut: nil, nalUnitHeaderLengthOut: &header)
            }
            guard status == noErr, header == 4, let pointer, (1...65536).contains(size) else { return nil }
            data.append(contentsOf: [0, 0, 0, 1])
            data.append(pointer, count: size)
        }
    }
    let prefix = data.count
    let end = prefix + bytes
    guard end <= maxFrameBytes else { return nil }
    data.count = end
    let valid = data.withUnsafeMutableBytes { (raw: UnsafeMutableRawBufferPointer) -> Bool in
        guard let p = raw.baseAddress,
              CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: bytes,
                                         destination: p.advanced(by: prefix)) == noErr else { return false }
        var offset = prefix
        while offset < end {
            guard offset + 4 <= end else { return false }
            let count = Int(UInt32(bigEndian: raw.loadUnaligned(fromByteOffset: offset, as: UInt32.self)))
            guard count > 0, offset + 4 + count <= end else { return false }
            raw.storeBytes(of: UInt32(1).bigEndian, toByteOffset: offset, as: UInt32.self)
            offset += 4 + count
        }
        return true
    }
    return valid ? data : nil
}

// Called only on the dedicated encoder queue. One access unit may be in
// flight. The sender coalesces raw capture buffers until the write completes.
final class HardwareEncoder {
    let width: Int
    let height: Int
    private let codec: WireCodec
    private let session: VTCompressionSession

    init?(_ codec: WireCodec, width: Int, height: Int) {
        guard codec != .jpeg, (2...1920).contains(width), (2...1080).contains(height) else { return nil }
        self.codec = codec
        self.width = width & ~1
        self.height = height & ~1
        let input: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferIOSurfacePropertiesKey: [:] as [String: Any],
            kCVPixelBufferMetalCompatibilityKey: true
        ]
        var created: VTCompressionSession?
        // Some hardware supports HEVC but not its low-latency rate controller.
        for lowLatency in [true, false] {
            var spec = [kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: true]
            if lowLatency { spec[kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = true }
            if VTCompressionSessionCreate(allocator: nil, width: Int32(self.width), height: Int32(self.height),
                codecType: codec.type, encoderSpecification: spec as CFDictionary,
                imageBufferAttributes: input as CFDictionary, compressedDataAllocator: nil,
                outputCallback: nil, refcon: nil, compressionSessionOut: &created) == noErr { break }
        }
        guard let session = created else { return nil }
        self.session = session
        func set(_ key: CFString, _ value: Any) {
            VTSessionSetProperty(session, key: key, value: value as CFTypeRef)
        }
        set(kVTCompressionPropertyKey_RealTime, true)
        set(kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, true)
        set(kVTCompressionPropertyKey_ExpectedFrameRate, 60)
        set(kVTCompressionPropertyKey_AllowOpenGOP, false)
        set(kVTCompressionPropertyKey_MaxFrameDelayCount, 0)
        set(kVTCompressionPropertyKey_MaxKeyFrameInterval, 60)
        set(kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, 2.0)
        set(kVTCompressionPropertyKey_AverageBitRate, max(2_000_000, width * height * (codec == .hevc ? 8 : 12)))
        guard VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AllowFrameReordering,
                                   value: kCFBooleanFalse) == noErr,
              VTCompressionSessionPrepareToEncodeFrames(session) == noErr else { return nil }
    }

    deinit { VTCompressionSessionInvalidate(session) }

    func newBuffer() -> CVPixelBuffer? {
        var pixel: CVPixelBuffer?
        guard let pool = VTCompressionSessionGetPixelBufferPool(session),
              CVPixelBufferPoolCreatePixelBuffer(nil, pool, &pixel) == kCVReturnSuccess else { return nil }
        return pixel
    }

    private final class Result: @unchecked Sendable {
        let ready = DispatchSemaphore(value: 0)
        var data: Data?
    }

    func encode(_ buffer: CVPixelBuffer) -> Data? {
        let result = Result()
        let codec = self.codec
        let status = VTCompressionSessionEncodeFrame(session, imageBuffer: buffer,
            presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()),
            duration: CMTime(value: 1, timescale: 60), frameProperties: nil, infoFlagsOut: nil
        ) { error, _, sample in
            if error == noErr, let sample { result.data = accessUnit(sample, codec: codec) }
            result.ready.signal()
        }
        guard status == noErr, result.ready.wait(timeout: .now() + 1) == .success else { return nil }
        return result.data
    }
}

// Parse three- and four-byte Annex B prefixes. Restrict the number of NALs
// and parameter sizes before allocating anything for the decoder.
private struct AnnexB {
    var parameters: [Range<Int>] = []
    var slices: [Range<Int>] = []
    var bytes = 0

    init?(_ data: UnsafeRawBufferPointer, codec: WireCodec) {
        guard (5...maxFrameBytes).contains(data.count) else { return nil }
        let expected = codec == .hevc ? [32, 33, 34] : [7, 8]
        var sets: [Int: Range<Int>] = [:]
        var begin = 0, index = 0, count = 0
        while index <= data.count {
            let zeros = index
            while index < data.count && data[index] == 0 { index += 1 }
            if index == data.count || (index - zeros >= 2 && data[index] == 1) {
                if begin != 0 {
                    guard zeros - begin >= (codec == .hevc ? 3 : 2), count < 2048,
                          data[begin] & 0x80 == 0 else { return nil }
                    let type = codec == .hevc ? Int((data[begin] >> 1) & 63) : Int(data[begin] & 31)
                    let range = begin..<zeros
                    if expected.contains(type) {
                        guard range.count <= 65536 else { return nil }
                        sets[type] = range
                    } else if codec == .hevc ? type <= 31 : (1...5).contains(type) {
                        slices.append(range)
                        bytes += 4 + range.count
                    }
                    count += 1
                } else if zeros != 0 { return nil }
                begin = index + 1
            } else if begin == 0 { return nil }
            index += 1
        }
        parameters = expected.compactMap { sets[$0] }
        guard !slices.isEmpty, bytes <= maxFrameBytes,
              parameters.isEmpty || parameters.count == expected.count else { return nil }
    }
}

// Created once per connection and handed to the serial decoder queue. The
// main actor never accesses its mutable state. A P-frame may reference a
// previous access unit, so only rendered images may be skipped.
final class HardwareDecoder: @unchecked Sendable {
    private let codec: WireCodec
    private var session: VTDecompressionSession?
    private var format: CMVideoFormatDescription?
    private var parameterSets: [Data] = []

    init(_ codec: WireCodec) { self.codec = codec }

    deinit { if let session { VTDecompressionSessionInvalidate(session) } }

    private func configure(_ data: UnsafeRawBufferPointer, parameters: [Range<Int>]) -> Bool {
        if parameters.isEmpty { return session != nil }
        guard let base = data.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return false }
        let pointers = parameters.map { base.advanced(by: $0.lowerBound) }
        let sizes = parameters.map { $0.count }
        let sets = parameters.map { Data(bytes: base.advanced(by: $0.lowerBound), count: $0.count) }
        if sets == parameterSets { return session != nil }
        var description: CMVideoFormatDescription?
        let status: OSStatus
        if codec == .hevc {
            status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(allocator: nil,
                parameterSetCount: pointers.count, parameterSetPointers: pointers, parameterSetSizes: sizes,
                nalUnitHeaderLength: 4, extensions: nil, formatDescriptionOut: &description)
        } else {
            status = CMVideoFormatDescriptionCreateFromH264ParameterSets(allocator: nil,
                parameterSetCount: pointers.count, parameterSetPointers: pointers, parameterSetSizes: sizes,
                nalUnitHeaderLength: 4, formatDescriptionOut: &description)
        }
        guard status == noErr, let description else { return false }
        let size = CMVideoFormatDescriptionGetDimensions(description)
        guard (1...1920).contains(size.width), (1...1080).contains(size.height) else { return false }
        let spec = [kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: true]
        let attributes: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
            kCVPixelBufferIOSurfacePropertiesKey: [:] as [String: Any]
        ]
        var created: VTDecompressionSession?
        guard VTDecompressionSessionCreate(allocator: nil, formatDescription: description,
                decoderSpecification: spec as CFDictionary, imageBufferAttributes: attributes as CFDictionary,
                outputCallback: nil, decompressionSessionOut: &created) == noErr, let created else { return false }
        VTSessionSetProperty(created, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        if let session { VTDecompressionSessionInvalidate(session) }
        session = created
        format = description
        parameterSets = sets
        return true
    }

    private func makeSample(_ data: UnsafeRawBufferPointer) -> CMSampleBuffer? {
        guard let unit = AnnexB(data, codec: codec), let base = data.baseAddress,
              configure(data, parameters: unit.parameters), let format else { return nil }
        var storage: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil, blockLength: unit.bytes,
              blockAllocator: nil, customBlockSource: nil, offsetToData: 0, dataLength: unit.bytes,
              flags: 0, blockBufferOut: &storage) == noErr, let storage else { return nil }
        var offset = 0
        for range in unit.slices {
            var length = UInt32(range.count).bigEndian
            guard CMBlockBufferReplaceDataBytes(with: &length, blockBuffer: storage,
                    offsetIntoDestination: offset, dataLength: 4) == noErr,
                  CMBlockBufferReplaceDataBytes(with: base.advanced(by: range.lowerBound), blockBuffer: storage,
                    offsetIntoDestination: offset + 4, dataLength: range.count) == noErr else { return nil }
            offset += range.count + 4
        }
        var sample: CMSampleBuffer?
        var timing = CMSampleTimingInfo(duration: .invalid,
            presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
        guard CMSampleBufferCreateReady(allocator: nil, dataBuffer: storage, formatDescription: format,
                sampleCount: 1, sampleTimingEntryCount: 1, sampleTimingArray: &timing, sampleSizeEntryCount: 1,
                sampleSizeArray: &offset, sampleBufferOut: &sample) == noErr else { return nil }
        return sample
    }

    private final class Result: @unchecked Sendable {
        var image: CVPixelBuffer?
    }

    func decode(_ data: Data) -> CVPixelBuffer? {
        guard let sample = data.withUnsafeBytes(makeSample), let session else { return nil }
        let result = Result()
        // Neither asynchronous nor temporal processing is enabled. The
        // callback has run before this call returns, even on a static desktop.
        let status = VTDecompressionSessionDecodeFrame(session, sampleBuffer: sample,
                                                      flags: [], infoFlagsOut: nil) { code, _, image, _, _ in
            if code == noErr { result.image = image }
        }
        return status == noErr ? result.image : nil
    }
}
