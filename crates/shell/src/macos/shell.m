#import "native.h"
#import <Carbon/Carbon.h>
#import <ServiceManagement/ServiceManagement.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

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
static NSString *hotkeyHints[GLINT_HOTKEY_COUNT];
static EventHandlerRef hotkeyHandler;
static const OSType signature = 'glnt';

static void post_action(GlintAction action) {
    CFRunLoopRef runLoop = CFRunLoopGetMain();
    CFRunLoopPerformBlock(runLoop, (__bridge CFArrayRef)@[NSDefaultRunLoopMode, NSModalPanelRunLoopMode], ^{
        if (app) app.handler(app.context, action, NULL);
    });
    CFRunLoopWakeUp(runLoop);
}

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
    if (item.tag == GlintRecent && [item.representedObject isKindOfClass:NSURL.class]) {
        [NSWorkspace.sharedWorkspace openURL:item.representedObject];
        return;
    }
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
    self.recent = [[NSMenu alloc] initWithTitle:@""];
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
    post_action(GlintQuit);
    return NSTerminateLater;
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
        hotkeyHints[i] = nil;
        if (!key.label) continue;
        const EventHotKeyID id = { signature, i };
        if (RegisterEventHotKey(key.key, key.modifiers, id, GetApplicationEventTarget(), 0, &registered[i]) != noErr) {
            NSLog(@"glint: hotkey %s is unavailable", key.label);
        }
        hotkeyHints[i] = registered[i] ? @(key.label) : [NSString stringWithFormat:@"%@ is unavailable", @(key.label)];
    }
}

void glint_mac_set_icon(const uint8_t *rgba, bool recording) {
    app.status.button.title = @"";
    app.status.button.image = icon_image(rgba);
    app.status.button.accessibilityLabel = recording ? @"glint recording" : @"glint";
}

void glint_mac_set_state(GlintState state) {
    app.state = state;
}

void glint_mac_set_menu(const GlintMenuItem *items, size_t count) {
    NSMenu *menu = app.status.menu;
    [menu removeAllItems];
    for (size_t i = 0; i < count; ++i) {
        GlintMenuItem spec = items[i];
        if (spec.action == GlintSeparator) {
            [menu addItem:NSMenuItem.separatorItem];
            continue;
        }
        NSMenuItem *item = [app item:@(spec.label) action:spec.action];
        item.enabled = spec.enabled;
        if (spec.action < GLINT_HOTKEY_COUNT) item.toolTip = hotkeyHints[spec.action];
        if (spec.action == GlintRecent) {
            item.submenu = app.recent;
            app.recentItem = item;
        } else if (spec.action == GlintQuit) {
            item.target = NSApp;
            item.action = @selector(terminate:);
        }
        [menu addItem:item];
    }
}

void glint_mac_set_recent(const GlintRecentItem *items, size_t count) {
    [app.recent removeAllItems];
    for (size_t i = 0; i < count; ++i) {
        NSMenuItem *item = [app item:@(items[i].label) action:GlintRecent];
        const GlintRecentItem entry = items[i];
        if (entry.link) {
            NSURL *url = [NSURL URLWithString:@(entry.target)];
            if (!url.host.length || ![@[@"https", @"http"] containsObject:url.scheme.lowercaseString]) continue;
            item.representedObject = url;
        } else {
            item.representedObject = [NSFileManager.defaultManager stringWithFileSystemRepresentation:entry.target length:strlen(entry.target)];
        }
        [app.recent addItem:item];
    }
    app.recentItem.enabled = app.recent.numberOfItems > 0;
}

void glint_mac_finish_quit(void) {
    [NSApp replyToApplicationShouldTerminate:YES];
}

void glint_mac_uploads_finished(void) {
    post_action(GlintReload);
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

bool glint_mac_copy_gallery_file(const char *path, bool asImage) {
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    id<NSPasteboardWriting> value = asImage ? [[NSImage alloc] initWithContentsOfURL:url] : url;
    if (!value) return false;
    NSPasteboard *pasteboard = NSPasteboard.generalPasteboard;
    [pasteboard clearContents];
    return [pasteboard writeObjects:@[value]];
}

bool glint_mac_copy_gallery_link(const char *link) {
    NSString *text = @(link);
    __block BOOL copied = NO;
    void (^copy)(void) = ^{
        NSPasteboard *pasteboard = NSPasteboard.generalPasteboard;
        [pasteboard clearContents];
        copied = [pasteboard setString:text forType:NSPasteboardTypeString];
    };
    if (NSThread.isMainThread) copy();
    else dispatch_sync(dispatch_get_main_queue(), copy);
    return copied;
}

bool glint_mac_trash_gallery_file(const char *path) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        return [NSFileManager.defaultManager trashItemAtURL:url resultingItemURL:nil error:nil];
    }
}

@interface GlintPinPanel : NSPanel
@end

@implementation GlintPinPanel
- (BOOL)canBecomeKeyWindow { return YES; }
@end

@interface GlintPinView : NSView <NSWindowDelegate>
@property NSImage *photo;
@property GlintPinHandler handler;
@end

static NSMutableSet<NSPanel *> *pins;

@implementation GlintPinView
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)drawRect:(NSRect)dirty {
    NSGraphicsContext.currentContext.imageInterpolation =
        self.bounds.size.width > self.photo.size.width ? NSImageInterpolationNone : NSImageInterpolationHigh;
    [self.photo drawInRect:self.bounds];
}

- (void)mouseDown:(NSEvent *)event {
    if (event.clickCount == 2) {
        [self.window close];
    } else {
        [self.window performWindowDragWithEvent:event];
    }
}

- (void)cancelOperation:(id)sender { [self.window close]; }

- (void)scrollWheel:(NSEvent *)event {
    if (event.modifierFlags & NSEventModifierFlagControl) {
        self.window.alphaValue = fmin(1.0, fmax(0.15, self.window.alphaValue + event.deltaY * 0.06));
        return;
    }
    NSRect old = self.window.frame;
    CGFloat zoom = pow(1.12, fmax(-4.0, fmin(4.0, event.deltaY)));
    CGFloat min = fmin(1.0, 18.0 / fmin(self.photo.size.width, self.photo.size.height));
    CGFloat max = fmax(1.0, fmin(12.0, sqrt(24000000.0 / (self.photo.size.width * self.photo.size.height))));
    CGFloat width = fmax(self.photo.size.width * min, fmin(self.photo.size.width * max, old.size.width * zoom));
    CGFloat ratio = width / old.size.width;
    NSPoint mouse = NSEvent.mouseLocation;
    NSRect frame = NSMakeRect(mouse.x - (mouse.x - old.origin.x) * ratio, mouse.y - (mouse.y - old.origin.y) * ratio,
        width, old.size.height * ratio);
    [self.window setFrame:frame display:YES];
}

- (void)deliver:(NSMenuItem *)item {
    CGImageRef image = [self.photo CGImageForProposedRect:NULL context:nil hints:nil];
    if (image && self.handler) self.handler((void *)image, (uint32_t)item.tag);
}

- (void)rightMouseDown:(NSEvent *)event {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@""];
    for (NSString *label in @[@"copy", @"save", @"close"]) {
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:label
            action:menu.numberOfItems == 2 ? @selector(cancelOperation:) : @selector(deliver:) keyEquivalent:@""];
        item.tag = menu.numberOfItems;
        item.target = self;
        [menu addItem:item];
    }
    [NSMenu popUpContextMenu:menu withEvent:event forView:self];
}

- (void)windowWillClose:(NSNotification *)note {
    [pins removeObject:note.object];
}
@end

void glint_mac_pin_image(void *image, GlintPinLocation location, GlintPinHandler handler) {
    if (!image) return;
    CGImageRef source = image;
    NSRect frame = NSMakeRect(location.x, location.y, location.w, location.h);
    if (NSIsEmptyRect(frame)) return;
    GlintPinPanel *panel = [[GlintPinPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    GlintPinView *view = [[GlintPinView alloc] initWithFrame:NSMakeRect(0, 0, frame.size.width, frame.size.height)];
    view.photo = [[NSImage alloc] initWithCGImage:source size:frame.size];
    view.handler = handler;
    panel.contentView = view;
    panel.delegate = view;
    panel.level = NSFloatingWindowLevel;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    panel.releasedWhenClosed = NO;
    panel.hasShadow = YES;
    if (!pins) pins = [NSMutableSet set];
    [pins addObject:panel];
    [panel makeKeyAndOrderFront:nil];
}

void glint_mac_pick_files(const char *extension, GlintPickedFile picked, void *context) {
    NSOpenPanel *panel = NSOpenPanel.openPanel;
    panel.canChooseDirectories = NO;
    panel.allowsMultipleSelection = YES;
    if (extension) {
        UTType *type = [UTType typeWithFilenameExtension:@(extension)];
        if (type) panel.allowedContentTypes = @[type];
    }
    if ([panel runModal] != NSModalResponseOK) return;
    for (NSURL *url in panel.URLs) picked(context, url.fileSystemRepresentation);
}

@interface GlintFileDrag : NSObject <NSDraggingSource>
@end

static NSMutableSet<GlintFileDrag *> *fileDrags;

@implementation GlintFileDrag
- (NSDragOperation)draggingSession:(NSDraggingSession *)session sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return NSDragOperationCopy;
}
- (void)draggingSession:(NSDraggingSession *)session endedAtPoint:(NSPoint)point operation:(NSDragOperation)operation {
    [fileDrags removeObject:self];
}
@end

bool glint_mac_mouse_in_view(void *opaque, double *x, double *y) {
    NSView *view = (__bridge NSView *)opaque;
    if (!view.window) return false;
    NSPoint pos = [view convertPoint:view.window.mouseLocationOutsideOfEventStream fromView:nil];
    *x = pos.x;
    *y = view.isFlipped ? pos.y : NSHeight(view.bounds) - pos.y;
    return NSPointInRect(pos, view.bounds);
}

bool glint_mac_drag_file(void *rawView, const char *path, double width, double height) {
    NSView *view = (__bridge NSView *)rawView;
    NSWindow *window = view.window;
    if (!window || !(NSEvent.pressedMouseButtons & 1)) return false;
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    if (!url) return false;

    NSPoint location = window.mouseLocationOutsideOfEventStream;
    NSEvent *event = NSApp.currentEvent;
    if (event.type != NSEventTypeLeftMouseDragged || event.window != window) {
        event = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDragged location:location modifierFlags:NSEvent.modifierFlags
            timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber context:nil
            eventNumber:0 clickCount:1 pressure:1.0];
    }
    if (!event) return false;
    NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:url];
    NSImage *photo = [[NSImage alloc] initWithContentsOfURL:url] ?: [NSWorkspace.sharedWorkspace iconForFile:url.path];
    CGFloat scale = fmin(1.0, fmin(width / photo.size.width, height / photo.size.height));
    NSSize size = NSMakeSize(fmax(1.0, photo.size.width * scale), fmax(1.0, photo.size.height * scale));
    NSPoint anchor = [view convertPoint:location fromView:nil];
    [item setDraggingFrame:NSMakeRect(anchor.x - size.width / 2, anchor.y - size.height / 2, size.width, size.height) contents:photo];
    GlintFileDrag *source = [GlintFileDrag new];
    if (!fileDrags) fileDrags = [NSMutableSet set];
    [fileDrags addObject:source];
    NSDraggingSession *session = [view beginDraggingSessionWithItems:@[item] event:event source:source];
    if (!session) [fileDrags removeObject:source];
    return session != nil;
}

void glint_mac_autostart(bool enabled, GlintStartupResult result, void *context) {
    SMAppService *service = SMAppService.mainAppService;
    SMAppServiceStatus status = service.status;
    if ((enabled && status == SMAppServiceStatusEnabled) || (!enabled && status == SMAppServiceStatusNotRegistered)) {
        return result(context, NULL);
    }
    NSError *error = nil;
    BOOL changed = enabled ? [service registerAndReturnError:&error] : [service unregisterAndReturnError:&error];
    if (enabled && service.status == SMAppServiceStatusRequiresApproval) {
        return result(context, "allow glint under system settings → general → login items.");
    }
    result(context, changed ? NULL : (error.localizedDescription ?: @"couldn't change launch at startup").UTF8String);
}

void glint_mac_pick_folder(const char *current, GlintPickedFile picked, void *context) {
    NSOpenPanel *panel = NSOpenPanel.openPanel;
    panel.canChooseDirectories = YES;
    panel.canChooseFiles = NO;
    panel.allowsMultipleSelection = NO;
    if (current) panel.directoryURL = [NSURL fileURLWithFileSystemRepresentation:current isDirectory:YES relativeToURL:nil];
    if ([panel runModal] == NSModalResponseOK) picked(context, panel.URL.fileSystemRepresentation);
}
