#import "movie.h"
#import <AudioToolbox/AudioToolbox.h>
#import <CoreImage/CoreImage.h>
#import <CoreText/CoreText.h>
#include <math.h>

@interface GlintMovie ()
@property AVAssetWriter *writer;
@property AVAssetWriterInput *video;
@property AVAssetWriterInput *systemAudio;
@property AVAssetWriterInput *microphone;
@property NSMutableDictionary<NSValue *, AVAssetWriterInput *> *apps;
@property dispatch_queue_t queue;
@property CMTime origin;
@property CMTime elapsed;
@property CMTime pauseStart;
@property CMTime suspended;
@property CMTime resumedAt;
@property BOOL paused;
@property BOOL ending;
@property CMSampleBufferRef lastVideo;
@property CIContext *images;
@property NSMutableArray<NSString *> *keys;
@property CFTimeInterval recentKey;
@property uint8_t keyPosition;
@property CVPixelBufferPoolRef overlays;
@end

static const int32_t timescale = 1000000000;

static NSError *movie_error(NSString *message) {
    return [NSError errorWithDomain:@"glint.recording" code:1 userInfo:@{NSLocalizedDescriptionKey: message}];
}

static AVAssetWriterInput *audio_input(NSString *title, NSInteger channels) {
    AVAssetWriterInput *input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeAudio outputSettings:@{
        AVFormatIDKey: @(kAudioFormatMPEG4AAC),
        AVSampleRateKey: @48000,
        AVNumberOfChannelsKey: @(channels),
        AVEncoderBitRateKey: @(channels * 64000),
    }];
    input.expectsMediaDataInRealTime = YES;
    AVMutableMetadataItem *metadata = [AVMutableMetadataItem metadataItem];
    metadata.identifier = AVMetadataCommonIdentifierTitle;
    metadata.value = title;
    input.metadata = @[metadata];
    return input;
}

static CGImageRef key_badge(NSString *label, CGFloat scale) {
    CGColorSpaceRef colors = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGColorRef white = CGColorCreateGenericRGB(1, 1, 1, 1);
    CTFontRef font = CTFontCreateUIFontForLanguage(kCTFontUIFontEmphasizedSystem, 18 * scale, NULL);
    NSDictionary *attributes = @{(__bridge NSString *)kCTFontAttributeName: (__bridge id)font,
        (__bridge NSString *)kCTForegroundColorAttributeName: (__bridge id)white};
    NSAttributedString *text = [[NSAttributedString alloc] initWithString:label attributes:attributes];
    CTLineRef line = CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)text);
    CGFloat ascent = 0, descent = 0;
    double textWidth = CTLineGetTypographicBounds(line, &ascent, &descent, NULL);
    size_t width = (size_t)ceil(textWidth + 26 * scale), height = (size_t)ceil(34 * scale);
    CGContextRef context = CGBitmapContextCreate(NULL, width, height, 8, 0, colors, (CGBitmapInfo)kCGImageAlphaPremultipliedLast);
    CGImageRef result = NULL;
    if (context) {
        CGRect inset = CGRectInset(CGRectMake(0, 0, width, height), scale, scale);
        CGPathRef outline = CGPathCreateWithRoundedRect(inset, 7 * scale, 7 * scale, NULL);
        CGContextSetRGBFillColor(context, 0.06, 0.07, 0.09, 0.9);
        CGContextAddPath(context, outline);
        CGContextFillPath(context);
        CGContextSetRGBStrokeColor(context, 0.95, 0.96, 1.0, 0.32);
        CGContextSetLineWidth(context, scale);
        CGContextAddPath(context, outline);
        CGContextStrokePath(context);
        CGContextSetTextMatrix(context, CGAffineTransformIdentity);
        CGContextSetTextPosition(context, (width - textWidth) / 2, (height - ascent + descent) / 2);
        CTLineDraw(line, context);
        result = CGBitmapContextCreateImage(context);
        CGPathRelease(outline);
        CGContextRelease(context);
    }
    CFRelease(line);
    CFRelease(font);
    CGColorRelease(white);
    CGColorSpaceRelease(colors);
    return result;
}

@implementation GlintMovie
- (instancetype)initWithURL:(NSURL *)url configuration:(SCStreamConfiguration *)configuration
                    options:(GlintRecordingOptions)options error:(NSError **)error {
    self = [super init];
    if (!self) return nil;
    self.writer = [AVAssetWriter assetWriterWithURL:url fileType:AVFileTypeMPEG4 error:error];
    if (!self.writer) return nil;
    self.writer.shouldOptimizeForNetworkUse = YES;
    self.queue = dispatch_queue_create("io.github.nitreojs.glint.macos.movie", DISPATCH_QUEUE_SERIAL);
    self.apps = [NSMutableDictionary dictionary];
    if (options.keys) {
        self.images = [CIContext contextWithOptions:@{kCIContextCacheIntermediates: @NO}];
        self.keys = [NSMutableArray array];
        self.keyPosition = options.keyPosition;
        CVPixelBufferPoolRef pool = NULL;
        NSDictionary *attrs = @{
            (id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA),
            (id)kCVPixelBufferWidthKey: @(configuration.width), (id)kCVPixelBufferHeightKey: @(configuration.height),
            (id)kCVPixelBufferIOSurfacePropertiesKey: @{},
        };
        CVPixelBufferPoolCreate(NULL, NULL, (__bridge CFDictionaryRef)attrs, &pool);
        self.overlays = pool;
    }
    self.origin = kCMTimeInvalid;
    self.elapsed = kCMTimeZero;
    self.suspended = kCMTimeZero;
    NSUInteger fps = options.fps ? MIN(240, options.fps) : 60;
    double quality = fmax(12, fmin(36, options.quality));
    double bits = configuration.width * (double)configuration.height * fps * 0.1 * pow(2.0, (28.0 - quality) / 8.0);
    self.video = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:@{
        AVVideoCodecKey: options.hevc ? AVVideoCodecTypeHEVC : AVVideoCodecTypeH264,
        AVVideoWidthKey: @(configuration.width),
        AVVideoHeightKey: @(configuration.height),
        AVVideoCompressionPropertiesKey: @{
            AVVideoAverageBitRateKey: @((NSUInteger)fmax(128000, bits)),
            AVVideoExpectedSourceFrameRateKey: @(fps),
            AVVideoMaxKeyFrameIntervalDurationKey: @2,
            AVVideoAllowFrameReorderingKey: @NO,
        },
    }];
    self.video.expectsMediaDataInRealTime = YES;
    if (options.audio) self.systemAudio = audio_input(@"system sound", 2);
    if (options.mic) self.microphone = audio_input(@"microphone", 1);

    NSMutableArray<AVAssetWriterInput *> *tracks = [NSMutableArray arrayWithObject:self.video];
    if (self.systemAudio) [tracks addObject:self.systemAudio];
    if (self.microphone) [tracks addObject:self.microphone];
    for (AVAssetWriterInput *track in tracks) {
        if (![self.writer canAddInput:track]) {
            if (error) *error = movie_error(@"couldn't configure an mp4 track for recording");
            return nil;
        }
        [self.writer addInput:track];
    }
    return self;
}

- (void)dealloc {
    if (self.lastVideo) CFRelease(self.lastVideo);
    if (self.overlays) CFRelease(self.overlays);
}

- (BOOL)attach:(SCStream *)stream error:(NSError **)error {
    if (![stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:self.queue error:error]) return NO;
    if (self.systemAudio && ![stream addStreamOutput:self type:SCStreamOutputTypeAudio sampleHandlerQueue:self.queue error:error]) return NO;
    if (self.microphone && ![stream addStreamOutput:self type:SCStreamOutputTypeMicrophone sampleHandlerQueue:self.queue error:error]) return NO;
    return YES;
}

- (BOOL)attachAudio:(SCStream *)stream name:(NSString *)name error:(NSError **)error {
    AVAssetWriterInput *track = audio_input(name, 2);
    if (![self.writer canAddInput:track]) {
        if (error) *error = movie_error(@"couldn't configure an app audio track");
        return NO;
    }
    if (![stream addStreamOutput:self type:SCStreamOutputTypeAudio sampleHandlerQueue:self.queue error:error]) return NO;
    [self.writer addInput:track];
    self.apps[[NSValue valueWithNonretainedObject:stream]] = track;
    return YES;
}

- (void)key:(NSString *)key {
    CFTimeInterval now = CMTimeGetSeconds(CMClockGetTime(CMClockGetHostTimeClock()));
    dispatch_async(self.queue, ^{
        if (self.paused || self.ending || !self.keys) return;
        if (now - self.recentKey >= 1.1) [self.keys removeAllObjects];
        if (self.keys.count >= 4) [self.keys removeObjectAtIndex:0];
        [self.keys addObject:key];
        self.recentKey = now;
    });
}

- (CMSampleBufferRef)decorate:(CMSampleBufferRef)source at:(CMTime)at CF_RETURNS_RETAINED {
    if (!self.overlays || !self.keys.count || CMTimeGetSeconds(at) - self.recentKey >= 1.1) return NULL;
    CVImageBufferRef pixels = CMSampleBufferGetImageBuffer(source);
    if (!pixels) return NULL;
    size_t width = CVPixelBufferGetWidth(pixels), height = CVPixelBufferGetHeight(pixels);
    CGFloat scale = fmax(0.7, fmin(2.4, height / 550.0));
    CGImageRef badge = key_badge([self.keys componentsJoinedByString:@"   "], scale);
    if (!badge) return NULL;
    CGFloat w = CGImageGetWidth(badge);
    CGFloat edge = 14 * scale;
    CGFloat x = self.keyPosition == 0 ? edge : (self.keyPosition == 2 ? width - edge - w : (width - w) / 2);
    CIImage *keys = [[CIImage imageWithCGImage:badge] imageByApplyingTransform:CGAffineTransformMakeTranslation(fmax(0, x), edge)];
    CGImageRelease(badge);
    CVPixelBufferRef rendered = NULL;
    if (CVPixelBufferPoolCreatePixelBuffer(NULL, self.overlays, &rendered) != kCVReturnSuccess) return NULL;
    CIImage *image = [keys imageByCompositingOverImage:[CIImage imageWithCVPixelBuffer:pixels]];
    [self.images render:image toCVPixelBuffer:rendered];
    CMVideoFormatDescriptionRef format = NULL;
    CMSampleBufferRef result = NULL;
    CMSampleTimingInfo timing;
    if (CMSampleBufferGetSampleTimingInfo(source, 0, &timing) == noErr &&
        CMVideoFormatDescriptionCreateForImageBuffer(NULL, rendered, &format) == noErr) {
        CMSampleBufferCreateReadyWithImageBuffer(NULL, rendered, format, &timing, &result);
        CFRelease(format);
    }
    CVPixelBufferRelease(rendered);
    return result;
}

- (void)pause:(BOOL)pause {
    CMTime now = CMClockGetTime(CMClockGetHostTimeClock());
    dispatch_async(self.queue, ^{
        if (self.ending || self.paused == pause) return;
        self.paused = pause;
        if (pause) {
            self.pauseStart = now;
            [self.keys removeAllObjects];
        } else {
            if (CMTIME_IS_VALID(self.origin)) self.suspended = CMTimeAdd(self.suspended, CMTimeSubtract(now, self.pauseStart));
            self.resumedAt = now;
            // Idle samples after resume may only repeat video captured after resume.
            if (self.lastVideo) CFRelease(self.lastVideo);
            self.lastVideo = NULL;
        }
    });
}

- (void)refreshVideo:(CMSampleBufferRef)sample from:(SCStream *)stream {
    CFRetain(sample);
    dispatch_async(self.queue, ^{
        if (!self.lastVideo) [self stream:stream didOutputSampleBuffer:sample ofType:SCStreamOutputTypeScreen];
        CFRelease(sample);
    });
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (self.ending || self.paused || !CMSampleBufferDataIsReady(sample)) return;
    CMTime pts = CMSampleBufferGetPresentationTimeStamp(sample);
    if (!CMTIME_IS_NUMERIC(pts) || (CMTIME_IS_VALID(self.resumedAt) && CMTimeCompare(pts, self.resumedAt) < 0)) return;
    CMSampleBufferRef source = sample;
    if (type == SCStreamOutputTypeScreen) {
        CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sample, false);
        NSDictionary *frame = attachments && CFArrayGetCount(attachments)
            ? (__bridge NSDictionary *)CFArrayGetValueAtIndex(attachments, 0) : nil;
        NSNumber *status = frame[SCStreamFrameInfoStatus];
        if (CMSampleBufferGetImageBuffer(sample)
            && (!status || status.integerValue == SCFrameStatusComplete || status.integerValue == SCFrameStatusStarted)) {
            if (self.lastVideo && CMTimeCompare(pts, CMSampleBufferGetPresentationTimeStamp(self.lastVideo)) <= 0) return;
            if (self.lastVideo) CFRelease(self.lastVideo);
            self.lastVideo = (CMSampleBufferRef)CFRetain(sample);
        } else if (self.lastVideo && status && status.integerValue == SCFrameStatusIdle) {
            source = self.lastVideo;
        } else {
            return;
        }
    }
    if (!CMTIME_IS_VALID(self.origin)) {
        if (type != SCStreamOutputTypeScreen || self.writer.status != AVAssetWriterStatusUnknown
            || ![self.writer startWriting]) return;
        self.origin = pts;
        [self.writer startSessionAtSourceTime:kCMTimeZero];
    }

    AVAssetWriterInput *input;
    switch (type) {
        case SCStreamOutputTypeScreen: input = self.video; break;
        case SCStreamOutputTypeAudio: input = self.apps[[NSValue valueWithNonretainedObject:stream]] ?: self.systemAudio; break;
        case SCStreamOutputTypeMicrophone: input = self.microphone; break;
        default: return;
    }
    CMTime offset = CMTimeAdd(self.origin, self.suspended);
    if (CMTimeCompare(pts, offset) < 0 || !input.readyForMoreMediaData) return;

    CMItemCount count = 0;
    if (CMSampleBufferGetSampleTimingInfoArray(source, 0, NULL, &count) != noErr || count <= 0) return;
    NSMutableData *timeBytes = [NSMutableData dataWithLength:(NSUInteger)count * sizeof(CMSampleTimingInfo)];
    CMSampleTimingInfo *times = timeBytes.mutableBytes;
    if (CMSampleBufferGetSampleTimingInfoArray(source, count, times, NULL) != noErr) return;
    CMTime shift = CMTimeAdd(offset, CMTimeSubtract(CMSampleBufferGetPresentationTimeStamp(source), pts));
    for (CMItemCount i = 0; i < count; ++i) {
        times[i].presentationTimeStamp = CMTimeSubtract(times[i].presentationTimeStamp, shift);
        if (CMTIME_IS_NUMERIC(times[i].decodeTimeStamp)) times[i].decodeTimeStamp = CMTimeSubtract(times[i].decodeTimeStamp, shift);
    }
    CMSampleBufferRef shifted = NULL;
    CMSampleBufferRef withKeys = type == SCStreamOutputTypeScreen ? [self decorate:source at:pts] : NULL;
    OSStatus result = CMSampleBufferCreateCopyWithNewTiming(kCFAllocatorDefault, withKeys ?: source, count, times, &shifted);
    if (withKeys) CFRelease(withKeys);
    if (result != noErr) return;
    if ([input appendSampleBuffer:shifted]) {
        CMTime end = CMTimeSubtract(pts, offset);
        CMTime duration = CMSampleBufferGetDuration(sample);
        if (CMTIME_IS_NUMERIC(duration) && CMTimeCompare(duration, kCMTimeZero) > 0) end = CMTimeAdd(end, duration);
        if (CMTimeCompare(end, self.elapsed) > 0) self.elapsed = end;
    }
    CFRelease(shifted);
}

- (void)finish:(GlintMovieFinished)done {
    dispatch_async(self.queue, ^{
        if (self.ending) return;
        self.ending = YES;
        if (self.writer.status != AVAssetWriterStatusWriting) {
            NSString *error = self.writer.error.localizedDescription ?: @"the recording has no video frames";
            dispatch_async(dispatch_get_main_queue(), ^{ done(error, 0); });
            return;
        }
        CMTime now = self.paused ? self.pauseStart : CMClockGetTime(CMClockGetHostTimeClock());
        CMTime elapsed = CMTimeSubtract(now, CMTimeAdd(self.origin, self.suspended));
        if (CMTIME_IS_NUMERIC(elapsed) && CMTimeCompare(elapsed, self.elapsed) > 0) self.elapsed = elapsed;
        if (CMTimeCompare(self.elapsed, kCMTimeZero) > 0) {
            [self.writer endSessionAtSourceTime:CMTimeConvertScale(self.elapsed, timescale, kCMTimeRoundingMethod_Default)];
        }
        [self.video markAsFinished];
        [self.systemAudio markAsFinished];
        [self.microphone markAsFinished];
        for (AVAssetWriterInput *track in self.apps.allValues) [track markAsFinished];
        [self.writer finishWritingWithCompletionHandler:^{
            NSString *error = self.writer.status == AVAssetWriterStatusCompleted
                ? nil : (self.writer.error.localizedDescription ?: @"couldn't finish writing the recording");
            double duration = CMTimeGetSeconds(self.elapsed);
            uint32_t ms = duration > 0 ? (uint32_t)fmin(duration * 1000, UINT32_MAX) : 0;
            dispatch_async(dispatch_get_main_queue(), ^{ done(error, ms); });
        }];
    });
}

- (void)discard {
    dispatch_sync(self.queue, ^{
        if (self.ending) return;
        self.ending = YES;
        if (self.writer.status == AVAssetWriterStatusWriting) [self.writer cancelWriting];
    });
}
@end
