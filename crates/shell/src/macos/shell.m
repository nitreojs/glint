#import "native.h"
#import <Carbon/Carbon.h>

@interface GlintDelegate : NSObject <NSApplicationDelegate, NSMenuDelegate, NSWindowDelegate>
@property NSStatusItem *status;
@property NSMenu *recent;
@property NSMenuItem *recentItem;
@property NSWindow *preview;
@property GlintActionHandler handler;
@property void *context;
@property GlintState state;
@end

static GlintDelegate *app;
static EventHotKeyRef registered[GLINT_HOTKEY_COUNT];
static EventHandlerRef hotkeyHandler;
static const OSType signature = 'glnt';

static OSStatus hotkey_event(__unused EventHandlerCallRef next, EventRef event, __unused void *data) {
    EventHotKeyID key;
    OSStatus result = GetEventParameter(event, kEventParamDirectObject, typeEventHotKeyID, NULL, sizeof(key), NULL, &key);
    if (result != noErr) return result;
    if (key.signature != signature || key.id >= GLINT_HOTKEY_COUNT) return eventNotHandledErr;
    app.handler(app.context, key.id, NULL);
    return noErr;
}

@implementation GlintDelegate
- (void)select:(NSMenuItem *)item {
    const char *path = item.tag == GlintRecent ? [item.representedObject fileSystemRepresentation] : NULL;
    self.handler(self.context, (GlintAction)item.tag, path);
}

- (NSMenuItem *)item:(NSString *)title action:(GlintAction)action {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:@selector(select:) keyEquivalent:@""];
    item.target = self;
    item.tag = action;
    return item;
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    self.status = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    self.status.button.toolTip = @"glint";
    self.status.button.title = @"●";
    self.status.button.accessibilityLabel = @"glint";
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"glint"];
    menu.delegate = self;
    menu.autoenablesItems = NO;
    [menu addItem:[self item:@"record region" action:GlintRecord]];
    [menu addItem:[self item:@"record window…" action:GlintRecordWindow]];
    [menu addItem:[self item:@"screenshot" action:GlintScreenshot]];
    [menu addItem:[self item:@"all screens" action:GlintAllScreens]];
    [menu addItem:[self item:@"this monitor" action:GlintMonitor]];
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *recent = [[NSMenuItem alloc] initWithTitle:@"recent" action:nil keyEquivalent:@""];
    self.recent = [[NSMenu alloc] initWithTitle:@"recent"];
    recent.submenu = self.recent;
    self.recentItem = recent;
    [menu addItem:recent];
    [menu addItem:[self item:@"open folder" action:GlintFolder]];
    [menu addItem:[self item:@"settings" action:GlintSettings]];
    [menu addItem:[self item:@"diagnostics" action:GlintLog]];
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *quit = [[NSMenuItem alloc] initWithTitle:@"quit" action:@selector(terminate:) keyEquivalent:@""];
    quit.target = NSApp;
    [menu addItem:quit];
    self.status.menu = menu;
    const EventTypeSpec event = { kEventClassKeyboard, kEventHotKeyReleased };
    InstallEventHandler(GetApplicationEventTarget(), hotkey_event, 1, &event, NULL, &hotkeyHandler);
    self.handler(self.context, GlintMenu, NULL);
    [NSTimer scheduledTimerWithTimeInterval:1 repeats:YES block:^(__unused NSTimer *timer) {
        self.handler(self.context, GlintReload, NULL);
    }];
}

- (void)menuWillOpen:(NSMenu *)menu {
    self.handler(self.context, GlintMenu, NULL);
}

- (void)windowWillClose:(NSNotification *)notification {
    if (notification.object == self.preview) self.preview = nil;
}

- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender {
    if (self.state != GlintIdle) {
        glint_mac_message("glint", "finish or cancel the current capture before quitting.");
        return NSTerminateCancel;
    }
    return NSTerminateNow;
}

- (void)applicationWillTerminate:(NSNotification *)notification {
    for (size_t i = 0; i < GLINT_HOTKEY_COUNT; ++i) {
        if (registered[i]) UnregisterEventHotKey(registered[i]);
    }
    if (hotkeyHandler) RemoveEventHandler(hotkeyHandler);
}
@end

static NSImage *icon_image(const uint8_t *rgba) {
    NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL
        pixelsWide:32 pixelsHigh:32 bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO
        colorSpaceName:NSDeviceRGBColorSpace bitmapFormat:NSBitmapFormatAlphaNonpremultiplied bytesPerRow:128 bitsPerPixel:32];
    memcpy(bitmap.bitmapData, rgba, 4096);
    NSImage *icon = [[NSImage alloc] initWithSize:NSMakeSize(16, 16)];
    [icon addRepresentation:bitmap];
    return icon;
}

void glint_mac_run(GlintActionHandler handler, void *context) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        app = [[GlintDelegate alloc] init];
        app.handler = handler;
        app.context = context;
        NSApp.delegate = app;
        [NSApp run];
        NSApp.delegate = nil;
        app = nil;
    }
}

void glint_mac_set_hotkeys(const GlintHotkey *keys) {
    for (uint32_t i = 0; i < GLINT_HOTKEY_COUNT; ++i) {
        if (registered[i]) UnregisterEventHotKey(registered[i]);
        registered[i] = NULL;
    }
    for (uint32_t i = 0; i < GLINT_HOTKEY_COUNT; ++i) {
        const GlintHotkey key = keys[i];
        if (!key.label) continue;
        const EventHotKeyID id = { signature, i };
        if (RegisterEventHotKey(key.key, key.modifiers, id, GetApplicationEventTarget(), 0, &registered[i]) != noErr) {
            NSLog(@"glint: hotkey %s is unavailable", key.label);
        }
        NSMenuItem *item = [app.status.menu itemWithTag:i];
        item.toolTip = registered[i] ? @(key.label) : [NSString stringWithFormat:@"%@ is unavailable", @(key.label)];
    }
}

void glint_mac_set_icon(const uint8_t *rgba, bool recording) {
    app.status.button.title = @"";
    app.status.button.image = icon_image(rgba);
    app.status.button.accessibilityLabel = recording ? @"glint recording" : @"glint";
}

void glint_mac_set_state(GlintState state) {
    app.state = state;
    [app.status.menu itemWithTag:GlintRecord].title = state == GlintRecording ? @"stop recording" : @"record region";
    [app.status.menu itemWithTag:GlintRecord].enabled = state == GlintIdle || state == GlintRecording;
    for (NSNumber *action in @[@(GlintScreenshot), @(GlintRecordWindow), @(GlintMonitor), @(GlintAllScreens)]) {
        [app.status.menu itemWithTag:action.integerValue].enabled = state == GlintIdle;
    }
}

void glint_mac_set_recent(const GlintRecentItem *items, size_t count) {
    [app.recent removeAllItems];
    for (size_t i = 0; i < count; ++i) {
        NSMenuItem *item = [app item:@(items[i].label) action:GlintRecent];
        item.representedObject = [NSFileManager.defaultManager stringWithFileSystemRepresentation:items[i].path length:strlen(items[i].path)];
        [app.recent addItem:item];
    }
    app.recentItem.enabled = count > 0;
}

void glint_mac_message(const char *title, const char *message) {
    NSString *heading = @(title);
    NSString *detail = @(message);
    dispatch_async(dispatch_get_main_queue(), ^{
        NSAlert *alert = [[NSAlert alloc] init];
        alert.messageText = heading;
        alert.informativeText = detail;
        [NSApp activate];
        [alert runModal];
    });
}

void glint_mac_preview_image(void *image) {
    NSImage *photo = [[NSImage alloc] initWithCGImage:image size:NSZeroSize];
    NSImageView *view = [NSImageView imageViewWithImage:photo];
    view.imageScaling = NSImageScaleProportionallyUpOrDown;
    view.accessibilityLabel = @"screenshot of all screens";

    NSSize screen = NSScreen.mainScreen.visibleFrame.size;
    NSSize size = photo.size;
    CGFloat scale = fmin(1.0, 0.8 * fmin(screen.width / size.width, screen.height / size.height));
    NSRect frame = NSMakeRect(0, 0, fmax(320.0, size.width * scale), fmax(200.0, size.height * scale));
    NSWindowStyleMask style = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskResizable;
    NSWindow *window = [[NSWindow alloc] initWithContentRect:frame styleMask:style backing:NSBackingStoreBuffered defer:NO];
    window.title = @"glint — all screens";
    window.releasedWhenClosed = NO;
    window.delegate = app;
    window.contentView = view;
    app.preview = window;
    [window center];
    [NSApp activate];
    [window makeKeyAndOrderFront:nil];
}

void glint_mac_close_preview(void) {
    [app.preview close];
}

void glint_mac_status(const char *message) {
    app.status.button.toolTip = @(message);
}

bool glint_mac_animations(void) {
    return !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
}

void glint_mac_activate(uint32_t pid) {
    [[NSRunningApplication runningApplicationWithProcessIdentifier:(pid_t)pid] activateWithOptions:0];
}
