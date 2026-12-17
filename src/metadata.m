// Called synchronously from Rust. Any data passed back is borrowed only
// for the duration of the callback, including on background threads.
#import <AudioToolbox/AudioToolbox.h>
#import <libkern/OSByteOrder.h>
#import <AVFoundation/AVFoundation.h>

extern void hs_tags(void *, const char *, const char *, const char *, uint32_t, uint32_t, double);
extern void hs_chapter(void *, double, const char *);
extern bool hs_thumbnail(const uint8_t *, size_t, uint8_t *, size_t, size_t);

static NSURL *fileURL(const char *path) {
    return [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
}

// AudioFile gives us packet counts and duration. AVFoundation also exposes
// the format-specific tags that AudioFile omits (in particular disc number).
static uint32_t tagNumber(AVMetadataItem *item) {
    NSData *bytes = item.dataValue;
    if (bytes.length >= 4)
        return OSReadBigInt16(bytes.bytes, 2);
    return item.stringValue.intValue;
}

bool hs_read_tags(const char *path, void *track) {
    @autoreleasepool {
        NSURL *url = fileURL(path);
        AudioFileID file;
        if (AudioFileOpenURL((__bridge CFURLRef)url, kAudioFileReadPermission, 0, &file))
            return false;
        double seconds = 0;
        UInt32 size = sizeof(seconds);
        AudioFileGetProperty(file, kAudioFilePropertyEstimatedDuration, &size, &seconds);
        // The bit-rate estimate for ADTS is often off by several seconds.
        if ([url.pathExtension.lowercaseString isEqualToString:@"aac"]) {
            UInt64 packets;
            AudioStreamBasicDescription format;
            size = sizeof(packets);
            if (!AudioFileGetProperty(file, kAudioFilePropertyAudioDataPacketCount, &size, &packets)) {
                size = sizeof(format);
                if (!AudioFileGetProperty(file, kAudioFilePropertyDataFormat, &size, &format) &&
                    format.mSampleRate > 0 && format.mFramesPerPacket && packets)
                    seconds = packets * format.mFramesPerPacket / format.mSampleRate;
            }
        }
        CFDictionaryRef info = NULL;
        size = sizeof(info);
        AudioFileGetProperty(file, kAudioFilePropertyInfoDictionary, &size, &info);
        AudioFileClose(file);
        NSDictionary *tags = CFBridgingRelease(info);
        uint32_t disc = [tags[@"disc"] intValue], number = [tags[@"track number"] ?: tags[@"track"] intValue];
        NSString *title = tags[@"title"], *artist = tags[@"artist"], *album = tags[@"album"];
        AVAsset *asset = [AVURLAsset URLAssetWithURL:url options:nil];
        for (AVMetadataItem *item in asset.metadata) {
            NSString *key = item.identifier;
            if ([key isEqual:AVMetadataIdentifieriTunesMetadataDiscNumber] ||
                [key isEqual:AVMetadataIdentifierID3MetadataPartOfASet] || [key isEqual:@"vorb/DISCNUMBER"])
                disc = tagNumber(item);
            if ([key isEqual:AVMetadataIdentifieriTunesMetadataTrackNumber] ||
                [key isEqual:AVMetadataIdentifierID3MetadataTrackNumber] || [key isEqual:@"vorb/TRACKNUMBER"])
                number = tagNumber(item);
            if ([item.commonKey isEqual:AVMetadataCommonKeyTitle])
                title = item.stringValue ?: title;
            if ([item.commonKey isEqual:AVMetadataCommonKeyArtist])
                artist = item.stringValue ?: artist;
            if ([item.commonKey isEqual:AVMetadataCommonKeyAlbumName])
                album = item.stringValue ?: album;
        }
        hs_tags(track, title.UTF8String, artist.UTF8String, album.UTF8String, disc, number, seconds);
        return true;
    }
}

// FLAC picture blocks (including base64-encoded Vorbis comments) carry
// length-prefixed MIME and description fields before the image dimensions.
static bool picture(NSData *block, uint8_t *pixels, size_t w, size_t h) {
    const uint8_t *bytes = block.bytes;
    size_t offset = 4;
    for (int i = 0; i < 2; i++) {
        if (offset + 4 > block.length)
            return false;
        offset += 4ULL + OSReadBigInt32(bytes, offset);
    }
    if (offset + 20 > block.length)
        return false;
    size_t len = OSReadBigInt32(bytes, offset + 16);
    offset += 20;
    return len <= block.length - offset && hs_thumbnail(bytes + offset, len, pixels, w, h);
}

bool hs_vorbis_art(const uint8_t *text, size_t len, uint8_t *pixels, size_t w, size_t h) {
    @autoreleasepool {
        NSData *encoded = [NSData dataWithBytesNoCopy:(void *)text length:len freeWhenDone:NO];
        return picture([[NSData alloc] initWithBase64EncodedData:encoded options:0], pixels, w, h);
    }
}

static bool flacArt(const char *path, uint8_t *pixels, size_t w, size_t h) {
    FILE *f = fopen(path, "rb");
    if (!f)
        return false;
    uint8_t header[4];
    bool found = false;
    if (fread(header, 1, 4, f) == 4 && !memcmp(header, "fLaC", 4)) {
        while (fread(header, 1, 4, f) == 4) {
            size_t len = OSReadBigInt32(header, 0) & 0xffffff;
            if ((header[0] & 127) == 6) {
                NSMutableData *data = [NSMutableData dataWithLength:len];
                found = fread(data.mutableBytes, 1, len, f) == len && picture(data, pixels, w, h);
                if (found)
                    break;
            } else if (fseek(f, len, SEEK_CUR))
                break;
            if (header[0] & 128)
                break;
        }
    }
    fclose(f);
    return found;
}

bool hs_art(const char *path, uint8_t *pixels, size_t w, size_t h) {
    @autoreleasepool {
        NSURL *url = fileURL(path);
        if ([url.pathExtension.lowercaseString isEqualToString:@"flac"] && flacArt(path, pixels, w, h))
            return true;
        AVAsset *asset = [AVURLAsset URLAssetWithURL:url options:nil];
        for (AVMetadataItem *item in asset.commonMetadata) {
            if ([item.commonKey isEqual:AVMetadataCommonKeyArtwork]) {
                NSData *art = item.dataValue;
                if (art.length && hs_thumbnail(art.bytes, art.length, pixels, w, h))
                    return true;
            }
        }
        return false;
    }
}

// Read the first title track even when its language is "und" or doesn't
// match the system language. All synchronous AVAsset work is off the UI.
extern void hs_nero(void *, const uint8_t *, size_t);
void hs_chapters(const char *path, void *chapters) {
    @autoreleasepool {
        AVAsset *asset = [AVURLAsset URLAssetWithURL:fileURL(path) options:nil];
        for (NSLocale *locale in asset.availableChapterLocales) {
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            __block NSArray *groups;
            [asset loadChapterMetadataGroupsWithTitleLocale:locale
                              containingItemsWithCommonKeys:@[]
                                          completionHandler:^(NSArray *result, NSError *error) {
                                              (void)error;
                                              groups = result;
                                              dispatch_semaphore_signal(done);
                                          }];
            dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
            for (AVTimedMetadataGroup *group in groups) {
                hs_chapter(chapters, CMTimeGetSeconds(group.timeRange.start),
                           group.items.firstObject.stringValue.UTF8String);
            }
            if (groups.count)
                return;
        }
        for (AVMetadataItem *item in asset.metadata) {
            if ([item.identifier hasSuffix:@"/chpl"]) {
                NSData *data = item.dataValue;
                if (data.length)
                    hs_nero(chapters, data.bytes, data.length);
                break;
            }
        }
    }
}

// Darwin's logical walk follows links and detects cycles without changing
// process cwd. fts_path remains valid until the next call to fts_read.
#include <sys/stat.h>
#include <fts.h>
FTS *hs_walk(const char *root) {
    char *paths[] = {(char *)root, NULL};
    return fts_open(paths, FTS_LOGICAL | FTS_NOCHDIR, NULL);
}

const char *hs_next_file(FTS *walk, uint64_t *modified) {
    FTSENT *entry;
    while ((entry = fts_read(walk))) {
        if (entry->fts_info == FTS_F) {
            // FTS_LOGICAL already obtained the target's stat information.
            time_t seconds = entry->fts_statp->st_mtime;
            *modified = seconds > 0 ? (uint64_t)seconds : 0;
            return entry->fts_path;
        }
    }
    return NULL;
}

void hs_end_walk(FTS *walk) {
    fts_close(walk);
}

// Use Foundation's Unicode case tables for non-ASCII search and sort keys.
extern void hs_string(void *, const char *);
void hs_lowercase(const uint8_t *bytes, size_t len, void *result) {
    @autoreleasepool {
        NSString *s = [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
        hs_string(result, s.lowercaseString.UTF8String);
    }
}
