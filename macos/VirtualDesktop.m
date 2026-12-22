#import "VirtualDesktop.h"
#import <Foundation/Foundation.h>

// These CoreGraphics classes are private. Look them up at runtime and keep
// the optional desktop scoped to the lifetime of one connected viewer.
@interface OKOMDescriptor : NSObject
@property(strong) NSString *name;
@property(strong) dispatch_queue_t queue;
@property unsigned vendorID, productID, serialNum, serialNumber;
@property unsigned maxPixelsWide, maxPixelsHigh;
@property CGSize sizeInMillimeters;
@property CGPoint redPrimary, greenPrimary, bluePrimary, whitePoint;
@end
@interface OKOMMode : NSObject
- (instancetype)initWithWidth:(unsigned)width height:(unsigned)height refreshRate:(double)rate;
@end
@interface OKOMSettings : NSObject
@property(strong) NSArray *modes;
@property unsigned hiDPI;
@end
@interface OKOMDesktop : NSObject
- (instancetype)initWithDescriptor:(OKOMDescriptor *)descriptor;
- (BOOL)applySettings:(OKOMSettings *)settings;
@property(readonly) CGDirectDisplayID displayID;
@end

static OKOMDesktop *desktop;

CGDirectDisplayID OKOMCreateDesktop(unsigned width, unsigned height) {
    if (desktop || width < 320 || height < 240 || width > 1920 || height > 1080) return 0;
    @try {
        OKOMDescriptor *spec = [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
        if (!spec) return 0;
        spec.name = @"OKOM · Windows monitor";
        spec.queue = dispatch_get_main_queue();
        // Stable identity lets macOS remember the user's native arrangement.
        spec.vendorID = 0x4f4b;
        spec.productID = 0x4f4d;
        spec.serialNum = 1;
        if ([spec respondsToSelector:@selector(setSerialNumber:)]) spec.serialNumber = 1;
        spec.maxPixelsWide = width;
        spec.maxPixelsHigh = height;
        spec.sizeInMillimeters = CGSizeMake(width * 0.25, height * 0.25);
        spec.redPrimary = CGPointMake(0.64, 0.33);
        spec.greenPrimary = CGPointMake(0.30, 0.60);
        spec.bluePrimary = CGPointMake(0.15, 0.06);
        spec.whitePoint = CGPointMake(0.3127, 0.329);
        OKOMMode *mode = [(OKOMMode *)[NSClassFromString(@"CGVirtualDisplayMode") alloc]
            initWithWidth:width height:height refreshRate:60.0];
        if (!mode) return 0;
        OKOMSettings *settings = [NSClassFromString(@"CGVirtualDisplaySettings") new];
        if (!settings) return 0;
        settings.hiDPI = 0;
        settings.modes = @[mode];
        OKOMDesktop *candidate = [(OKOMDesktop *)[NSClassFromString(@"CGVirtualDisplay") alloc]
            initWithDescriptor:spec];
        if (![candidate applySettings:settings] || !candidate.displayID) return 0;
        desktop = candidate;
        return desktop.displayID;
    } @catch (NSException *exception) {
        NSLog(@"OKOM virtual display unavailable: %@", exception.name);
        return 0;
    }
}

// Some MacBooks initially mirror the internal panel to a new display.
// Only detach links involving our own screen, never other mirror groups.
bool OKOMExtendDesktop(CGDirectDisplayID display) {
    if (!desktop || !display || desktop.displayID != display) return false;
    if (!CGDisplayIsInMirrorSet(display)) return true;
    CGDirectDisplayID list[32];
    uint32_t count = 0;
    if (CGGetOnlineDisplayList(32, list, &count)) return false;
    CGDisplayConfigRef change = NULL;
    if (CGBeginDisplayConfiguration(&change)) return false;
    for (unsigned i = 0; i < count; i++) {
        CGDirectDisplayID parent = CGDisplayMirrorsDisplay(list[i]);
        if (parent != display && !(parent && list[i] == display)) continue;
        if (CGConfigureDisplayMirrorOfDisplay(change, list[i], kCGNullDirectDisplay)) {
            CGCancelDisplayConfiguration(change);
            return false;
        }
    }
    return CGCompleteDisplayConfiguration(change, kCGConfigureForSession) == kCGErrorSuccess;
}

void OKOMReleaseDesktop(void) {
    desktop = nil;
}
