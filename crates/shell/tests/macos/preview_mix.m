#import <MediaToolbox/MediaToolbox.h>

static BOOL rejectTap;

static OSStatus create_tap(CFAllocatorRef allocator, const MTAudioProcessingTapCallbacks *callbacks,
    MTAudioProcessingTapCreationFlags flags, MTAudioProcessingTapRef *tap) {
    if (rejectTap) return -50;
    return MTAudioProcessingTapCreate(allocator, callbacks, flags, tap);
}

#define MTAudioProcessingTapCreate create_tap
#import "../../src/macos/clip.m"
#undef MTAudioProcessingTapCreate

int main(void) {
    @autoreleasepool {
        AVMutableComposition *composition = [AVMutableComposition composition];
        for (size_t i = 0; i < 2; ++i) {
            [composition addMutableTrackWithMediaType:AVMediaTypeAudio preferredTrackID:kCMPersistentTrackID_Invalid];
        }
        AVPlayerItem *item = [AVPlayerItem playerItemWithAsset:composition];
        GlintClipAudio *audio = [GlintClipAudio new];
        audio.player = [AVPlayer playerWithPlayerItem:item];
        void *player = (__bridge void *)audio;
        GlintGain mute = {0, 10000000, 0, 0};
        GlintGain boost = {0, 10000000, 2, 2};
        GlintSound sounds[] = {{.gain = &mute, .gainCount = 1}, {.gain = &boost, .gainCount = 1}};

        rejectTap = YES;
        NSCAssert(!glint_clip_audio_mix(player, sounds, 2), @"a failed boost must be reported");
        NSCAssert(!item.audioMix && audio.player.rate == 0, @"the player must stay paused without a complete mix");

        rejectTap = NO;
        NSCAssert(glint_clip_audio_mix(player, sounds, 2), @"a successful retry must install the mix");
        NSCAssert(item.audioMix.inputParameters.count == 2, @"the retry must keep both tracks in the mix");
        NSCAssert(item.audioMix.inputParameters[1].audioTapProcessor, @"the boosted track must have its tap");
    }
    return 0;
}
