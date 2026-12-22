#import <AppKit/AppKit.h>
#include <math.h>
#include <stdbool.h>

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
@property NSDictionary *labels;
@property NSDictionary *desktops;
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
        NSMutableParagraphStyle *paragraph = [NSMutableParagraphStyle new];
        paragraph.alignment = NSTextAlignmentCenter;
        paragraph.lineBreakMode = NSLineBreakByTruncatingTail;
        NSMutableDictionary *attributes = [textStyle mutableCopy];
        attributes[NSParagraphStyleAttributeName] = paragraph;
        NSString *label = self.labels[name] ?: name;
        BOOL showSize = NSHeight(rect) >= 65 && NSWidth(rect) >= 88;
        BOOL showDesktop = NSHeight(rect) >= 40 && NSWidth(rect) >= 70;
        CGFloat start = NSMidY(rect) - (showSize ? 25 : showDesktop ? 17 : 8);
        [label drawInRect:NSMakeRect(NSMinX(rect)+4,start,MAX(1,NSWidth(rect)-8),18) withAttributes:attributes];
        attributes[NSFontAttributeName] = [NSFont systemFontOfSize:11];
        if (showSize) {
            NSString *dimensions = [NSString stringWithFormat:@"%@ × %@", display[@"width"], display[@"height"]];
            [dimensions drawInRect:NSMakeRect(NSMinX(rect)+4,start+18,NSWidth(rect)-8,16) withAttributes:attributes];
        }
        if (showDesktop) {
            [self.desktops[name] drawInRect:NSMakeRect(NSMinX(rect)+4,start+(showSize?34:18),NSWidth(rect)-8,16)
                             withAttributes:attributes];
        }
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
@property NSMutableDictionary *tileRects;
@property NSDictionary *tileCatalog;
@property NSMutableDictionary<NSString *, NSString *> *sources;
@property NSDictionary<NSString *, NSString *> *initialSources;
@property NSPopUpButton *physical;
@property NSPopUpButton *virtualConfiguration;
@property NSMutableArray<NSButton *> *configButtons;
@property NSTextField *physicalInfo;
@property NSTextField *virtualInfo;
@property NSTextField *desktopInfo;
@property NSTextField *keyHeading;
@property NSButton *reapply;
@property NSButton *discard;
@property NSString *lastError;
@property BOOL changedRemotely;
@property NSMutableDictionary *draftSources;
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
@property NSPopUpButton *desktopSource;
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
    NSPopUpButton *picker = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 0, 180, 26) pullsDown:NO];
    picker.autoenablesItems = NO;
    return picker;
}

static void FitWidth(NSView *view, CGFloat width) {
    [view setContentCompressionResistancePriority:NSLayoutPriorityDefaultLow forOrientation:NSLayoutConstraintOrientationHorizontal];
    [view.widthAnchor constraintEqualToConstant:width].active = YES;
}

static NSTextField *Caption(CGFloat width) {
    NSTextField *label = [NSTextField labelWithString:@""];
    label.font = [NSFont systemFontOfSize:12];
    label.textColor = NSColor.secondaryLabelColor;
    label.lineBreakMode = NSLineBreakByTruncatingTail;
    FitWidth(label, width);
    return label;
}

static void Choice(NSPopUpButton *picker, NSString *title, id value) {
    // Two monitors may have identical labels. Their stable IDs stay distinct.
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:NULL keyEquivalent:@""];
    item.representedObject = value;
    [picker.menu addItem:item];
    if (picker.numberOfItems == 1) [picker selectItem:item];
}

static void SelectChoice(NSPopUpButton *picker, id value) {
    for (NSMenuItem *item in picker.itemArray) {
        if ([item.representedObject isEqual:value]) { [picker selectItem:item]; return; }
    }
}

// The receiver captures physical F keys, including ones from the other
// computer. The editor only handles the single result for its own request.
@interface OKOMShortcuts : NSObject
@property NSURL *state;
@property NSURL *listener;
@property NSAlert *alert;
@property NSPopUpButton *picker;
@property NSTextField *hint;
@property NSButton *press;
@property NSButton *clear;
@property NSMutableDictionary *bindings;
@property NSDictionary *names;
@property NSString *token;
@property NSDate *deadline;
@property NSTimer *timer;
@end

@implementation OKOMShortcuts
- (void)update {
    for (NSMenuItem *item in self.picker.itemArray) {
        NSString *key = item.representedObject;
        NSNumber *number = self.bindings[key];
        item.title = [NSString stringWithFormat:@"%@   ·   %@", self.names[key],
                      number ? [@"F" stringByAppendingString:number.stringValue] : @"Unassigned"];
    }
    [self.picker synchronizeTitleAndSelectedItem];
    self.picker.enabled = self.token == nil;
    self.clear.enabled = !self.token && self.bindings[self.picker.selectedItem.representedObject] != nil;
    self.press.title = self.token ? @"Stop listening" : @"Press key";
    self.alert.buttons.firstObject.enabled = !self.token;
}

- (void)stopListening {
    [self.timer invalidate];
    self.timer = nil;
    if (self.token && [[NSString stringWithContentsOfURL:self.listener encoding:NSUTF8StringEncoding error:NULL]
                         isEqual:self.token])
        [NSFileManager.defaultManager removeItemAtURL:self.listener error:NULL];
    self.token = nil;
    [self update];
}

- (void)choose:(id)sender {
    self.hint.stringValue = @"";
    [self update];
}

- (void)clearKey:(id)sender {
    [self.bindings removeObjectForKey:self.picker.selectedItem.representedObject];
    self.hint.stringValue = @"Choose Save shortcuts to sync your changes.";
    [self update];
}

- (void)pollKey:(NSTimer *)timer {
    if (!self.alert.window.keyWindow || self.deadline.timeIntervalSinceNow <= 0) {
        self.hint.stringValue = @"Recording stopped. Choose Press key to try again.";
        [self stopListening];
        return;
    }
    NSDictionary *snapshot = ReadLayoutJSON([self.state URLByAppendingPathComponent:@"native-layout.json"]);
    NSDictionary *result = snapshot[@"shortcut_capture"];
    if (![result isKindOfClass:NSDictionary.class] || ![result[@"token"] isEqual:self.token]) return;
    NSNumber *key = result[@"key"];
    if (![key isKindOfClass:NSNumber.class]) {
        self.hint.stringValue = @"Press F1–F11 or F13–F20 without modifiers.";
        return;
    }
    NSString *target = self.picker.selectedItem.representedObject;
    NSString *existing = [self.bindings allKeysForObject:key].firstObject;
    if (existing && ![target isEqual:existing]) {
        self.hint.stringValue = [NSString stringWithFormat:@"F%@ belongs to %@. Clear it first.", key, self.names[existing]];
    } else {
        self.bindings[target] = key;
        self.hint.stringValue = @"Choose Save shortcuts to sync your changes.";
    }
    self.hint.toolTip = self.hint.stringValue;
    [self stopListening];
}

- (void)pressKey:(id)sender {
    if (self.token) { [self stopListening]; self.hint.stringValue = @"Recording cancelled."; return; }
    self.token = [NSUUID.UUID.UUIDString stringByReplacingOccurrencesOfString:@"-" withString:@""];
    NSError *error = nil;
    if (![self.token writeToURL:self.listener atomically:YES encoding:NSUTF8StringEncoding error:&error]) {
        self.hint.stringValue = error.localizedDescription;
        self.token = nil;
        return;
    }
    self.hint.stringValue = @"Preparing keyboard…";
    self.deadline = [NSDate dateWithTimeIntervalSinceNow:12];
    self.timer = [NSTimer timerWithTimeInterval:0.07 target:self selector:@selector(pollKey:) userInfo:nil repeats:YES];
    [NSRunLoop.mainRunLoop addTimer:self.timer forMode:NSModalPanelRunLoopMode];
    [self update];
}

- (NSDictionary *)runWithCatalog:(NSDictionary *)catalog state:(NSURL *)state {
    self.state = state;
    self.listener = [state URLByAppendingPathComponent:@"native-shortcut-listen"];
    self.bindings = [NSMutableDictionary new];
    self.alert = [NSAlert new];
    self.alert.messageText = @"Display shortcuts";
    self.alert.informativeText = @"Select a preset and choose Press key. F13–F20 work on both computers. F12 switches control. Hold Esc to restore the original displays.";
    [self.alert addButtonWithTitle:@"Save shortcuts"];
    [self.alert addButtonWithTitle:@"Cancel"];
    self.picker = Picker();
    self.picker.accessibilityLabel = @"Virtual configuration and shortcut";
    self.picker.target = self;
    self.picker.action = @selector(choose:);
    FitWidth(self.picker, 410);
    NSMutableDictionary *names = [NSMutableDictionary new];
    for (NSDictionary *p in catalog[@"physical"]) {
        for (NSDictionary *v in catalog[@"virtuals"]) {
            if (![v[@"physical_id"] isEqual:p[@"id"]]) continue;
            NSString *key = v[@"id"];
            names[key] = [NSString stringWithFormat:@"%@ / %@", p[@"name"], v[@"name"]];
            if (v[@"shortcut"]) self.bindings[key] = v[@"shortcut"];
            Choice(self.picker, names[key], key);
        }
    }
    self.names = names;
    SelectChoice(self.picker, catalog[@"active_id"]);
    self.press = [NSButton buttonWithTitle:@"Press key" target:self action:@selector(pressKey:)];
    FitWidth(self.press, 130);
    self.clear = [NSButton buttonWithTitle:@"Clear" target:self action:@selector(clearKey:)];
    self.hint = Caption(410);
    NSStackView *stack = Stack(@[self.picker, Stack(@[self.press,self.clear], NO), self.hint], YES);
    stack.frame = NSMakeRect(0, 0, 410, 96);
    self.alert.accessoryView = stack;
    [self update];
    NSModalResponse result = [self.alert runModal];
    [self stopListening];
    return result == NSAlertFirstButtonReturn ? self.bindings : nil;
}
@end

@implementation OKOMLayoutWindow
- (NSButton *)button:(NSString *)title action:(SEL)action {
    return [NSButton buttonWithTitle:title target:self action:action];
}

- (NSStackView *)configurationSection:(BOOL)physical {
    NSString *title = physical ? @"Physical layout" : @"Virtual configuration";
    NSPopUpButton *picker = physical ? self.physical : self.virtualConfiguration;
    picker.accessibilityLabel = title;
    picker.target = self;
    picker.action = @selector(switchConfiguration:);
    FitWidth(picker, 272);
    NSMutableArray *controls = [NSMutableArray arrayWithObject:picker];
    for (NSString *kind in @[@"create", @"rename", @"delete"]) {
        BOOL create = [kind isEqual:@"create"];
        BOOL rename = [kind isEqual:@"rename"];
        NSString *verb = create ? @"New" : rename ? @"Rename" : @"Delete";
        NSString *description = [NSString stringWithFormat:@"%@ %@", verb, title.lowercaseString];
        NSButton *button = [self button:[verb stringByAppendingString:@"…"] action:@selector(editConfiguration:)];
        button.identifier = [kind stringByAppendingString:physical ? @"_physical" : @"_virtual"];
        button.toolTip = description;
        button.accessibilityLabel = description;
        if (!create) {
            button.image = [NSImage imageWithSystemSymbolName:rename ? @"pencil" : @"trash"
                                   accessibilityDescription:description];
            button.imagePosition = NSImageOnly;
            FitWidth(button, 30);
        }
        [controls addObject:button];
        [self.configButtons addObject:button];
    }
    NSStackView *row = Stack(controls, NO);
    row.spacing = 5;
    NSView *top = Heading(title);
    if (!physical) {
        NSButton *shortcuts = [self button:@"Display shortcuts…" action:@selector(editShortcuts:)];
        [self.configButtons addObject:shortcuts];
        top = Stack(@[top, shortcuts], NO);
    }
    NSStackView *section = Stack(@[top, row, physical ? self.physicalInfo : self.virtualInfo], YES);
    section.spacing = 5;
    return section;
}

- (instancetype)initWithState:(NSURL *)state {
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 960, 680)
         styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable
           backing:NSBackingStoreBuffered defer:NO];
    if (!(self = [super initWithWindow:window])) return nil;
    self.state = state;
    window.title = @"One Keyboard One Mouse · Layout";
    window.delegate = self;
    [window center];
    _physical = Picker(); _virtualConfiguration = Picker();
    _physicalInfo = Caption(440); _virtualInfo = Caption(440);
    _configButtons = [NSMutableArray new];
    NSStackView *header = Stack(@[[self configurationSection:YES], [self configurationSection:NO]], NO);
    header.spacing = 32;
    _canvas = [[OKOMArrangement alloc] initWithFrame:NSZeroRect];
    FitWidth(_canvas, 516);
    [_canvas.heightAnchor constraintEqualToConstant:328].active = YES;
    __weak OKOMLayoutWindow *editor = self;
    _canvas.selectDisplay = ^(NSString *name) { editor.selected = name; [editor updateSelection]; };
    _canvas.moveDisplay = ^(NSString *name, NSPoint point) {
        if (editor.pending) return;
        NSMutableDictionary *rect = [editor editableTile:name];
        rect[@"x"] = @((NSInteger)point.x); rect[@"y"] = @((NSInteger)point.y);
        [editor updateCoordinates];
        [editor changed];
    };
    _selection = Picker();
    _selection.target = self; _selection.action = @selector(selectDisplay:);
    _selection.accessibilityLabel = @"Physical monitor";
    FitWidth(_selection, 374);
    NSMutableArray *coordinates = [NSMutableArray new], *fields = [NSMutableArray new];
    for (NSString *name in @[@"X", @"Y", @"Width", @"Height"]) {
        NSTextField *field = [NSTextField textFieldWithString:@""];
        field.delegate = self;
        field.accessibilityLabel = name;
        FitWidth(field, 122);
        [coordinates addObject:field];
        [fields addObject:Stack(@[[NSTextField labelWithString:name], field], YES)];
    }
    _coordinates = coordinates;
    _source = Picker(); _target = Picker(); _mappings = Picker();
    FitWidth(_source, 125); FitWidth(_target, 125); FitWidth(_mappings, 266);
    _source.accessibilityLabel = @"From key";
    _target.accessibilityLabel = @"To key";
    _mappings.target = self; _mappings.action = @selector(pickMapping:);
    [self fillKeys:_source]; [self fillKeys:_target];
    _priority = Picker(); _unlisted = Picker();
    FitWidth(_priority, 276); FitWidth(_unlisted, 238);
    _priority.accessibilityLabel = @"Controller priority";
    _unlisted.accessibilityLabel = @"Paired device";
    NSStackView *left = Stack(@[Heading(@"Drag monitors to match your desk"), _canvas,
        Stack(fields, NO), Heading(@"Controller priority"), Stack(@[_priority,
            [self button:@"Move up" action:@selector(moveUp:)],
            [self button:@"Move down" action:@selector(moveDown:)]], NO)], YES);
    _desktopSource = Picker();
    _desktopSource.target = self;
    _desktopSource.action = @selector(assignDesktop:);
    _desktopSource.accessibilityLabel = @"Desktop shown here";
    FitWidth(_desktopSource, 374);
    _desktopInfo = Caption(374);
    _swap = [self button:@"Restore original displays" action:@selector(restoreDisplays:)];
    _reapply = [self button:@"Reapply" action:@selector(reapplyConfiguration:)];
    _reapply.toolTip = @"Reapply the saved desktop assignments for this configuration.";
    _keyHeading = Heading(@"Key mappings");
    FitWidth(_keyHeading, 374);
    NSStackView *right = Stack(@[Heading(@"Physical monitor"), _selection, Heading(@"Desktop shown here"),
        _desktopSource, _desktopInfo, Stack(@[_swap, _reapply], NO),
        [NSTextField labelWithString:@"Hold Esc to restore the original displays."], _keyHeading,
        Stack(@[_source, [NSTextField labelWithString:@"→"], _target, [self button:@"Set" action:@selector(setMapping:)]], NO),
        Stack(@[_mappings, [self button:@"Remove" action:@selector(removeMapping:)]], NO),
        Heading(@"Add paired device"), Stack(@[_unlisted, [self button:@"Add to layout" action:@selector(addDevice:)]], NO)], YES);
    right.spacing = 12;
    NSStackView *body = Stack(@[left, right], NO);
    body.alignment = NSLayoutAttributeTop;
    body.spacing = 22;
    _status = [NSTextField wrappingLabelWithString:@""];
    FitWidth(_status, 644);
    _status.maximumNumberOfLines = 2;
    _discard = [self button:@"Discard edits" action:@selector(discardEdits:)];
    _save = [self button:@"Save and apply" action:@selector(saveLayout:)];
    _save.keyEquivalent = @"s";
    _save.keyEquivalentModifierMask = NSEventModifierFlagCommand;
    NSStackView *content = Stack(@[header, body, Stack(@[_status, _discard, _save], NO)], YES);
    content.spacing = 16;
    content.edgeInsets = NSEdgeInsetsMake(22, 22, 22, 22);
    window.contentView = content;
    [self poll];
    self.refresh = [NSTimer scheduledTimerWithTimeInterval:0.15 repeats:YES block:^(NSTimer *timer) {
        (void)timer;
        [editor poll];
    }];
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

- (NSDictionary *)activeConfiguration {
    NSDictionary *catalog = self.snapshot[@"configurations"];
    for (NSDictionary *configuration in catalog[@"virtuals"])
        if ([configuration[@"id"] isEqual:catalog[@"active_id"]]) return configuration;
    return nil;
}

- (NSArray *)configurationsUsing:(NSString *)physicalID {
    NSMutableArray *matches = [NSMutableArray new];
    for (NSDictionary *config in self.snapshot[@"configurations"][@"virtuals"])
        if ([config[@"physical_id"] isEqual:physicalID]) [matches addObject:config];
    return matches;
}

- (void)refreshConfigurations {
    NSDictionary *active = self.activeConfiguration;
    [self.physical removeAllItems];
    [self.virtualConfiguration removeAllItems];
    if (!active) {
        self.physicalInfo.stringValue = @"Update the receiver to manage configurations.";
        self.virtualInfo.stringValue = @"";
        return;
    }
    for (NSDictionary *physical in self.snapshot[@"configurations"][@"physical"])
        Choice(self.physical, physical[@"name"], physical[@"id"]);
    SelectChoice(self.physical, active[@"physical_id"]);
    self.physical.toolTip = self.physical.titleOfSelectedItem;
    NSArray *options = [self configurationsUsing:active[@"physical_id"]];
    for (NSDictionary *config in options)
        Choice(self.virtualConfiguration, config[@"name"], config[@"id"]);
    SelectChoice(self.virtualConfiguration, active[@"id"]);
    self.virtualConfiguration.toolTip = self.virtualConfiguration.titleOfSelectedItem;
    NSUInteger offline = [self.snapshot[@"offline_count"] unsignedIntegerValue];
    NSString *counts = [NSString stringWithFormat:@"%lu online", (unsigned long)[self.snapshot[@"tiles"] count]];
    if (offline) counts = [counts stringByAppendingFormat:@" · %lu offline", (unsigned long)offline];
    self.physicalInfo.stringValue = [counts stringByAppendingFormat:@" · %lu linked configuration%@",
        (unsigned long)options.count, options.count == 1 ? @"" : @"s"];
    [self updateVirtualInfo];
}

// Keep a local draft intact across menu actions, reconnects and remote saves.
// Selecting a different version is explicit via Discard edits on conflict.
- (void)refreshButtons {
    BOOL ready = self.activeConfiguration && !self.pending && !self.dirty;
    self.physical.enabled = ready && self.physical.numberOfItems > 1;
    self.virtualConfiguration.enabled = ready && self.virtualConfiguration.numberOfItems > 1;
    for (NSButton *button in self.configButtons) {
        BOOL lastPhysical = [button.identifier isEqual:@"delete_physical"] && self.physical.numberOfItems <= 1;
        BOOL lastVirtual = [button.identifier isEqual:@"delete_virtual"] && self.virtualConfiguration.numberOfItems <= 1;
        button.enabled = ready && !lastPhysical && !lastVirtual;
    }
    self.reapply.enabled = ready;
    self.swap.enabled = ready && [self swapEnabled];
    self.desktopSource.enabled = self.desktopSource.numberOfItems > 1 && !self.pending;
    for (NSTextField *field in self.coordinates) field.enabled = self.selected && !self.pending;
    self.discard.enabled = self.dirty && !self.pending;
    self.save.enabled = self.dirty && !self.pending && !self.changedRemotely;
}

- (void)loadSnapshot:(NSDictionary *)snapshot {
    self.snapshot = snapshot;
    self.version = snapshot[@"profile"][@"version"];
    self.draft = [snapshot[@"profile"][@"layout"] mutableCopy];
    self.draft[@"displays"] = [self.draft[@"displays"] mutableCopy];
    self.initialSources = snapshot[@"active_sources"] ?: @{};
    self.draftSources = [NSMutableDictionary new];
    self.sources = [self.initialSources mutableCopy];
    self.changedRemotely = NO;
    self.dirty = NO;
    [self refreshConfigurations];
    [self reloadControls];
    [self refreshButtons];
}

- (void)poll {
    NSDictionary *current = ReadLayoutJSON([self.state URLByAppendingPathComponent:@"native-layout.json"]);
    if (!current) {
        // A missing snapshot must not leave a pending editor impossible to close.
        if (self.pending && [self.deadline timeIntervalSinceNow] <= 0) self.pending = nil;
        self.status.stringValue = @"Start OKOM to edit the shared layout.";
        self.save.enabled = self.discard.enabled = self.desktopSource.enabled = NO;
        self.physical.enabled = self.virtualConfiguration.enabled = NO;
        self.reapply.enabled = self.swap.enabled = NO;
        for (NSButton *button in self.configButtons) button.enabled = NO;
        return;
    }
    BOOL accepted = NO;
    if (self.pending) {
        NSDictionary *reply = ReadLayoutJSON([self.state URLByAppendingPathComponent:@"native-layout-result.json"]);
        BOOL matches = [reply[@"id"] isEqual:self.pending];
        if (!matches && [self.deadline timeIntervalSinceNow] > 0) return;
        self.pending = nil;
        if (!matches || [reply[@"error"] isKindOfClass:NSString.class]) {
            self.lastError = matches ? reply[@"error"] : @"OKOM did not respond. Check that the receiver is running.";
        } else {
            // The receiver publishes the new profile before acknowledging the edit.
            current = ReadLayoutJSON([self.state URLByAppendingPathComponent:@"native-layout.json"]) ?: current;
            accepted = YES;
        }
    }
    BOOL versionChanged = ![current[@"profile"][@"version"] isEqual:self.version];
    BOOL catalogChanged = NO;
    for (NSString *key in @[@"devices", @"tiles", @"source_options", @"active_sources", @"offline_count"]) {
        if (![(current[key] ?: @{}) isEqual:(self.snapshot[key] ?: @{})]) { catalogChanged = YES; break; }
    }
    if (!accepted && self.canvas.dragging) return;
    if (accepted || (!self.dirty && (versionChanged || catalogChanged))) {
        if (accepted || versionChanged) self.lastError = nil;
        [self loadSnapshot:current];
    } else if (self.dirty && versionChanged) {
        self.changedRemotely = YES;
    } else if (self.dirty && catalogChanged) {
        // Keep the editable geometry, priority and key mappings in the draft.
        // Only refresh endpoints and choices for this same saved revision.
        for (NSTextField *field in self.coordinates) if (field.currentEditor) return;
        for (NSString *key in self.sources) {
            if (![self.sources[key] isEqual:self.initialSources[key]]) self.draftSources[key] = self.sources[key];
            else if (self.draftSources[key] && self.snapshot[@"source_options"][key][self.draftSources[key]])
                [self.draftSources removeObjectForKey:key];
        }
        self.snapshot = current;
        self.initialSources = current[@"active_sources"] ?: @{};
        self.sources = [self.initialSources mutableCopy];
        for (NSString *key in self.draftSources)
            if (current[@"source_options"][key][self.draftSources[key]]) self.sources[key] = self.draftSources[key];
        [self refreshConfigurations];
        [self reloadControls];
    }
    if (self.changedRemotely)
        self.status.stringValue = @"The layout changed elsewhere. Your edits are still here. Discard edits to reload.";
    else if (self.lastError)
        self.status.stringValue = self.lastError;
    else if (!self.dirty) {
        NSString *leader = [current[@"leader"] isKindOfClass:NSString.class] ? current[@"leader"] : @"Unavailable";
        self.status.stringValue = [NSString stringWithFormat:@"Main device · %@%@", leader,
            [current[@"swap_active"] boolValue] ? @"     •     Desktop mapping active" : [self swapEnabled] ? @"     •     Waiting for displays" : @""];
    }
    self.status.toolTip = self.status.stringValue;
    [self refreshButtons];
}

- (void)reloadControls {
    NSDictionary *displays = self.draft[@"displays"];
    self.tileCatalog = self.snapshot[@"tiles"];
    self.tileRects = [NSMutableDictionary new];
    NSMutableDictionary *labels = [NSMutableDictionary new];
    NSMutableSet *represented = [NSMutableSet new];
    for (NSString *id in self.tileCatalog) {
        NSDictionary *tile = self.tileCatalog[id];
        NSString *device = tile[@"device"];
        if (!displays[device]) continue;
        labels[id] = tile[@"label"];
        [represented addObject:device];
        NSString *monitor = [tile[@"monitor"] isKindOfClass:NSString.class] ? tile[@"monitor"] : nil;
        self.tileRects[id] = monitor ? (self.draft[@"monitors"][device][monitor] ?: [tile[@"rect"] mutableCopy]) : displays[device];
    }
    // A saved anchor may belong to an unplugged device. Only a newly added
    // device in this draft needs a provisional rectangle.
    for (NSString *device in displays)
        if (![represented containsObject:device] && !self.snapshot[@"profile"][@"layout"][@"displays"][device])
            self.tileRects[device] = displays[device];
    if (!self.tileRects[self.selected ?: @""]) self.selected = SortedNames(self.tileRects).firstObject;
    NSMutableArray *order = self.draft[@"priority"] ?: [NSMutableArray new];
    for (NSString *name in SortedNames(displays)) if (![order containsObject:name]) [order addObject:name];
    self.draft[@"priority"] = order;
    [self.selection removeAllItems];
    for (NSString *name in SortedNames(self.tileRects)) Choice(self.selection, labels[name] ?: name, name);
    self.canvas.displays = self.tileRects;
    self.canvas.labels = labels;
    [self updateSelection];
    [self updatePriority:nil];
    [self updateDevices];
}

- (NSString *)deviceForTile:(NSString *)tile {
    if (!tile) return nil;
    NSString *source = [self sourceOf:tile];
    if ([source hasSuffix:@"/@virtual"]) return source.stringByDeletingLastPathComponent;
    return self.tileCatalog[source][@"device"] ?: [source componentsSeparatedByString:@"/"].firstObject;
}

- (NSMutableDictionary *)editableTile:(NSString *)name {
    NSMutableDictionary *rect = self.tileRects[name];
    NSDictionary *tile = self.tileCatalog[name];
    NSString *monitor = [tile[@"monitor"] isKindOfClass:NSString.class] ? tile[@"monitor"] : nil;
    if (rect && monitor) {
        NSString *device = tile[@"device"];
        if (!self.draft[@"monitors"]) self.draft[@"monitors"] = [NSMutableDictionary new];
        if (!self.draft[@"monitors"][device]) self.draft[@"monitors"][device] = [NSMutableDictionary new];
        self.draft[@"monitors"][device][monitor] = rect;
    }
    return rect;
}

- (void)updateSelection {
    SelectChoice(self.selection, self.selected);
    self.canvas.selected = self.selected;
    [self refreshAssignments];
    [self updateCoordinates];
    [self.mappings removeAllItems];
    NSString *device = [self deviceForTile:self.selected];
    self.keyHeading.stringValue = device ? [NSString stringWithFormat:@"Key mappings for %@", device] : @"Key mappings";
    NSDictionary *map = device ? self.draft[@"keymap"][device] : nil;
    for (NSString *code in SortedNames(map)) {
        Choice(self.mappings, [NSString stringWithFormat:@"%@ → %@", [self nameForKey:@(code.intValue)],
                               [self nameForKey:map[code]]], @(code.intValue));
    }
}

- (void)updateCoordinates {
    NSDictionary *display = self.selected ? self.tileRects[self.selected] : nil;
    NSArray *names = @[@"x", @"y", @"width", @"height"];
    for (NSUInteger i = 0; i < names.count; i++) {
        self.coordinates[i].integerValue = [display[names[i]] integerValue];
        self.coordinates[i].enabled = display != nil;
    }
    self.canvas.needsDisplay = YES;
}

- (void)controlTextDidChange:(NSNotification *)note {
    if (!self.pending && !self.dirty && [self.coordinates containsObject:note.object])
        [self changed];
}

- (void)controlTextDidEndEditing:(NSNotification *)note {
    NSUInteger index = [self.coordinates indexOfObjectIdenticalTo:note.object];
    if (index == NSNotFound || !self.selected || self.pending) return;
    NSString *key = (@[@"x", @"y", @"width", @"height"])[index];
    NSDictionary *display = self.tileRects[self.selected];
    NSNumber *value = @([note.object integerValue]);
    if (![display[key] isEqual:value]) { [self editableTile:self.selected][key] = value; [self changed]; }
    self.canvas.needsDisplay = YES;
}

- (void)selectDisplay:(id)sender { self.selected = self.selection.selectedItem.representedObject; [self updateSelection]; }
- (void)pickMapping:(id)sender {
    NSNumber *key = self.mappings.selectedItem.representedObject;
    if (!key || !self.selected) return;
    NSNumber *target = self.draft[@"keymap"][[self deviceForTile:self.selected]][key.stringValue];
    SelectChoice(self.source, key); SelectChoice(self.target, target);
}
- (void)setMapping:(id)sender {
    NSNumber *from = self.source.selectedItem.representedObject;
    NSNumber *to = self.target.selectedItem.representedObject;
    if (self.pending || !self.selected || !from.integerValue || !to.integerValue) return;
    if (!self.draft[@"keymap"]) self.draft[@"keymap"] = [NSMutableDictionary new];
    NSMutableDictionary *mappings = self.draft[@"keymap"];
    NSString *device = [self deviceForTile:self.selected];
    if (!mappings[device]) mappings[device] = [NSMutableDictionary new];
    mappings[device][from.stringValue] = to;
    [self updateSelection]; [self changed];
}
- (void)removeMapping:(id)sender {
    NSNumber *key = self.mappings.selectedItem.representedObject;
    if (self.pending || !key || !self.selected) return;
    [self.draft[@"keymap"][[self deviceForTile:self.selected]] removeObjectForKey:key.stringValue];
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
    if (self.pending) return;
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
- (NSString *)sourceOf:(NSString *)tile {
    return self.sources[tile] ?: tile;
}

- (NSString *)desktopLabel:(NSString *)source forTile:(NSString *)tile {
    NSString *label = self.snapshot[@"source_options"][tile][source];
    if (label) return label;
    if ([source hasSuffix:@"/@virtual"]) return [@"Virtual desktop · " stringByAppendingString:source.stringByDeletingLastPathComponent];
    return self.tileCatalog[source][@"label"] ?: source;
}

- (void)updateVirtualInfo {
    NSDictionary *active = self.activeConfiguration;
    if (!active) return;
    BOOL paused = NO;
    for (NSString *tile in active[@"sources"]) {
        NSString *saved = active[@"sources"][tile];
        if (![saved isEqual:tile] && [self.initialSources[tile] isEqual:tile]) {
            paused = YES;
            break;
        }
    }
    NSString *details = [self.sources isEqual:self.initialSources]
        ? paused ? @"Saved desktops paused · Reapply to resume" : @"Saved desktop assignments"
        : @"Preview · Save to apply";
    self.virtualInfo.stringValue = [NSString stringWithFormat:@"%@ · %@", details, self.physical.titleOfSelectedItem];
    self.virtualInfo.toolTip = self.virtualInfo.stringValue;
}

- (void)refreshAssignments {
    NSCountedSet *counts = [NSCountedSet new];
    for (NSString *name in self.tileRects) [counts addObject:[self sourceOf:name]];
    NSMutableDictionary *desktops = [NSMutableDictionary new];
    for (NSString *name in self.tileRects) {
        NSString *source = [self sourceOf:name];
        NSString *label = [self desktopLabel:source forTile:name];
        desktops[name] = [counts countForObject:source] > 1 ? [@"Mirror · " stringByAppendingString:label] : label;
    }
    self.canvas.desktops = desktops;
    self.canvas.needsDisplay = YES;
    [self.desktopSource removeAllItems];
    if (self.selected) {
        NSDictionary *options = self.snapshot[@"source_options"][self.selected];
        NSString *current = [self sourceOf:self.selected];
        NSArray *ordered = [options keysSortedByValueUsingSelector:@selector(localizedStandardCompare:)];
        for (NSString *source in ordered) {
            NSString *label = [self desktopLabel:source forTile:self.selected];
            if ([source isEqual:self.selected]) label = [label stringByAppendingString:@" (original)"];
            Choice(self.desktopSource, label, source);
        }
        if (!options[current]) {
            NSString *label = [self desktopLabel:current forTile:self.selected];
            Choice(self.desktopSource, [label stringByAppendingString:@" (unavailable)"], current);
            self.desktopSource.lastItem.enabled = NO;
        }
        SelectChoice(self.desktopSource, current);
        self.desktopSource.toolTip = self.desktopSource.titleOfSelectedItem;
        NSMutableArray *mirrors = [NSMutableArray new];
        for (NSString *other in SortedNames(self.tileRects))
            if (![other isEqual:self.selected] && [[self sourceOf:other] isEqual:current])
                [mirrors addObject:self.tileCatalog[other][@"label"] ?: other];
        self.desktopInfo.stringValue = mirrors.count
            ? [@"Mirrored with " stringByAppendingString:[mirrors componentsJoinedByString:@", "]]
            : @"Choose the same desktop on two monitors to mirror it.";
        self.desktopInfo.toolTip = self.desktopInfo.stringValue;
    }
    self.desktopSource.enabled = self.desktopSource.numberOfItems > 1 && !self.pending;
    [self updateVirtualInfo];
}

- (void)assignDesktop:(id)sender {
    NSString *source = self.desktopSource.selectedItem.representedObject;
    if (!source || self.pending || !self.selected || [source isEqual:[self sourceOf:self.selected]]) return;
    // Physical displays are independent targets. Reusing a source mirrors it.
    self.sources[self.selected] = source;
    [self updateSelection];
    [self changed];
}

- (void)updateDevices {
    [self refreshAssignments];
    NSString *old = self.unlisted.selectedItem.representedObject;
    [self.unlisted removeAllItems];
    for (NSString *name in SortedNames(self.snapshot[@"devices"]))
        if (!self.draft[@"displays"][name]) Choice(self.unlisted, name, name);
    SelectChoice(self.unlisted, old);
}
- (void)addDevice:(id)sender {
    NSString *name = self.unlisted.selectedItem.representedObject;
    if (self.pending || !name || self.draft[@"displays"][name]) return;
    NSInteger x = 0;
    for (NSDictionary *rect in [self.draft[@"displays"] allValues]) x = MAX(x, NSMaxX(DisplayRect(rect)));
    id bounds = self.snapshot[@"devices"][name][@"bounds"];
    NSInteger width = [bounds isKindOfClass:NSDictionary.class] ? [bounds[@"width"] integerValue] : 1920;
    NSInteger height = [bounds isKindOfClass:NSDictionary.class] ? [bounds[@"height"] integerValue] : 1080;
    self.draft[@"displays"][name] = [@{@"x":@(x), @"y":@0, @"width":@(width), @"height":@(height)} mutableCopy];
    self.selected = name;
    [self reloadControls]; [self changed];
}
- (BOOL)readyToSwitch {
    [self.window makeFirstResponder:nil];
    if (self.pending || self.dirty || !self.activeConfiguration) {
        [self refreshConfigurations];
        return NO;
    }
    return YES;
}

- (void)editShortcuts:(id)sender {
    if (![self readyToSwitch]) return;
    NSDictionary *keys = [[OKOMShortcuts new] runWithCatalog:self.snapshot[@"configurations"] state:self.state];
    if (keys) [self submit:@{@"kind":@"set_shortcuts", @"shortcuts":keys}];
}

- (void)switchConfiguration:(NSPopUpButton *)picker {
    if (![self readyToSwitch]) return;
    NSString *configID = picker.selectedItem.representedObject;
    if (picker == self.physical)
        configID = [self configurationsUsing:configID].firstObject[@"id"];
    // Do not display the selected option as active until the service accepts it.
    [self refreshConfigurations];
    if (configID && ![configID isEqual:self.activeConfiguration[@"id"]])
        [self submit:@{@"kind":@"select_virtual", @"id":configID}];
}

- (void)reapplyConfiguration:(id)sender {
    if ([self readyToSwitch])
        [self submit:@{@"kind":@"select_virtual", @"id":self.activeConfiguration[@"id"]}];
}

- (void)editConfiguration:(NSButton *)sender {
    if (![self readyToSwitch]) return;
    NSString *kind = sender.identifier;
    BOOL physical = [kind hasSuffix:@"_physical"];
    BOOL create = [kind hasPrefix:@"create_"];
    BOOL remove = [kind hasPrefix:@"delete_"];
    NSString *type = physical ? @"physical layout" : @"virtual configuration";
    NSPopUpButton *picker = physical ? self.physical : self.virtualConfiguration;
    NSString *itemID = picker.selectedItem.representedObject;
    if (!itemID) return;
    NSMutableDictionary *operation = [@{@"kind":kind} mutableCopy];
    if (!create) operation[@"id"] = itemID;
    if (create && !physical) operation[@"physical_id"] = self.physical.selectedItem.representedObject;
    NSAlert *alert = [NSAlert new];
    if (remove) {
        alert.messageText = [NSString stringWithFormat:@"Delete %@ “%@”?", type, picker.titleOfSelectedItem];
        if (physical) {
            NSArray *names = [[self configurationsUsing:itemID] valueForKey:@"name"];
            alert.informativeText = [NSString stringWithFormat:
                @"This also deletes the linked virtual configurations (%@) on all devices. OKOM will switch to another layout.",
                [names componentsJoinedByString:@", "]];
        } else {
            alert.informativeText = @"OKOM will delete this configuration on all devices and apply another one using this physical layout.";
        }
        [alert addButtonWithTitle:@"Cancel"];
        [alert addButtonWithTitle:@"Delete"];
        if ([alert runModal] != NSAlertSecondButtonReturn) return;
    } else {
        alert.messageText = [NSString stringWithFormat:@"%@ %@", create ? @"New" : @"Rename", type];
        if (create && physical)
            alert.informativeText = @"Copy the current monitor positions and start with the original desktops.";
        if (create && !physical)
            alert.informativeText = [NSString stringWithFormat:
                @"Copy the desktop assignments and share the monitor positions in “%@”.", self.physical.titleOfSelectedItem];
        NSTextField *field = [NSTextField textFieldWithString:create ? @"" : picker.titleOfSelectedItem];
        field.frame = NSMakeRect(0, 0, 310, 24);
        field.placeholderString = physical ? @"e.g. Home office" : @"e.g. Presentation";
        field.accessibilityLabel = @"Configuration name";
        alert.accessoryView = field;
        [alert addButtonWithTitle:create ? @"Create" : @"Rename"];
        [alert addButtonWithTitle:@"Cancel"];
        alert.window.initialFirstResponder = field;
        if ([alert runModal] != NSAlertFirstButtonReturn) return;
        NSString *name = [field.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
        if (!name.length) {
            self.lastError = @"Choose a non-empty name.";
            return;
        }
        if (!create && [name isEqual:picker.titleOfSelectedItem]) return;
        operation[@"name"] = name;
    }
    [self submit:operation];
}

- (void)restoreDisplays:(id)sender {
    if ([self readyToSwitch] && [self swapEnabled]) [self submit:@{@"kind":@"restore"}];
}

- (void)discardEdits:(id)sender {
    if (!self.dirty || self.pending) return;
    [self.window makeFirstResponder:nil];
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"Discard unsaved edits and reload the shared layout?";
    [alert addButtonWithTitle:@"Keep editing"];
    [alert addButtonWithTitle:@"Discard edits"];
    if ([alert runModal] != NSAlertSecondButtonReturn) return;
    NSDictionary *current = ReadLayoutJSON([self.state URLByAppendingPathComponent:@"native-layout.json"]);
    if (!current) return;
    self.lastError = nil;
    [self loadSnapshot:current];
}

- (void)changed {
    self.dirty = YES;
    self.lastError = nil;
    [self refreshButtons];
    self.status.stringValue = @"Unsaved changes · Save or discard edits before switching configurations.";
}

- (void)saveLayout:(id)sender {
    [self.window makeFirstResponder:nil];
    if (self.pending || !self.dirty || self.changedRemotely) return;
    // Keep the exact tiles shown on the canvas, including unmoved screens.
    for (NSString *name in self.tileRects) [self editableTile:name];
    NSMutableDictionary *operation = [@{@"kind":@"save"} mutableCopy];
    if (![self.sources isEqual:self.initialSources]) operation[@"sources"] = self.sources;
    [self submit:operation];
}

- (void)submit:(NSDictionary *)operation {
    if (self.pending || !self.draft || !self.version) return;
    NSString *request = NSUUID.UUID.UUIDString;
    NSError *error = nil;
    // The receiver owns the catalog. Send only this layout and the requested change.
    NSMutableDictionary *layout = [self.draft mutableCopy];
    [layout removeObjectForKey:@"configurations"];
    NSDictionary *edit = @{@"id":request, @"version":self.version, @"layout":layout, @"operation":operation};
    NSData *data = [NSJSONSerialization dataWithJSONObject:edit options:0 error:&error];
    NSURL *url = [self.state URLByAppendingPathComponent:@"native-layout-edit.json"];
    NSURL *tmp = [self.state URLByAppendingPathComponent:[request stringByAppendingString:@".tmp"]];
    if (![data writeToURL:tmp options:0 error:&error] ||
        ![NSFileManager.defaultManager moveItemAtURL:tmp toURL:url error:&error]) {
        [NSFileManager.defaultManager removeItemAtURL:tmp error:NULL];
        self.lastError = error.localizedDescription ?: @"The layout could not be saved.";
        self.status.stringValue = self.lastError;
        return;
    }
    self.pending = request;
    self.lastError = nil;
    self.deadline = [NSDate dateWithTimeIntervalSinceNow:3];
    self.status.stringValue = @"Applying configuration…";
    [self refreshButtons];
}
- (BOOL)windowShouldClose:(NSWindow *)sender {
    if (self.pending) return NO;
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

bool okom_layout_has_edits(void) {
    return layoutWindow.refresh.valid && (layoutWindow.dirty || layoutWindow.pending != nil);
}

void okom_show_layout(NSURL *state) {
    if (!layoutWindow.refresh.valid) layoutWindow = [[OKOMLayoutWindow alloc] initWithState:state];
    if (layoutWindow.window.miniaturized) [layoutWindow.window deminiaturize:nil];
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
