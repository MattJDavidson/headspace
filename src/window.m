// Small AppKit host for the bitmap player. See macos.rs for the main-thread
// callbacks. No window-sized backing image is allocated by the player.
#import <AppKit/AppKit.h>
#import <IOSurface/IOSurface.h>
#import <MediaPlayer/MediaPlayer.h>
#import <QuartzCore/QuartzCore.h>
#import <CoreText/CoreText.h>
#import <ImageIO/ImageIO.h>

typedef struct {
    float scale;
    bool top, scanning;
    uint32_t mode;
    size_t viz;
} Options;
// Layer order and action values match view.rs and macos.rs.
enum {
    EqLayer,
    PlaylistLayer,
    ScreenLayer,
    NoticeLayer,
    ChooserLayer,
    HeadLayer,
    TransportLayer,
    ButtonsLayer,
    SeekLayer,
    PartCount
};
enum { Down, Move, Up };
enum { NoAction, Minimize, Quit, Drag, ListMenu, Folder };

extern void hs_start(void), hs_directory(void), hs_save(void);
extern Options hs_options(void);
extern bool hs_playback_menus(void *, void *);
extern double hs_tick(bool);
extern void hs_move(double, double);
extern bool hs_hover(float, float, bool *);
extern uint32_t hs_drag(uint32_t, float, float, uint32_t);
extern bool hs_scroll(float), hs_key(uint16_t, const char *, bool, bool);
extern void hs_menu(const char *), hs_drop(const char *const *, size_t);

@interface HeadspaceWindow : NSWindow
@end
@implementation HeadspaceWindow
- (BOOL)canBecomeKeyWindow {
    return YES;
}
- (BOOL)canBecomeMainWindow {
    return YES;
}
@end

@interface PlayerView : NSView <NSWindowDelegate, NSApplicationDelegate, NSMenuDelegate>
@property(nonatomic) NSSize nativeSize;
@property(nonatomic) double slideDuration;
@property(nonatomic) NSMutableArray<CALayer *> *parts;
@property(nonatomic) NSMutableArray<NSString *> *presets;
@property(nonatomic) NSURL *directory;
@property(nonatomic) dispatch_source_t timer;
@property(nonatomic) NSTimer *throughTimer;
@property(nonatomic) id localMotion, globalMotion;
- (void)tick:(BOOL)repaint;
- (NSMenuItem *)add:(NSString *)title to:(NSMenu *)menu id:(NSString *)identifier checked:(BOOL)checked;
@end

static PlayerView *player;
static CGColorSpaceRef space;

void hs_set_directory(const char *path) {
    player.directory = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:YES relativeToURL:nil];
}

void hs_add_preset(const char *name) {
    [player.presets addObject:@(name)];
}

void hs_add_item(void *menu, const char *label, const char *identifier, bool checked) {
    [player add:@(label) to:(__bridge NSMenu *)menu id:@(identifier) checked:checked];
}

extern void hs_remote(uint32_t key, double position);

static void setupRemoteCommands(void) {
    MPRemoteCommandCenter *c = MPRemoteCommandCenter.sharedCommandCenter;
    c.skipForwardCommand.preferredIntervals = @[@10];
    c.skipBackwardCommand.preferredIntervals = @[@10];
    NSArray *commands = @[c.playCommand, c.pauseCommand, c.togglePlayPauseCommand, c.nextTrackCommand,
                          c.previousTrackCommand, c.stopCommand, c.changePlaybackPositionCommand,
                          c.skipForwardCommand, c.skipBackwardCommand];
    [commands enumerateObjectsUsingBlock:^(MPRemoteCommand *command, NSUInteger index, BOOL *stop) {
        (void)stop;
        command.enabled = YES;
        [command addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent *event) {
            double position = index == 6 ? [(MPChangePlaybackPositionCommandEvent *)event positionTime] : 0;
            dispatch_async(dispatch_get_main_queue(), ^{
                hs_remote((uint32_t)index, position);
                [player tick:YES];
            });
            return MPRemoteCommandHandlerStatusSuccess;
        }];
    }];
}

void hs_track(const char *title, const char *artist, const char *album, float duration) {
    MPNowPlayingInfoCenter.defaultCenter.nowPlayingInfo = @{
        MPMediaItemPropertyTitle: @(title), MPMediaItemPropertyArtist: @(artist),
        MPMediaItemPropertyAlbumTitle: @(album), MPMediaItemPropertyPlaybackDuration: @(duration)
    };
}

void hs_playback(bool playing, bool stopped, double position) {
    MPNowPlayingInfoCenter *center = MPNowPlayingInfoCenter.defaultCenter;
    NSMutableDictionary *info = center.nowPlayingInfo.mutableCopy;
    info[MPNowPlayingInfoPropertyElapsedPlaybackTime] = @(position);
    info[MPNowPlayingInfoPropertyPlaybackRate] = @(playing ? 1.0 : 0.0);
    center.nowPlayingInfo = info;
    center.playbackState = playing ? MPNowPlayingPlaybackStatePlaying :
                           stopped ? MPNowPlayingPlaybackStateStopped : MPNowPlayingPlaybackStatePaused;
}

void hs_wake(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [player tick:NO];
    });
}

// Keep immutable screen frames until both the layer and the compositor
// are done. Fall back to a CGImage if all three surfaces are busy.
static bool presentScreen(CALayer *layer, const uint8_t *bytes, size_t w, size_t h) {
    static IOSurfaceRef pool[3];
    static unsigned next;
    for (unsigned i = 0; i < 3; i++) {
        unsigned slot = next;
        next = (next + 1) % 3;
        IOSurfaceRef surface = pool[slot];
        if (!surface) {
            NSDictionary *attrs = @{
                (__bridge NSString *)kIOSurfaceWidth : @(w),
                (__bridge NSString *)kIOSurfaceHeight : @(h),
                (__bridge NSString *)kIOSurfaceBytesPerElement : @4,
                (__bridge NSString *)kIOSurfacePixelFormat : @((uint32_t)'BGRA')
            };
            surface = IOSurfaceCreate((__bridge CFDictionaryRef)attrs);
            if (!surface) return false;
            CFPropertyListRef color = CGColorSpaceCopyPropertyList(space);
            IOSurfaceSetValue(surface, kIOSurfaceColorSpace, color);
            CFRelease(color);
            pool[slot] = surface;
        }
        if (layer.contents == (__bridge id)surface || IOSurfaceIsInUse(surface) ||
            IOSurfaceGetWidth(surface) != w || IOSurfaceGetHeight(surface) != h)
            continue;
        if (IOSurfaceLock(surface, kIOSurfaceLockAvoidSync, NULL)) continue;
        uint8_t *dst = IOSurfaceGetBaseAddress(surface);
        size_t stride = IOSurfaceGetBytesPerRow(surface);
        for (size_t y = 0; y < h; ++y, dst += stride, bytes += 4*w) {
            for (size_t x = 0; x < 4*w; x += 4) {
                dst[x]   = bytes[x+2];
                dst[x+1] = bytes[x+1];
                dst[x+2] = bytes[x];
                dst[x+3] = bytes[x+3];
            }
        }
        IOSurfaceUnlock(surface, kIOSurfaceLockAvoidSync, NULL);
        layer.contents = (__bridge id)surface;
        return true;
    }
    return false;
}

extern void hs_free_pixels(void *, const void *, size_t);

void hs_present(uint32_t index, const uint8_t *bytes, size_t w, size_t h, float x, float y, bool owned) {
    CALayer *layer = player.parts[index];
    if (!bytes) {
        layer.contents = nil;
        return;
    }
    if (!owned && index == HeadLayer && layer.contents)
        return;
    CGRect frame = CGRectMake(x, player.nativeSize.height - y - h, w, h);
    CGPoint position = CGPointMake(x + layer.anchorPoint.x * w, frame.origin.y);
    if (layer.contents && !CGPointEqualToPoint(position, layer.position)) {
        CABasicAnimation *slide = [CABasicAnimation animationWithKeyPath:@"position"];
        slide.fromValue = [NSValue valueWithPoint:(layer.presentationLayer ?: layer).position];
        slide.duration = player.slideDuration;
        slide.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseOut];
        [layer addAnimation:slide forKey:@"slide"];
    }
    if (index != ScreenLayer || !layer.contents)
        layer.frame = frame;
    // Screen buffers are borrowed only for this call. The head has static
    // storage and the remaining layers hand over owned, immutable pixels.
    CGDataProviderRef provider;
    if (index == ScreenLayer) {
        if (presentScreen(layer, bytes, w, h)) return;
        CFDataRef data = CFDataCreate(NULL, bytes, 4 * w * h);
        if (!data) return;
        provider = CGDataProviderCreateWithCFData(data);
        CFRelease(data);
    } else {
        provider = CGDataProviderCreateWithData(NULL, bytes, 4 * w * h, owned ? hs_free_pixels : NULL);
    }
    if (!provider) {
        if (owned) hs_free_pixels(NULL, bytes, 4 * w * h);
        return;
    }
    CGImageRef image = CGImageCreate(w, h, 8, 32, 4 * w, space, (CGBitmapInfo)kCGImageAlphaPremultipliedLast,
                                     provider, NULL, false, kCGRenderingIntentDefault);
    layer.contents = (__bridge id)image;
    CGImageRelease(image);
    CGDataProviderRelease(provider);
}

void hs_text_end(CGContextRef context) {
    CGContextRelease(context);
}

// The main thread draws a handful of fixed Verdana sizes. Keep the line
// cache bounded even while scrolling through a very large music library.
void hs_text(CGContextRef *context, uint8_t *bytes, size_t w, size_t h, const uint8_t *utf8, size_t len,
             float x, float y, float width, float size, uint32_t color, float align, bool shadow) {
    if (!len)
        return;
    if (!*context)
        *context = CGBitmapContextCreate(bytes, w, h, 8, 4 * w, space, (CGBitmapInfo)kCGImageAlphaPremultipliedLast);
    CGContextRef c = *context;
    static NSMutableDictionary *styles, *lines;
    if (!styles) {
        styles = [NSMutableDictionary new];
        lines = [NSMutableDictionary new];
    }
    NSDictionary *attrs = styles[@(size)];
    if (!attrs) {
        attrs = @{
            (__bridge id)kCTFontAttributeName : CFBridgingRelease(CTFontCreateWithName(CFSTR("Verdana"), size, NULL)),
            (__bridge id)kCTForegroundColorFromContextAttributeName : @YES
        };
        styles[@(size)] = attrs;
    }
    CTFontRef font = (__bridge CTFontRef)attrs[(__bridge id)kCTFontAttributeName];
    NSString *text = [[NSString alloc] initWithBytes:utf8 length:len encoding:NSUTF8StringEncoding];
    NSArray *key = @[text, @(size), @(width)];
    CTLineRef line = (__bridge CTLineRef)lines[key];
    if (!line) {
        line = CTLineCreateWithAttributedString(
            (__bridge CFAttributedStringRef)[[NSAttributedString alloc] initWithString:text attributes:attrs]);
        if (CTLineGetTypographicBounds(line, NULL, NULL, NULL) > width) {
            CTLineRef dots = CTLineCreateWithAttributedString(
                (__bridge CFAttributedStringRef)[[NSAttributedString alloc] initWithString:@"…" attributes:attrs]);
            CTLineRef shortLine = CTLineCreateTruncatedLine(line, width, kCTLineTruncationEnd, dots);
            if (shortLine) {
                CFRelease(line);
                line = shortLine;
            }
            CFRelease(dots);
        }
        if (lines.count >= 128)
            [lines removeAllObjects];
        lines[key] = CFBridgingRelease(line);
    }
    CGContextSaveGState(c);
    CGContextSetRGBFillColor(c, ((color >> 16) & 255) / 255., ((color >> 8) & 255) / 255., (color & 255) / 255., 1);
    if (shadow)
        CGContextSetShadow(c, CGSizeMake(0, -1), 3);
    CGContextSetTextPosition(c, x + CTLineGetPenOffsetForFlush(line, align, width),
                             h - y - ceil(CTFontGetAscent(font)));
    CTLineDraw(line, c);
    CGContextRestoreGState(c);
}

// ImageIO can downsample while decoding, avoiding a full-size RGBA copy.
bool hs_thumbnail(const uint8_t *data, size_t len, uint8_t *out, size_t w, size_t h) {
    @autoreleasepool {
        NSData *bytes = [NSData dataWithBytesNoCopy:(void *)data length:len freeWhenDone:NO];
        CGImageSourceRef src = CGImageSourceCreateWithData((__bridge CFDataRef)bytes, NULL);
        if (!src)
            return false;
        NSDictionary *opts = @{
            (__bridge id)kCGImageSourceCreateThumbnailFromImageAlways : @YES,
            (__bridge id)kCGImageSourceThumbnailMaxPixelSize : @(MAX(w, h)),
            (__bridge id)kCGImageSourceCreateThumbnailWithTransform : @YES
        };
        CGImageRef image = CGImageSourceCreateThumbnailAtIndex(src, 0, (__bridge CFDictionaryRef)opts);
        CFRelease(src);
        if (!image)
            return false;
        CGFloat iw = CGImageGetWidth(image), ih = CGImageGetHeight(image);
        CGFloat scale = MIN(w / iw, h / ih);
        iw = round(iw * scale);
        ih = round(ih * scale);
        CGColorSpaceRef rgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef c =
            CGBitmapContextCreate(out, w, h, 8, 4 * w, rgb, (CGBitmapInfo)kCGImageAlphaPremultipliedLast);
        CGContextDrawImage(c, CGRectMake(floor((w - iw) / 2), floor((h - ih) / 2), iw, ih), image);
        CGContextRelease(c);
        CGColorSpaceRelease(rgb);
        CGImageRelease(image);
        return true;
    }
}

@implementation PlayerView

- (BOOL)acceptsFirstResponder {
    return YES;
}
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
    return YES;
}
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    return YES;
}
- (void)applicationWillTerminate:(NSNotification *)note {
    hs_save();
}

- (void)windowDidMove:(NSNotification *)note {
    NSRect frame = self.window.frame;
    hs_move(NSMinX(frame), NSMaxY(NSScreen.screens.firstObject.frame) - NSMaxY(frame));
}

- (void)tick:(BOOL)repaint {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    double delay = hs_tick(repaint);
    [CATransaction commit];
    // One deadline, also while tracking menus. A strict timer avoids losing
    // frames to background timer coalescing. No deadline parks the source.
    if (!self.timer) {
        self.timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, DISPATCH_TIMER_STRICT,
                                            dispatch_get_main_queue());
        dispatch_source_set_event_handler(self.timer, ^{ [player tick:NO]; });
        dispatch_resume(self.timer);
    }
    dispatch_time_t deadline = isfinite(delay) ? dispatch_time(DISPATCH_TIME_NOW, MAX(0.001, delay) * NSEC_PER_SEC)
                                               : DISPATCH_TIME_FOREVER;
    dispatch_source_set_timer(self.timer, deadline, DISPATCH_TIME_FOREVER, 0);
}

- (void)applyOptions {
    Options options = hs_options();
    self.window.level = options.top ? NSFloatingWindowLevel : NSNormalWindowLevel;
    NSSize size = NSMakeSize(self.nativeSize.width * options.scale, self.nativeSize.height * options.scale);
    if (!NSEqualSizes(size, self.window.frame.size)) {
        NSRect frame = self.window.frame;
        frame.origin.y += frame.size.height - size.height;
        frame.size = size;
        [self.window setFrame:frame display:YES];
    }
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.layer.sublayerTransform = CATransform3DMakeScale(options.scale, options.scale, 1);
    [CATransaction commit];
}

- (NSPoint)point:(NSEvent *)event {
    NSPoint p = event.locationInWindow;
    return NSMakePoint(p.x, self.bounds.size.height - p.y);
}

- (void)checkPointer {
    NSPoint mouse = self.window.mouseLocationOutsideOfEventStream;
    [self trackPoint:NSMakePoint(mouse.x, self.bounds.size.height - mouse.y)];
}

// Ignoring mouse events removes this window from normal tracking. Observe
// motion over our own and other applications only while over a hole. Keep a
// slow fallback for stationary pointers, e.g. when a drawer slides underneath.
- (void)trackPoint:(NSPoint)p {
    bool changed = false;
    bool hit = hs_hover(p.x, p.y, &changed);
    BOOL through = !hit && NSPointInRect(p, self.bounds);
    if (through != self.window.ignoresMouseEvents) {
        self.window.ignoresMouseEvents = through;
        [self.throughTimer invalidate];
        self.throughTimer = nil;
        if (through) {
            NSEventMask motion = NSEventMaskMouseMoved | NSEventMaskLeftMouseDragged |
                                 NSEventMaskRightMouseDragged | NSEventMaskOtherMouseDragged;
            self.localMotion = [NSEvent addLocalMonitorForEventsMatchingMask:motion
                                                                    handler:^NSEvent *(NSEvent *event) {
                [player checkPointer];
                return event;
            }];
            self.globalMotion = [NSEvent addGlobalMonitorForEventsMatchingMask:motion
                                                                      handler:^(__unused NSEvent *event) {
                [player checkPointer];
            }];
            double interval = self.localMotion && self.globalMotion ? 0.25 : 1. / 60;
            self.throughTimer = [NSTimer scheduledTimerWithTimeInterval:interval repeats:YES
                                                                  block:^(__unused NSTimer *timer) {
                [player checkPointer];
            }];
        } else {
            if (self.localMotion) [NSEvent removeMonitor:self.localMotion];
            if (self.globalMotion) [NSEvent removeMonitor:self.globalMotion];
            self.localMotion = self.globalMotion = nil;
        }
    }
    if (changed)
        [self tick:YES];
}

- (void)mouseMoved:(NSEvent *)e {
    [self trackPoint:[self point:e]];
}
- (void)mouseEntered:(NSEvent *)e {
    [self mouseMoved:e];
}
- (void)mouseExited:(NSEvent *)e {
    if (!self.window.ignoresMouseEvents)
        [self trackPoint:NSMakePoint(-1, -1)];
}

- (void)scrollWheel:(NSEvent *)e {
    [self mouseMoved:e];
    if (hs_scroll(e.scrollingDeltaY * (e.hasPreciseScrollingDeltas ? 1 : 12)))
        [self tick:YES];
}

- (void)keyDown:(NSEvent *)e {
    if (hs_key(e.keyCode, e.characters.UTF8String, e.modifierFlags & NSEventModifierFlagCommand,
               e.modifierFlags & NSEventModifierFlagControl))
        [self tick:YES];
    else
        [super keyDown:e];
}

- (void)openURLs:(NSArray<NSURL *> *)urls {
    if (!urls.count)
        return;
    const char **paths = calloc(urls.count, sizeof(*paths));
    if (!paths)
        return;
    for (NSUInteger i = 0; i < urls.count; ++i)
        paths[i] = urls[i].fileSystemRepresentation;
    hs_drop(paths, urls.count);
    free(paths);
    [self tick:YES];
}

- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)sender {
    return NSDragOperationCopy;
}
- (BOOL)performDragOperation:(id<NSDraggingInfo>)sender {
    NSArray *urls =
        [sender.draggingPasteboard readObjectsForClasses:@[ NSURL.class ]
                                                 options:@{NSPasteboardURLReadingFileURLsOnlyKey : @YES}];
    [self openURLs:urls];
    return urls.count > 0;
}

- (void)chooseFolder:(id)sender {
    hs_directory();
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.title = @"Choose your music folder";
    panel.canChooseDirectories = YES;
    panel.canChooseFiles = NO;
    panel.directoryURL = self.directory;
    [panel beginWithCompletionHandler:^(NSModalResponse result) {
        if (result == NSModalResponseOK)
            [player openURLs:panel.URLs];
    }];
}

- (void)selected:(NSMenuItem *)item {
    hs_menu([item.representedObject UTF8String]);
    [self applyOptions];
    [self tick:YES];
}

- (NSMenuItem *)add:(NSString *)title to:(NSMenu *)menu id:(NSString *)identifier checked:(BOOL)checked {
    NSMenuItem *item = [menu addItemWithTitle:title action:@selector(selected:) keyEquivalent:@""];
    item.target = self;
    item.representedObject = identifier;
    item.state = checked ? NSControlStateValueOn : NSControlStateValueOff;
    return item;
}

- (void)addPlaybackItems:(NSMenu *)menu {
    NSMenu *book = [[NSMenu alloc] initWithTitle:@"Chapters"];
    NSMenu *recent = [[NSMenu alloc] initWithTitle:@"Resume"];
    BOOL current = hs_playback_menus((__bridge void *)book, (__bridge void *)recent);
    if (book.numberOfItems)
        [menu addItemWithTitle:book.title action:nil keyEquivalent:@""].submenu = book;
    if (recent.numberOfItems)
        [menu addItemWithTitle:recent.title action:nil keyEquivalent:@""].submenu = recent;
    if (current)
        [self add:@"Start Over" to:menu id:@"restart" checked:NO];
}

- (void)menuNeedsUpdate:(NSMenu *)menu {
    [menu removeAllItems];
    [self addPlaybackItems:menu];
    if (!menu.numberOfItems)
        [menu addItemWithTitle:@"No Saved Positions" action:nil keyEquivalent:@""].enabled = NO;
}

- (void)rightMouseDown:(NSEvent *)event {
    Options options = hs_options();
    NSMenu *menu = [NSMenu new];
    menu.autoenablesItems = NO;
    [self addPlaybackItems:menu];
    if (menu.numberOfItems)
        [menu addItem:NSMenuItem.separatorItem];
    [menu addItemWithTitle:@"Choose Music Folder…" action:@selector(chooseFolder:) keyEquivalent:@""].target = self;
    [self add:@"Rescan Library" to:menu id:@"rescan" checked:NO].enabled = !options.scanning;
    [menu addItem:NSMenuItem.separatorItem];
    NSMenu *viz = [[NSMenu alloc] initWithTitle:@"Visualization"];
    for (NSUInteger i = 0; i < self.presets.count; ++i) {
        [self add:self.presets[i] to:viz id:[NSString stringWithFormat:@"viz:%lu", i] checked:i == options.viz];
    }
    [menu addItemWithTitle:viz.title action:nil keyEquivalent:@""].submenu = viz;
    NSMenu *size = [[NSMenu alloc] initWithTitle:@"Size"];
    for (NSNumber *v in @[ @1, @1.5, @2 ]) {
        [self add:[NSString stringWithFormat:@"%@×", v]
                 to:size
                 id:[NSString stringWithFormat:@"scale:%@", v]
            checked:v.floatValue == options.scale];
    }
    [menu addItemWithTitle:size.title action:nil keyEquivalent:@""].submenu = size;
    [self add:@"Always on Top" to:menu id:@"top" checked:options.top];
    [menu addItem:NSMenuItem.separatorItem];
    [menu addItemWithTitle:@"Quit Headspace" action:@selector(terminate:) keyEquivalent:@""].target = NSApp;
    [NSMenu popUpContextMenu:menu withEvent:event forView:self];
}

- (void)drag:(NSEvent *)event phase:(uint32_t)phase {
    NSPoint point = [self point:event];
    uint32_t action = hs_drag(phase, point.x, point.y, phase == Down ? (uint32_t)event.clickCount : 0);
    [self tick:YES];
    switch (action) {
    case Drag:
        [self.window performWindowDragWithEvent:event];
        break;
    case Minimize:
        [self.window miniaturize:self];
        break;
    case Quit:
        [NSApp terminate:self];
        break;
    case Folder:
        [self chooseFolder:self];
        break;
    case ListMenu: {
        uint32_t mode = hs_options().mode;
        NSMenu *menu = [NSMenu new];
        [self add:@"Now Playing" to:menu id:@"queue" checked:mode == 0];
        [self add:@"All Music" to:menu id:@"all" checked:mode == 1];
        [self add:@"Albums" to:menu id:@"albums" checked:mode == 2];
        [NSMenu popUpContextMenu:menu withEvent:event forView:self];
        break;
    }
    }
}

- (void)mouseDown:(NSEvent *)e {
    if (e.modifierFlags & NSEventModifierFlagControl)
        [self rightMouseDown:e];
    else
        [self drag:e phase:Down];
}
- (void)mouseDragged:(NSEvent *)e {
    [self drag:e phase:Move];
}
- (void)mouseUp:(NSEvent *)e {
    [self drag:e phase:Up];
}
@end

void hs_run(float width, float height, double x, double y, float duration) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        NSRect frame = NSMakeRect(0, 0, width, height);
        HeadspaceWindow *window = [[HeadspaceWindow alloc]
            initWithContentRect:frame
                      styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskMiniaturizable
                        backing:NSBackingStoreBuffered
                          defer:NO];
        window.title = @"Headspace";
        window.opaque = NO;
        window.backgroundColor = NSColor.clearColor;
        window.hasShadow = NO;
        window.acceptsMouseMovedEvents = YES;

        player = [[PlayerView alloc] initWithFrame:frame];
        player.nativeSize = frame.size;
        player.slideDuration = duration;
        player.presets = [NSMutableArray new];
        player.parts = [NSMutableArray new];
        CALayer *root = [CALayer layer];
        root.anchorPoint = CGPointZero;
        player.layer = root;
        player.wantsLayer = YES;
        for (int i = 0; i < PartCount; i++) {
            CALayer *part = [CALayer layer];
            part.anchorPoint = CGPointMake(i == PlaylistLayer ? 1 : 0, 0);
            part.magnificationFilter = kCAFilterNearest;
            part.minificationFilter = kCAFilterNearest;
            [root addSublayer:part];
            [player.parts addObject:part];
        }
        window.contentView = player;
        [player registerForDraggedTypes:@[ NSPasteboardTypeFileURL ]];
        [player addTrackingArea:[[NSTrackingArea alloc]
                                    initWithRect:NSZeroRect
                                         options:NSTrackingInVisibleRect | NSTrackingActiveAlways |
                                                 NSTrackingMouseEnteredAndExited | NSTrackingMouseMoved
                                           owner:player
                                        userInfo:nil]];
        NSApp.delegate = player;
        hs_start();
        [player applyOptions];
        if (isfinite(x) && isfinite(y)) {
            [window setFrameTopLeftPoint:NSMakePoint(x, NSMaxY(NSScreen.screens.firstObject.frame) - y)];
        } else
            [window center];
        window.delegate = player;
        [window makeFirstResponder:player];
        [player tick:YES];
        [window makeKeyAndOrderFront:nil];
        // Submit the first frame before registering global commands. Both
        // menus and Now Playing are ready before AppKit dispatches events.
        [window displayIfNeeded];
        [CATransaction flush];
        NSMenu *bar = [NSMenu new];
        NSMenu *app = [[NSMenu alloc] initWithTitle:@"Headspace"];
        [bar addItemWithTitle:@"Headspace" action:nil keyEquivalent:@""].submenu = app;
        [app addItemWithTitle:@"Choose Music Folder…" action:@selector(chooseFolder:) keyEquivalent:@"o"].target =
            player;
        [app addItemWithTitle:@"Minimize" action:@selector(miniaturize:) keyEquivalent:@"m"].target = window;
        [app addItemWithTitle:@"Hide Headspace" action:@selector(hide:) keyEquivalent:@"h"].target = NSApp;
        [app addItem:NSMenuItem.separatorItem];
        [app addItemWithTitle:@"Quit Headspace" action:@selector(terminate:) keyEquivalent:@"q"].target = NSApp;
        NSMenu *playback = [[NSMenu alloc] initWithTitle:@"Playback"];
        playback.delegate = player;
        [bar addItemWithTitle:playback.title action:nil keyEquivalent:@""].submenu = playback;
        NSApp.mainMenu = bar;
        setupRemoteCommands();
    }
    [NSApp run];
}
