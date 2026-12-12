#import "../../src/macos/movie.m"

static CMSampleBufferRef screen_sample(CMTime time, SCFrameStatus status, BOOL hasImage) {
    CMSampleTimingInfo timing = { CMTimeMake(1, 30), time, kCMTimeInvalid };
    CMSampleBufferRef sample = NULL;
    if (hasImage) {
        CVPixelBufferRef pixels = NULL;
        if (CVPixelBufferCreate(NULL, 64, 64, kCVPixelFormatType_32BGRA, NULL, &pixels) != kCVReturnSuccess) abort();
        CMVideoFormatDescriptionRef format = NULL;
        if (CMVideoFormatDescriptionCreateForImageBuffer(NULL, pixels, &format) != noErr) abort();
        if (CMSampleBufferCreateReadyWithImageBuffer(NULL, pixels, format, &timing, &sample) != noErr) abort();
        CFRelease(format);
        CVPixelBufferRelease(pixels);
    } else {
        if (CMSampleBufferCreateReady(NULL, NULL, NULL, 1, 1, &timing, 0, NULL, &sample) != noErr) abort();
    }
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sample, true);
    CFMutableDictionaryRef info = (CFMutableDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
    CFDictionarySetValue(info, (__bridge CFStringRef)SCStreamFrameInfoStatus, (__bridge CFNumberRef)@(status));
    return sample;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 2) return 2;
        SCStreamConfiguration *configuration = [[SCStreamConfiguration alloc] init];
        configuration.width = 64;
        configuration.height = 64;
        NSError *error = nil;
        GlintRecordingOptions options = {.fps = 30, .quality = 24};
        GlintMovie *movie = [[GlintMovie alloc] initWithURL:[NSURL fileURLWithPath:@(argv[1])]
            configuration:configuration options:options error:&error];
        NSCAssert(movie, @"couldn't open movie: %@", error);
        // The movie only uses the identity of streams for audio routing.
        SCStream *stream = (SCStream *)[NSObject new];
        CMTime initial = CMClockGetTime(CMClockGetHostTimeClock());
        CMSampleBufferRef slide = screen_sample(initial, SCFrameStatusComplete, YES);
        dispatch_sync(movie.queue, ^{
            [movie stream:stream didOutputSampleBuffer:slide ofType:SCStreamOutputTypeScreen];
            NSCAssert(movie.writer.status == AVAssetWriterStatusWriting, @"couldn't start writing: %@", movie.writer.error);
            NSCAssert(movie.lastVideo == slide, @"expected a cached frame while recording");
        });

        [movie pause:YES];
        dispatch_sync(movie.queue, ^{
            CMTime time = CMTimeAdd(movie.pauseStart, CMTimeMake(1, 10000000));
            CMSampleBufferRef note = screen_sample(time, SCFrameStatusComplete, YES);
            [movie stream:stream didOutputSampleBuffer:note ofType:SCStreamOutputTypeScreen];
            NSCAssert(movie.lastVideo == slide, @"a frame shown only during pause must not replace the cache");
            CFRelease(note);
        });

        [movie pause:NO];
        dispatch_sync(movie.queue, ^{
            CMTime delayed = CMTimeSubtract(movie.resumedAt, CMTimeMake(1, 10000000));
            CMSampleBufferRef stale = screen_sample(delayed, SCFrameStatusComplete, YES);
            CMSampleBufferRef idle = screen_sample(CMTimeAdd(movie.resumedAt, CMTimeMake(1, 1000)), SCFrameStatusIdle, NO);
            CMTime elapsed = movie.elapsed;
            [movie stream:stream didOutputSampleBuffer:stale ofType:SCStreamOutputTypeScreen];
            [movie stream:stream didOutputSampleBuffer:idle ofType:SCStreamOutputTypeScreen];
            NSCAssert(!movie.lastVideo, @"a late or idle sample must not refill the cache");
            NSCAssert(CMTimeCompare(movie.elapsed, elapsed) == 0, @"no video should be appended before a fresh frame");
            CFRelease(idle);
            CFRelease(stale);
        });

        CMSampleBufferRef fresh = screen_sample(CMTimeAdd(movie.resumedAt, CMTimeMake(1, 30)), SCFrameStatusComplete, YES);
        [movie refreshVideo:fresh from:stream];
        dispatch_sync(movie.queue, ^{
            NSCAssert(movie.lastVideo == fresh, @"a post-resume screenshot should refill the cache");
            CMTime elapsed = movie.elapsed;
            CMSampleBufferRef idle = screen_sample(CMTimeAdd(movie.resumedAt, CMTimeMake(2, 30)), SCFrameStatusIdle, NO);
            [movie stream:stream didOutputSampleBuffer:idle ofType:SCStreamOutputTypeScreen];
            NSCAssert(movie.lastVideo == fresh, @"idle samples can reuse the new frame");
            NSCAssert(CMTimeCompare(movie.elapsed, elapsed) > 0, @"idle samples should advance once the cache is safe");
            CFRelease(idle);
        });
        [movie discard];
        CFRelease(fresh);
        CFRelease(slide);
    }
    return 0;
}
