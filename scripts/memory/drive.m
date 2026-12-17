// Test-only driver for the ad hoc signed bundle, including older revisions.
// Exercise the ordinary key path without activating the app or posting global events.
#import <AppKit/AppKit.h>

__attribute__((constructor)) static void schedulePlayback(void) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        for (NSWindow *window in NSApp.windows) {
            if (![window.title isEqual:@"Headspace"])
                continue;
            [window.contentView keyDown:[NSEvent keyEventWithType:NSEventTypeKeyDown
                location:NSZeroPoint modifierFlags:0 timestamp:0 windowNumber:window.windowNumber
                context:nil characters:@" " charactersIgnoringModifiers:@" " isARepeat:NO keyCode:49]];
            return;
        }
        abort();
    });
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 11 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        [NSApp terminate:nil];
    });
}
