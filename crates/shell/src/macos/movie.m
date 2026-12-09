#import "movie.h"
#import <AudioToolbox/AudioToolbox.h>
#include <math.h>

@interface GlintMovie ()
@property AVAssetWriter *writer;
@property AVAssetWriterInput *video;
@property AVAssetWriterInput *systemAudio;
@property AVAssetWriterInput *microphone;
@property dispatch_queue_t queue;
@property CMTime origin;
@property CMTime elapsed;
@property CMTime pauseStart;
@property CMTime suspended;
@property CMTime resumedAt;
@property BOOL paused;
@property BOOL ending;
@property CMSampleBufferRef lastVideo;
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

@implementation GlintMovie
- (instancetype)initWithURL:(NSURL *)url configuration:(SCStreamConfiguration *)configuration
                    options:(GlintRecordingOptions)options error:(NSError **)error {
    self = [super init];
    if (!self) return nil;
    self.writer = [AVAssetWriter assetWriterWithURL:url fileType:AVFileTypeMPEG4 error:error];
    if (!self.writer) return nil;
    self.writer.shouldOptimizeForNetworkUse = YES;
    self.queue = dispatch_queue_create("io.github.nitreojs.glint.macos.movie", DISPATCH_QUEUE_SERIAL);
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
}

- (BOOL)attach:(SCStream *)stream error:(NSError **)error {
    if (![stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:self.queue error:error]) return NO;
    if (self.systemAudio && ![stream addStreamOutput:self type:SCStreamOutputTypeAudio sampleHandlerQueue:self.queue error:error]) return NO;
    if (self.microphone && ![stream addStreamOutput:self type:SCStreamOutputTypeMicrophone sampleHandlerQueue:self.queue error:error]) return NO;
    return YES;
}

- (void)pause:(BOOL)pause {
    CMTime now = CMClockGetTime(CMClockGetHostTimeClock());
    dispatch_async(self.queue, ^{
        if (self.ending || self.paused == pause) return;
        self.paused = pause;
        if (pause) {
            self.pauseStart = now;
        } else {
            if (CMTIME_IS_VALID(self.origin)) self.suspended = CMTimeAdd(self.suspended, CMTimeSubtract(now, self.pauseStart));
            self.resumedAt = now;
        }
    });
}

- (void)stream:(__unused SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (self.ending || self.paused || !CMSampleBufferDataIsReady(sample)) return;
    CMSampleBufferRef source = sample;
    if (type == SCStreamOutputTypeScreen) {
        if (CMSampleBufferGetImageBuffer(sample)) {
            if (self.lastVideo) CFRelease(self.lastVideo);
            self.lastVideo = (CMSampleBufferRef)CFRetain(sample);
        } else if (self.lastVideo) {
            CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sample, false);
            NSDictionary *frame = attachments && CFArrayGetCount(attachments)
                ? (__bridge NSDictionary *)CFArrayGetValueAtIndex(attachments, 0) : nil;
            NSNumber *status = frame[SCStreamFrameInfoStatus];
            if (!status || status.integerValue != SCFrameStatusIdle) return;
            source = self.lastVideo;
        } else {
            return;
        }
    }

    CMTime pts = CMSampleBufferGetPresentationTimeStamp(sample);
    if (!CMTIME_IS_NUMERIC(pts) || (CMTIME_IS_VALID(self.resumedAt) && CMTimeCompare(pts, self.resumedAt) < 0)) return;
    if (!CMTIME_IS_VALID(self.origin)) {
        if (type != SCStreamOutputTypeScreen || ![self.writer startWriting]) return;
        self.origin = pts;
        [self.writer startSessionAtSourceTime:kCMTimeZero];
    }

    AVAssetWriterInput *input;
    switch (type) {
        case SCStreamOutputTypeScreen: input = self.video; break;
        case SCStreamOutputTypeAudio: input = self.systemAudio; break;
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
    if (CMSampleBufferCreateCopyWithNewTiming(kCFAllocatorDefault, source, count, times, &shifted) != noErr) return;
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
