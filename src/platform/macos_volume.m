#import <AppKit/AppKit.h>
#include <IOKit/hidsystem/IOLLEvent.h>
#include <stdbool.h>
#include <stdint.h>

double okom_double_click_interval(void) {
    @autoreleasepool {
        return NSEvent.doubleClickInterval;
    }
}

bool okom_read_aux_button(CGEventRef event, uint16_t *key, bool *down) {
    @autoreleasepool {
        NSEvent *native = [NSEvent eventWithCGEvent:event];
        if (!native || native.type != NSEventTypeSystemDefined ||
            native.subtype != NX_SUBTYPE_AUX_CONTROL_BUTTONS) {
            return false;
        }
        uint32_t data = (uint32_t)native.data1;
        uint8_t state = (uint8_t)(data >> 8);
        if (state != NX_KEYDOWN && state != NX_KEYUP) {
            return false;
        }
        *key = data >> 16;
        *down = state == NX_KEYDOWN;
        return true;
    }
}

CGEventRef okom_create_aux_button(uint16_t key, bool down) {
    @autoreleasepool {
        uint32_t flags = (down ? NX_KEYDOWN : NX_KEYUP) << 8;
        NSEvent *event = [NSEvent otherEventWithType:NSEventTypeSystemDefined
                                           location:NSZeroPoint
                                      modifierFlags:flags
                                          timestamp:0
                                       windowNumber:0
                                            context:nil
                                            subtype:NX_SUBTYPE_AUX_CONTROL_BUTTONS
                                              data1:((uint32_t)key << 16) | flags
                                              data2:-1];
        CGEventRef quartz = event.CGEvent;
        return quartz ? CGEventCreateCopy(quartz) : NULL;
    }
}
