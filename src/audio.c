// Only the decoder touches ExtAudioFile. Its output is interleaved stereo
// float PCM at the source sample rate.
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

// The default output unit follows the system device and handles rate conversion.
// The render callback never locks, allocates or calls back into the player.
typedef struct {
    AudioUnit unit;
    uint32_t capacity, history;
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
        data->mBuffers[0].mDataByteSize < frames * 2ULL * sizeof(float))
        return kAudio_ParamError;
    uint64_t pos = out->read, available = out->written - pos;
    UInt32 count = available < frames ? (UInt32)available : frames;
    float *dst = data->mBuffers[0].mData;
    float volume = out->volume;
    uint32_t start = pos % out->capacity;
    uint32_t first = out->capacity - start;
    if (first > count)
        first = count;
    // At most two contiguous spans. Keep modulo out of both sample loops.
    const float *src = out->samples + 2 * start;
    for (uint32_t i = 0; i < 2 * first; ++i)
        dst[i] = src[i] * volume;
    dst += 2 * first;
    for (uint32_t i = 0; i < 2 * (count - first); ++i)
        dst[i] = out->samples[i] * volume;
    memset(dst + 2 * (count - first), 0, (frames - count) * 2 * sizeof(float));
    out->read = pos + count;
    return noErr;
}

void hs_close(Output *out) {
    AudioOutputUnitStop(out->unit);
    AudioUnitUninitialize(out->unit);
    AudioComponentInstanceDispose(out->unit);
    free(out);
}

Output *hs_output(uint32_t rate, uint32_t history) {
    if (!rate || rate > 768000 || history > 768000)
        return NULL;
    AudioComponentDescription desc = {kAudioUnitType_Output, kAudioUnitSubType_DefaultOutput,
                                      kAudioUnitManufacturer_Apple, 0, 0};
    AudioComponent component = AudioComponentFindNext(NULL, &desc);
    if (!component)
        return NULL;
    // Reserve an extra FFT window behind the read cursor. The UI can inspect
    // those frames in place, even when all 120 ms ahead of it are queued.
    uint32_t frames = rate * 120 / 1000 + 1 + history;
    Output *out = calloc(1, sizeof(Output) + frames * 2 * sizeof(float));
    if (!out)
        return NULL;
    out->capacity = frames;
    out->history = history;
    if (AudioComponentInstanceNew(component, &out->unit)) {
        free(out);
        return NULL;
    }
    AudioStreamBasicDescription pcm = stereo(rate);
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
    err = AudioUnitReset(out->unit, kAudioUnitScope_Global, 0);
    if (err)
        return err;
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
    size_t stride = 2 * sizeof(float);
    memcpy(out->samples + start * 2, samples, first * stride);
    memcpy(out->samples, samples + first * 2, (frames - first) * stride);
    out->written = pos + frames;
    return frames;
}

// The producer holds Worker.state throughout this read. The render thread
// only reads samples, so the history at this snapshot cannot be overwritten.
void hs_samples(Output *out, float *mono, size_t count) {
    uint64_t end = out->read;
    size_t n = count < out->history ? count : out->history;
    if (n > end)
        n = end;
    memset(mono, 0, (count - n) * sizeof(float));
    mono += count - n;
    size_t start = (end - n) % out->capacity;
    size_t first = out->capacity - start;
    if (first > n)
        first = n;
    const float *src = out->samples + 2 * start;
    for (size_t i = 0; i < first; ++i)
        mono[i] = (src[2 * i] + src[2 * i + 1]) * 0.5f;
    for (size_t i = 0; i < n - first; ++i)
        mono[first + i] = (out->samples[2 * i] + out->samples[2 * i + 1]) * 0.5f;
}
