// Each run is a new process. Keep the requested resources live through sampling.
#include <unistd.h>
#include <malloc/malloc.h>
#ifdef BARE
int main(void) { pause(); }
#elif defined(HAL)
#include <CoreAudio/CoreAudio.h>
#include <assert.h>
#include <string.h>
static OSStatus silentDevice(AudioDeviceID device, const AudioTimeStamp *now, const AudioBufferList *input,
                             const AudioTimeStamp *inTime, AudioBufferList *output,
                             const AudioTimeStamp *outTime, void *context) {
    for (UInt32 i = 0; i < output->mNumberBuffers; i++) {
        AudioBuffer *b = &output->mBuffers[i];
        if (b->mData)
            memset(b->mData, 0, b->mDataByteSize);
    }
    return noErr;
}

int main(void) {
    AudioObjectPropertyAddress key = {kAudioHardwarePropertyDefaultOutputDevice,
                                      kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
    AudioDeviceID device;
    UInt32 size = sizeof(device);
    assert(!AudioObjectGetPropertyData(kAudioObjectSystemObject, &key, 0, NULL, &size, &device));
    AudioDeviceIOProcID io;
    assert(!AudioDeviceCreateIOProcID(device, silentDevice, NULL, &io));
    assert(!AudioDeviceStart(device, io));
    pause();
}
#else
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#ifdef MEDIA
#import <MediaPlayer/MediaPlayer.h>
#endif
#ifdef AV
#import <AVFoundation/AVFoundation.h>
#endif
#ifdef AUDIO
#import <AudioToolbox/AudioToolbox.h>
static OSStatus silence(void *ctx, AudioUnitRenderActionFlags *flags, const AudioTimeStamp *ts,
                        UInt32 bus, UInt32 n, AudioBufferList *data) {
    for (int i = 0; i < data->mNumberBuffers; i++)
        memset(data->mBuffers[i].mData, 0, data->mBuffers[i].mDataByteSize);
    return noErr;
}
static void queueSilence(void *ctx, AudioQueueRef q, AudioQueueBufferRef buf) {
    memset(buf->mAudioData, 0, buf->mAudioDataByteSize = buf->mAudioDataBytesCapacity);
    assert(!AudioQueueEnqueueBuffer(q, buf, 0, NULL));
}
static void output(bool queue) {
    AudioStreamBasicDescription pcm = {44100, kAudioFormatLinearPCM, kAudioFormatFlagsNativeFloatPacked,
                                       8, 1, 8, 2, 32, 0};
    if (queue) {
        AudioQueueRef q;
        assert(!AudioQueueNewOutput(&pcm, queueSilence, NULL, NULL, NULL, 0, &q));
        for (int i = 0; i < 3; i++) {
            AudioQueueBufferRef buf;
            assert(!AudioQueueAllocateBuffer(q, 1764 * 8, &buf));
            queueSilence(NULL, q, buf);
        }
        assert(!AudioQueueStart(q, NULL));
        return;
    }
    AudioComponentDescription desc = {kAudioUnitType_Output, kAudioUnitSubType_DefaultOutput,
                                      kAudioUnitManufacturer_Apple};
    AudioUnit unit;
    assert(!AudioComponentInstanceNew(AudioComponentFindNext(NULL, &desc), &unit));
    AURenderCallbackStruct cb = {silence, NULL};
    assert(!AudioUnitSetProperty(unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &pcm, sizeof(pcm)));
    assert(!AudioUnitSetProperty(unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, sizeof(cb)));
    assert(!AudioUnitInitialize(unit));
    assert(!AudioOutputUnitStart(unit));
}
#endif

@interface DrawView : NSView
@end
@implementation DrawView
- (void)drawRect:(NSRect)dirty {
    [NSColor.greenColor set];
    NSRectFill(NSMakeRect(200, 150, 216, 159));
}
@end

// Same head-sized two-colour pattern, two read-only source formats. The
// indexed case is intentionally optimistic (the real head has 4901 colours).
static CGImageRef pattern(bool indexed) {
    enum { w = 234, h = 394 };
    static const uint32_t rgba[w*h] = {[0 ... w*h/2-1] = 0xff00ff00, [w*h/2 ... w*h-1] = 0xff000000};
    static const uint8_t indices[w*h] = {[0 ... w*h/2-1] = 1};
    static const uint8_t palette[] = {0, 0, 0, 0, 255, 0};
    CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
    CGColorSpaceRef space = indexed ? CGColorSpaceCreateIndexed(rgb, 1, palette) : CGColorSpaceRetain(rgb);
    size_t stride = indexed ? w : 4*w;
    const void *data = indexed ? (const void *)indices : (const void *)rgba;
    CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, data, stride*h, NULL);
    CGBitmapInfo flags = (CGBitmapInfo)(indexed ? kCGImageAlphaNone : kCGImageAlphaPremultipliedLast);
    CGImageRef image = CGImageCreate(w, h, 8, indexed ? 8 : 32, stride, space, flags, provider, NULL, false,
                                     kCGRenderingIntentDefault);
    CGDataProviderRelease(provider);
    CGColorSpaceRelease(space);
    CGColorSpaceRelease(rgb);
    assert(image);
    return image;
}

int main(int argc, char **argv) {
    const char *mode = argv[1];
#define has(flag) (strstr(mode, flag) != NULL)
    if (has("link")) pause();
    @autoreleasepool {
        if (has("app") || has("win")) {
            [NSApplication sharedApplication];
            [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        }
        if (has("win")) {
            NSRect frame = NSMakeRect(10, 50, 760, 394);
            NSWindow *w = [[NSWindow alloc] initWithContentRect:frame styleMask:NSWindowStyleMaskBorderless
                                                       backing:NSBackingStoreBuffered defer:NO];
            w.opaque = NO;
            w.hasShadow = NO;
            w.backgroundColor = NSColor.clearColor;
            NSView *v = has("draw") ? [DrawView new] : [NSView new];
            if (has("layer")) {
                v.layer = [CALayer layer];
                v.wantsLayer = YES;
                int count = has("nine") ? 9 : 1;
                for (int i = 0; i < count; i++) {
                    CALayer *part = [CALayer layer];
                    part.frame = CGRectMake(200+i, 150+i, 216, 159);
                    part.backgroundColor = NSColor.greenColor.CGColor;
                    if (has("rgba") || has("indexed")) {
                        CGImageRef image = pattern(has("indexed"));
                        part.frame = CGRectMake(261, 0, 234, 394);
                        part.contents = (__bridge id)image;
                        CGImageRelease(image);
                    }
                    [v.layer addSublayer:part];
                }
            }
            w.contentView = v;
            [w orderFront:nil];
        }
        if (has("bitmap")) {
            static const uint8_t glyph[] = {17,17,17,31,17,17,17};
            static volatile uint32_t pixels[216*36];
            for (int i = 0; i < 10; i++)
                for (int y = 0; y < 7; y++)
                    for (int x = 0; x < 5; x++)
                        pixels[y*216+i*6+x] = glyph[y] & (1<<x) ? 0xff00ff00 : 0;
        }
        if (has("text")) {
            CTFontRef f = CTFontCreateWithName(CFSTR("Verdana"), 10.5, NULL);
            NSAttributedString *s = [[NSAttributedString alloc] initWithString:@"Press play"
                attributes:@{NSFontAttributeName:(__bridge id)f}];
            CTLineRef line = CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)s);
            CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
            CGContextRef c = CGBitmapContextCreate(NULL, 216, 36, 8, 0, space,
                                                  (CGBitmapInfo)kCGImageAlphaPremultipliedLast);
            CTLineDraw(line, c);
            CGContextRelease(c);
            CGColorSpaceRelease(space);
            CFRelease(line);
            CFRelease(f);
        }
        if (has("image")) {
            NSURL *url = [NSURL fileURLWithPath:@"skin/head.bmp"];
            CGImageSourceRef s = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
            CGImageRef img = CGImageSourceCreateThumbnailAtIndex(s, 0, (__bridge CFDictionaryRef)@{
                (__bridge id)kCGImageSourceCreateThumbnailFromImageAlways:@YES,
                (__bridge id)kCGImageSourceThumbnailMaxPixelSize:@216});
            assert(img);
            CGImageRelease(img);
            CFRelease(s);
        }
#ifdef MEDIA
        if (has("keys")) {
            [MPRemoteCommandCenter.sharedCommandCenter.playCommand addTargetWithHandler:
                ^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent *event) { return MPRemoteCommandHandlerStatusSuccess; }];
        }
        if (has("now")) {
            MPNowPlayingInfoCenter.defaultCenter.nowPlayingInfo = @{MPMediaItemPropertyTitle:@"Tone",
                MPNowPlayingInfoPropertyPlaybackRate:@1, MPMediaItemPropertyPlaybackDuration:@75};
            MPNowPlayingInfoCenter.defaultCenter.playbackState = MPNowPlayingPlaybackStatePlaying;
        }
#endif
#ifdef AUDIO
        if (has("decode")) {
            NSURL *url = [NSURL fileURLWithPath:@(argv[2])];
            ExtAudioFileRef file;
            assert(!ExtAudioFileOpenURL((__bridge CFURLRef)url, &file));
            AudioStreamBasicDescription pcm = {44100, kAudioFormatLinearPCM, kAudioFormatFlagsNativeFloatPacked,
                                               8, 1, 8, 2, 32, 0};
            assert(!ExtAudioFileSetProperty(file, kExtAudioFileProperty_ClientDataFormat, sizeof(pcm), &pcm));
            float samples[2048];
            AudioBufferList buffers = {1, {{2, sizeof(samples), samples}}};
            UInt32 frames = 1024;
            for (int i = 0; i < 40; i++)
                assert(!ExtAudioFileRead(file, &frames, &buffers) && frames);
        }
        if (has("queue") || has("unit")) output(has("queue"));
#endif
#ifdef AV
        if (has("av")) {
            static AVAudioPlayer *audio;
            audio = [[AVAudioPlayer alloc] initWithContentsOfURL:[NSURL fileURLWithPath:@(argv[2])] error:nil];
            audio.volume = 0;
            assert([audio play]);
        }
#endif
        if (has("trim"))
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                malloc_zone_pressure_relief(NULL, 0);
            });
    }
    if (has("manual")) {
        [CATransaction flush];
        for (;;) {
            @autoreleasepool {
                NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:NSDate.distantFuture
                                                   inMode:NSDefaultRunLoopMode dequeue:YES];
                if (e) [NSApp sendEvent:e];
                [NSApp updateWindows];
            }
        }
    }
    if (NSApp && !has("init")) [NSApp run];
    CFRunLoopRunInMode(kCFRunLoopDefaultMode, 30, false);
    pause();
}
#endif
