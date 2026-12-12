#import "native.h"
#import <AVFoundation/AVFoundation.h>

typedef void (^GlintMovieFinished)(NSString *error, uint32_t duration);

@interface GlintMovie : NSObject <SCStreamOutput>
- (instancetype)initWithURL:(NSURL *)url
              configuration:(SCStreamConfiguration *)configuration
                    options:(GlintRecordingOptions)options
                      error:(NSError **)error;
- (BOOL)attach:(SCStream *)stream error:(NSError **)error;
- (BOOL)attachAudio:(SCStream *)stream name:(NSString *)name error:(NSError **)error;
- (void)key:(NSString *)key;
- (void)pause:(BOOL)pause;
- (void)refreshVideo:(CMSampleBufferRef)sample from:(SCStream *)stream;
- (void)finish:(GlintMovieFinished)done;
- (void)discard;
@end
