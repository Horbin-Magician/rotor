#import <AVFoundation/AVFoundation.h>

// Returned at +1 for Retained::from_raw in video/macos.rs.
void *rotor_mp4_audio_input(AVAssetWriter *writer, uint32_t rate, uint32_t bitrate) {
    NSDictionary *settings = @{
        AVFormatIDKey: @(kAudioFormatMPEG4AAC),
        AVSampleRateKey: @(rate),
        AVNumberOfChannelsKey: @2,
        AVEncoderBitRateKey: @(bitrate),
    };
    AVAssetWriterInput *input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeAudio
                                                                  outputSettings:settings];
    if (!input || ![writer canAddInput:input]) return NULL;
    input.expectsMediaDataInRealTime = NO;
    [writer addInput:input];
    return (__bridge_retained void *)input;
}

bool rotor_mp4_append_audio(AVAssetWriterInput *input, const int16_t *pcm, size_t frames,
                            int64_t firstFrame, int32_t rate) {
    AudioStreamBasicDescription desc = {
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        .mBytesPerPacket = 4,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = 4,
        .mChannelsPerFrame = 2,
        .mBitsPerChannel = 16,
    };
    CMAudioFormatDescriptionRef format = NULL;
    CMBlockBufferRef data = NULL;
    CMSampleBufferRef sample = NULL;
    size_t bytes = frames * desc.mBytesPerFrame;
    // AVAssetWriter can retain the sample after append returns. Copy PCM into
    // CoreMedia-owned storage before the Rust mixer reuses its scratch buffer.
    bool ok = CMAudioFormatDescriptionCreate(NULL, &desc, 0, NULL, 0, NULL, NULL, &format) == noErr
        && CMBlockBufferCreateWithMemoryBlock(NULL, NULL, bytes, NULL, NULL, 0, bytes, 0, &data) == noErr
        && CMBlockBufferReplaceDataBytes(pcm, data, 0, bytes) == noErr
        && CMAudioSampleBufferCreateReadyWithPacketDescriptions(NULL, data, format, frames,
            CMTimeMake(firstFrame, rate), NULL, &sample) == noErr
        && [input appendSampleBuffer:sample];
    if (sample) CFRelease(sample);
    if (data) CFRelease(data);
    if (format) CFRelease(format);
    return ok;
}
