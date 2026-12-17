// The default output unit follows the system device and handles rate conversion.
// The decoder and the UI share a mutex on the Rust side. The render callback
// never takes it, allocates, or calls back into the player.
#include <AudioToolbox/AudioToolbox.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    AudioUnit unit;
    uint32_t channels, capacity, history;
    _Atomic float volume;
    _Atomic uint64_t read, written;
    float samples[];
} Output;

// One producer, one consumer. Publish each cursor only after copying. An
// underrun contributes silence, but does not advance the position in the file.
static OSStatus render(void *context, AudioUnitRenderActionFlags *flags, const AudioTimeStamp *time, UInt32 bus,
                       UInt32 frames, AudioBufferList *data) {
    (void)flags;
    (void)time;
    (void)bus;
    Output *out = context;
    if (!data || data->mNumberBuffers != 1 || !data->mBuffers[0].mData ||
        data->mBuffers[0].mDataByteSize < frames * out->channels * sizeof(float))
        return kAudio_ParamError;
    uint64_t pos = out->read, available = out->written - pos;
    UInt32 count = available < frames ? (UInt32)available : frames;
    float *dst = data->mBuffers[0].mData;
    float volume = out->volume;
    for (UInt32 i = 0; i < count; i++) {
        const float *src = out->samples + ((pos + i) % out->capacity) * out->channels;
        for (UInt32 ch = 0; ch < out->channels; ch++)
            *dst++ = src[ch] * volume;
    }
    memset(dst, 0, (frames - count) * out->channels * sizeof(float));
    out->read = pos + count;
    return noErr;
}

void hs_close(Output *out) {
    AudioOutputUnitStop(out->unit);
    AudioUnitUninitialize(out->unit);
    AudioComponentInstanceDispose(out->unit);
    free(out);
}

Output *hs_output(uint32_t rate, uint32_t channels, uint32_t history) {
    if (!rate || rate > 768000 || !channels || channels > 32)
        return NULL;
    AudioComponentDescription desc = {kAudioUnitType_Output, kAudioUnitSubType_DefaultOutput,
                                      kAudioUnitManufacturer_Apple, 0, 0};
    AudioComponent component = AudioComponentFindNext(NULL, &desc);
    if (!component)
        return NULL;
    // Reserve an extra FFT window behind the read cursor. The UI can inspect
    // those frames in place, even when all 120 ms ahead of it are queued.
    uint32_t frames = rate * 120 / 1000 + 1 + history;
    Output *out = calloc(1, sizeof(Output) + frames * channels * sizeof(float));
    if (!out)
        return NULL;
    out->channels = channels;
    out->capacity = frames;
    out->history = history;
    if (AudioComponentInstanceNew(component, &out->unit)) {
        free(out);
        return NULL;
    }
    AudioStreamBasicDescription pcm = {
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
        .mBytesPerPacket = channels * sizeof(float),
        .mFramesPerPacket = 1,
        .mBytesPerFrame = channels * sizeof(float),
        .mChannelsPerFrame = channels,
        .mBitsPerChannel = 32,
    };
    AURenderCallbackStruct cb = {render, out};
    if (AudioUnitSetProperty(out->unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &pcm, sizeof(pcm)) ||
        AudioUnitSetProperty(out->unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, sizeof(cb)) ||
        AudioUnitInitialize(out->unit)) {
        hs_close(out);
        return NULL;
    }
    return out;
}

void hs_volume(Output *out, float volume) {
    out->volume = volume;
}

uint64_t hs_heard(Output *out) {
    return out->read;
}

int32_t hs_play(Output *out, bool playing) {
    return playing ? AudioOutputUnitStart(out->unit) : AudioOutputUnitStop(out->unit);
}

int32_t hs_flush(Output *out) {
    OSStatus err = AudioOutputUnitStop(out->unit);
    if (err)
        return err;
    AudioUnitReset(out->unit, kAudioUnitScope_Global, 0);
    out->read = out->written = 0;
    return noErr;
}

uint32_t hs_push(Output *out, const float *samples, uint32_t frames) {
    uint64_t pos = out->written;
    uint32_t room = out->capacity - out->history - (pos - out->read);
    if (frames > room)
        frames = room;
    uint32_t start = pos % out->capacity;
    uint32_t first = out->capacity - start;
    if (first > frames)
        first = frames;
    size_t stride = out->channels * sizeof(float);
    memcpy(out->samples + start * out->channels, samples, first * stride);
    memcpy(out->samples, samples + first * out->channels, (frames - first) * stride);
    out->written = pos + frames;
    return frames;
}

void hs_samples(Output *out, float *mono, size_t count) {
    uint64_t end = out->read;
    for (size_t i = 0; i < count; i++) {
        size_t back = count - i;
        float sum = 0;
        if (back <= end && back <= out->history) {
            const float *frame = out->samples + ((end - back) % out->capacity) * out->channels;
            for (uint32_t ch = 0; ch < out->channels; ch++)
                sum += frame[ch];
        }
        mono[i] = sum / out->channels;
    }
}
