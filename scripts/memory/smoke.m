// Optional in-process checks, separate from the memory samples. Only invoke
// handlers on the test window. No system events or Accessibility permission.
#import <AppKit/AppKit.h>
#import <MediaPlayer/MediaPlayer.h>
#import <IOSurface/IOSurface.h>
#import <QuartzCore/QuartzCore.h>

@interface NSView (PlayerActions)
- (void)selected:(NSMenuItem *)item;
- (void)trackPoint:(NSPoint)point;
- (void)openURLs:(NSArray<NSURL *> *)urls;
- (void)addPlaybackItems:(NSMenu *)menu;
@end

static void choose(NSView *view, NSString *command) {
    NSMenuItem *item = [NSMenuItem new];
    item.representedObject = command;
    [view selected:item];
}

static void click(NSView *view, CGFloat x, CGFloat y) {
    for (NSNumber *down in @[@YES, @NO]) {
        NSEvent *event = [NSEvent mouseEventWithType:down.boolValue ? NSEventTypeLeftMouseDown : NSEventTypeLeftMouseUp
            location:NSMakePoint(x, 394-y) modifierFlags:0 timestamp:0 windowNumber:view.window.windowNumber
            context:nil eventNumber:1 clickCount:1 pressure:1];
        if (down.boolValue)
            [view mouseDown:event];
        else
            [view mouseUp:event];
    }
}

__attribute__((constructor)) static void checkPlayer(void) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        NSView *v = (NSView *)NSApp.delegate;
        assert(v.window.frame.size.width == 760);
        [v trackPoint:NSMakePoint(1, 1)];
        assert(v.window.ignoresMouseEvents);
        [v trackPoint:NSMakePoint(346, 43)];
        assert(!v.window.ignoresMouseEvents);
        NSString *book = [@(getenv("HOME")) stringByAppendingPathComponent:@"Music/Tone.m4b"];
        [v openURLs:@[[NSURL fileURLWithPath:book]]];
        click(v, 285, 225);
        click(v, 474, 224);
        for (int i = 0; i < 6; i++) {
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (2+i)*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                choose(v, [NSString stringWithFormat:@"viz:%d", i]);
                CGFloat scale = 1 + (i%3)*0.5;
                choose(v, [NSString stringWithFormat:@"scale:%g", scale]);
                assert(v.window.frame.size.width == 760*scale);
                NSArray<CALayer *> *parts = v.layer.sublayers;
                assert(parts[0].bounds.size.width == 269 && parts[1].bounds.size.width == 272);
                CFTypeRef contents = (__bridge CFTypeRef)parts[2].contents;
                assert(contents);
                if (CFGetTypeID(contents) == IOSurfaceGetTypeID()) {
                    IOSurfaceRef surface = (IOSurfaceRef)contents;
                    assert(IOSurfaceGetWidth(surface) == 216 && IOSurfaceGetHeight(surface) == 159);
                } else {
                    assert(CFGetTypeID(contents) == CGImageGetTypeID());
                    CGImageRef image = (CGImageRef)contents;
                    assert(CGImageGetWidth(image) == 216 && CGImageGetHeight(image) == 159);
                }
            });
        }
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 8*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            NSMenu *menu = [NSMenu new];
            [v addPlaybackItems:menu];
            NSMenu *chapters = [menu itemWithTitle:@"Chapters"].submenu;
            assert(chapters.numberOfItems == 3);
            assert(MPNowPlayingInfoCenter.defaultCenter.playbackState == MPNowPlayingPlaybackStatePlaying);
            [v selected:[chapters itemAtIndex:1]];
        });
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            [NSApp terminate:nil];
        });
    });
}
