#import <AppKit/AppKit.h>
#include <math.h>

static NSMutableDictionary *ReadLayoutJSON(NSURL *url) {
    NSData *data = [NSData dataWithContentsOfURL:url];
    if (!data) return nil;
    id value = [NSJSONSerialization JSONObjectWithData:data options:NSJSONReadingMutableContainers error:NULL];
    return [value isKindOfClass:NSMutableDictionary.class] ? value : nil;
}

static NSRect DisplayRect(NSDictionary *display) {
    return NSMakeRect([display[@"x"] doubleValue], [display[@"y"] doubleValue],
                      [display[@"width"] doubleValue], [display[@"height"] doubleValue]);
}

static NSArray<NSString *> *SortedNames(NSDictionary *values) {
    return [[values allKeys] sortedArrayUsingSelector:@selector(localizedStandardCompare:)];
}

@interface OKOMArrangement : NSView
@property NSDictionary *displays;
@property NSString *selected;
@property (copy) void (^selectDisplay)(NSString *);
@property (copy) void (^moveDisplay)(NSString *, NSPoint);
@property CGFloat ratio;
@property NSPoint offset;
@property NSPoint start;
@property NSPoint origin;
@property NSString *dragging;
@end

@implementation OKOMArrangement
- (BOOL)isFlipped { return YES; }
- (NSRect)visibleRectForDisplay:(NSDictionary *)value {
    NSRect display = DisplayRect(value);
    return NSMakeRect(self.offset.x + display.origin.x * self.ratio, self.offset.y + display.origin.y * self.ratio,
                      display.size.width * self.ratio, display.size.height * self.ratio);
}
- (void)drawRect:(NSRect)dirtyRect {
    [NSColor.controlBackgroundColor setFill];
    NSRectFill(dirtyRect);
    if (self.displays.count == 0) return;
    if (!self.dragging) {
        NSRect all = NSZeroRect;
        for (NSDictionary *display in self.displays.allValues) all = NSUnionRect(all, DisplayRect(display));
        self.ratio = MIN(MAX(1, NSWidth(self.bounds) - 38) / MAX(1, NSWidth(all)),
                         MAX(1, NSHeight(self.bounds) - 38) / MAX(1, NSHeight(all)));
        self.offset = NSMakePoint((NSWidth(self.bounds) - NSWidth(all) * self.ratio) / 2 - NSMinX(all) * self.ratio,
                                  (NSHeight(self.bounds) - NSHeight(all) * self.ratio) / 2 - NSMinY(all) * self.ratio);
    }
    for (NSString *name in SortedNames(self.displays)) {
        NSDictionary *display = self.displays[name];
        NSRect rect = [self visibleRectForDisplay:display];
        BOOL selected = [name isEqualToString:self.selected];
        [(selected ? NSColor.controlAccentColor : NSColor.windowBackgroundColor) setFill];
        NSBezierPath *outline = [NSBezierPath bezierPathWithRoundedRect:rect xRadius:7 yRadius:7];
        [outline fill];
        [NSColor.separatorColor setStroke];
        [outline stroke];
        NSDictionary *textStyle = @{NSFontAttributeName: [NSFont systemFontOfSize:13 weight:NSFontWeightSemibold],
                                    NSForegroundColorAttributeName: selected ? NSColor.whiteColor : NSColor.labelColor};
        NSSize size = [name sizeWithAttributes:textStyle];
        [name drawAtPoint:NSMakePoint(NSMidX(rect) - size.width / 2, NSMidY(rect) - size.height / 2) withAttributes:textStyle];
    }
}
- (void)mouseDown:(NSEvent *)event {
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    for (NSString *name in SortedNames(self.displays).reverseObjectEnumerator) {
        if (!NSPointInRect(point, [self visibleRectForDisplay:self.displays[name]])) continue;
        self.dragging = name;
        self.start = point;
        self.origin = DisplayRect(self.displays[name]).origin;
        self.selectDisplay(name);
        break;
    }
}
- (void)mouseDragged:(NSEvent *)event {
    if (!self.dragging || self.ratio == 0) return;
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    NSPoint next = NSMakePoint(round(self.origin.x + (point.x - self.start.x) / self.ratio),
                               round(self.origin.y + (point.y - self.start.y) / self.ratio));
    if (!(event.modifierFlags & NSEventModifierFlagShift)) {
        NSRect size = DisplayRect(self.displays[self.dragging]);
        CGFloat bestX = 8 / self.ratio, bestY = bestX;
        for (NSString *name in self.displays) {
            if ([name isEqualToString:self.dragging]) continue;
            NSRect other = DisplayRect(self.displays[name]);
            CGFloat xTargets[] = {NSMinX(other), NSMaxX(other), NSMinX(other) - NSWidth(size), NSMaxX(other) - NSWidth(size)};
            CGFloat yTargets[] = {NSMinY(other), NSMaxY(other), NSMinY(other) - NSHeight(size), NSMaxY(other) - NSHeight(size)};
            for (int i = 0; i < 4; i++) {
                CGFloat dx = fabs(next.x - xTargets[i]), dy = fabs(next.y - yTargets[i]);
                if (dx < bestX) { point.x = xTargets[i]; bestX = dx; }
                if (dy < bestY) { point.y = yTargets[i]; bestY = dy; }
            }
        }
        if (bestX < 8 / self.ratio) next.x = point.x;
        if (bestY < 8 / self.ratio) next.y = point.y;
    }
    self.moveDisplay(self.dragging, next);
}
- (void)mouseUp:(NSEvent *)event {
    self.dragging = nil;
    self.needsDisplay = YES;
}
@end

@interface OKOMLayoutWindow : NSWindowController <NSWindowDelegate, NSTextFieldDelegate>
@property NSURL *state;
@property NSDictionary *snapshot;
@property NSMutableDictionary *draft;
@property NSDictionary *version;
@property NSString *selected;
@property NSString *pending;
@property NSDate *deadline;
@property BOOL dirty;
@property BOOL standalone;
@property OKOMArrangement *canvas;
@property NSPopUpButton *selection;
@property NSArray<NSTextField *> *coordinates;
@property NSPopUpButton *source;
@property NSPopUpButton *target;
@property NSPopUpButton *mappings;
@property NSPopUpButton *priority;
@property NSPopUpButton *unlisted;
@property NSPopUpButton *macDisplay;
@property NSPopUpButton *windowsDisplay;
@property NSButton *swap;
@property NSButton *save;
@property NSTextField *status;
@property NSTimer *refresh;
- (instancetype)initWithState:(NSURL *)state;
@end

static NSStackView *Stack(NSArray<NSView *> *views, BOOL vertical) {
    NSStackView *stack = [NSStackView stackViewWithViews:views];
    stack.orientation = vertical ? NSUserInterfaceLayoutOrientationVertical : NSUserInterfaceLayoutOrientationHorizontal;
    stack.alignment = vertical ? NSLayoutAttributeLeading : NSLayoutAttributeCenterY;
    stack.spacing = 9;
    return stack;
}

static NSTextField *Heading(NSString *text) {
    NSTextField *label = [NSTextField labelWithString:text];
    label.font = [NSFont systemFontOfSize:15 weight:NSFontWeightSemibold];
    return label;
}

static NSPopUpButton *Picker(void) {
    return [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 0, 180, 26) pullsDown:NO];
}

static void Choice(NSPopUpButton *picker, NSString *title, id value) {
    [picker addItemWithTitle:title];
    picker.lastItem.representedObject = value;
}

static void SelectChoice(NSPopUpButton *picker, id value) {
    for (NSMenuItem *item in picker.itemArray) {
        if ([item.representedObject isEqual:value]) { [picker selectItem:item]; return; }
    }
}

@implementation OKOMLayoutWindow
- (NSButton *)button:(NSString *)title action:(SEL)action {
    return [NSButton buttonWithTitle:title target:self action:action];
}

- (instancetype)initWithState:(NSURL *)state {
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 900, 667)
         styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable
           backing:NSBackingStoreBuffered defer:NO];
    if (!(self = [super initWithWindow:window])) return nil;
    self.state = state;
    window.title = @"One Keyboard One Mouse · Layout";
    window.delegate = self;
    [window center];
    _canvas = [[OKOMArrangement alloc] initWithFrame:NSZeroRect];
    [_canvas.widthAnchor constraintEqualToConstant:548].active = YES;
    [_canvas.heightAnchor constraintEqualToConstant:322].active = YES;
    __weak OKOMLayoutWindow *editor = self;
    _canvas.selectDisplay = ^(NSString *name) { editor.selected = name; [editor updateSelection]; };
    _canvas.moveDisplay = ^(NSString *name, NSPoint point) {
        NSMutableDictionary *rect = editor.draft[@"displays"][name];
        rect[@"x"] = @((NSInteger)point.x); rect[@"y"] = @((NSInteger)point.y);
        [editor updateCoordinates];
        [editor changed];
    };
    _selection = Picker();
    _selection.target = self; _selection.action = @selector(selectDisplay:);
    NSMutableArray *coordinates = [NSMutableArray new], *fields = [NSMutableArray new];
    for (NSString *name in @[@"X", @"Y", @"Width", @"Height"]) {
        NSTextField *field = [NSTextField textFieldWithString:@""];
        field.delegate = self;
        field.accessibilityLabel = name;
        [field.widthAnchor constraintEqualToConstant:76].active = YES;
        [coordinates addObject:field];
        [fields addObject:Stack(@[[NSTextField labelWithString:name], field], YES)];
    }
    _coordinates = coordinates;
    _source = Picker(); _target = Picker(); _mappings = Picker();
    _mappings.target = self; _mappings.action = @selector(pickMapping:);
    [self fillKeys:_source]; [self fillKeys:_target];
    NSStackView *left = Stack(@[Heading(@"Display arrangement"), _canvas, _selection,
        Stack(fields, NO), Heading(@"Key mappings"),
        Stack(@[_source, [NSTextField labelWithString:@"→"], _target, [self button:@"Set mapping" action:@selector(setMapping:)]], NO),
        Stack(@[_mappings, [self button:@"Remove mapping" action:@selector(removeMapping:)]], NO)], YES);
    _priority = Picker(); _unlisted = Picker();
    _windowsDisplay = Picker(); _macDisplay = Picker();
    _swap = [self button:@"Swap displays" action:@selector(toggleSwap:)];
    NSStackView *right = Stack(@[Heading(@"Display swap"), [NSTextField labelWithString:@"Windows display"], _windowsDisplay,
        [NSTextField labelWithString:@"Mac display"], _macDisplay, _swap, Heading(@"Controller priority"), _priority,
        Stack(@[[self button:@"Move up" action:@selector(moveUp:)], [self button:@"Move down" action:@selector(moveDown:)]], NO),
        Heading(@"Add paired device"), _unlisted, [self button:@"Add to layout" action:@selector(addDevice:)]], YES);
    NSStackView *body = Stack(@[left, right], NO);
    body.alignment = NSLayoutAttributeTop;
    body.spacing = 22;
    _status = [NSTextField wrappingLabelWithString:@""];
    [_status.widthAnchor constraintEqualToConstant:690].active = YES;
    _save = [self button:@"Save layout" action:@selector(saveLayout:)];
    _save.keyEquivalent = @"s";
    _save.keyEquivalentModifierMask = NSEventModifierFlagCommand;
    NSStackView *content = Stack(@[body, Stack(@[_status, _save], NO)], YES);
    content.spacing = 22;
    content.edgeInsets = NSEdgeInsetsMake(22, 22, 22, 22);
    window.contentView = content;
    [self poll];
    self.refresh = [NSTimer scheduledTimerWithTimeInterval:0.15 repeats:YES block:^(NSTimer *timer) { [editor poll]; }];
    return self;
}

- (void)fillKeys:(NSPopUpButton *)picker {
    Choice(picker, @"Choose key", @0);
    NSArray *mods = @[@"Left Control", @"Left Shift", @"Left Option", @"Left Command",
                      @"Right Control", @"Right Shift", @"Right Option", @"Right Command"];
    for (NSUInteger i = 0; i < mods.count; i++) Choice(picker, mods[i], @(224 + i));
    for (int i = 0; i < 26; i++) Choice(picker, [NSString stringWithFormat:@"%C", (unichar)('A' + i)], @(4 + i));
    for (int i = 0; i < 12; i++) Choice(picker, [NSString stringWithFormat:@"F%d", i + 1], @(58 + i));
    NSArray *names = @[@"Enter", @"Escape", @"Backspace", @"Tab", @"Space"];
    for (NSUInteger i = 0; i < names.count; i++) Choice(picker, names[i], @(40 + i));
    NSArray *extras = @[@"Page Up", @"Delete", @"End", @"Page Down", @"Right arrow", @"Left arrow", @"Down arrow", @"Up arrow"];
    for (NSUInteger i = 0; i < extras.count; i++) Choice(picker, extras[i], @(75 + i));
    Choice(picker, @"Mute", @127); Choice(picker, @"Volume up", @128); Choice(picker, @"Volume down", @129);
}

- (NSString *)nameForKey:(NSNumber *)key {
    for (NSMenuItem *item in self.source.itemArray)
        if ([item.representedObject isEqual:key]) return item.title;
    return [NSString stringWithFormat:@"HID %@", key];
}

- (void)poll {
    NSDictionary *current = ReadLayoutJSON([self.state URLByAppendingPathComponent:@"native-layout.json"]);
    if (!current) { self.status.stringValue = @"Start OKOM to edit the shared layout."; self.save.enabled = NO; return; }
    BOOL catalogChanged = ![current[@"devices"] isEqual:self.snapshot[@"devices"]];
    self.snapshot = current;
    if (self.pending) {
        NSDictionary *reply = ReadLayoutJSON([self.state URLByAppendingPathComponent:@"native-layout-result.json"]);
        BOOL matches = [reply[@"id"] isEqual:self.pending];
        if (!matches && [self.deadline timeIntervalSinceNow] > 0) return;
        self.pending = nil;
        if (!matches || [reply[@"error"] isKindOfClass:NSString.class]) {
            self.status.stringValue = (matches && [reply[@"error"] isKindOfClass:NSString.class]) ? reply[@"error"] : @"OKOM did not respond.";
            self.save.enabled = self.dirty;
            return;
        }
        self.dirty = NO;
    }
    if (!self.dirty && ![self.version isEqual:current[@"profile"][@"version"]]) {
        self.version = current[@"profile"][@"version"];
        self.draft = current[@"profile"][@"layout"];
        [self reloadControls];
    } else if (catalogChanged) {
        [self updateDevices];
    }
    if (!self.dirty) {
        NSString *leader = [current[@"leader"] isKindOfClass:NSString.class] ? current[@"leader"] : @"Unavailable";
        self.status.stringValue = [NSString stringWithFormat:@"Main device · %@%@", leader,
            [current[@"swap_active"] boolValue] ? @"     •     Swap running" : [self swapEnabled] ? @"     •     Waiting for both displays" : @""];
    }
    self.save.enabled = self.dirty;
}

- (void)reloadControls {
    NSDictionary *displays = self.draft[@"displays"];
    if (!displays[self.selected ?: @""]) self.selected = SortedNames(displays).firstObject;
    NSMutableArray *order = self.draft[@"priority"] ?: [NSMutableArray new];
    for (NSString *name in SortedNames(displays)) if (![order containsObject:name]) [order addObject:name];
    self.draft[@"priority"] = order;
    [self.selection removeAllItems];
    for (NSString *name in SortedNames(displays)) Choice(self.selection, name, name);
    self.canvas.displays = displays;
    [self updateSelection];
    [self updatePriority:nil];
    [self updateDevices];
}

- (void)updateSelection {
    SelectChoice(self.selection, self.selected);
    self.canvas.selected = self.selected;
    [self updateCoordinates];
    [self.mappings removeAllItems];
    NSDictionary *map = self.selected ? self.draft[@"keymap"][self.selected] : nil;
    for (NSString *code in SortedNames(map)) {
        Choice(self.mappings, [NSString stringWithFormat:@"%@ → %@", [self nameForKey:@(code.intValue)],
                               [self nameForKey:map[code]]], @(code.intValue));
    }
}

- (void)updateCoordinates {
    NSDictionary *display = self.selected ? self.draft[@"displays"][self.selected] : nil;
    NSArray *names = @[@"x", @"y", @"width", @"height"];
    for (NSUInteger i = 0; i < names.count; i++) {
        self.coordinates[i].integerValue = [display[names[i]] integerValue];
        self.coordinates[i].enabled = display != nil;
    }
    self.canvas.needsDisplay = YES;
}

- (void)controlTextDidEndEditing:(NSNotification *)note {
    NSUInteger index = [self.coordinates indexOfObjectIdenticalTo:note.object];
    if (index == NSNotFound || !self.selected) return;
    NSString *key = (@[@"x", @"y", @"width", @"height"])[index];
    NSMutableDictionary *display = self.draft[@"displays"][self.selected];
    NSNumber *value = @([note.object integerValue]);
    if (![display[key] isEqual:value]) { display[key] = value; [self changed]; }
    self.canvas.needsDisplay = YES;
}

- (void)selectDisplay:(id)sender { self.selected = self.selection.selectedItem.representedObject; [self updateSelection]; }
- (void)pickMapping:(id)sender {
    NSNumber *key = self.mappings.selectedItem.representedObject;
    if (!key || !self.selected) return;
    NSNumber *target = self.draft[@"keymap"][self.selected][key.stringValue];
    SelectChoice(self.source, key); SelectChoice(self.target, target);
}
- (void)setMapping:(id)sender {
    NSNumber *from = self.source.selectedItem.representedObject;
    NSNumber *to = self.target.selectedItem.representedObject;
    if (!self.selected || !from.integerValue || !to.integerValue) return;
    NSMutableDictionary *mappings = self.draft[@"keymap"];
    if (!mappings[self.selected]) mappings[self.selected] = [NSMutableDictionary new];
    mappings[self.selected][from.stringValue] = to;
    [self updateSelection]; [self changed];
}
- (void)removeMapping:(id)sender {
    NSNumber *key = self.mappings.selectedItem.representedObject;
    if (!key || !self.selected) return;
    [self.draft[@"keymap"][self.selected] removeObjectForKey:key.stringValue];
    [self updateSelection]; [self changed];
}

- (void)updatePriority:(NSString *)name {
    [self.priority removeAllItems];
    NSArray *order = self.draft[@"priority"];
    for (NSUInteger i = 0; i < order.count; i++)
        Choice(self.priority, [NSString stringWithFormat:@"%lu. %@", (unsigned long)i + 1, order[i]], order[i]);
    SelectChoice(self.priority, name);
}
- (void)movePriority:(NSInteger)step {
    NSInteger i = self.priority.indexOfSelectedItem, next = i + step;
    NSMutableArray *order = self.draft[@"priority"];
    if (i < 0 || next < 0 || next >= (NSInteger)order.count) return;
    NSString *name = order[i];
    [order exchangeObjectAtIndex:i withObjectAtIndex:next];
    [self updatePriority:name]; [self changed];
}
- (void)moveUp:(id)sender { [self movePriority:-1]; }
- (void)moveDown:(id)sender { [self movePriority:1]; }

- (BOOL)swapEnabled {
    id swap = self.draft[@"swap"];
    return [swap isKindOfClass:NSDictionary.class] && (swap[@"enabled"] == nil || [swap[@"enabled"] boolValue]);
}
- (void)fillMonitors:(NSPopUpButton *)picker platform:(NSString *)platform {
    NSDictionary *previous = picker.selectedItem.representedObject;
    NSDictionary *swap = [self.draft[@"swap"] isKindOfClass:NSDictionary.class] ? self.draft[@"swap"] : nil;
    NSDictionary *devices = self.snapshot[@"devices"];
    [picker removeAllItems];
    for (NSString *name in SortedNames(devices)) {
        if (![devices[name][@"platform"] isEqual:platform] || !self.draft[@"displays"][name]) continue;
        for (NSDictionary *display in devices[name][@"displays"]) {
            Choice(picker, [NSString stringWithFormat:@"%@ · %@", name, display[@"label"]],
                   @{@"device": name, @"id": display[@"id"]});
        }
    }
    NSString *device = swap[platform], *identifier = swap[[platform stringByAppendingString:@"_display"]];
    if (device && identifier && ([self swapEnabled] || !previous)) previous = @{@"device":device, @"id":identifier};
    SelectChoice(picker, previous);
    picker.enabled = ![self swapEnabled] && picker.numberOfItems > 0;
}
- (void)updateDevices {
    [self fillMonitors:self.windowsDisplay platform:@"windows"];
    [self fillMonitors:self.macDisplay platform:@"mac"];
    self.swap.title = [self swapEnabled] ? @"Stop swap" : @"Swap displays";
    self.swap.enabled = [self swapEnabled] || (self.windowsDisplay.numberOfItems && self.macDisplay.numberOfItems);
    NSString *old = self.unlisted.selectedItem.representedObject;
    [self.unlisted removeAllItems];
    for (NSString *name in SortedNames(self.snapshot[@"devices"]))
        if (!self.draft[@"displays"][name]) Choice(self.unlisted, name, name);
    SelectChoice(self.unlisted, old);
}
- (void)addDevice:(id)sender {
    NSString *name = self.unlisted.selectedItem.representedObject;
    if (!name || self.draft[@"displays"][name]) return;
    NSInteger x = 0;
    for (NSDictionary *rect in [self.draft[@"displays"] allValues]) x = MAX(x, NSMaxX(DisplayRect(rect)));
    id bounds = self.snapshot[@"devices"][name][@"bounds"];
    NSInteger width = [bounds isKindOfClass:NSDictionary.class] ? [bounds[@"width"] integerValue] : 1920;
    NSInteger height = [bounds isKindOfClass:NSDictionary.class] ? [bounds[@"height"] integerValue] : 1080;
    self.draft[@"displays"][name] = [@{@"x":@(x), @"y":@0, @"width":@(width), @"height":@(height)} mutableCopy];
    self.selected = name;
    [self reloadControls]; [self changed];
}
- (void)toggleSwap:(id)sender {
    if (!self.draft || self.pending) return;
    NSDictionary *win = self.windowsDisplay.selectedItem.representedObject;
    NSDictionary *mac = self.macDisplay.selectedItem.representedObject;
    if ([self swapEnabled]) self.draft[@"swap"][@"enabled"] = @NO;
    else if (win && mac) self.draft[@"swap"] = [@{@"windows":win[@"device"], @"windows_display":win[@"id"],
        @"mac":mac[@"device"], @"mac_display":mac[@"id"], @"enabled":@YES} mutableCopy];
    else return;
    [self changed]; [self saveLayout:sender]; [self updateDevices];
}
- (void)changed {
    self.dirty = YES;
    self.save.enabled = !self.pending;
    self.status.stringValue = @"Unsaved changes";
}
- (void)saveLayout:(id)sender {
    if (self.pending || !self.draft) return;
    [self.window makeFirstResponder:self.window.contentView];
    NSString *request = NSUUID.UUID.UUIDString;
    NSError *error = nil;
    NSData *data = [NSJSONSerialization dataWithJSONObject:@{@"id":request, @"version":self.version, @"layout":self.draft}
                                                    options:0 error:&error];
    NSURL *url = [self.state URLByAppendingPathComponent:@"native-layout-edit.json"];
    if (![data writeToURL:url options:NSDataWritingAtomic error:&error]) {
        self.status.stringValue = error.localizedDescription ?: @"The layout could not be saved.";
        return;
    }
    self.pending = request;
    self.deadline = [NSDate dateWithTimeIntervalSinceNow:3];
    self.status.stringValue = @"Saving layout…";
    self.save.enabled = NO;
}
- (BOOL)windowShouldClose:(NSWindow *)sender {
    if (!self.dirty) return YES;
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"Discard unsaved layout changes?";
    [alert addButtonWithTitle:@"Keep editing"];
    [alert addButtonWithTitle:@"Discard"];
    return [alert runModal] == NSAlertSecondButtonReturn;
}
- (void)windowWillClose:(NSNotification *)note {
    [self.refresh invalidate];
    if (self.standalone) [NSApp stop:nil];
}
@end

static OKOMLayoutWindow *layoutWindow;

void okom_show_layout(NSURL *state) {
    if (!layoutWindow.window.isVisible) layoutWindow = [[OKOMLayoutWindow alloc] initWithState:state];
    [layoutWindow showWindow:nil];
    [layoutWindow.window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
}

void okom_run_layout(const char *state) {
    @autoreleasepool {
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyRegular];
        okom_show_layout([NSURL fileURLWithPath:@(state) isDirectory:YES]);
        layoutWindow.standalone = YES;
        [app run];
    }
}
