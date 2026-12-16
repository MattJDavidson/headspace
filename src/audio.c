// Core Audio owns the render thread. Only the decoder touches ExtAudioFile.
// Both sides use interleaved stereo floats at the source sample rate.
#include <AudioToolbox/AudioToolbox.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

static AudioStreamBasicDescription stereo(double rate) {
    return (AudioStreamBasicDescription){
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
        .mBytesPerPacket = 8,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = 8,
        .mChannelsPerFrame = 2,
        .mBitsPerChannel = 32,
    };
}

ExtAudioFileRef hs_decoder(const char *path, uint32_t *rate) {
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)path, strlen(path), false);
    if (!url)
        return NULL;
    ExtAudioFileRef file;
    OSStatus err = ExtAudioFileOpenURL(url, &file);
    CFRelease(url);
    if (err)
        return NULL;
    AudioStreamBasicDescription source;
    UInt32 size = sizeof(source);
    if (!ExtAudioFileGetProperty(file, kExtAudioFileProperty_FileDataFormat, &size, &source) &&
        source.mSampleRate >= 1 && source.mSampleRate <= 768000) {
        AudioStreamBasicDescription client = stereo(source.mSampleRate);
        if (!ExtAudioFileSetProperty(file, kExtAudioFileProperty_ClientDataFormat, sizeof(client), &client)) {
            *rate = source.mSampleRate;
            return file;
        }
    }
    ExtAudioFileDispose(file);
    return NULL;
}

int32_t hs_decode(ExtAudioFileRef file, float *samples, UInt32 frames) {
    AudioBufferList buffers = {1, {{2, frames * 8, samples}}};
    return ExtAudioFileRead(file, &frames, &buffers) ? -1 : (int32_t)frames;
}

typedef struct {
    AudioUnit unit;
    _Atomic float volume;
    _Atomic uint64_t read, written;
    uint32_t capacity;
    float samples[];
} Output;

// Single producer and single consumer. Publish each cursor only after the
// corresponding copy. Silence during underruns must not advance the clock.
static OSStatus render(void *context, AudioUnitRenderActionFlags *flags, const AudioTimeStamp *time, UInt32 bus,
                       UInt32 frames, AudioBufferList *data) {
    (void)flags;
    (void)time;
    (void)bus;
    Output *out = context;
    uint64_t pos = out->read, available = out->written - pos;
    float *dst = data->mBuffers[0].mData;
    float volume = out->volume;
    UInt32 count = available < frames ? (UInt32)available : frames;
    for (UInt32 i = 0; i < count; i++) {
        const float *src = out->samples + 2 * ((pos + i) % out->capacity);
        *dst++ = src[0] * volume;
        *dst++ = src[1] * volume;
    }
    memset(dst, 0, (frames - count) * 8);
    out->read = pos + count;
    return noErr;
}

void hs_close(Output *out) {
    AudioOutputUnitStop(out->unit);
    AudioUnitUninitialize(out->unit);
    AudioComponentInstanceDispose(out->unit);
    free(out);
}

Output *hs_output(uint32_t rate) {
    AudioComponentDescription desc = {kAudioUnitType_Output, kAudioUnitSubType_DefaultOutput,
                                      kAudioUnitManufacturer_Apple, 0, 0};
    AudioComponent component = AudioComponentFindNext(NULL, &desc);
    if (!component)
        return NULL;
    uint32_t frames = rate * 120 / 1000 + 1;
    Output *out = calloc(1, sizeof(Output) + frames * 8);
    if (!out)
        return NULL;
    out->capacity = frames;
    if (AudioComponentInstanceNew(component, &out->unit)) {
        free(out);
        return NULL;
    }
    AudioStreamBasicDescription format = stereo(rate);
    AURenderCallbackStruct callback = {render, out};
    if (AudioUnitSetProperty(out->unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &format,
                             sizeof(format)) ||
        AudioUnitSetProperty(out->unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &callback,
                             sizeof(callback)) ||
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

void hs_flush(Output *out) {
    AudioOutputUnitStop(out->unit);
    AudioUnitReset(out->unit, kAudioUnitScope_Global, 0);
    out->read = out->written = 0;
}

uint32_t hs_push(Output *out, const float *samples, uint32_t frames) {
    uint64_t pos = out->written;
    uint32_t room = out->capacity - (pos - out->read);
    if (frames > room)
        frames = room;
    uint32_t start = pos % out->capacity;
    uint32_t first = out->capacity - start;
    if (first > frames)
        first = frames;
    memcpy(out->samples + start * 2, samples, first * 8);
    memcpy(out->samples, samples + first * 2, (frames - first) * 8);
    out->written = pos + frames;
    return frames;
}
