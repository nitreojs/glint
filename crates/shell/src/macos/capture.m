#import "movie.h"
#import <AVFoundation/AVFoundation.h>
#import <ImageIO/ImageIO.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

static NSString *const cancelled = @"";
static NSString *screen_access_problem(void) {
    if (CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess()) return nil;
    NSURL *settings = [NSURL URLWithString:@"x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_ScreenCapture"];
    if ([NSWorkspace.sharedWorkspace openURL:settings]) return cancelled;
    return @"allow glint under system settings → privacy & security → screen & system audio recording, then reopen glint.";
}

static NSScreen *screen_under_mouse(void) {
    NSPoint mouse = NSEvent.mouseLocation;
    for (NSScreen *screen in NSScreen.screens) {
        if (NSPointInRect(mouse, screen.frame)) return screen;
    }
    return NSScreen.screens.firstObject;
}

static SCStreamConfiguration *full_display(SCContentFilter *filter, bool cursor) {
    SCStreamConfiguration *configuration = [[SCStreamConfiguration alloc] init];
    configuration.showsCursor = cursor;
    configuration.width = lround(filter.contentRect.size.width * filter.pointPixelScale);
    configuration.height = lround(filter.contentRect.size.height * filter.pointPixelScale);
    return configuration;
}

@interface GlintPanel : NSPanel
@end
@implementation GlintPanel
- (BOOL)canBecomeKeyWindow { return YES; }
@end

static GlintEditorArea pixel_rect(NSRect rect, NSRect frame, NSSize pixels) {
    double sx = pixels.width / frame.size.width, sy = pixels.height / frame.size.height;
    return (GlintEditorArea){
        lround((NSMinX(rect) - NSMinX(frame)) * sx), lround((NSMaxY(frame) - NSMaxY(rect)) * sy),
        lround(NSWidth(rect) * sx), lround(NSHeight(rect) * sy),
    };
}

static void target_rects(NSRect frame, NSSize pixels, GlintReadTarget read, void *context) {
    for (NSScreen *screen in NSScreen.screens) {
        if (NSIsEmptyRect(NSIntersectionRect(screen.frame, frame))) continue;
        GlintEditorArea area = pixel_rect(screen.frame, frame, pixels);
        read(context, true, area);
    }
    CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    NSArray *info = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    for (NSDictionary *window in info) {
        if ([window[(id)kCGWindowOwnerPID] intValue] == NSProcessInfo.processInfo.processIdentifier
            || [window[(id)kCGWindowLayer] intValue] != 0
            || [window[(id)kCGWindowAlpha] doubleValue] < 0.1) continue;
        CGRect bounds;
        CFDictionaryRef extent = (__bridge CFDictionaryRef)window[(id)kCGWindowBounds];
        if (!extent || !CGRectMakeWithDictionaryRepresentation(extent, &bounds)) continue;
        NSRect rect = NSMakeRect(bounds.origin.x, top - CGRectGetMaxY(bounds), bounds.size.width, bounds.size.height);
        if (NSIsEmptyRect(NSIntersectionRect(rect, frame))) continue;
        GlintEditorArea area = pixel_rect(rect, frame, pixels);
        read(context, false, area);
    }
}

typedef struct {
    void *screens;
    void *windows;
} GlintSnapRects;

static void append_snap_rect(void *context, bool screen, GlintEditorArea area) {
    GlintSnapRects *rects = context;
    NSMutableData *data = (__bridge NSMutableData *)(screen ? rects->screens : rects->windows);
    [data appendBytes:&area length:sizeof(area)];
}

void *glint_mac_snap_targets(NSRect frame, NSSize pixels) {
    NSMutableData *screens = [NSMutableData data], *windows = [NSMutableData data];
    GlintSnapRects rects = { (__bridge void *)screens, (__bridge void *)windows };
    target_rects(frame, pixels, append_snap_rect, &rects);
    return glint_editor_snap_new(windows.bytes, windows.length / sizeof(GlintEditorArea),
        screens.bytes, screens.length / sizeof(GlintEditorArea));
}

bool glint_mac_editor_geometry(const GlintShotRegion *shot, uint32_t width, uint32_t height,
    GlintEditorGeometry *out, GlintReadTarget read, void *context) {
    NSPanel *panel = shot ? (__bridge NSPanel *)shot->panel : nil;
    if (!panel) return false;
    NSRect frame = panel.frame;
    if (NSIsEmptyRect(frame)) return false;
    NSSize pixels = NSMakeSize(width, height);
    NSPoint mouse = NSEvent.mouseLocation;
    NSRect selected = shot->region;
    double sx = width / NSWidth(frame), sy = height / NSHeight(frame);
    int32_t x = lround(NSMinX(selected) * sx), y = lround(NSMinY(selected) * sy);
    out->region = (GlintEditorArea){ x, y, lround(NSMaxX(selected) * sx) - x, lround(NSMaxY(selected) * sy) - y };
    out->desktop = (GlintPinLocation){ frame.origin.x, frame.origin.y, frame.size.width, frame.size.height };
    out->pointer = (GlintEditorPixel){ lround((mouse.x - NSMinX(frame)) * sx), lround((NSMaxY(frame) - mouse.y) * sy) };
    out->options = shot->options;
    target_rects(frame, pixels, read, context);
    return true;
}

NSPoint glint_mac_aid_corner(NSRect selection, NSPoint cursor, bool left, bool top) {
    if (NSIsEmptyRect(selection)) return cursor;
    return NSMakePoint(left ? NSMinX(selection) : NSMaxX(selection), top ? NSMinY(selection) : NSMaxY(selection));
}

void glint_mac_draw_selection_aids(NSView *view, NSImage *source, GlintShotOptions options,
    NSPoint at, NSRect clear, bool left, bool top) {
    if (!options.crosshair && !options.magnifier) return;
    if (options.crosshair) {
        [NSGraphicsContext saveGraphicsState];
        NSBezierPath *path = [NSBezierPath bezierPathWithRect:view.bounds];
        path.windingRule = NSWindingRuleEvenOdd;
        if (!NSIsEmptyRect(clear)) [path appendBezierPathWithRect:NSInsetRect(clear, -1, -1)];
        [path addClip];
        CGFloat xs = floor(at.x) + 0.5, ys = floor(at.y) + 0.5;
        NSBezierPath *lines = [NSBezierPath bezierPath];
        [lines moveToPoint:NSMakePoint(0, ys)];
        [lines lineToPoint:NSMakePoint(NSWidth(view.bounds), ys)];
        [lines moveToPoint:NSMakePoint(xs, 0)];
        [lines lineToPoint:NSMakePoint(xs, NSHeight(view.bounds))];
        lines.lineWidth = 1;
        [[NSColor colorWithWhite:0 alpha:0.6] setStroke];
        [lines stroke];
        CGFloat dashes[] = {4, 4};
        [lines setLineDash:dashes count:2 phase:0];
        [[NSColor colorWithWhite:1 alpha:0.75] setStroke];
        [lines stroke];
        [NSGraphicsContext restoreGraphicsState];
    }
    if (!options.magnifier) return;
    CGImageRef image = [source CGImageForProposedRect:NULL context:nil hints:nil];
    if (!image) return;
    NSSize pixels = NSMakeSize(CGImageGetWidth(image), CGImageGetHeight(image));
    if (pixels.width < 1 || pixels.height < 1) return;
    NSRect frame = view.window.frame;
    NSRect monitor = view.bounds;
    for (NSScreen *screen in NSScreen.screens) {
        GlintEditorArea candidate = pixel_rect(NSIntersectionRect(screen.frame, frame), frame, view.bounds.size);
        NSRect bounds = NSMakeRect(candidate.x, candidate.y, candidate.w, candidate.h);
        if (NSPointInRect(at, NSInsetRect(bounds, -0.5, -0.5))) {
            monitor = bounds;
            break;
        }
    }
    GlintEditorArea bounds = { NSMinX(monitor), NSMinY(monitor), NSWidth(monitor), NSHeight(monitor) };
    GlintEditorPixel cursor = { lround(at.x), lround(at.y) };
    int32_t cells = 0;
    GlintEditorArea block = glint_loupe_layout(cursor, bounds, left, top, &cells);
    const CGFloat cell = 10;
    NSRect zoom = NSMakeRect(block.x + 2, block.y + 2, cells * cell, cells * cell);
    NSInteger x = fmax(0, fmin(pixels.width - 1, floor(at.x * pixels.width / NSWidth(view.bounds))));
    NSInteger y = fmax(0, fmin(pixels.height - 1, floor(at.y * pixels.height / NSHeight(view.bounds))));
    NSRect sourceRect = NSMakeRect(x - cells / 2, y - cells / 2, cells, cells);
    NSRect crop = NSIntersectionRect(sourceRect, NSMakeRect(0, 0, pixels.width, pixels.height));
    CGImageRef tile = CGImageCreateWithImageInRect(image, crop);
    if (!tile) return;

    [NSColor.blackColor setFill];
    NSRectFill(NSInsetRect(zoom, -2, -2));
    [NSColor.whiteColor setStroke];
    [[NSBezierPath bezierPathWithRect:NSInsetRect(zoom, -0.5, -0.5)] stroke];
    NSImage *sample = [[NSImage alloc] initWithCGImage:tile size:crop.size];
    NSRect enlarged = NSMakeRect(zoom.origin.x + (crop.origin.x - sourceRect.origin.x) * cell,
        zoom.origin.y + (crop.origin.y - sourceRect.origin.y) * cell, crop.size.width * cell, crop.size.height * cell);
    [sample drawInRect:enlarged fromRect:NSZeroRect operation:NSCompositingOperationSourceOver fraction:1
        respectFlipped:YES hints:@{NSImageHintInterpolation: @(NSImageInterpolationNone)}];
    CGImageRef pixel = CGImageCreateWithImageInRect(tile, NSMakeRect(x - crop.origin.x, y - crop.origin.y, 1, 1));
    CFRelease(tile);
    if (!pixel) return;
    NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc] initWithCGImage:pixel];
    CFRelease(pixel);
    NSColor *color = [[bitmap colorAtX:0 y:0] colorUsingColorSpace:NSColorSpace.sRGBColorSpace] ?: NSColor.blackColor;
    [[NSColor colorWithWhite:0 alpha:0.32] setStroke];
    NSBezierPath *grid = [NSBezierPath bezierPath];
    for (int32_t i = 1; i < cells; ++i) {
        CGFloat offset = cell * i;
        [grid moveToPoint:NSMakePoint(NSMinX(zoom) + offset, NSMinY(zoom))];
        [grid lineToPoint:NSMakePoint(NSMinX(zoom) + offset, NSMaxY(zoom))];
        [grid moveToPoint:NSMakePoint(NSMinX(zoom), NSMinY(zoom) + offset)];
        [grid lineToPoint:NSMakePoint(NSMaxX(zoom), NSMinY(zoom) + offset)];
    }
    [grid stroke];
    NSRect center = NSMakeRect(NSMinX(zoom) + (cells / 2) * cell, NSMinY(zoom) + (cells / 2) * cell, cell, cell);
    [NSColor.blackColor setStroke];
    [[NSBezierPath bezierPathWithRect:center] stroke];
    [NSColor.whiteColor setStroke];
    [[NSBezierPath bezierPathWithRect:NSInsetRect(center, 1, 1)] stroke];

    NSRect pill = NSMakeRect(block.x, block.y + block.w + 4, block.w, 26);
    [[NSColor colorWithWhite:0.08 alpha:0.93] setFill];
    [[NSBezierPath bezierPathWithRoundedRect:pill xRadius:13 yRadius:13] fill];
    NSString *position = [NSString stringWithFormat:@"%ld, %ld", (long)x, (long)y];
    NSString *hex = [NSString stringWithFormat:@"#%02lX%02lX%02lX",
        lround(color.redComponent * 255), lround(color.greenComponent * 255), lround(color.blueComponent * 255)];
    NSDictionary *attrs = @{NSFontAttributeName: [NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName: NSColor.whiteColor};
    NSSize positionSize = [position sizeWithAttributes:attrs];
    CGFloat width = positionSize.width + 26 + [hex sizeWithAttributes:attrs].width;
    CGFloat pen = NSMidX(pill) - width / 2;
    CGFloat topLine = NSMidY(pill) - positionSize.height / 2;
    [position drawAtPoint:NSMakePoint(pen, topLine) withAttributes:attrs];
    pen += positionSize.width + 8;
    [color setFill];
    [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(pen, NSMidY(pill) - 5, 10, 10) xRadius:2 yRadius:2] fill];
    [hex drawAtPoint:NSMakePoint(pen + 18, topLine) withAttributes:attrs];
}

typedef void (^PickRegion)(NSPanel *panel, CGRect region);
typedef void (^FinishDrag)(CGRect region);

@interface GlintRegion : NSView
@property NSImage *background;
@property NSPoint anchor;
@property NSPoint guide;
@property BOOL hasGuide;
@property GlintShotOptions options;
@property void *snapTargets;
@property NSRect selection;
@property BOOL dragging;
@property (copy) FinishDrag finish;
@end

@implementation GlintRegion
- (void)dealloc { if (self.snapTargets) glint_editor_snap_free(self.snapTargets); }
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)resetCursorRects { [self addCursorRect:self.bounds cursor:NSCursor.crosshairCursor]; }

- (void)drawRect:(NSRect)dirty {
    [self.background drawInRect:self.bounds fromRect:NSZeroRect operation:NSCompositingOperationCopy fraction:1 respectFlipped:YES hints:nil];
    NSBezierPath *shade = [NSBezierPath bezierPathWithRect:self.bounds];
    shade.windingRule = NSWindingRuleEvenOdd;
    if (self.dragging) [shade appendBezierPathWithRect:self.selection];
    [[NSColor colorWithWhite:0 alpha:0.46] setFill];
    [shade fill];
    if (self.dragging) {
        [NSColor.whiteColor setStroke];
        NSFrameRectWithWidth(self.selection, 1);
    }
    if (self.hasGuide) {
        BOOL left = self.dragging && self.guide.x < self.anchor.x;
        BOOL top = self.dragging && self.guide.y < self.anchor.y;
        NSRect selected = self.dragging ? self.selection : NSZeroRect;
        NSPoint corner = glint_mac_aid_corner(selected, self.guide, left, top);
        glint_mac_draw_selection_aids(self, self.background, self.options, corner, selected, left, top);
    }
}

- (NSPoint)location:(NSEvent *)event {
    NSPoint p = [self convertPoint:event.locationInWindow fromView:nil];
    GlintEditorPixel point = { lround(p.x), lround(p.y) };
    point = glint_editor_snap_point(point, self.snapTargets, 1, !(event.modifierFlags & NSEventModifierFlagOption));
    return NSMakePoint(fmax(0, fmin(self.bounds.size.width, point.x)), fmax(0, fmin(self.bounds.size.height, point.y)));
}

- (void)mouseDown:(NSEvent *)event {
    self.anchor = [self location:event];
    self.dragging = YES;
    [self mouseDragged:event];
}

- (void)mouseMoved:(NSEvent *)event {
    self.hasGuide = YES;
    self.guide = [self location:event];
    self.needsDisplay = YES;
}

- (void)mouseDragged:(NSEvent *)event {
    if (!self.dragging) return;
    [self mouseMoved:event];
    NSPoint p = self.guide;
    self.selection = NSMakeRect(fmin(self.anchor.x, p.x), fmin(self.anchor.y, p.y), fabs(p.x - self.anchor.x), fabs(p.y - self.anchor.y));
    self.needsDisplay = YES;
}

- (void)mouseUp:(NSEvent *)event {
    if (!self.dragging) return;
    [self mouseDragged:event];
    CGRect region = CGRectIntegral(self.selection);
    if (region.size.width >= 2 && region.size.height >= 2) {
        self.finish(region);
    } else {
        self.dragging = NO;
        self.needsDisplay = YES;
    }
}

- (void)rightMouseDown:(NSEvent *)event { self.finish(CGRectNull); }
- (void)cancelOperation:(id)sender { self.finish(CGRectNull); }
@end

static GlintPanel *overlay;

static void select_region(NSRect frame, CGImageRef image, BOOL keepPanel, GlintShotOptions options, PickRegion picked) {
    GlintRegion *view = [[GlintRegion alloc] initWithFrame:NSMakeRect(0, 0, frame.size.width, frame.size.height)];
    view.background = [[NSImage alloc] initWithCGImage:image size:frame.size];
    view.options = options;
    if (!options.drawFirst) view.snapTargets = glint_mac_snap_targets(frame, frame.size);
    overlay = [[GlintPanel alloc] initWithContentRect:frame styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    overlay.contentView = view;
    overlay.acceptsMouseMovedEvents = options.crosshair || options.magnifier;
    overlay.level = NSScreenSaverWindowLevel;
    overlay.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    view.finish = ^(CGRect region) {
        GlintPanel *panel = overlay;
        if (!panel) return;
        overlay = nil;
        if (!keepPanel || CGRectIsNull(region)) [panel orderOut:nil];
        dispatch_async(dispatch_get_main_queue(), ^{ picked(panel, region); });
    };
    [overlay makeFirstResponder:view];
    [overlay makeKeyAndOrderFront:nil];
    if (options.drawFirst) view.finish(view.bounds);
}

void glint_mac_cancel_shot(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        GlintRegion *view = (GlintRegion *)overlay.contentView;
        if (view.finish) view.finish(CGRectNull);
    });
}

typedef void (^DisplayCapture)(NSScreen *, SCContentFilter *, CGImageRef, NSString *);

static void display_snapshot(bool cursor, DisplayCapture done) {
    NSScreen *screen = screen_under_mouse();
    NSNumber *number = screen.deviceDescription[@"NSScreenNumber"];
    if (!number) return done(nil, nil, NULL, @"no display found");
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
        SCDisplay *display = nil;
        for (SCDisplay *candidate in content.displays) {
            if (candidate.displayID == number.unsignedIntValue) {
                display = candidate;
                break;
            }
        }
        if (!display) {
            dispatch_async(dispatch_get_main_queue(), ^{ done(nil, nil, NULL, error.localizedDescription ?: @"the display was disconnected"); });
            return;
        }
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
        [SCScreenshotManager captureImageWithFilter:filter configuration:full_display(filter, cursor) completionHandler:^(CGImageRef image, NSError *failure) {
            if (image) CGImageRetain(image);
            dispatch_async(dispatch_get_main_queue(), ^{
                done(screen, filter, image, failure.localizedDescription);
                if (image) CGImageRelease(image);
            });
        }];
    }];
}

typedef void (^DesktopCapture)(NSRect, CGImageRef, NSString *);

static void desktop_snapshot(BOOL cursor, DesktopCapture done) {
    NSNumber *pointerDisplay = cursor ? screen_under_mouse().deviceDescription[@"NSScreenNumber"] : nil;
    NSMutableDictionary<NSNumber *, NSValue *> *frames = [NSMutableDictionary dictionary];
    NSRect panel = NSZeroRect;
    for (NSScreen *screen in NSScreen.screens) {
        NSNumber *number = screen.deviceDescription[@"NSScreenNumber"];
        if (!number) continue;
        frames[number] = [NSValue valueWithRect:screen.frame];
        panel = NSUnionRect(panel, screen.frame);
    }
    if (NSIsEmptyRect(panel)) return done(NSZeroRect, NULL, @"no display found");

    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
        if (!content) {
            dispatch_async(dispatch_get_main_queue(), ^{ done(panel, NULL, error.localizedDescription ?: @"no display found"); });
            return;
        }
        NSMutableDictionary<NSNumber *, SCDisplay *> *displays = [NSMutableDictionary dictionary];
        for (SCDisplay *display in content.displays) displays[@(display.displayID)] = display;
        NSMutableDictionary<NSNumber *, SCContentFilter *> *filters = [NSMutableDictionary dictionary];
        CGFloat scale = 1;
        for (NSNumber *number in frames) {
            SCDisplay *display = displays[number];
            if (!display) {
                dispatch_async(dispatch_get_main_queue(), ^{ done(panel, NULL, @"a display was disconnected"); });
                return;
            }
            SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
            filters[number] = filter;
            scale = fmax(scale, filter.pointPixelScale);
        }
        // Keep a 256 MiB budget for the result on large, mixed-DPI desktops.
        scale = fmin(scale, sqrt((64.0 * 1024 * 1024) / (panel.size.width * panel.size.height)));
        const size_t width = ceil(panel.size.width * scale), height = ceil(panel.size.height * scale);
        CGColorSpaceRef colors = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef composition = CGBitmapContextCreate(NULL, width, height, 8, 0, colors,
            kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
        CGColorSpaceRelease(colors);
        if (!composition) {
            dispatch_async(dispatch_get_main_queue(), ^{ done(panel, NULL, @"couldn't allocate the desktop screenshot"); });
            return;
        }

        CGContextSetRGBFillColor(composition, 0, 0, 0, 1);
        CGContextFillRect(composition, CGRectMake(0, 0, width, height));
        dispatch_group_t pending = dispatch_group_create();
        dispatch_queue_t compose = dispatch_queue_create("glint.desktop.screenshot", DISPATCH_QUEUE_SERIAL);
        __block NSString *failure;
        const CGFloat ratio = scale;
        for (NSNumber *number in filters) {
            SCContentFilter *filter = filters[number];
            NSRect frame = frames[number].rectValue;
            CGFloat x = round((NSMinX(frame) - NSMinX(panel)) * ratio);
            CGFloat y = round((NSMinY(frame) - NSMinY(panel)) * ratio);
            CGFloat right = round((NSMaxX(frame) - NSMinX(panel)) * ratio);
            CGFloat top = round((NSMaxY(frame) - NSMinY(panel)) * ratio);
            CGRect target = CGRectMake(x, y, right - x, top - y);
            SCStreamConfiguration *configuration = full_display(filter, pointerDisplay != nil && [number isEqualToNumber:pointerDisplay]);
            dispatch_group_enter(pending);
            [SCScreenshotManager captureImageWithFilter:filter configuration:configuration completionHandler:^(CGImageRef image, NSError *error) {
                if (image) CGImageRetain(image);
                dispatch_async(compose, ^{
                    if (image) {
                        CGContextDrawImage(composition, target, image);
                        CGImageRelease(image);
                    } else if (!failure) {
                        failure = error.localizedDescription ?: @"no screenshot returned";
                    }
                    dispatch_group_leave(pending);
                });
            }];
        }
        dispatch_group_notify(pending, compose, ^{
            CGImageRef image = failure ? NULL : CGBitmapContextCreateImage(composition);
            CGContextRelease(composition);
            dispatch_async(dispatch_get_main_queue(), ^{
                done(panel, image, image ? nil : (failure ?: @"couldn't compose the desktop screenshot"));
                if (image) CGImageRelease(image);
            });
        });
    }];
}

static void screenshot_region(NSRect frame, CGImageRef image, GlintShotOptions options, GlintShotHandler handler, void *context) {
    CGImageRetain(image);
    select_region(frame, image, YES, options, ^(NSPanel *panel, CGRect region) {
        if (CGRectIsNull(region)) {
            handler(context, NULL, NULL, NULL);
        } else {
            NSView *picker = panel.contentView;
            GlintShotRegion selection = { (__bridge void *)panel, region, options };
            handler(context, (void *)image, &selection, NULL);
            if (panel.contentView == picker) [panel orderOut:nil];
        }
        CGImageRelease(image);
    });
}

void glint_mac_shot(GlintAction action, GlintShotOptions options, GlintShotHandler handler, void *context) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSString *problem = screen_access_problem();
        if (problem) return handler(context, NULL, NULL, problem.length ? problem.UTF8String : NULL);
        if (action == GlintAllScreens || (action == GlintScreenshot && NSScreen.screens.count > 1)) {
            glint_mac_close_preview();
            return desktop_snapshot(options.cursor, ^(NSRect frame, CGImageRef image, NSString *error) {
                if (!image) return handler(context, NULL, NULL, error.UTF8String);
                if (action == GlintAllScreens) return handler(context, (void *)image, NULL, NULL);
                screenshot_region(frame, image, options, handler, context);
            });
        }
        display_snapshot(options.cursor, ^(NSScreen *screen, __unused SCContentFilter *filter, CGImageRef image, NSString *error) {
            if (!image) return handler(context, NULL, NULL, (error ?: @"no screenshot returned").UTF8String);
            if (action == GlintMonitor) return handler(context, (void *)image, NULL, NULL);
            screenshot_region(screen.frame, image, options, handler, context);
        });
    });
}

@interface GlintCountdownView : NSVisualEffectView
@property (copy) void (^cancel)(void);
@end

@implementation GlintCountdownView
- (BOOL)acceptsFirstResponder { return YES; }
- (void)cancelOperation:(id)sender { if (self.cancel) self.cancel(); }
@end

@interface GlintRecordingSession : NSObject <SCStreamDelegate, SCContentSharingPickerObserver>
@property SCStream *stream;
@property GlintMovie *movie;
@property uint32_t duration;
@property NSURL *url;
@property GlintRecordingOptions options;
@property GlintRecordingHandler handler;
@property void *context;
@property BOOL pickingWindow;
@property BOOL usesPicker;
@property BOOL stopping;
@property BOOL discarding;
@property NSTimer *countdown;
@property NSPanel *countdownPanel;
@property NSTextField *countdownLabel;
@property uint32_t secondsToGo;
- (void)begin:(SCContentFilter *)filter region:(CGRect)region;
- (void)complete:(NSString *)error;
@end

static GlintRecordingSession *activeRecording;

@implementation GlintRecordingSession
- (void)closePicker {
    SCContentSharingPicker *picker = SCContentSharingPicker.sharedPicker;
    [picker removeObserver:self];
    picker.active = NO;
}

- (void)start:(SCContentFilter *)filter region:(CGRect)region {
    if (activeRecording != self) return;
    SCStreamConfiguration *configuration = [[SCStreamConfiguration alloc] init];
    CGSize points = CGRectIsNull(region) ? filter.contentRect.size : region.size;
    if (points.width < 2 || points.height < 2) return [self complete:@"the recording area is too small"];
    CGFloat scale = fmin(filter.pointPixelScale, 4096.0 / fmax(points.width, points.height));
    configuration.width = MAX(2, (size_t)floor(points.width * scale) & ~(size_t)1);
    configuration.height = MAX(2, (size_t)floor(points.height * scale) & ~(size_t)1);
    if (!CGRectIsNull(region)) configuration.sourceRect = region;
    if (self.options.fps) configuration.minimumFrameInterval = CMTimeMake(1, MIN(240, self.options.fps));
    configuration.showsCursor = self.options.cursor;
    configuration.capturesAudio = self.options.audio;
    configuration.excludesCurrentProcessAudio = YES;
    configuration.captureMicrophone = self.options.mic;
    configuration.ignoreShadowsSingleWindow = YES;

    NSError *error = nil;
    self.movie = [[GlintMovie alloc] initWithURL:self.url configuration:configuration options:self.options error:&error];
    self.stream = [[SCStream alloc] initWithFilter:filter configuration:configuration delegate:self];
    if (!self.movie || ![self.movie attach:self.stream error:&error]) {
        return [self complete:error.localizedDescription ?: @"couldn't configure recording"];
    }
    [self.stream startCaptureWithCompletionHandler:^(NSError *failure) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (activeRecording != self || self.stopping) return;
            if (failure) [self complete:failure.localizedDescription];
            else self.handler(self.context, 1, 0, NULL);
        });
    }];
}

- (void)closeCountdown {
    [self.countdown invalidate];
    self.countdown = nil;
    [self.countdownPanel close];
    self.countdownPanel = nil;
    self.countdownLabel = nil;
}

- (void)showCountdown {
    NSScreen *screen = screen_under_mouse();
    NSRect available = screen.visibleFrame;
    NSPoint mouse = NSEvent.mouseLocation;
    CGFloat width = 168, height = 68;
    CGFloat x = fmax(NSMinX(available), fmin(mouse.x - width / 2, NSMaxX(available) - width));
    CGFloat y = fmax(NSMinY(available), fmin(mouse.y - height - 14, NSMaxY(available) - height));
    GlintPanel *panel = [[GlintPanel alloc] initWithContentRect:NSMakeRect(x, y, width, height)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.releasedWhenClosed = NO;
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.level = NSScreenSaverWindowLevel;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    GlintCountdownView *view = [[GlintCountdownView alloc] initWithFrame:NSMakeRect(0, 0, width, height)];
    view.material = NSVisualEffectMaterialHUDWindow;
    view.state = NSVisualEffectStateActive;
    view.blendingMode = NSVisualEffectBlendingModeBehindWindow;
    view.wantsLayer = YES;
    view.layer.cornerRadius = 10;
    view.layer.masksToBounds = YES;
    __weak GlintRecordingSession *weak = self;
    view.cancel = ^{ [weak complete:cancelled]; };
    self.countdownLabel = [NSTextField labelWithString:@""];
    self.countdownLabel.font = [NSFont monospacedDigitSystemFontOfSize:15 weight:NSFontWeightSemibold];
    self.countdownLabel.alignment = NSTextAlignmentCenter;
    self.countdownLabel.frame = NSMakeRect(4, 36, width - 8, 24);
    [view addSubview:self.countdownLabel];
    NSButton *cancelButton = [NSButton buttonWithTitle:@"cancel" target:view action:@selector(cancelOperation:)];
    cancelButton.frame = NSMakeRect(43, 6, 82, 28);
    [view addSubview:cancelButton];
    panel.contentView = view;
    self.countdownPanel = panel;
    [panel makeKeyAndOrderFront:nil];
    [panel makeFirstResponder:view];
}

- (void)reportCountdown {
    self.countdownLabel.stringValue = [NSString stringWithFormat:@"starting in %u", self.secondsToGo];
    self.handler(self.context, 4, self.secondsToGo, NULL);
}

- (void)scheduleStart:(SCContentFilter *)filter region:(CGRect)region {
    if (activeRecording != self) return;
    if (!self.options.countdown) {
        [self start:filter region:region];
        return;
    }
    self.secondsToGo = self.options.countdown;
    [self showCountdown];
    [self reportCountdown];
    __weak GlintRecordingSession *weak = self;
    self.countdown = [NSTimer scheduledTimerWithTimeInterval:1 repeats:YES block:^(__unused NSTimer *timer) {
        GlintRecordingSession *recording = weak;
        if (!recording || activeRecording != recording) return;
        if (--recording.secondsToGo) {
            [recording reportCountdown];
        } else {
            [recording closeCountdown];
            dispatch_async(dispatch_get_main_queue(), ^{ [recording start:filter region:region]; });
        }
    }];
}

- (void)begin:(SCContentFilter *)filter region:(CGRect)region {
    if (self.options.mic && [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] != AVAuthorizationStatusAuthorized) {
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (granted) [self scheduleStart:filter region:region];
                else [self complete:@"allow microphone access in system settings or turn it off in glint settings."];
            });
        }];
    } else {
        [self scheduleStart:filter region:region];
    }
}

- (void)complete:(NSString *)error {
    if (activeRecording != self) return;
    activeRecording = nil;
    [self closeCountdown];
    if (self.discarding) error = cancelled;
    if (self.usesPicker) [self closePicker];
    if (!self.stopping && self.stream) [self.stream stopCaptureWithCompletionHandler:nil];
    if (error) [self.movie discard];
    self.handler(self.context, error ? (error.length ? 3 : 0) : 2, self.duration, error.UTF8String);
}

- (void)finishAfterStop:(NSError *)streamError {
    if (activeRecording != self) return;
    self.stopping = YES;
    if (self.discarding) return [self complete:cancelled];
    [self.movie finish:^(NSString *error, uint32_t duration) {
        self.duration = duration;
        if (!error && streamError) NSLog(@"glint: recording stopped early: %@", streamError.localizedDescription);
        [self complete:error];
    }];
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    dispatch_async(dispatch_get_main_queue(), ^{ [self finishAfterStop:error]; });
}

- (void)contentSharingPicker:(SCContentSharingPicker *)picker didCancelForStream:(SCStream *)stream {
    dispatch_async(dispatch_get_main_queue(), ^{ [self complete:cancelled]; });
}

- (void)contentSharingPicker:(SCContentSharingPicker *)picker didUpdateWithFilter:(SCContentFilter *)filter forStream:(SCStream *)stream {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!self.pickingWindow) return;
        self.pickingWindow = NO;
        [self begin:filter region:CGRectNull];
    });
}

- (void)contentSharingPickerStartDidFailWithError:(NSError *)error {
    dispatch_async(dispatch_get_main_queue(), ^{ [self complete:error.localizedDescription]; });
}
@end

void glint_mac_record(bool window, const char *path, GlintRecordingOptions options, GlintRecordingHandler handler, void *context) {
    GlintRecordingSession *recording = [[GlintRecordingSession alloc] init];
    recording.url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    recording.options = options;
    recording.usesPicker = window;
    recording.handler = handler;
    recording.context = context;
    activeRecording = recording;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (window) {
            SCContentSharingPicker *picker = SCContentSharingPicker.sharedPicker;
            SCContentSharingPickerConfiguration *configuration = [[SCContentSharingPickerConfiguration alloc] init];
            configuration.allowedPickerModes = SCContentSharingPickerModeSingleWindow;
            configuration.allowsChangingSelectedContent = NO;
            picker.defaultConfiguration = configuration;
            recording.pickingWindow = YES;
            [picker addObserver:recording];
            picker.active = YES;
            [picker presentPickerUsingContentStyle:SCShareableContentStyleWindow];
        } else {
            NSString *problem = screen_access_problem();
            if (problem) return [recording complete:problem];
            display_snapshot(false, ^(NSScreen *screen, SCContentFilter *filter, CGImageRef image, NSString *error) {
                if (activeRecording != recording) return;
                if (!image) return [recording complete:error ?: @"no display found"];
                select_region(screen.frame, image, NO, (GlintShotOptions){0}, ^(__unused NSPanel *panel, CGRect region) {
                    if (CGRectIsNull(region)) [recording complete:cancelled];
                    else [recording begin:filter region:region];
                });
            });
        }
    });
}

void glint_mac_cancel_recording_start(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        GlintRecordingSession *recording = activeRecording;
        if (!recording) return;
        recording.discarding = YES;
        if (recording.stream) {
            glint_mac_stop_recording();
        } else {
            GlintRegion *view = (GlintRegion *)overlay.contentView;
            if (view.finish) view.finish(CGRectNull);
            [recording complete:cancelled];
        }
    });
}

void glint_mac_pause_recording(bool pause) {
    GlintRecordingSession *recording = activeRecording;
    if (recording && !recording.stopping) [recording.movie pause:pause];
}

void glint_mac_stop_recording(void) {
    GlintRecordingSession *recording = activeRecording;
    if (!recording || recording.stopping) return;
    recording.stopping = YES;
    [recording.stream stopCaptureWithCompletionHandler:^(NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{ [recording finishAfterStop:error]; });
    }];
}

bool glint_mac_encode_image(void *image, bool jpg, uint32_t quality, GlintImageDataHandler handler, void *context) {
    NSMutableData *data = [NSMutableData data];
    CFStringRef type = (__bridge CFStringRef)(jpg ? UTTypeJPEG.identifier : UTTypePNG.identifier);
    CGImageDestinationRef file = CGImageDestinationCreateWithData((__bridge CFMutableDataRef)data, type, 1, NULL);
    if (!file) return false;
    NSDictionary *options = jpg ? @{(__bridge NSString *)kCGImageDestinationLossyCompressionQuality: @(quality / 100.0)} : nil;
    CGImageDestinationAddImage(file, image, (__bridge CFDictionaryRef)options);
    bool result = CGImageDestinationFinalize(file);
    CFRelease(file);
    if (!result || data.length == 0) return false;
    handler(context, data.bytes, data.length);
    return true;
}

bool glint_mac_copy_image(void *image) {
    NSImage *copy = [[NSImage alloc] initWithCGImage:image size:NSZeroSize];
    NSPasteboard *clipboard = NSPasteboard.generalPasteboard;
    [clipboard clearContents];
    return [clipboard writeObjects:@[copy]];
}

void *glint_mac_video_reader(const char *path, uint32_t width, uint32_t height) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url options:nil];
        AVAssetImageGenerator *generator = [AVAssetImageGenerator assetImageGeneratorWithAsset:asset];
        generator.appliesPreferredTrackTransform = YES;
        if (width && height) generator.maximumSize = CGSizeMake(width, height);
        return (__bridge_retained void *)generator;
    }
}

bool glint_mac_video_frame(void *reader, uint64_t timeMillis, bool exact, GlintVideoFrameHandler handler, void *context) {
    @autoreleasepool {
        AVAssetImageGenerator *generator = (__bridge AVAssetImageGenerator *)reader;
        CMTime tolerance = exact ? CMTimeMake(60, 1000) : kCMTimePositiveInfinity;
        generator.requestedTimeToleranceBefore = tolerance;
        generator.requestedTimeToleranceAfter = tolerance;
        dispatch_semaphore_t ready = dispatch_semaphore_create(0);
        __block NSBitmapImageRep *result = nil;
        [generator generateCGImageAsynchronouslyForTime:CMTimeMake(timeMillis, 1000)
            completionHandler:^(CGImageRef image, __unused CMTime time, __unused NSError *error) {
                if (image) result = [[NSBitmapImageRep alloc] initWithCGImage:image];
                dispatch_semaphore_signal(ready);
            }];
        if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC)) != 0) {
            [generator cancelAllCGImageGeneration];
            return false;
        }
        CGImageRef frame = result.CGImage;
        if (!frame) return false;
        size_t width = CGImageGetWidth(frame), height = CGImageGetHeight(frame);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef bitmap = space ? CGBitmapContextCreate(NULL, width, height, 8, 0, space, (CGBitmapInfo)kCGImageAlphaNoneSkipLast) : NULL;
        if (space) CGColorSpaceRelease(space);
        if (bitmap) {
            CGContextDrawImage(bitmap, CGRectMake(0, 0, width, height), frame);
            handler(context, (uint32_t)width, (uint32_t)height, CGBitmapContextGetData(bitmap), CGBitmapContextGetBytesPerRow(bitmap));
            CGContextRelease(bitmap);
        }
        return bitmap != NULL;
    }
}

void glint_mac_release_video_reader(void *reader) {
    CFRelease(reader);
}
