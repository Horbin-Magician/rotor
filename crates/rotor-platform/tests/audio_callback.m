// Synthetic ScreenCaptureKit sample buffers. This test never opens a device.
#import "../src/audio/capture.m"
#include <assert.h>

static int received = 0;

static void verify(const void *context, uint64_t host, uint32_t rate, const float *left,
                   const float *right, size_t count, const char *error) {
    if (error) fprintf(stderr, "Audio callback failed: %s\n", error);
    assert(!error && count == 480 && rate == 48000 && host == 3000000000);
    const int channels = *(const int *)context;
    assert(left[10] == 0.25f);
    assert(right[10] == (channels == 2 ? -0.5f : 0.25f));
    received++;
}

int main(void) {
    @autoreleasepool {
        RotorAudioInput *input = [RotorAudioInput new];
        input.callback = verify;
        for (int channels = 1; channels <= 2; channels++) {
            input.context = &channels;
            for (int fp = 0; fp <= 1; fp++) {
                AVAudioFormat *fmt = [[AVAudioFormat alloc]
                    initWithCommonFormat:(fp ? AVAudioPCMFormatFloat32 : AVAudioPCMFormatInt16)
                    sampleRate:48000 channels:channels interleaved:!fp];
                AVAudioPCMBuffer *pcm = [[AVAudioPCMBuffer alloc] initWithPCMFormat:fmt frameCapacity:480];
                pcm.frameLength = 480;
                for (int j = 0; j < 480; j++) {
                    for (int ch = 0; ch < channels; ch++) {
                        if (fp) pcm.floatChannelData[ch][j] = ch ? -0.5 : 0.25;
                        else pcm.int16ChannelData[ch][j * pcm.stride] = ch ? -16384 : 8192;
                    }
                }
                CMSampleBufferRef sample = NULL;
                assert(!CMAudioSampleBufferCreateWithPacketDescriptions(NULL, NULL, false, NULL, NULL,
                    fmt.formatDescription, 480, CMTimeMake(3, 1), NULL, &sample));
                assert(!CMSampleBufferSetDataBufferFromAudioBufferList(sample, NULL, NULL, 0, pcm.audioBufferList));
                assert(!CMSampleBufferSetDataReady(sample));
                [input processAudio:sample clock:CMClockGetHostTimeClock()];
                CFRelease(sample);
            }
        }
        assert(received == 4);
    }
    return 0;
}
