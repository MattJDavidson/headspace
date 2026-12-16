// Use Launch Services just like Finder, including the signed LSEnvironment.
// Report only the PID of the fresh instance and clean it up on timeout.
#import <AppKit/AppKit.h>

int main(int argc, char **argv) {
    @autoreleasepool {
        NSWorkspaceOpenConfiguration *config = [NSWorkspaceOpenConfiguration configuration];
        config.activates = NO;
        config.createsNewApplicationInstance = YES;
        config.environment = argc == 4 ? @{@"HOME": @(argv[2]), @"DYLD_INSERT_LIBRARIES": @(argv[3])}
                                       : @{@"HOME": @(argv[2])};
        [NSWorkspace.sharedWorkspace openApplicationAtURL:[NSURL fileURLWithPath:@(argv[1])]
            configuration:config completionHandler:^(NSRunningApplication *app, NSError *error) {
                if (error) {
                    NSLog(@"%@", error);
                    exit(1);
                }
                printf("%d\n", app.processIdentifier);
                fflush(stdout);
                pid_t pid = app.processIdentifier;
                static dispatch_source_t watch;
                watch = dispatch_source_create(DISPATCH_SOURCE_TYPE_PROC, pid, DISPATCH_PROC_EXIT,
                                               dispatch_get_main_queue());
                dispatch_source_set_event_handler(watch, ^{ exit(0); });
                dispatch_resume(watch);
                // The playback driver quits normally to save the position.
                // Idle has no driver. End only our own disposable instance.
                int timeout = argc == 4 ? 15 : 6;
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, timeout * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                    kill(pid, SIGTERM);
                    exit(argc == 4 ? 1 : 0);
                });
            }];
        [NSRunLoop.mainRunLoop run];
    }
}
