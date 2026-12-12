#import <AppKit/AppKit.h>
#import <ServiceManagement/ServiceManagement.h>
#include <libproc.h>
#include <signal.h>
#include <stdbool.h>

void okom_show_layout(NSURL *state);

static NSString *const BundleID = @"com.github.tch1001.okom";
static NSString *const ReceiverPreference = @"StartReceiverAutomatically";

@interface OKOMMenu : NSObject <NSApplicationDelegate, NSMenuDelegate>
@property NSStatusItem *item;
@property NSMenuItem *status;
@property NSMenuItem *startItem;
@property NSMenuItem *stopItem;
@property NSMenuItem *restartItem;
@property NSMenuItem *loginItem;
@property NSURL *project;
@property NSURL *state;
@property NSTask *receiver;
@property NSTimer *timer;
@property BOOL wantsReceiver;
@property BOOL onFirstLaunch;
@property BOOL restartPending;
@property BOOL waitForAccess;
@property BOOL takingOver;
@property BOOL registerAtLogin;
@property NSString *failure;
@end

@implementation OKOMMenu

- (void)record:(NSString *)line {
    NSURL *url = [self.state URLByAppendingPathComponent:@"menu-bar.log"];
    if (![[NSFileManager defaultManager] fileExistsAtPath:url.path]) {
        [[NSFileManager defaultManager] createFileAtPath:url.path contents:nil attributes:nil];
    }
    NSFileHandle *file = [NSFileHandle fileHandleForWritingAtPath:url.path];
    [file seekToEndOfFile];
    [file writeData:[[line stringByAppendingString:@"\n"] dataUsingEncoding:NSUTF8StringEncoding]];
    [file closeFile];
}

- (void)applicationDidFinishLaunching:(NSNotification *)note {
    NSString *path = [[NSBundle mainBundle] objectForInfoDictionaryKey:@"OKOMProjectPath"];
    self.project = [NSURL fileURLWithPath:path ?: [NSHomeDirectory() stringByAppendingPathComponent:@"one-keyboard-one-mouse"] isDirectory:YES];
    NSString *override = [NSProcessInfo processInfo].environment[@"OKOM_STATE"];
    NSURL *support = [NSFileManager.defaultManager URLsForDirectory:NSApplicationSupportDirectory inDomains:NSUserDomainMask].firstObject;
    self.state = override ? [NSURL fileURLWithPath:override isDirectory:YES]
                          : [support URLByAppendingPathComponent:@"one-keyboard-one-mouse" isDirectory:YES];
    [NSFileManager.defaultManager createDirectoryAtURL:self.state withIntermediateDirectories:YES attributes:nil error:NULL];

    self.item = [[NSStatusBar systemStatusBar] statusItemWithLength:NSVariableStatusItemLength];
    NSImage *icon = [NSImage imageWithSystemSymbolName:@"keyboard" accessibilityDescription:@"One Keyboard One Mouse"];
    icon.template = YES;
    if (icon) self.item.button.image = icon;
    else self.item.button.title = @"OKOM";
    self.item.button.toolTip = @"One Keyboard One Mouse";
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"One Keyboard One Mouse"];
    menu.delegate = self;
    menu.autoenablesItems = NO;
    self.status = [self add:@"Receiver stopped" to:menu action:NULL];
    self.status.enabled = NO;
    [menu addItem:NSMenuItem.separatorItem];
    self.startItem = [self add:@"Start Receiver" to:menu action:@selector(start:)];
    self.stopItem = [self add:@"Stop Receiver" to:menu action:@selector(stop:)];
    self.restartItem = [self add:@"Restart Receiver" to:menu action:@selector(restart:)];
    [menu addItem:NSMenuItem.separatorItem];
    [self add:@"Open Project Folder" to:menu action:@selector(openProject:)];
    [self add:@"Open Receiver Log" to:menu action:@selector(openLog:)];
    [self add:@"Toggle Display Swap" to:menu action:@selector(toggleSwap:)];
    [self add:@"Edit Layout and Key Mappings" to:menu action:@selector(openLayout:)];
    [self add:@"Accessibility Settings" to:menu action:@selector(openAccessibility:)];
    self.loginItem = [self add:@"Start at Login" to:menu action:@selector(toggleLogin:)];
    [menu addItem:NSMenuItem.separatorItem];
    [self add:@"Quit One Keyboard One Mouse" to:menu action:@selector(quit:)];
    self.item.menu = menu;
    [self record:@"Mac menu bar item registered"];

    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    self.onFirstLaunch = ![defaults boolForKey:@"MenuBarLaunched"];
    [defaults setBool:YES forKey:@"MenuBarLaunched"];
    self.wantsReceiver = ![defaults objectForKey:ReceiverPreference] || [defaults boolForKey:ReceiverPreference];
    if (self.registerAtLogin) [self registerLogin];
    if (self.wantsReceiver) [self attemptStart:self.onFirstLaunch];
    [self refreshMenu];
    self.timer = [NSTimer scheduledTimerWithTimeInterval:2 target:self selector:@selector(tick:) userInfo:nil repeats:YES];
}

- (NSMenuItem *)add:(NSString *)title to:(NSMenu *)menu action:(SEL)selector {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:selector keyEquivalent:@""];
    item.target = self;
    [menu addItem:item];
    return item;
}

- (void)refreshMenu {
    NSString *status = @"Receiver stopped";
    if (self.receiver.running) status = @"Receiver running";
    else if (self.waitForAccess) status = @"Accessibility permission needed";
    else if (self.takingOver) status = @"Starting receiver…";
    else if (self.failure) status = @"Receiver stopped · see log";
    self.status.title = status;
    self.item.button.toolTip = [@"One Keyboard One Mouse · " stringByAppendingString:status];
    self.startItem.enabled = !self.receiver && !self.takingOver;
    self.stopItem.enabled = self.receiver || self.waitForAccess || self.takingOver;
    self.restartItem.enabled = self.receiver.running;
    if (@available(macOS 13.0, *)) {
        SMAppServiceStatus status = SMAppService.mainAppService.status;
        self.loginItem.state = status == SMAppServiceStatusEnabled ? NSControlStateValueOn : NSControlStateValueOff;
    } else {
        self.loginItem.enabled = NO;
    }
}

- (void)menuWillOpen:(NSMenu *)menu { [self refreshMenu]; }

- (void)tick:(NSTimer *)timer {
    if (self.wantsReceiver && self.waitForAccess && CGPreflightPostEventAccess()) [self attemptStart:NO];
    [self refreshMenu];
}

- (NSArray<NSNumber *> *)legacyReceivers {
    NSTask *search = [[NSTask alloc] init];
    search.executableURL = [NSURL fileURLWithPath:@"/usr/bin/pgrep"];
    search.arguments = @[@"-f", @"^\\./target/debug/one-keyboard-one-mouse run($| --managed )"];
    NSPipe *output = [NSPipe pipe];
    search.standardOutput = output;
    if (![search launchAndReturnError:NULL]) return @[];
    NSData *data = [output.fileHandleForReading readDataToEndOfFile];
    [search waitUntilExit];
    NSString *results = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    NSString *path = [[[self.project URLByAppendingPathComponent:@"target/debug/one-keyboard-one-mouse"] URLByResolvingSymlinksInPath] path];
    NSMutableArray<NSNumber *> *matches = [NSMutableArray array];
    for (NSString *line in [results componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet]) {
        pid_t pid = line.intValue;
        char executable[PROC_PIDPATHINFO_MAXSIZE];
        if (pid > 0 && proc_pidpath(pid, executable, sizeof(executable)) > 0 && [path isEqualToString:@(executable)]) {
            [matches addObject:@(pid)];
        }
    }
    return matches;
}

- (void)attemptStart:(BOOL)prompt {
    if (!self.wantsReceiver || self.receiver || self.takingOver) return;
    if (!CGPreflightPostEventAccess()) {
        if (!self.waitForAccess) [self record:@"Waiting for macOS Accessibility permission; existing receiver left running"];
        self.waitForAccess = YES;
        if (prompt) (void)CGRequestPostEventAccess();
        [self refreshMenu];
        return;
    }
    self.waitForAccess = NO;
    NSArray<NSNumber *> *old = [self legacyReceivers];
    if (old.count == 0) { [self launchReceiver]; return; }
    self.takingOver = YES;
    for (NSNumber *pid in old) kill(pid.intValue, SIGINT);
    [self waitForOldReceivers:old retries:20];
}

- (void)waitForOldReceivers:(NSArray<NSNumber *> *)old retries:(NSUInteger)retries {
    for (NSNumber *pid in old) {
        if (kill(pid.intValue, 0) != 0) continue;
        if (retries == 0) {
            self.takingOver = NO;
            self.failure = @"The Terminal receiver did not stop. Close it and choose Start Receiver again.";
            [self record:self.failure];
            [self refreshMenu];
            return;
        }
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 100 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            [self waitForOldReceivers:old retries:retries - 1];
        });
        return;
    }
    self.takingOver = NO;
    if (self.wantsReceiver) [self launchReceiver];
}

- (NSURL *)receiverLog { return [self.state URLByAppendingPathComponent:@"macos-receiver.log"]; }

- (void)launchReceiver {
    self.failure = nil;
    NSURL *logURL = [self receiverLog];
    [[NSFileManager defaultManager] createFileAtPath:logURL.path contents:NSData.data attributes:nil];
    NSFileHandle *log = [NSFileHandle fileHandleForWritingAtPath:logURL.path];
    if (!log) {
        self.failure = @"The receiver log could not be opened.";
        [self record:self.failure];
        [self refreshMenu];
        return;
    }
    NSTask *receiver = [[NSTask alloc] init];
    receiver.executableURL = NSBundle.mainBundle.executableURL;
    receiver.currentDirectoryURL = self.project;
    receiver.arguments = @[@"run", @"--managed", @"mac", @"layout.json"];
    receiver.standardOutput = log;
    receiver.standardError = log;
    __weak OKOMMenu *menu = self;
    receiver.terminationHandler = ^(NSTask *process) {
        dispatch_async(dispatch_get_main_queue(), ^{ [menu receiverEnded:process]; });
    };
    NSError *error;
    if ([receiver launchAndReturnError:&error]) {
        self.receiver = receiver;
        [self record:[NSString stringWithFormat:@"Background receiver started (PID %d)", receiver.processIdentifier]];
    } else {
        self.failure = error.localizedDescription;
        [self record:self.failure];
    }
    [log closeFile];
    [self refreshMenu];
}

- (void)receiverEnded:(NSTask *)receiver {
    if (self.receiver != receiver) return;
    self.receiver = nil;
    if (self.restartPending) {
        self.restartPending = NO;
        [self attemptStart:YES];
    } else if (self.wantsReceiver && receiver.terminationStatus != 0) {
        self.failure = @"The receiver exited. See the receiver log.";
        [self record:self.failure];
    }
    [self refreshMenu];
}

- (void)start:(id)sender {
    self.wantsReceiver = YES;
    [NSUserDefaults.standardUserDefaults setBool:YES forKey:ReceiverPreference];
    [self attemptStart:YES];
}

- (void)stop:(id)sender {
    self.wantsReceiver = NO;
    self.waitForAccess = NO;
    self.restartPending = NO;
    [NSUserDefaults.standardUserDefaults setBool:NO forKey:ReceiverPreference];
    if (self.receiver.running) [self.receiver interrupt];
    [self refreshMenu];
}

- (void)restart:(id)sender {
    if (!self.receiver.running) return;
    self.restartPending = YES;
    [self.receiver interrupt];
}

- (void)registerLogin {
    if (@available(macOS 13.0, *)) {
        SMAppService *service = SMAppService.mainAppService;
        if (service.status == SMAppServiceStatusEnabled || service.status == SMAppServiceStatusRequiresApproval) return;
        NSError *error;
        if ([service registerAndReturnError:&error]) [self record:@"Start at Login registered"];
        else [self record:[@"Start at Login: " stringByAppendingString:error.localizedDescription]];
    }
}

- (void)toggleLogin:(id)sender {
    if (@available(macOS 13.0, *)) {
        SMAppService *service = SMAppService.mainAppService;
        if (service.status == SMAppServiceStatusRequiresApproval) {
            [SMAppService openSystemSettingsLoginItems];
        } else if (service.status == SMAppServiceStatusEnabled) {
            NSError *error;
            if (![service unregisterAndReturnError:&error]) [self record:error.localizedDescription];
        } else {
            [self registerLogin];
        }
        [self refreshMenu];
    }
}

- (void)openAccessibility:(id)sender {
    [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:@"x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"]];
}

- (void)openProject:(id)sender { [NSWorkspace.sharedWorkspace openURL:self.project]; }

- (void)openLayout:(id)sender {
    NSURL *layout = [self.state URLByAppendingPathComponent:@"native-layout.json"];
    if (![NSFileManager.defaultManager fileExistsAtPath:layout.path]) [self start:sender];
    okom_show_layout(self.state);
}

- (void)toggleSwap:(id)sender {
    NSURL *layout = [self.state URLByAppendingPathComponent:@"native-layout.json"];
    NSData *data = [NSData dataWithContentsOfURL:layout];
    NSDictionary *snapshot = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL] : nil;
    if (![snapshot[@"profile"][@"layout"][@"swap"] isKindOfClass:NSDictionary.class]) {
        NSAlert *alert = [NSAlert new];
        alert.messageText = @"Choose your swap displays first";
        alert.informativeText = @"Open Edit Layout and Key Mappings once to select which displays to swap.";
        [alert runModal];
        return;
    }
    if (!self.receiver.running && self.legacyReceivers.count == 0) [self start:sender];
    NSURL *command = [self.state URLByAppendingPathComponent:@"native-layout-toggle-swap"];
    NSError *error = nil;
    if (![[NSData data] writeToURL:command options:NSDataWritingAtomic error:&error]) {
        NSAlert *alert = [NSAlert alertWithError:error];
        [alert runModal];
    }
}

- (void)openLog:(id)sender {
    NSURL *url = [self receiverLog];
    if (![NSFileManager.defaultManager fileExistsAtPath:url.path]) url = [self.state URLByAppendingPathComponent:@"menu-bar.log"];
    [NSWorkspace.sharedWorkspace openURL:url];
}

- (void)quit:(id)sender { [NSApp terminate:sender]; }

- (void)applicationWillTerminate:(NSNotification *)note {
    [self.timer invalidate];
    if (self.receiver.running) [self.receiver interrupt];
}

@end

bool okom_is_menu_bar_bundle(void) {
    @autoreleasepool { return [NSBundle.mainBundle.bundleIdentifier isEqualToString:BundleID]; }
}

void okom_run_menu_bar(bool start_at_login) {
    @autoreleasepool {
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        OKOMMenu *menu = [[OKOMMenu alloc] init];
        menu.registerAtLogin = start_at_login;
        app.delegate = menu;
        [app run];
        app.delegate = nil;
    }
}
