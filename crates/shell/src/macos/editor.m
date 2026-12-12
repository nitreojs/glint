#import "native.h"
#import <Carbon/Carbon.h>

static NSPanel *activePanel;

enum { MouseMove, MouseDown, MouseUp, MouseRight, KeyDown, KeyUp, Text, Scroll, Tick };

static uint32_t modifiers(NSEvent *event) {
    NSEventModifierFlags flags = event.modifierFlags;
    return ((flags & NSEventModifierFlagControl) ? 1 : 0) | ((flags & NSEventModifierFlagCommand) ? 2 : 0)
        | ((flags & NSEventModifierFlagOption) ? 4 : 0) | ((flags & NSEventModifierFlagShift) ? 8 : 0);
}

static uint32_t key_code(NSEvent *event) {
    switch (event.keyCode) {
        case 36: case 76: return 0x0D;
        case 48: return 0x09;
        case 51: return 0x08;
        case 53: return 0x1B;
        case 115: return 0x24;
        case 117: return 0x2E;
        case 119: return 0x23;
        case 123: return 0x25;
        case 124: return 0x27;
        case 125: return 0x28;
        case 126: return 0x26;
        default: break;
    }
    NSString *key = event.charactersIgnoringModifiers.uppercaseString;
    unichar ch = key.length == 1 ? [key characterAtIndex:0] : 0;
    if (ch == '[') return 0xDB;
    if (ch == ']') return 0xDD;
    if (ch == ' ' || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9')) return ch;

    // Shortcuts stay available when the active keyboard layout types a different alphabet.
    static const uint32_t ansi[128] = {
        [kVK_ANSI_A] = 'A', [kVK_ANSI_B] = 'B', [kVK_ANSI_C] = 'C', [kVK_ANSI_D] = 'D',
        [kVK_ANSI_E] = 'E', [kVK_ANSI_F] = 'F', [kVK_ANSI_G] = 'G', [kVK_ANSI_H] = 'H',
        [kVK_ANSI_I] = 'I', [kVK_ANSI_J] = 'J', [kVK_ANSI_K] = 'K', [kVK_ANSI_L] = 'L',
        [kVK_ANSI_M] = 'M', [kVK_ANSI_N] = 'N', [kVK_ANSI_O] = 'O', [kVK_ANSI_P] = 'P',
        [kVK_ANSI_Q] = 'Q', [kVK_ANSI_R] = 'R', [kVK_ANSI_S] = 'S', [kVK_ANSI_T] = 'T',
        [kVK_ANSI_U] = 'U', [kVK_ANSI_V] = 'V', [kVK_ANSI_W] = 'W', [kVK_ANSI_X] = 'X',
        [kVK_ANSI_Y] = 'Y', [kVK_ANSI_Z] = 'Z',
        [kVK_ANSI_0] = '0', [kVK_ANSI_1] = '1', [kVK_ANSI_2] = '2', [kVK_ANSI_3] = '3',
        [kVK_ANSI_4] = '4', [kVK_ANSI_5] = '5', [kVK_ANSI_6] = '6', [kVK_ANSI_7] = '7',
        [kVK_ANSI_8] = '8', [kVK_ANSI_9] = '9',
        [kVK_ANSI_LeftBracket] = 0xDB, [kVK_ANSI_RightBracket] = 0xDD,
    };
    return event.keyCode < sizeof(ansi) / sizeof(*ansi) ? ansi[event.keyCode] : 0;
}

static NSCursor *cursor(uint32_t value) {
    switch (value) {
        case 1: return NSCursor.crosshairCursor;
        case 2: return NSCursor.pointingHandCursor;
        case 3: return NSCursor.IBeamCursor;
        case 4: return NSCursor.openHandCursor;
        case 5: return [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionRight inDirections:NSCursorFrameResizeDirectionsAll];
        case 6: return [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTop inDirections:NSCursorFrameResizeDirectionsAll];
        case 7: return [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTopLeft inDirections:NSCursorFrameResizeDirectionsAll];
        case 8: return [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTopRight inDirections:NSCursorFrameResizeDirectionsAll];
        default: return NSCursor.arrowCursor;
    }
}

@interface GlintEditorView : NSView <NSWindowDelegate>
@property GlintEditorCallbacks callbacks;
@property void *context;
@property GlintShotOptions options;
@property GlintEditorUpdate update;
@property NSImage *source;
@property NSSize pixels;
@property NSTimer *tick;
@property NSTrackingArea *tracking;
@property double wheelRemainder;
@property NSArray *editorControls;
@property BOOL controlsDirty;
- (void)send:(GlintEditorInput)event;
- (NSRect)pointsForArea:(GlintEditorArea)area;
@end

@interface GlintEditorControl : NSAccessibilityElement
@property (weak) GlintEditorView *editorView;
@property GlintEditorPixel point;
@end

@implementation GlintEditorControl
- (BOOL)accessibilityPerformPress {
    GlintEditorView *view = self.editorView;
    if (!view.context || !self.isAccessibilityEnabled) return NO;
    [view send:(GlintEditorInput){ .kind = MouseMove, .point = self.point }];
    [view send:(GlintEditorInput){ .kind = MouseDown, .point = self.point }];
    [view send:(GlintEditorInput){ .kind = MouseUp, .point = self.point }];
    return YES;
}
@end

typedef struct {
    void *view;
    void *previous;
    void *children;
} ControlList;

static void add_control(void *context, GlintEditorArea area, const char *name, bool enabled) {
    ControlList *list = context;
    GlintEditorView *view = (__bridge GlintEditorView *)list->view;
    NSMutableArray *children = (__bridge NSMutableArray *)list->children;
    NSRect local = [view pointsForArea:area];
    NSRect inWindow = [view convertRect:local toView:nil];
    NSArray<GlintEditorControl *> *previous = (__bridge NSArray *)list->previous;
    NSString *label = @(name);
    NSUInteger index = children.count;
    GlintEditorControl *control = (index < previous.count && [previous[index].accessibilityLabel isEqualToString:label])
        ? previous[index] : [[GlintEditorControl alloc] init];
    control.accessibilityElement = YES;
    control.editorView = view;
    control.point = (GlintEditorPixel){ area.x + area.w / 2, area.y + area.h / 2 };
    control.accessibilityRole = NSAccessibilityButtonRole;
    control.accessibilityLabel = label;
    control.accessibilityParent = view;
    control.accessibilityFrame = [view.window convertRectToScreen:inWindow];
    control.accessibilityEnabled = enabled;
    [children addObject:control];
}

@implementation GlintEditorView
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (BOOL)isAccessibilityElement { return YES; }
- (NSString *)accessibilityRole { return NSAccessibilityGroupRole; }

- (NSArray *)accessibilityChildren {
    if (!self.context) return @[];
    if (self.editorControls && !self.controlsDirty) return self.editorControls;
    NSMutableArray *children = [NSMutableArray array];
    ControlList list = { (__bridge void *)self, (__bridge void *)self.editorControls, (__bridge void *)children };
    self.callbacks.controls(self.context, add_control, &list);
    self.editorControls = children;
    self.controlsDirty = NO;
    return self.editorControls;
}

- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (self.tracking) [self removeTrackingArea:self.tracking];
    self.tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseMoved | NSTrackingActiveInKeyWindow | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:self.tracking];
}

- (NSRect)pointsForArea:(GlintEditorArea)area {
    CGFloat sx = NSWidth(self.bounds) / self.pixels.width, sy = NSHeight(self.bounds) / self.pixels.height;
    return NSMakeRect(area.x * sx, area.y * sy, area.w * sx, area.h * sy);
}

- (GlintEditorPixel)pointForEvent:(NSEvent *)event {
    NSPoint location = [self convertPoint:event.locationInWindow fromView:nil];
    CGFloat sx = self.pixels.width / NSWidth(self.bounds), sy = self.pixels.height / NSHeight(self.bounds);
    return (GlintEditorPixel){ lround(location.x * sx), lround(location.y * sy) };
}

- (void)send:(GlintEditorInput)event {
    if (!self.context) return;
    bool oldGuide = self.update.guide;
    self.update = self.callbacks.send(self.context, event);
    if (self.update.close) {
        [self.window close];
        return;
    }
    if (event.kind <= MouseRight) [cursor(self.update.cursor) set];
    if (self.update.redraw) {
        self.controlsDirty = YES;
        bool aids = (self.options.crosshair || self.options.magnifier) && (oldGuide || self.update.guide);
        NSRect dirty = [self pointsForArea:self.update.dirty];
        if (aids || NSIsEmptyRect(dirty)) self.needsDisplay = YES;
        else [self setNeedsDisplayInRect:dirty];
    }
    [self.tick invalidate];
    self.tick = nil;
    if (self.update.tickMillis) {
        __weak GlintEditorView *weak = self;
        self.tick = [NSTimer scheduledTimerWithTimeInterval:self.update.tickMillis / 1000.0 repeats:NO block:^(__unused NSTimer *timer) {
            [weak send:(GlintEditorInput){ .kind = Tick }];
        }];
    }
}

- (void)pointer:(uint32_t)kind event:(NSEvent *)event {
    [self send:(GlintEditorInput){ .kind = kind, .point = [self pointForEvent:event], .mods = modifiers(event) }];
}

- (void)mouseMoved:(NSEvent *)event { [self pointer:MouseMove event:event]; }
- (void)mouseDragged:(NSEvent *)event { [self pointer:MouseMove event:event]; }
- (void)mouseDown:(NSEvent *)event { [self pointer:MouseDown event:event]; }
- (void)mouseUp:(NSEvent *)event { [self pointer:MouseUp event:event]; }
- (void)rightMouseDown:(NSEvent *)event { [self pointer:MouseRight event:event]; }
- (void)flagsChanged:(NSEvent *)event { [self pointer:MouseMove event:event]; }

- (void)scrollWheel:(NSEvent *)event {
    self.wheelRemainder += event.scrollingDeltaY * (event.hasPreciseScrollingDeltas ? 4 : 120);
    int32_t delta = (int32_t)self.wheelRemainder;
    self.wheelRemainder -= delta;
    [self send:(GlintEditorInput){ .kind = Scroll, .mods = modifiers(event), .delta = delta }];
}

- (BOOL)performKeyEquivalent:(NSEvent *)event {
    if (self.context && (event.modifierFlags & NSEventModifierFlagCommand)) {
        uint32_t code = key_code(event);
        if (code > 0 && code < 128 && strchr("ABCISUVXYZ", (int)code)) {
            [self send:(GlintEditorInput){ .kind = KeyDown, .value = code, .mods = modifiers(event) }];
            return YES;
        }
    }
    return [super performKeyEquivalent:event];
}

- (void)keyDown:(NSEvent *)event {
    uint32_t code = key_code(event), mods = modifiers(event);
    [self send:(GlintEditorInput){ .kind = KeyDown, .value = code, .mods = mods }];
    if (self.context && self.update.text && !(mods & 3) && !(code < 0x20 && code != 0)) {
        [self interpretKeyEvents:@[event]];
    }
}

- (void)keyUp:(NSEvent *)event {
    [self send:(GlintEditorInput){ .kind = KeyUp, .value = key_code(event), .mods = modifiers(event) }];
}

- (void)insertText:(id)value {
    NSString *string = [value isKindOfClass:NSAttributedString.class] ? [value string] : value;
    for (NSUInteger index = 0; index < string.length && self.context; ++index) {
        [self send:(GlintEditorInput){ .kind = Text, .value = [string characterAtIndex:index] }];
    }
}

- (void)doCommandBySelector:(SEL)selector {
    // Navigation and editing commands already went to the shared editor in keyDown.
}

- (void)drawRect:(NSRect)dirty {
    if (!self.context) return;
    CGFloat sx = NSWidth(self.bounds) / self.pixels.width, sy = NSHeight(self.bounds) / self.pixels.height;
    if (sx <= 0 || sy <= 0) return;
    CGContextRef ctx = NSGraphicsContext.currentContext.CGContext;
    CGContextSaveGState(ctx);
    CGContextScaleCTM(ctx, sx, sy);
    NSRect pixels = NSIntegralRect(CGRectApplyAffineTransform(dirty, CGAffineTransformMakeScale(1 / sx, 1 / sy)));
    GlintEditorArea area = { NSMinX(pixels), NSMinY(pixels), NSWidth(pixels), NSHeight(pixels) };
    bool painted = self.callbacks.paint(self.context, ctx, area);
    CGContextRestoreGState(ctx);
    if (!painted) {
        dispatch_async(dispatch_get_main_queue(), ^{ [self.window close]; });
        return;
    }
    GlintEditorUpdate update = self.update;
    if (update.guide) {
        NSPoint aim = NSMakePoint(update.aim.x * sx, update.aim.y * sy);
        glint_mac_draw_selection_aids(self, self.source, self.options, aim,
            [self pointsForArea:update.clear], update.left, update.top);
    }
}

- (void)windowWillClose:(NSNotification *)event {
    [self.tick invalidate];
    self.tick = nil;
    if (event.object == activePanel) activePanel = nil;
    void *context = self.context;
    self.context = NULL;
    if (context) {
        void (*closed)(void *) = self.callbacks.closed;
        dispatch_async(dispatch_get_main_queue(), ^{ closed(context); });
    }
}
@end

bool glint_mac_open_editor(CGImageRef image, const GlintShotRegion *shot, GlintEditorCallbacks callbacks, void *context) {
    NSPanel *panel = shot ? (__bridge NSPanel *)shot->panel : nil;
    if (!panel || !image || activePanel) return false;
    activePanel = panel;
    GlintEditorView *view = [[GlintEditorView alloc] initWithFrame:panel.contentView.bounds];
    view.callbacks = callbacks;
    view.context = context;
    view.options = shot->options;
    view.pixels = NSMakeSize(CGImageGetWidth(image), CGImageGetHeight(image));
    view.source = [[NSImage alloc] initWithCGImage:image size:view.pixels];
    panel.title = @"glint — screenshot";
    panel.releasedWhenClosed = NO;
    panel.delegate = view;
    panel.acceptsMouseMovedEvents = YES;
    panel.contentView = view;
    [panel makeKeyAndOrderFront:nil];
    [panel makeFirstResponder:view];
    [view send:(GlintEditorInput){ .kind = Tick }];
    return true;
}
