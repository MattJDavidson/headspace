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

#import <libproc.h>
#import <pthread.h>
#import <sys/resource.h>

// Take snapshots outside the timed interval. Group short-lived workers into
// the residual rather than assigning their CPU time to a reused thread port.
static NSDictionary *threads(void) {
    thread_act_array_t list;
    mach_msg_type_number_t count;
    if (task_threads(mach_task_self(), &list, &count) != KERN_SUCCESS) abort();
    NSMutableDictionary *times = [NSMutableDictionary new];
    for (unsigned i = 0; i < count; i++) {
        thread_identifier_info_data_t idInfo;
        thread_basic_info_data_t info;
        mach_msg_type_number_t n = THREAD_IDENTIFIER_INFO_COUNT;
        thread_t thread = list[i];
        if (thread_info(thread, THREAD_IDENTIFIER_INFO, (thread_info_t)&idInfo, &n) == KERN_SUCCESS) {
            n = THREAD_BASIC_INFO_COUNT;
            if (thread_info(thread, THREAD_BASIC_INFO, (thread_info_t)&info, &n) == KERN_SUCCESS) {
                double us = (info.user_time.seconds + info.system_time.seconds) * 1e6 +
                            info.user_time.microseconds + info.system_time.microseconds;
                char name[128] = "";
                pthread_t p = pthread_from_mach_thread_np(thread);
                if (p) pthread_getname_np(p, name, sizeof(name));
                NSString *label = p == pthread_self() ? @"main" : name[0] ? @(name) : @"other";
                times[@(idInfo.thread_id)] = @[label, @(us)];
            }
        }
        mach_port_deallocate(mach_task_self(), thread);
    }
    vm_deallocate(mach_task_self(), (vm_address_t)list, count * sizeof(thread_t));
    return times;
}

static struct rusage_info_v4 usage(void) {
    struct rusage_info_v4 data = {0};
    if (proc_pid_rusage(getpid(), RUSAGE_INFO_V4, (rusage_info_t *)&data)) abort();
    return data;
}

static void breakdown(NSDictionary *before, struct rusage_info_v4 begin, double dt) {
    struct rusage_info_v4 end = usage();
    NSDictionary *after = threads();
    printf("instructions %.2f M/s cycles %.2f M/s tick wall %.2f ms/s\n",
           (end.ri_instructions - begin.ri_instructions)/1e6/dt,
           (end.ri_cycles - begin.ri_cycles)/1e6/dt, tickTime*1000/dt);
    for (NSNumber *key in before) {
        if (!after[key]) continue;
        double ms = ([after[key][1] doubleValue] - [before[key][1] doubleValue])/1000/dt;
        if (ms >= 0.01) printf("thread %s %.3f ms/s\n", [before[key][0] UTF8String], ms);
    }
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
        NSDictionary *before = threads();
        struct rusage_info_v4 beginUsage = usage();
        tickTime = 0;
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
            breakdown(before, beginUsage, dt);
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
#ifdef HS_SURFACES
        if (CFGetTypeID((__bridge CFTypeRef)part.contents) == IOSurfaceGetTypeID()) {
            IOSurfaceRef s = (__bridge IOSurfaceRef)part.contents;
            if (IOSurfaceLock(s, kIOSurfaceLockReadOnly, NULL)) abort();
            const uint8_t *row = IOSurfaceGetBaseAddress(s);
            for (size_t y = 0; y < IOSurfaceGetHeight(s); y++, row += IOSurfaceGetBytesPerRow(s))
                for (size_t x = 0; x < 4 * IOSurfaceGetWidth(s); x += 4)
                    fwrite((uint8_t[]){row[x+2], row[x+1], row[x], row[x+3]}, 4, 1, file);
            IOSurfaceUnlock(s, kIOSurfaceLockReadOnly, NULL);
            continue;
        }
#endif
        CFDataRef bytes = CGDataProviderCopyData(CGImageGetDataProvider((__bridge CGImageRef)part.contents));
        fwrite(CFDataGetBytePtr(bytes), 1, CFDataGetLength(bytes), file);
        CFRelease(bytes);
    }
}
