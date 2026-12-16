#import <mach/mach.h>
#import <AudioToolbox/AudioToolbox.h>
extern void micro(void), pause_playback(void);
extern uint64_t waits(void);
extern double live_position(bool);
void present_screen(void) {
    static uint8_t pixels[216 * 159 * 4];
    hs_present(ScreenLayer, pixels, 216, 159, 270, 59);
}

static task_power_info_data_t power_info(void) {
    task_power_info_data_t data;
    mach_msg_type_number_t count = TASK_POWER_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_POWER_INFO, (task_info_t)&data, &count) != KERN_SUCCESS)
        abort();
    return data;
}

static void bench_start(void) {
    setbuf(stdout, NULL);
    puts("paint");
    if (!strcmp(getenv("BENCH"), "startup"))
        exit(0);
    if (!strcmp(getenv("BENCH"), "micro")) {
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        micro();
        [CATransaction commit];
        // Exercise the real click-through state machine without moving the pointer.
        [player trackPoint:NSMakePoint(1, 1)];
        if (!player.window.ignoresMouseEvents || !player.throughTimer) abort();
        printf("stationary click-through polling %.2f Hz\n", 1. / player.throughTimer.timeInterval);
        [player trackPoint:NSMakePoint(346, 43)];
        if (player.window.ignoresMouseEvents || player.throughTimer) abort();
        exit(0);
    }
    static id activity __attribute__((used));
    activity = [NSProcessInfo.processInfo beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep
                                                           reason:@"Headspace playback benchmark"];
    if (!activity) abort();
    NSString *path = [@(getenv("HOME")) stringByAppendingPathComponent:@"live.mp3"];
    [player openURLs:@[[NSURL fileURLWithPath:path]]];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        double pos = live_position(true);
        int start = frames;
        uint64_t prev = waits();
        task_power_info_data_t info = power_info();
        double t = CACurrentMediaTime();
        clock_t cpu = clock();
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            double busy = (clock()-cpu)/(double)CLOCKS_PER_SEC;
            double dt = CACurrentMediaTime()-t;
            task_power_info_data_t end = power_info();
            double audio = live_position(false)-pos;
            printf("preset %zu CPU %.3f%% interrupts/s %.2f idle/s %.2f fps %.2f audio %.3f / %.3f\n",
                   hs_options().viz, 100*busy/dt, (end.task_interrupt_wakeups-info.task_interrupt_wakeups)/dt,
                   (end.task_platform_idle_wakeups-info.task_platform_idle_wakeups)/dt,
                   (frames-start)/dt, audio, dt);
            printf("decoder waits/s %.2f\n", (waits()-prev)/dt);
            if (fabs(audio-dt) > 0.2) exit(1);
            if (hs_options().viz != 5) exit(0);
            pause_playback();
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                double pauseTime = CACurrentMediaTime();
                uint64_t paused = waits();
                task_power_info_data_t begin = power_info();
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 4*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                    double elapsed = CACurrentMediaTime() - pauseTime;
                    printf("paused waits/s %.2f interrupts/s %.2f\n", (waits()-paused)/elapsed,
                           (power_info().task_interrupt_wakeups-begin.task_interrupt_wakeups)/elapsed);
                    exit(0);
                });
            });
        });
    });
}

static int compare(const void *a, const void *b) {
    return (*(double *)a > *(double *)b) - (*(double *)a < *(double *)b);
}

void native(const char *path) {
    NSURL *url = [NSURL fileURLWithPath:@(path)];
    double decode[7], seek[7];
    float pcm[8192];
    int i = 0;
    for (int rep = -1; rep < 7; ++rep) {
        double start = CACurrentMediaTime();
        ExtAudioFileRef file;
        OSStatus err = ExtAudioFileOpenURL((__bridge CFURLRef)url, &file);
        if (err) {printf("ExtAudioFile open error %d\n", (int)err); return;}
        AudioStreamBasicDescription fmt = {44100, kAudioFormatLinearPCM, kAudioFormatFlagsNativeFloatPacked,
                                            8, 1, 8, 2, 32, 0};
        if (ExtAudioFileSetProperty(file, kExtAudioFileProperty_ClientDataFormat, sizeof(fmt), &fmt)) abort();
        UInt32 n, total = 0;
        AudioBufferList buf = {1, {{2, sizeof(pcm), pcm}}};
        do {
            n = 4096;
            buf.mBuffers[0].mDataByteSize = sizeof(pcm);
            if (ExtAudioFileRead(file, &n, &buf)) abort();
            total += n;
        } while (n);
        if (total < 11 * 44100) abort();
        if (rep >= 0) decode[rep] = (CACurrentMediaTime()-start)*1e6;
        start = CACurrentMediaTime();
        for (int j = 0; j < 30; ++j) {
            i = (i+7)%11;
            n = 1024;
            buf.mBuffers[0].mDataByteSize = sizeof(pcm);
            if (ExtAudioFileSeek(file, (i+0.3)*44100) || ExtAudioFileRead(file, &n, &buf) || !n) abort();
        }
        if (rep >= 0) seek[rep] = (CACurrentMediaTime()-start)*1e6/30;
        ExtAudioFileDispose(file);
    }
    qsort(decode, 7, sizeof(double), compare);
    qsort(seek, 7, sizeof(double), compare);
    printf("ExtAudioFile decode %.3f seek %.3f us\n", decode[3], seek[3]);
}

// Include retained layer contents so an accidental missed redraw fails comparison.
void capture(void) {
    static FILE *file;
    if (!file) {
        NSString *path = [@(getenv("HOME")) stringByAppendingPathComponent:@"layers"];
        file = fopen(path.fileSystemRepresentation, "wb");
    }
    for (CALayer *part in player.parts) {
        CGRect frame = part.frame;
        fwrite(&frame, sizeof(frame), 1, file);
        if (!part.contents) continue;
        CFDataRef bytes = CGDataProviderCopyData(CGImageGetDataProvider((__bridge CGImageRef)part.contents));
        fwrite(CFDataGetBytePtr(bytes), 1, CFDataGetLength(bytes), file);
        CFRelease(bytes);
    }
}
