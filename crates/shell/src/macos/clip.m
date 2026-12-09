#import "native.h"
#import <AVFoundation/AVFoundation.h>
#import <CoreImage/CoreImage.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

// These Objective-C APIs support the deployment target. Asset I/O runs on the editor's workers.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"

static const int32_t ticksPerSecond = 10000000;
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

bool glint_clip_probe(const char *path, ReadClip info, ReadTrack audio, ReportError report, void *context) {
    @autoreleasepool {
        AVURLAsset *asset = open_asset(path);
        AVAssetTrack *video = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        CGSize size = display_size(video);
        int64_t duration = time_ticks(asset.duration);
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
        CMTime at = kCMTimeZero;
        for (size_t i = 0; i < count; ++i) {
            CMTimeRange want = CMTimeRangeFromTimeToTime(ticks(spans[i].start), ticks(spans[i].end));
            CMTimeRange have = CMTimeRangeGetIntersection(want, source.timeRange);
            if (CMTIMERANGE_IS_VALID(have) && !CMTIMERANGE_IS_EMPTY(have)) {
                CMTime before = CMTimeSubtract(have.start, want.start);
                if (CMTimeCompare(before, kCMTimeZero) > 0) [dest insertEmptyTimeRange:CMTimeRangeMake(at, before)];
                NSError *error = nil;
                if (![dest insertTimeRange:have ofTrack:source atTime:CMTimeAdd(at, before) error:&error]) {
                    failure(report, context, error, @"couldn't add a kept range");
                    return nil;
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
    }
    return composition;
}

typedef bool (*ExportProgress)(void *, uint32_t);

uint32_t glint_clip_export(const char *path, const char *out, const GlintClipSpan *spans, size_t count,
    const uint32_t *audio, size_t audioCount, ExportProgress progress, ReportError report, void *context) {
    @autoreleasepool {
        if (!progress(context, 0)) return 0;
        AVURLAsset *asset = open_asset(path);
        AVMutableComposition *composition = make_composition(asset, spans, count, true, audio, audioCount, report, context);
        if (!composition) return 2;
        // A passthrough edit list can retain pre-roll frames at the ends of the pieces.
        AVAssetExportSession *export = [AVAssetExportSession exportSessionWithAsset:composition
            presetName:AVAssetExportPresetHighestQuality];
        if (!export || ![export.supportedFileTypes containsObject:AVFileTypeMPEG4]) {
            failure(report, context, nil, @"this video can't be exported as mp4");
            return 2;
        }
        export.outputURL = [NSURL fileURLWithFileSystemRepresentation:out isDirectory:NO relativeToURL:nil];
        export.outputFileType = AVFileTypeMPEG4;
        export.videoComposition = [AVMutableVideoComposition videoCompositionWithPropertiesOfAsset:composition];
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

static void dialog_types(NSSavePanel *panel, bool save) {
    NSMutableArray<UTType *> *types = [NSMutableArray array];
    NSArray<NSString *> *exts = save ? @[@"mp4"] : @[@"mp4", @"mov", @"m4v"];
    for (NSString *ext in exts) {
        UTType *type = [UTType typeWithFilenameExtension:ext];
        if (type) [types addObject:type];
    }
    panel.allowedContentTypes = types;
}

typedef void (*ReadPath)(void *, const char *);

void glint_clip_dialog(const char *path, bool save, ReadPath read, void *context) {
    NSSavePanel *panel = save ? NSSavePanel.savePanel : NSOpenPanel.openPanel;
    dialog_types(panel, save);
    if (path) {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:!save relativeToURL:nil];
        panel.directoryURL = save ? url.URLByDeletingLastPathComponent : url;
        if (save) panel.nameFieldStringValue = url.lastPathComponent;
    }
    if ([panel runModal] == NSModalResponseOK && panel.URL) read(context, panel.URL.fileSystemRepresentation);
}

#pragma clang diagnostic pop
