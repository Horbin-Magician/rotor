// ScreenCaptureKit owns its asynchronous callbacks. Serialize callback delivery
// with cancellation so Rust can immediately free the receiver on mute or stop.
#import <AVFoundation/AVFoundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>

typedef void (*RotorCallback)(const void *, uint64_t, uint32_t, const float *,
                              const float *, size_t, const char *);

static uint64_t nanoseconds(CMTime time) {
    return CMTimeConvertScale(time, 1000000000, kCMTimeRoundingMethod_Default).value;
}

uint64_t rotor_audio_host_ns(void) {
    return nanoseconds(CMClockGetTime(CMClockGetHostTimeClock()));
}

@interface RotorAudioInput : NSObject <SCStreamOutput, SCStreamDelegate>
@property(nonatomic) const void *context;
@property(nonatomic) RotorCallback callback;
@property(nonatomic, strong) SCStream *stream;
@property(nonatomic, strong) AVAudioConverter *converter;
@end

@implementation RotorAudioInput
- (void)fail:(NSString *)message {
    @synchronized (self) {
        if (_callback) _callback(_context, 0, 0, NULL, NULL, 0, message.UTF8String);
    }
}

- (void)openDisplay:(uint32_t)displayID microphone:(BOOL)mic {
    @synchronized (self) {
        if (!_callback) return;
    }
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES
                                              onScreenWindowsOnly:YES
                                                completionHandler:^(SCShareableContent *content, NSError *error) {
        SCDisplay *display = nil;
        for (SCDisplay *candidate in content.displays) {
            if (candidate.displayID == displayID) {
                display = candidate;
                break;
            }
        }
        if (!display) {
            [self fail:error.localizedDescription ?: @"Recording display unavailable"];
            return;
        }
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
        SCStreamConfiguration *config = [SCStreamConfiguration new];
        // Video still comes from the native region capturer. Subscribe to just
        // one audio output so either input can be released independently.
        config.width = config.height = 16;
        config.minimumFrameInterval = CMTimeMake(1, 1);
        config.capturesAudio = !mic;
        config.captureMicrophone = mic;
        config.excludesCurrentProcessAudio = YES;
        config.sampleRate = 48000;
        config.channelCount = 2;
        SCStreamOutputType type = mic ? SCStreamOutputTypeMicrophone : SCStreamOutputTypeAudio;
        SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:self];
        dispatch_queue_t queue = dispatch_queue_create("cc.fluctus.rotor.audio", DISPATCH_QUEUE_SERIAL);
        NSError *failure = nil;
        if (![stream addStreamOutput:self type:type sampleHandlerQueue:queue error:&failure]) {
            [self fail:failure.localizedDescription ?: @"Cannot attach audio output"];
            return;
        }
        @synchronized (self) {
            if (!self.callback) return;
            self.stream = stream;
        }
        [stream startCaptureWithCompletionHandler:^(NSError *startError) {
            if (startError) {
                [self fail:startError.localizedDescription];
                return;
            }
            @synchronized (self) {
                if (self.callback) {
                    self.callback(self.context, 0, 0, NULL, NULL, 0, NULL);
                    return;
                }
            }
            // Cancellation can race the asynchronous start.
            [stream stopCaptureWithCompletionHandler:nil];
        }];
    }];
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    [self fail:error.localizedDescription];
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)buffer
        ofType:(SCStreamOutputType)type {
    @autoreleasepool {
        [self processAudio:buffer clock:stream.synchronizationClock];
    }
}

- (void)processAudio:(CMSampleBufferRef)buffer clock:(CMClockRef)clock {
    if (!CMSampleBufferDataIsReady(buffer)) return;
    CMItemCount count = CMSampleBufferGetNumSamples(buffer);
    if (count <= 0) return;
    CMTime pts = CMSampleBufferGetPresentationTimeStamp(buffer);
    if (clock) pts = CMSyncConvertTime(pts, clock, CMClockGetHostTimeClock());
    if (!CMTIME_IS_NUMERIC(pts) || pts.value < 0) {
        [self fail:@"Invalid audio timestamp"];
        return;
    }
    // The microphone delivers its native layout regardless of the stream's
    // channelCount and sampleRate. Normalize layout but retain its actual rate.
    AVAudioFormat *format = [[AVAudioFormat alloc]
        initWithCMAudioFormatDescription:CMSampleBufferGetFormatDescription(buffer)];
    if (!format || !format.channelCount || format.sampleRate < 8000 ||
        format.sampleRate > 384000 || count > format.sampleRate) {
        [self fail:@"Unsupported audio format"];
        return;
    }
    __attribute__((objc_precise_lifetime)) AVAudioPCMBuffer *pcm = [[AVAudioPCMBuffer alloc] initWithPCMFormat:format frameCapacity:(uint32_t)count];
    // CoreMedia validates mDataByteSize, which is initially zero even with
    // non-zero frameCapacity. Publish the destination length before copying.
    pcm.frameLength = (uint32_t)count;
    OSStatus status = pcm ? CMSampleBufferCopyPCMDataIntoAudioBufferList(
        buffer, 0, (int32_t)count, pcm.mutableAudioBufferList) : memFullErr;
    if (status != noErr) {
        [self fail:[NSString stringWithFormat:@"Cannot read captured audio (%d)", (int)status]];
        return;
    }
    if (!format.isStandard) {
        if (![_converter.inputFormat isEqual:format]) {
            AVAudioFormat *out = [[AVAudioFormat alloc] initStandardFormatWithSampleRate:format.sampleRate
                                                                              channels:format.channelCount];
            _converter = [[AVAudioConverter alloc] initFromFormat:format toFormat:out];
        }
        AVAudioPCMBuffer *converted = _converter ? [[AVAudioPCMBuffer alloc]
            initWithPCMFormat:_converter.outputFormat frameCapacity:pcm.frameLength] : nil;
        NSError *error = nil;
        if (!converted || ![_converter convertToBuffer:converted fromBuffer:pcm error:&error]) {
            [self fail:error.localizedDescription ?: @"Cannot convert captured audio"];
            return;
        }
        pcm = converted;
    }
    float *const *channels = pcm.floatChannelData;
    if (!channels || !pcm.frameLength) return;
    @synchronized (self) {
        if (_callback) _callback(_context, nanoseconds(pts), (uint32_t)format.sampleRate,
                                 channels[0], channels[format.channelCount > 1 ? 1 : 0],
                                 pcm.frameLength, NULL);
    }
}
@end

void *rotor_audio_start(bool mic, uint32_t display, const void *context, RotorCallback callback) {
    @autoreleasepool {
        RotorAudioInput *input = [RotorAudioInput new];
        input.context = context;
        input.callback = callback;
        if (mic) {
            if (![NSBundle.mainBundle objectForInfoDictionaryKey:@"NSMicrophoneUsageDescription"]) {
                [input fail:@"Microphone permission description missing"];
            } else {
                [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) {
                    if (granted) [input openDisplay:display microphone:YES];
                    else [input fail:@"Microphone access denied"];
                }];
            }
        } else {
            [input openDisplay:display microphone:NO];
        }
        return (__bridge_retained void *)input;
    }
}

void rotor_audio_stop(void *handle) {
    @autoreleasepool {
        RotorAudioInput *input = (__bridge_transfer RotorAudioInput *)handle;
        SCStream *stream;
        @synchronized (input) {
            input.callback = NULL;
            input.context = NULL;
            stream = input.stream;
            input.stream = nil;
        }
        [stream stopCaptureWithCompletionHandler:nil];
    }
}
