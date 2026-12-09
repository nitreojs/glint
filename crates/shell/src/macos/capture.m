#import "native.h"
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

typedef void (^PickRegion)(CGRect region);

@interface GlintRegion : NSView
@property NSImage *background;
@property NSPoint anchor;
@property NSRect selection;
@property BOOL dragging;
@property (copy) PickRegion finish;
@end

@implementation GlintRegion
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
}

- (NSPoint)location:(NSEvent *)event {
    NSPoint p = [self convertPoint:event.locationInWindow fromView:nil];
    return NSMakePoint(fmax(0, fmin(self.bounds.size.width, p.x)), fmax(0, fmin(self.bounds.size.height, p.y)));
}

- (void)mouseDown:(NSEvent *)event {
    self.anchor = [self location:event];
    self.dragging = YES;
    [self mouseDragged:event];
}

- (void)mouseDragged:(NSEvent *)event {
    if (!self.dragging) return;
    NSPoint p = [self location:event];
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

static void select_region(NSScreen *screen, CGImageRef image, PickRegion picked) {
    GlintRegion *view = [[GlintRegion alloc] initWithFrame:NSMakeRect(0, 0, screen.frame.size.width, screen.frame.size.height)];
    view.background = [[NSImage alloc] initWithCGImage:image size:screen.frame.size];
    overlay = [[GlintPanel alloc] initWithContentRect:screen.frame styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    overlay.contentView = view;
    overlay.level = NSScreenSaverWindowLevel;
    overlay.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    view.finish = ^(CGRect region) {
        [overlay orderOut:nil];
        overlay = nil;
        dispatch_async(dispatch_get_main_queue(), ^{ picked(region); });
    };
    [overlay makeFirstResponder:view];
    [overlay makeKeyAndOrderFront:nil];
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

static void all_screens(GlintShotHandler handler, void *context) {
    CGRect desktop = CGRectNull;
    for (NSScreen *screen in NSScreen.screens) {
        NSNumber *number = screen.deviceDescription[@"NSScreenNumber"];
        if (number) desktop = CGRectUnion(desktop, CGDisplayBounds(number.unsignedIntValue));
    }
    if (CGRectIsNull(desktop)) return handler(context, NULL, "no display found");
    [SCScreenshotManager captureImageInRect:desktop completionHandler:^(CGImageRef image, NSError *error) {
        if (image) CGImageRetain(image);
        dispatch_async(dispatch_get_main_queue(), ^{
            NSString *failure = image ? nil : (error.localizedDescription ?: @"no screenshot returned");
            handler(context, (void *)image, failure.UTF8String);
            if (image) CGImageRelease(image);
        });
    }];
}

void glint_mac_shot(GlintAction action, bool cursor, GlintShotHandler handler, void *context) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSString *problem = screen_access_problem();
        if (problem) return handler(context, NULL, problem.length ? problem.UTF8String : NULL);
        if (action == GlintAllScreens) {
            glint_mac_close_preview();
            return all_screens(handler, context);
        }
        display_snapshot(cursor, ^(NSScreen *screen, SCContentFilter *filter, CGImageRef image, NSString *error) {
            if (!image) return handler(context, NULL, (error ?: @"no screenshot returned").UTF8String);
            if (action == GlintMonitor) return handler(context, (void *)image, NULL);
            CGImageRetain(image);
            select_region(screen, image, ^(CGRect region) {
                if (CGRectIsNull(region)) {
                    handler(context, NULL, NULL);
                } else {
                    CGFloat scale = filter.pointPixelScale;
                    CGRect pixels = CGRectIntegral(CGRectApplyAffineTransform(region, CGAffineTransformMakeScale(scale, scale)));
                    CGImageRef crop = CGImageCreateWithImageInRect(image, pixels);
                    handler(context, (void *)crop, crop ? NULL : "couldn't crop the screenshot");
                    if (crop) CGImageRelease(crop);
                }
                CGImageRelease(image);
            });
        });
    });
}

@interface GlintRecordingSession : NSObject <SCRecordingOutputDelegate, SCStreamDelegate, SCContentSharingPickerObserver>
@property SCStream *stream;
@property SCRecordingOutput *output;
@property NSURL *url;
@property GlintRecordingOptions options;
@property GlintRecordingHandler handler;
@property void *context;
@property BOOL pickingWindow;
@property BOOL usesPicker;
@property BOOL stopping;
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

    SCRecordingOutputConfiguration *file = [[SCRecordingOutputConfiguration alloc] init];
    file.outputURL = self.url;
    file.outputFileType = AVFileTypeMPEG4;
    file.videoCodecType = self.options.hevc ? AVVideoCodecTypeHEVC : AVVideoCodecTypeH264;
    self.output = [[SCRecordingOutput alloc] initWithConfiguration:file delegate:self];
    self.stream = [[SCStream alloc] initWithFilter:filter configuration:configuration delegate:self];
    NSError *error = nil;
    if (![self.stream addRecordingOutput:self.output error:&error]) return [self complete:error.localizedDescription ?: @"couldn't configure recording"];
    [self.stream startCaptureWithCompletionHandler:^(NSError *failure) {
        if (failure) dispatch_async(dispatch_get_main_queue(), ^{ [self complete:failure.localizedDescription]; });
    }];
}

- (void)begin:(SCContentFilter *)filter region:(CGRect)region {
    if (self.options.mic && [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] != AVAuthorizationStatusAuthorized) {
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (granted) [self start:filter region:region];
                else [self complete:@"allow microphone access in system settings or turn it off in glint settings."];
            });
        }];
    } else {
        [self start:filter region:region];
    }
}

- (void)complete:(NSString *)error {
    if (activeRecording != self) return;
    activeRecording = nil;
    if (self.usesPicker) [self closePicker];
    if (!self.stopping) [self.stream stopCaptureWithCompletionHandler:nil];
    double seconds = self.output ? CMTimeGetSeconds(self.output.recordedDuration) : 0;
    uint32_t duration = seconds > 0 ? (uint32_t)fmin(seconds * 1000, UINT32_MAX) : 0;
    self.handler(self.context, error ? (error.length ? 3 : 0) : 2, duration, error.UTF8String);
}

- (void)recordingOutputDidStartRecording:(SCRecordingOutput *)output {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (activeRecording == self) self.handler(self.context, 1, 0, NULL);
    });
}

- (void)recordingOutput:(SCRecordingOutput *)output didFailWithError:(NSError *)error {
    dispatch_async(dispatch_get_main_queue(), ^{ [self complete:error.localizedDescription]; });
}

- (void)recordingOutputDidFinishRecording:(SCRecordingOutput *)output {
    dispatch_async(dispatch_get_main_queue(), ^{ [self complete:nil]; });
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    dispatch_async(dispatch_get_main_queue(), ^{ [self complete:error.localizedDescription]; });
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
                if (!image) return [recording complete:error ?: @"no display found"];
                select_region(screen, image, ^(CGRect region) {
                    if (CGRectIsNull(region)) [recording complete:cancelled];
                    else [recording begin:filter region:region];
                });
            });
        }
    });
}

void glint_mac_stop_recording(void) {
    GlintRecordingSession *recording = activeRecording;
    recording.stopping = YES;
    [recording.stream stopCaptureWithCompletionHandler:^(NSError *error) {
        if (error) dispatch_async(dispatch_get_main_queue(), ^{ [recording complete:error.localizedDescription]; });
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
