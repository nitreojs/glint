#import "native.h"
#import <AVFoundation/AVFoundation.h>
#import <CoreImage/CoreImage.h>
#import <ImageIO/ImageIO.h>
#import <MediaToolbox/MediaToolbox.h>
#import <VideoToolbox/VideoToolbox.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

// These Objective-C APIs support the deployment target. Asset I/O runs on the editor's workers.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"

static const int32_t ticksPerSecond = 10000000;

bool glint_clip_hevc(void) {
    CFArrayRef encoders = NULL;
    if (VTCopyVideoEncoderList(NULL, &encoders) != noErr) return false;
    bool supported = false;
    for (NSDictionary *encoder in CFBridgingRelease(encoders)) {
        if ([encoder[(__bridge NSString *)kVTVideoEncoderList_CodecType] unsignedIntValue] == kCMVideoCodecType_HEVC) {
            supported = true;
            break;
        }
    }
    return supported;
}
typedef void (*ReportError)(void *, const char *);
typedef struct { int64_t start, end, length; } GlintClipSpan;

static CMTime ticks(int64_t value) { return CMTimeMake(value, ticksPerSecond); }

static int64_t time_ticks(CMTime time) {
    return CMTIME_IS_NUMERIC(time) ? CMTimeConvertScale(time, ticksPerSecond, kCMTimeRoundingMethod_RoundHalfAwayFromZero).value : 0;
}

static AVURLAsset *open_asset(const char *path) {
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    return [AVURLAsset URLAssetWithURL:url options:@{AVURLAssetPreferPreciseDurationAndTimingKey: @YES}];
}

static void failure(ReportError report, void *context, NSError *error, NSString *fallback) {
    report(context, (error.localizedDescription ?: fallback).UTF8String);
}

static CGSize display_size(AVAssetTrack *track) {
    CGSize size = CGSizeApplyAffineTransform(track.naturalSize, track.preferredTransform);
    return CGSizeMake(fabs(size.width), fabs(size.height));
}

typedef void (*ReadClip)(void *, int64_t, uint32_t, uint32_t, double, uint32_t);
typedef void (*ReadTrack)(void *, uint32_t, const char *);

bool glint_clip_probe(const char *path, bool sound, ReadClip info, ReadTrack audio, ReportError report, void *context) {
    @autoreleasepool {
        AVURLAsset *asset = open_asset(path);
        int64_t duration = time_ticks(asset.duration);
        if (sound) {
            AVAssetTrack *track = [asset tracksWithMediaType:AVMediaTypeAudio].firstObject;
            id format = track.formatDescriptions.firstObject;
            const AudioStreamBasicDescription *audioFormat = format
                ? CMAudioFormatDescriptionGetStreamBasicDescription((__bridge CMAudioFormatDescriptionRef)format) : NULL;
            if (!audioFormat || !(audioFormat->mSampleRate >= 8000 && audioFormat->mSampleRate <= 384000)) {
                failure(report, context, nil, @"couldn't read the sound or its sample rate");
                return false;
            }
            info(context, duration, 0, 0, 0, 0);
            audio(context, (uint32_t)track.trackID, "sound");
            return true;
        }
        AVAssetTrack *video = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        CGSize size = display_size(video);
        if (!video || duration <= 0 || !isfinite(size.width) || !isfinite(size.height)
            || size.width < 1 || size.height < 1 || size.width >= UINT32_MAX || size.height >= UINT32_MAX) {
            failure(report, context, nil, @"couldn't read the video's dimensions or duration");
            return false;
        }
        id format = video.formatDescriptions.firstObject;
        FourCharCode codec = format ? CMFormatDescriptionGetMediaSubType((__bridge CMFormatDescriptionRef)format) : 0;
        double fps = video.nominalFrameRate;
        if (!isfinite(fps) || fps < 1) fps = 30;
        info(context, duration, (uint32_t)round(size.width), (uint32_t)round(size.height), fps, codec);
        NSArray<AVAssetTrack *> *tracks = [asset tracksWithMediaType:AVMediaTypeAudio];
        for (NSUInteger index = 0; index < tracks.count; ++index) {
            AVAssetTrack *track = tracks[index];
            NSArray *titles = [AVMetadataItem metadataItemsFromArray:track.commonMetadata withKey:AVMetadataCommonKeyTitle keySpace:AVMetadataKeySpaceCommon];
            NSString *title = [titles.firstObject stringValue];
            if (!title.length) title = [NSString stringWithFormat:@"audio %lu", (unsigned long)index + 1];
            audio(context, (uint32_t)track.trackID, title.UTF8String);
        }
        return true;
    }
}

@interface GlintClipReader : NSObject
@property AVURLAsset *asset;
@property AVAssetTrack *video;
@property AVAssetReader *reader;
@property AVAssetReaderTrackOutput *output;
@property CIContext *images;
@property CGSize size;
@end

@implementation GlintClipReader
@end

static bool seek(GlintClipReader *stream, int64_t at, ReportError report, void *context) {
    [stream.reader cancelReading];
    NSError *error = nil;
    stream.reader = [[AVAssetReader alloc] initWithAsset:stream.asset error:&error];
    if (!stream.reader) {
        failure(report, context, error, @"couldn't open the video decoder");
        return false;
    }
    CMTime end = stream.asset.duration;
    // Leave a frame before the requested time so the shared player can choose the covering sample.
    double fps = stream.video.nominalFrameRate;
    int64_t preroll = fps > 0 ? (int64_t)ceil(2.0 * ticksPerSecond / fps) : ticksPerSecond / 10;
    CMTime start = ticks(MAX(0, MIN(at, time_ticks(end)) - preroll));
    stream.reader.timeRange = CMTimeRangeFromTimeToTime(start, end);
    stream.output = [[AVAssetReaderTrackOutput alloc] initWithTrack:stream.video
        outputSettings:@{(id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)}];
    stream.output.alwaysCopiesSampleData = NO;
    if (![stream.reader canAddOutput:stream.output]) {
        failure(report, context, nil, @"couldn't configure the video decoder");
        return false;
    }
    [stream.reader addOutput:stream.output];
    if (![stream.reader startReading]) {
        failure(report, context, stream.reader.error, @"couldn't start the video decoder");
        return false;
    }
    return true;
}

void *glint_clip_reader(const char *path, uint32_t width, uint32_t height, ReportError report, void *context) {
    @autoreleasepool {
        GlintClipReader *reader = [GlintClipReader new];
        reader.asset = open_asset(path);
        reader.video = [reader.asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        if (!reader.video) {
            failure(report, context, nil, @"video track not found");
            return NULL;
        }
        reader.size = CGSizeMake(width, height);
        if (!seek(reader, 0, report, context)) return NULL;
        reader.images = [CIContext contextWithOptions:@{kCIContextCacheIntermediates: @NO}];
        return (__bridge_retained void *)reader;
    }
}

bool glint_clip_seek(void *opaque, int64_t at, ReportError report, void *context) {
    @autoreleasepool { return seek((__bridge GlintClipReader *)opaque, at, report, context); }
}

void *glint_clip_next(void *opaque, int64_t *at, int64_t *duration, ReportError report, void *context) {
    @autoreleasepool {
        GlintClipReader *reader = (__bridge GlintClipReader *)opaque;
        CMSampleBufferRef sample = [reader.output copyNextSampleBuffer];
        if (!sample) {
            if (reader.reader.status == AVAssetReaderStatusFailed) failure(report, context, reader.reader.error, @"video decoding failed");
            return NULL;
        }
        *at = time_ticks(CMSampleBufferGetPresentationTimeStamp(sample));
        *duration = time_ticks(CMSampleBufferGetDuration(sample));
        return sample;
    }
}

bool glint_clip_pixels(void *opaque, void *buffer, uint8_t *pixels, size_t stride) {
    @autoreleasepool {
        GlintClipReader *reader = (__bridge GlintClipReader *)opaque;
        CVImageBufferRef frame = CMSampleBufferGetImageBuffer(buffer);
        if (!frame) return false;
        CIImage *image = [[CIImage imageWithCVPixelBuffer:frame] imageByApplyingTransform:reader.video.preferredTransform];
        CGRect extent = image.extent;
        if (CGRectIsEmpty(extent) || CGRectIsInfinite(extent)) return false;
        image = [image imageByApplyingTransform:CGAffineTransformMakeTranslation(-extent.origin.x, -extent.origin.y)];
        image = [image imageByApplyingTransform:CGAffineTransformMakeScale(reader.size.width / extent.size.width,
            reader.size.height / extent.size.height)];
        CGColorSpaceRef colors = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        [reader.images render:image toBitmap:pixels rowBytes:stride
            bounds:CGRectMake(0, 0, reader.size.width, reader.size.height) format:kCIFormatBGRA8 colorSpace:colors];
        CGColorSpaceRelease(colors);
        return true;
    }
}

void glint_clip_release(void *object) { CFRelease(object); }

static bool append_spans(AVMutableCompositionTrack *dest, AVAssetTrack *source, const GlintClipSpan *spans,
    size_t count, CMTime at, ReportError report, void *context) {
    for (size_t i = 0; i < count; ++i) {
        CMTimeRange want = CMTimeRangeFromTimeToTime(ticks(spans[i].start), ticks(spans[i].end));
        CMTimeRange have = CMTimeRangeGetIntersection(want, source.timeRange);
        if (CMTIMERANGE_IS_VALID(have) && !CMTIMERANGE_IS_EMPTY(have)) {
            CMTime before = CMTimeSubtract(have.start, want.start);
            if (CMTimeCompare(before, kCMTimeZero) > 0) [dest insertEmptyTimeRange:CMTimeRangeMake(at, before)];
            NSError *error = nil;
            if (![dest insertTimeRange:have ofTrack:source atTime:CMTimeAdd(at, before) error:&error]) {
                failure(report, context, error, @"couldn't add a kept range");
                return false;
            }
            CMTime after = CMTimeSubtract(CMTimeRangeGetEnd(want), CMTimeRangeGetEnd(have));
            if (CMTimeCompare(after, kCMTimeZero) > 0) {
                [dest insertEmptyTimeRange:CMTimeRangeMake(CMTimeAdd(CMTimeAdd(at, before), have.duration), after)];
            }
        } else {
            [dest insertEmptyTimeRange:CMTimeRangeMake(at, want.duration)];
        }
        if (spans[i].length != spans[i].end - spans[i].start) {
            [dest scaleTimeRange:CMTimeRangeMake(at, want.duration) toDuration:ticks(spans[i].length)];
        }
        at = CMTimeAdd(at, ticks(spans[i].length));
    }
    return true;
}

static AVMutableComposition *make_composition(
    AVURLAsset *asset, const GlintClipSpan *spans, size_t count, bool video,
    const uint32_t *audio, size_t audioCount, ReportError report, void *context) {
    AVMutableComposition *composition = [AVMutableComposition composition];
    NSMutableArray<AVAssetTrack *> *sources = [NSMutableArray array];
    if (video) {
        AVAssetTrack *track = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        if (!track) {
            failure(report, context, nil, @"video track not found");
            return nil;
        }
        [sources addObject:track];
    }
    NSArray<AVAssetTrack *> *tracks = [asset tracksWithMediaType:AVMediaTypeAudio];
    for (size_t i = 0; i < audioCount; ++i) {
        AVAssetTrack *found = nil;
        for (AVAssetTrack *track in tracks) {
            if (track.trackID == (CMPersistentTrackID)audio[i]) {
                found = track;
                break;
            }
        }
        if (!found) {
            failure(report, context, nil, @"audio track not found");
            return nil;
        }
        [sources addObject:found];
    }
    for (AVAssetTrack *source in sources) {
        AVMutableCompositionTrack *dest = [composition addMutableTrackWithMediaType:source.mediaType
            preferredTrackID:kCMPersistentTrackID_Invalid];
        if (!dest) {
            failure(report, context, nil, @"couldn't add a track to the trimmed video");
            return nil;
        }
        dest.preferredTransform = source.preferredTransform;
        dest.extendedLanguageTag = source.extendedLanguageTag;
        if (!append_spans(dest, source, spans, count, kCMTimeZero, report, context)) return nil;
    }
    return composition;
}

typedef bool (*ExportProgress)(void *, uint32_t);

uint32_t glint_clip_copy(const char *path, const char *out, int64_t start, int64_t end, const uint32_t *audio,
    size_t audioCount, ExportProgress progress, ReportError report, void *context) {
    @autoreleasepool {
        if (!progress(context, 0)) return 0;
        AVURLAsset *asset = open_asset(path);
        GlintClipSpan span = { start, end, end - start };
        AVMutableComposition *composition = make_composition(asset, &span, 1, true, audio, audioCount, report, context);
        if (!composition) return 2;
        AVAssetExportSession *export = [AVAssetExportSession exportSessionWithAsset:composition
            presetName:AVAssetExportPresetPassthrough];
        if (!export || ![export.supportedFileTypes containsObject:AVFileTypeMPEG4]) {
            failure(report, context, nil, @"this video can't be exported as mp4");
            return 2;
        }
        export.outputURL = [NSURL fileURLWithFileSystemRepresentation:out isDirectory:NO relativeToURL:nil];
        export.outputFileType = AVFileTypeMPEG4;
        export.shouldOptimizeForNetworkUse = YES;
        dispatch_semaphore_t finished = dispatch_semaphore_create(0);
        [export exportAsynchronouslyWithCompletionHandler:^{ dispatch_semaphore_signal(finished); }];
        bool stopped = false;
        while (dispatch_semaphore_wait(finished, dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC))) {
            if (!stopped && !progress(context, (uint32_t)round(export.progress * 1000))) {
                stopped = true;
                [export cancelExport];
            }
        }
        if (stopped || export.status == AVAssetExportSessionStatusCancelled) return 0;
        if (export.status != AVAssetExportSessionStatusCompleted) {
            failure(report, context, export.error, @"couldn't write the trimmed mp4");
            return 2;
        }
        return progress(context, 1000) ? 1 : 0;
    }
}

typedef struct { int64_t start, end; float from, to; } GlintGain;
typedef struct { uint32_t stream; size_t output; const GlintGain *gain; size_t gainCount; } GlintSound;
typedef struct {
    const char *path;
    int64_t at;
    const GlintClipSpan *spans;
    size_t spanCount;
    uint32_t crop[4], place[4];
    const GlintSound *sound;
    size_t soundCount;
} GlintPart;
typedef struct { int64_t start, end, fadeStart, fadeEnd; intptr_t part, fade; } GlintCut;
typedef struct {
    const GlintPart *parts;
    size_t partCount, videoCount;
    const GlintCut *cuts;
    size_t cutCount;
    const char *const *names;
    size_t nameCount;
    uint32_t width, height, bitrate;
    double fps;
    int64_t duration;
    bool hevc, sourceTiming;
} GlintProject;

static AVAssetTrack *audio_track(AVAsset *asset, uint32_t stream) {
    for (AVAssetTrack *track in [asset tracksWithMediaType:AVMediaTypeAudio]) {
        if (track.trackID == (CMPersistentTrackID)stream) return track;
    }
    return nil;
}

static CGRect rect_of(const uint32_t values[4]) {
    return CGRectMake(values[0], values[1], values[2], values[3]);
}

static AVMutableVideoCompositionLayerInstruction *layer_for(AVCompositionTrack *track,
    const GlintPart *part, CMTime start) {
    CGRect crop = rect_of(part->crop);
    CGRect place = rect_of(part->place);
    CGAffineTransform transform = track.preferredTransform;
    CGRect natural = CGRectMake(0, 0, track.naturalSize.width, track.naturalSize.height);
    CGRect display = CGRectApplyAffineTransform(natural, transform);
    transform = CGAffineTransformConcat(transform, CGAffineTransformMakeTranslation(-display.origin.x, -display.origin.y));
    if (CGRectIsEmpty(crop)) crop = CGRectMake(0, 0, display.size.width, display.size.height);
    CGRect sourceCrop = CGRectApplyAffineTransform(crop, CGAffineTransformInvert(transform));
    transform = CGAffineTransformConcat(transform, CGAffineTransformMakeTranslation(-crop.origin.x, -crop.origin.y));
    transform = CGAffineTransformConcat(transform, CGAffineTransformMakeScale(place.size.width / crop.size.width, place.size.height / crop.size.height));
    transform = CGAffineTransformConcat(transform, CGAffineTransformMakeTranslation(place.origin.x, place.origin.y));
    AVMutableVideoCompositionLayerInstruction *layer = [AVMutableVideoCompositionLayerInstruction videoCompositionLayerInstructionWithAssetTrack:track];
    [layer setCropRectangle:sourceCrop atTime:start];
    [layer setTransform:transform atTime:start];
    return layer;
}

static AVMutableVideoComposition *project_video(const GlintProject *project, NSArray<AVCompositionTrack *> *tracks) {
    NSMutableArray *instructions = [NSMutableArray arrayWithCapacity:project->cutCount];
    for (size_t i = 0; i < project->cutCount; ++i) {
        const GlintCut *cut = &project->cuts[i];
        CMTime start = ticks(cut->start);
        CMTimeRange range = CMTimeRangeFromTimeToTime(start, ticks(cut->end));
        AVMutableVideoCompositionInstruction *instruction = [AVMutableVideoCompositionInstruction videoCompositionInstruction];
        instruction.timeRange = range;
        NSMutableArray *layers = [NSMutableArray array];
        if (cut->fade >= 0) {
            AVMutableVideoCompositionLayerInstruction *fade = layer_for(tracks[(NSUInteger)cut->fade], &project->parts[cut->fade], start);
            double duration = MAX(1, cut->fadeEnd - cut->fadeStart);
            float from = (float)fmin(1, fmax(0, (cut->start - cut->fadeStart) / duration));
            float to = (float)fmin(1, fmax(0, (cut->end - cut->fadeStart) / duration));
            [fade setOpacityRampFromStartOpacity:from toEndOpacity:to timeRange:range];
            [layers addObject:fade];
        }
        if (cut->part >= 0) [layers addObject:layer_for(tracks[(NSUInteger)cut->part], &project->parts[cut->part], start)];
        instruction.layerInstructions = layers;
        [instructions addObject:instruction];
    }
    AVMutableVideoComposition *video = [AVMutableVideoComposition videoComposition];
    video.renderSize = CGSizeMake(project->width, project->height);
    video.frameDuration = CMTimeMakeWithSeconds(1.0 / project->fps, ticksPerSecond);
    if (project->sourceTiming && tracks.count == 1) video.sourceTrackIDForFrameTiming = tracks.firstObject.trackID;
    video.instructions = instructions;
    return video;
}

typedef struct {
    float boost;
    AudioStreamBasicDescription format;
} GlintBoost;

static void boost_init(__unused MTAudioProcessingTapRef tap, void *client, void **storage) {
    *storage = client;
}

static void boost_finalize(MTAudioProcessingTapRef tap) {
    free(MTAudioProcessingTapGetStorage(tap));
}

static void boost_prepare(MTAudioProcessingTapRef tap, __unused CMItemCount frames, const AudioStreamBasicDescription *format) {
    GlintBoost *state = MTAudioProcessingTapGetStorage(tap);
    state->format = *format;
}

static void boost_process(MTAudioProcessingTapRef tap, CMItemCount frames, __unused MTAudioProcessingTapFlags flags,
    AudioBufferList *buffers, CMItemCount *framesOut, MTAudioProcessingTapFlags *flagsOut) {
    *framesOut = 0;
    if (MTAudioProcessingTapGetSourceAudio(tap, frames, buffers, flagsOut, NULL, framesOut) != noErr) return;
    const GlintBoost *state = MTAudioProcessingTapGetStorage(tap);
    const AudioStreamBasicDescription *format = &state->format;
    if (format->mFormatID != kAudioFormatLinearPCM || (format->mFormatFlags & kAudioFormatFlagIsBigEndian)) return;
    for (UInt32 i = 0; i < buffers->mNumberBuffers; ++i) {
        AudioBuffer buffer = buffers->mBuffers[i];
        size_t samples = (size_t)*framesOut * buffer.mNumberChannels;
        if (!buffer.mData) continue;
        if ((format->mFormatFlags & kAudioFormatFlagIsFloat) && format->mBitsPerChannel == 32) {
            float *data = buffer.mData;
            samples = MIN(samples, buffer.mDataByteSize / sizeof(*data));
            for (size_t k = 0; k < samples; ++k) data[k] *= state->boost;
        } else if ((format->mFormatFlags & kAudioFormatFlagIsSignedInteger) && format->mBitsPerChannel == 16) {
            int16_t *data = buffer.mData;
            samples = MIN(samples, buffer.mDataByteSize / sizeof(*data));
            for (size_t k = 0; k < samples; ++k) {
                data[k] = (int16_t)fminf(INT16_MAX, fmaxf(INT16_MIN, data[k] * state->boost));
            }
        } else if ((format->mFormatFlags & kAudioFormatFlagIsFloat) && format->mBitsPerChannel == 64) {
            double *data = buffer.mData;
            samples = MIN(samples, buffer.mDataByteSize / sizeof(*data));
            for (size_t k = 0; k < samples; ++k) data[k] *= state->boost;
        } else if ((format->mFormatFlags & kAudioFormatFlagIsSignedInteger) && format->mBitsPerChannel == 32) {
            int32_t *data = buffer.mData;
            samples = MIN(samples, buffer.mDataByteSize / sizeof(*data));
            for (size_t k = 0; k < samples; ++k) {
                data[k] = (int32_t)fmin(INT32_MAX, fmax(INT32_MIN, data[k] * (double)state->boost));
            }
        }
    }
}

static bool set_gains(AVMutableAudioMixInputParameters *parameter, const GlintGain *gains, size_t count) {
    float boost = 1;
    for (size_t i = 0; i < count; ++i) boost = fmaxf(boost, fmaxf(gains[i].from, gains[i].to));
    if (boost > 1) {
        GlintBoost *state = calloc(1, sizeof(*state));
        if (!state) return false;
        state->boost = boost;
        MTAudioProcessingTapCallbacks callbacks = {kMTAudioProcessingTapCallbacksVersion_0,
            state, boost_init, boost_finalize, boost_prepare, NULL, boost_process};
        MTAudioProcessingTapRef tap = NULL;
        if (MTAudioProcessingTapCreate(NULL, &callbacks, kMTAudioProcessingTapCreationFlag_PostEffects, &tap) != noErr) {
            free(state);
            return false;
        }
        parameter.audioTapProcessor = tap;
        CFRelease(tap);
    }
    // AVFoundation applies the ramp first. The tap restores the gain on the resulting PCM.
    for (size_t i = 0; i < count; ++i) {
        GlintGain gain = gains[i];
        float from = fmaxf(0, gain.from) / boost;
        float to = fmaxf(0, gain.to) / boost;
        if (from != to && gain.end > gain.start) {
            [parameter setVolumeRampFromStartVolume:from toEndVolume:to
                timeRange:CMTimeRangeFromTimeToTime(ticks(gain.start), ticks(gain.end))];
        } else {
            [parameter setVolume:from atTime:ticks(gain.start)];
        }
    }
    return true;
}

static AVAssetWriterInput *project_sound_input(const char *name) {
    AVAssetWriterInput *input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeAudio outputSettings:@{
        AVFormatIDKey: @(kAudioFormatMPEG4AAC), AVSampleRateKey: @48000, AVNumberOfChannelsKey: @2, AVEncoderBitRateKey: @160000,
    }];
    AVMutableMetadataItem *title = [AVMutableMetadataItem metadataItem];
    title.keySpace = AVMetadataKeySpaceCommon;
    title.key = AVMetadataCommonKeyTitle;
    title.value = @(name);
    input.metadata = @[title];
    return input;
}

static CMSampleBufferRef silent_audio(int64_t first, int64_t total) {
    CMItemCount count = MIN(1024, total - first);
    if (count < 1) return NULL;
    AudioStreamBasicDescription asbd = {
        .mSampleRate = 48000, .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kLinearPCMFormatFlagIsSignedInteger | kLinearPCMFormatFlagIsPacked,
        .mBytesPerPacket = 4, .mFramesPerPacket = 1, .mBytesPerFrame = 4, .mChannelsPerFrame = 2, .mBitsPerChannel = 16,
    };
    CMAudioFormatDescriptionRef format = NULL;
    CMBlockBufferRef block = NULL;
    CMSampleBufferRef sample = NULL;
    size_t len = (size_t)count * asbd.mBytesPerFrame;
    if (CMAudioFormatDescriptionCreate(NULL, &asbd, 0, NULL, 0, NULL, NULL, &format) == noErr &&
        CMBlockBufferCreateWithMemoryBlock(NULL, NULL, len, NULL, NULL, 0, len, kCMBlockBufferAssureMemoryNowFlag, &block) == noErr &&
        CMBlockBufferFillDataBytes(0, block, 0, len) == noErr) {
        CMAudioSampleBufferCreateReadyWithPacketDescriptions(NULL, block, format, count, CMTimeMake(first, 48000), NULL, &sample);
    }
    if (block) CFRelease(block);
    if (format) CFRelease(format);
    return sample;
}

static uint32_t write_project(const GlintProject *project, AVAssetReader *reader, AVAssetWriter *writer,
    NSArray *outputs, NSArray<AVAssetWriterInput *> *inputs, ExportProgress progress, ReportError report, void *context) {
    if (![reader startReading] || ![writer startWriting]) {
        failure(report, context, reader.error ?: writer.error, @"couldn't start the export");
        [reader cancelReading];
        return 2;
    }
    [writer startSessionAtSourceTime:kCMTimeZero];
    NSMutableIndexSet *pending = [NSMutableIndexSet indexSetWithIndexesInRange:NSMakeRange(0, inputs.count)];
    int64_t silenceEnd = CMTimeConvertScale(ticks(project->duration), 48000, kCMTimeRoundingMethod_RoundHalfAwayFromZero).value;
    int64_t silence[inputs.count];
    memset(silence, 0, sizeof(silence));
    int64_t at = 0;
    while (pending.count && writer.status == AVAssetWriterStatusWriting && reader.status != AVAssetReaderStatusFailed) {
        @autoreleasepool {
            if (!progress(context, (uint32_t)MIN(985, MAX(0, (double)at * 985 / project->duration)))) {
                [reader cancelReading];
                [writer cancelWriting];
                return 0;
            }
            bool advanced = false;
            for (NSUInteger i = pending.firstIndex; i != NSNotFound; i = [pending indexGreaterThanIndex:i]) {
                AVAssetWriterInput *input = inputs[i];
                if (!input.readyForMoreMediaData) continue;
                AVAssetReaderOutput *output = outputs[i] == NSNull.null ? nil : outputs[i];
                CMSampleBufferRef sample = output ? [output copyNextSampleBuffer] : silent_audio(silence[i], silenceEnd);
                advanced = true;
                if (!sample) {
                    [input markAsFinished];
                    [pending removeIndex:i];
                    continue;
                }
                if (!output) silence[i] += CMSampleBufferGetNumSamples(sample);
                if (i == 0) at = time_ticks(CMSampleBufferGetPresentationTimeStamp(sample));
                bool ok = [input appendSampleBuffer:sample];
                CFRelease(sample);
                if (!ok) {
                    failure(report, context, writer.error, @"couldn't encode an output sample");
                    [reader cancelReading];
                    [writer cancelWriting];
                    return 2;
                }
            }
            if (!advanced) [NSThread sleepForTimeInterval:0.004];
        }
    }
    if (writer.status != AVAssetWriterStatusWriting || reader.status == AVAssetReaderStatusFailed) {
        failure(report, context, reader.error ?: writer.error, @"couldn't finish the output");
        [writer cancelWriting];
        [reader cancelReading];
        return 2;
    }
    [writer endSessionAtSourceTime:ticks(project->duration)];
    dispatch_semaphore_t finished = dispatch_semaphore_create(0);
    [writer finishWritingWithCompletionHandler:^{ dispatch_semaphore_signal(finished); }];
    dispatch_semaphore_wait(finished, DISPATCH_TIME_FOREVER);
    if (writer.status != AVAssetWriterStatusCompleted) {
        failure(report, context, writer.error, @"couldn't finish the output");
        return 2;
    }
    return progress(context, 1000) ? 1 : 0;
}

uint32_t glint_clip_project(const char *out, const GlintProject *project, ExportProgress progress, ReportError report, void *context) {
    @autoreleasepool {
        if (!progress(context, 0)) return 0;
        AVMutableComposition *composition = [AVMutableComposition composition];
        NSMutableArray<AVCompositionTrack *> *pictures = [NSMutableArray array];
        NSMutableArray<NSMutableArray<AVCompositionTrack *> *> *groups = [NSMutableArray array];
        NSMutableArray<NSMutableArray<AVAudioMixInputParameters *> *> *mixers = [NSMutableArray array];
        NSMutableDictionary<NSData *, AVURLAsset *> *assets = [NSMutableDictionary dictionary];
        for (size_t j = 0; j < project->nameCount; ++j) {
            [groups addObject:[NSMutableArray array]];
            [mixers addObject:[NSMutableArray array]];
        }
        for (size_t i = 0; i < project->partCount; ++i) {
            if (!progress(context, 0)) return 0;
            const GlintPart *part = &project->parts[i];
            NSData *key = [NSData dataWithBytes:part->path length:strlen(part->path)];
            AVURLAsset *asset = assets[key];
            if (!asset) assets[key] = asset = open_asset(part->path);
            if (i < project->videoCount) {
                AVAssetTrack *source = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
                AVMutableCompositionTrack *video = [composition addMutableTrackWithMediaType:AVMediaTypeVideo preferredTrackID:kCMPersistentTrackID_Invalid];
                if (!source || !video) {
                    failure(report, context, nil, @"couldn't open a video track in the project");
                    return 2;
                }
                video.preferredTransform = source.preferredTransform;
                if (!append_spans(video, source, part->spans, part->spanCount, ticks(part->at), report, context)) return 2;
                [pictures addObject:video];
            }
            for (size_t k = 0; k < part->soundCount; ++k) {
                const GlintSound *sound = &part->sound[k];
                AVAssetTrack *track = audio_track(asset, sound->stream);
                AVMutableCompositionTrack *audio = [composition addMutableTrackWithMediaType:AVMediaTypeAudio preferredTrackID:kCMPersistentTrackID_Invalid];
                if (!track || !audio) {
                    failure(report, context, nil, @"couldn't open an audio track in the project");
                    return 2;
                }
                if (!append_spans(audio, track, part->spans, part->spanCount, ticks(part->at), report, context)) return 2;
                AVMutableAudioMixInputParameters *parameters = [AVMutableAudioMixInputParameters audioMixInputParametersWithTrack:audio];
                parameters.audioTimePitchAlgorithm = AVAudioTimePitchAlgorithmSpectral;
                if (!set_gains(parameters, sound->gain, sound->gainCount)) {
                    failure(report, context, nil, @"couldn't configure audio gain");
                    return 2;
                }
                [groups[sound->output] addObject:audio];
                [mixers[sound->output] addObject:parameters];
            }
        }
        if (time_ticks(composition.duration) < project->duration) {
            [composition insertEmptyTimeRange:CMTimeRangeFromTimeToTime(composition.duration, ticks(project->duration))];
        }
        NSError *error = nil;
        AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:composition error:&error];
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:out isDirectory:NO relativeToURL:nil];
        AVAssetWriter *writer = [[AVAssetWriter alloc] initWithURL:url fileType:AVFileTypeMPEG4 error:&error];
        if (!reader || !writer) {
            failure(report, context, error, @"couldn't set up the export");
            return 2;
        }
        writer.shouldOptimizeForNetworkUse = YES;
        AVAssetReaderVideoCompositionOutput *picture = [AVAssetReaderVideoCompositionOutput assetReaderVideoCompositionOutputWithVideoTracks:pictures
            videoSettings:@{(id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)}];
        picture.videoComposition = project_video(project, pictures);
        picture.alwaysCopiesSampleData = NO;
        NSDictionary *settings = @{
            AVVideoCodecKey: project->hevc ? AVVideoCodecTypeHEVC : AVVideoCodecTypeH264,
            AVVideoWidthKey: @(project->width), AVVideoHeightKey: @(project->height),
            AVVideoCompressionPropertiesKey: @{ AVVideoAverageBitRateKey: @(project->bitrate), AVVideoExpectedSourceFrameRateKey: @(project->fps) },
        };
        if (![reader canAddOutput:picture] || ![writer canApplyOutputSettings:settings forMediaType:AVMediaTypeVideo]) {
            failure(report, context, nil, @"this codec or size isn't available for export");
            return 2;
        }
        AVAssetWriterInput *image = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:settings];
        if (![writer canAddInput:image]) {
            failure(report, context, nil, @"couldn't configure the video encoder");
            return 2;
        }
        [reader addOutput:picture];
        [writer addInput:image];
        NSMutableArray *inputs = [NSMutableArray arrayWithObject:image];
        NSMutableArray *outputs = [NSMutableArray arrayWithObject:picture];
        for (size_t i = 0; i < project->nameCount; ++i) {
            AVAssetWriterInput *input = project_sound_input(project->names[i]);
            if (![writer canAddInput:input]) {
                failure(report, context, nil, @"couldn't configure the audio encoder");
                return 2;
            }
            [writer addInput:input];
            [inputs addObject:input];
            if (!groups[i].count) {
                [outputs addObject:NSNull.null];
                continue;
            }
            AVAssetReaderAudioMixOutput *output = [AVAssetReaderAudioMixOutput assetReaderAudioMixOutputWithAudioTracks:groups[i] audioSettings:@{
                AVFormatIDKey: @(kAudioFormatLinearPCM), AVSampleRateKey: @48000, AVNumberOfChannelsKey: @2,
                AVLinearPCMBitDepthKey: @16, AVLinearPCMIsFloatKey: @NO, AVLinearPCMIsNonInterleaved: @NO,
            }];
            AVMutableAudioMix *mix = [AVMutableAudioMix audioMix];
            mix.inputParameters = mixers[i];
            output.audioMix = mix;
            if (![reader canAddOutput:output]) {
                failure(report, context, nil, @"couldn't configure an audio mix");
                return 2;
            }
            [reader addOutput:output];
            [outputs addObject:output];
        }
        return write_project(project, reader, writer, outputs, inputs, progress, report, context);
    }
}

typedef struct {
    uint32_t width, height, fps;
    uint32_t crop[4];
    int64_t duration;
} GlintGif;

uint32_t glint_clip_gif(const char *path, const char *out, const GlintClipSpan *spans, size_t count,
    const GlintGif *gif, ExportProgress progress, ReportError report, void *context) {
    @autoreleasepool {
        if (!progress(context, 0)) return 0;
        AVMutableComposition *composition = make_composition(open_asset(path), spans, count, true, NULL, 0, report, context);
        if (!composition) return 2;
        NSArray *tracks = [composition tracksWithMediaType:AVMediaTypeVideo];
        GlintPart part = { .place = {0, 0, gif->width, gif->height} };
        memcpy(part.crop, gif->crop, sizeof(part.crop));
        GlintCut cut = { .start = 0, .end = gif->duration, .part = 0, .fade = -1 };
        GlintProject project = { .parts = &part, .partCount = 1, .videoCount = 1, .cuts = &cut, .cutCount = 1,
            .width = gif->width, .height = gif->height, .fps = gif->fps };
        NSError *error = nil;
        AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:composition error:&error];
        AVAssetReaderVideoCompositionOutput *output = [AVAssetReaderVideoCompositionOutput assetReaderVideoCompositionOutputWithVideoTracks:tracks
            videoSettings:@{(id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)}];
        output.videoComposition = project_video(&project, tracks);
        if (!reader || ![reader canAddOutput:output]) {
            failure(report, context, error, @"couldn't configure gif frames");
            return 2;
        }
        [reader addOutput:output];
        if (![reader startReading]) {
            failure(report, context, reader.error, @"couldn't read gif frames");
            return 2;
        }
        size_t frames = (size_t)ceil((double)gif->duration * gif->fps / ticksPerSecond);
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:out isDirectory:NO relativeToURL:nil];
        CGImageDestinationRef file = CGImageDestinationCreateWithURL((__bridge CFURLRef)url,
            (__bridge CFStringRef)UTTypeGIF.identifier, frames, NULL);
        if (!file) {
            failure(report, context, nil, @"couldn't open the gif output");
            [reader cancelReading];
            return 2;
        }
        NSDictionary *global = @{(id)kCGImagePropertyGIFDictionary: @{(id)kCGImagePropertyGIFLoopCount: @0}};
        CGImageDestinationSetProperties(file, (__bridge CFDictionaryRef)global);
        CIContext *images = [CIContext contextWithOptions:@{kCIContextCacheIntermediates: @NO}];
        CGImageRef last = NULL;
        bool cancelled = false;
        size_t written = 0;
        for (; written < frames; ++written) {
            @autoreleasepool {
                if (!progress(context, (uint32_t)(1000.0 * written / frames))) {
                    cancelled = true;
                    break;
                }
                CMSampleBufferRef sample = [output copyNextSampleBuffer];
                if (sample) {
                    CVImageBufferRef pixels = CMSampleBufferGetImageBuffer(sample);
                    CIImage *frame = pixels ? [CIImage imageWithCVPixelBuffer:pixels] : nil;
                    CGImageRef image = frame ? [images createCGImage:frame fromRect:frame.extent] : NULL;
                    CFRelease(sample);
                    if (image) {
                        if (last) CGImageRelease(last);
                        last = image;
                    }
                }
                if (!last || reader.status == AVAssetReaderStatusFailed) break;
                double before = round(100.0 * written / gif->fps), after = round(100.0 * (written + 1) / gif->fps);
                double delay = (after - before) / 100;
                NSDictionary *properties = @{(id)kCGImagePropertyGIFDictionary: @{
                    (id)kCGImagePropertyGIFDelayTime: @(delay), (id)kCGImagePropertyGIFUnclampedDelayTime: @(delay),
                }};
                CGImageDestinationAddImage(file, last, (__bridge CFDictionaryRef)properties);
            }
        }
        if (last) CGImageRelease(last);
        bool success = !cancelled && written == frames && CGImageDestinationFinalize(file);
        CFRelease(file);
        if (reader.status == AVAssetReaderStatusReading) [reader cancelReading];
        if (cancelled) return 0;
        if (!success) {
            failure(report, context, reader.error, @"couldn't write the gif");
            return 2;
        }
        return progress(context, 1000) ? 1 : 0;
    }
}

@interface GlintClipAudio : NSObject
@property AVURLAsset *asset;
@property AVPlayer *player;
@end

@implementation GlintClipAudio
@end

void *glint_clip_audio(const char *path) {
    @autoreleasepool {
        GlintClipAudio *audio = [GlintClipAudio new];
        audio.asset = open_asset(path);
        audio.player = [AVPlayer playerWithPlayerItem:nil];
        return (__bridge_retained void *)audio;
    }
}

bool glint_clip_prepare_audio(void *opaque, const GlintClipSpan *spans, size_t count,
    const uint32_t *streams, size_t streamCount, ReportError report, void *context) {
    @autoreleasepool {
        GlintClipAudio *audio = (__bridge GlintClipAudio *)opaque;
        AVMutableComposition *composition = make_composition(audio.asset, spans, count, false, streams, streamCount, report, context);
        if (!composition) return false;
        AVPlayerItem *item = [AVPlayerItem playerItemWithAsset:composition];
        item.audioTimePitchAlgorithm = AVAudioTimePitchAlgorithmSpectral;
        [audio.player pause];
        [audio.player replaceCurrentItemWithPlayerItem:item];
        return true;
    }
}

bool glint_clip_audio_mix(void *opaque, const GlintSound *tracks, size_t count) {
    @autoreleasepool {
        GlintClipAudio *audio = (__bridge GlintClipAudio *)opaque;
        AVPlayerItem *item = audio.player.currentItem;
        if (!item) return false;
        NSArray<AVAssetTrack *> *sources = [item.asset tracksWithMediaType:AVMediaTypeAudio];
        if (sources.count != count) {
            [audio.player pause];
            return false;
        }
        NSMutableArray *parameters = [NSMutableArray arrayWithCapacity:count];
        for (size_t i = 0; i < count; ++i) {
            AVMutableAudioMixInputParameters *parameter = [AVMutableAudioMixInputParameters audioMixInputParametersWithTrack:sources[i]];
            parameter.audioTimePitchAlgorithm = AVAudioTimePitchAlgorithmSpectral;
            if (!set_gains(parameter, tracks[i].gain, tracks[i].gainCount)) {
                [audio.player pause];
                return false;
            }
            [parameters addObject:parameter];
        }
        AVMutableAudioMix *mix = [AVMutableAudioMix audioMix];
        mix.inputParameters = parameters;
        item.audioMix = mix;
        return true;
    }
}

void glint_clip_audio_play(void *opaque, bool play) {
    @autoreleasepool {
        GlintClipAudio *audio = (__bridge GlintClipAudio *)opaque;
        if (play) [audio.player play];
        else [audio.player pause];
    }
}

void glint_clip_audio_volume(void *opaque, float volume) {
    GlintClipAudio *audio = (__bridge GlintClipAudio *)opaque;
    audio.player.volume = volume;
}

int64_t glint_clip_audio_clock(void *opaque) {
    GlintClipAudio *audio = (__bridge GlintClipAudio *)opaque;
    AVPlayerItem *item = audio.player.currentItem;
    if (item.status == AVPlayerItemStatusFailed) return -2;
    if (!item || item.status != AVPlayerItemStatusReadyToPlay) return -1;
    return time_ticks(audio.player.currentTime);
}

typedef bool (*ReadPcm)(void *, int64_t, uint32_t, uint32_t, const float *, size_t);

bool glint_clip_pcm(const char *path, uint32_t trackID, int64_t start, int64_t end,
    ReadPcm read, ReportError report, void *context) {
    @autoreleasepool {
        AVURLAsset *asset = open_asset(path);
        AVAssetTrack *track = nil;
        for (AVAssetTrack *candidate in [asset tracksWithMediaType:AVMediaTypeAudio]) {
            if (candidate.trackID == (CMPersistentTrackID)trackID) { track = candidate; break; }
        }
        if (!track) {
            failure(report, context, nil, @"audio track not found");
            return false;
        }
        NSError *error = nil;
        AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:asset error:&error];
        if (!reader) {
            failure(report, context, error, @"couldn't open the audio decoder");
            return false;
        }
        CMTime last = end > start ? CMTimeMinimum(ticks(end), asset.duration) : asset.duration;
        if (CMTimeCompare(last, ticks(start)) <= 0) return true;
        reader.timeRange = CMTimeRangeFromTimeToTime(ticks(start), last);
        AVAssetReaderTrackOutput *output = [[AVAssetReaderTrackOutput alloc] initWithTrack:track outputSettings:@{
            AVFormatIDKey: @(kAudioFormatLinearPCM), AVLinearPCMBitDepthKey: @32,
            AVLinearPCMIsFloatKey: @YES, AVLinearPCMIsNonInterleaved: @NO,
        }];
        if (![reader canAddOutput:output]) {
            failure(report, context, nil, @"couldn't configure the audio decoder");
            return false;
        }
        [reader addOutput:output];
        if (![reader startReading]) {
            failure(report, context, reader.error, @"couldn't start the audio decoder");
            return false;
        }
        NSMutableData *pcm = [NSMutableData data];
        for (;;) {
            CMSampleBufferRef sample = [output copyNextSampleBuffer];
            if (!sample) break;
            const AudioStreamBasicDescription *format = CMAudioFormatDescriptionGetStreamBasicDescription(CMSampleBufferGetFormatDescription(sample));
            CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample);
            size_t length = block ? CMBlockBufferGetDataLength(block) : 0;
            bool next = true;
            if (format && length && format->mChannelsPerFrame && format->mSampleRate > 0) {
                pcm.length = length;
                if (CMBlockBufferCopyDataBytes(block, 0, length, pcm.mutableBytes) != kCMBlockBufferNoErr) {
                    CFRelease(sample);
                    failure(report, context, nil, @"couldn't read the decoded audio samples");
                    return false;
                }
                next = read(context, time_ticks(CMSampleBufferGetPresentationTimeStamp(sample)), (uint32_t)format->mSampleRate,
                    format->mChannelsPerFrame, pcm.bytes, length / sizeof(float));
            }
            CFRelease(sample);
            if (!next) {
                [reader cancelReading];
                return true;
            }
        }
        if (reader.status == AVAssetReaderStatusFailed) {
            failure(report, context, reader.error, @"audio decoding failed");
            return false;
        }
        return true;
    }
}

typedef void (*ReadPath)(void *, const char *);

void glint_clip_dialog(const char *path, bool save, const char *const *extensions, size_t count, ReadPath read, void *context) {
    NSSavePanel *panel = save ? NSSavePanel.savePanel : NSOpenPanel.openPanel;
    NSMutableArray<UTType *> *types = [NSMutableArray array];
    for (size_t i = 0; i < count; ++i) {
        UTType *type = [UTType typeWithFilenameExtension:[NSString stringWithUTF8String:extensions[i]]];
        if (type) [types addObject:type];
    }
    panel.allowedContentTypes = types;
    if (path) {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:!save relativeToURL:nil];
        panel.directoryURL = save ? url.URLByDeletingLastPathComponent : url;
        if (save) panel.nameFieldStringValue = url.lastPathComponent;
    }
    if ([panel runModal] == NSModalResponseOK && panel.URL) read(context, panel.URL.fileSystemRepresentation);
}

#pragma clang diagnostic pop
