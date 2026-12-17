// Keep the existing JSON format. Only scalars and borrowed UTF-8 strings
// cross the bridge. Each entry is copied before either side returns.
#import <Foundation/Foundation.h>

typedef struct {
    float volume, balance, scale, eq[10];
    uint32_t viz;
    bool eq_open, pl_open, top;
    double x, y;
} Settings;

extern void hs_music(void *, const char *);
extern void hs_recent(void *, const char *, double);
extern void hs_cached(void *, const char *, const char *, const char *, const char *, uint32_t, uint32_t, float,
                      uint64_t);

static NSDictionary *readJSON(const char *path) {
    NSData *data = [NSData dataWithContentsOfFile:@(path) options:NSDataReadingMappedIfSafe error:nil];
    id json = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:nil] : nil;
    return [json isKindOfClass:NSDictionary.class] ? json : nil;
}

static NSString *string(id value) {
    return [value isKindOfClass:NSString.class] ? value : nil;
}
static NSNumber *number(id value) {
    return [value isKindOfClass:NSNumber.class] ? value : nil;
}
static NSArray *array(id value) {
    return [value isKindOfClass:NSArray.class] ? value : nil;
}

void hs_load_settings(const char *path, Settings *s, void *config) {
    @autoreleasepool {
        NSDictionary *json = readJSON(path);
        id music = json[@"music_dir"];
        if (music == NSNull.null || string(music))
            hs_music(config, string(music).UTF8String);
        if (number(json[@"volume"]))
            s->volume = [json[@"volume"] floatValue];
        if (number(json[@"balance"]))
            s->balance = [json[@"balance"] floatValue];
        if (number(json[@"scale"]))
            s->scale = [json[@"scale"] floatValue];
        s->viz = number(json[@"viz"]).unsignedIntValue;
        s->eq_open = number(json[@"eq_open"]).boolValue;
        s->pl_open = number(json[@"pl_open"]).boolValue;
        s->top = number(json[@"always_on_top"]).boolValue;
        NSArray *eq = array(json[@"eq"]);
        if (eq.count == 10)
            for (int i = 0; i < 10; i++)
                s->eq[i] = number(eq[i]).floatValue;
        NSArray *pos = array(json[@"window_pos"]);
        if (pos.count == 2 && number(pos[0]) && number(pos[1])) {
            s->x = [pos[0] doubleValue];
            s->y = [pos[1] doubleValue];
        }
        for (NSDictionary *entry in array(json[@"recent"])) {
            if (![entry isKindOfClass:NSDictionary.class])
                continue;
            NSString *file = string(entry[@"path"]);
            if (file)
                hs_recent(config, file.UTF8String, number(entry[@"seconds"]).doubleValue);
        }
    }
}

void hs_save_settings(const char *path, const Settings *s, const char *music, const char *const *files,
                      const double *seconds, size_t count) {
    @autoreleasepool {
        NSMutableArray *eq = [NSMutableArray array], *recent = [NSMutableArray array];
        for (int i = 0; i < 10; i++)
            [eq addObject:@(s->eq[i])];
        for (size_t i = 0; i < count; i++)
            [recent addObject:@{@"path" : @(files[i]), @"seconds" : @(seconds[i])}];
        NSDictionary *json = @{
            @"music_dir" : music ? @(music) : NSNull.null,
            @"volume" : @(s->volume),
            @"balance" : @(s->balance),
            @"eq" : eq,
            @"viz" : @(s->viz),
            @"scale" : @(s->scale),
            @"eq_open" : @(s->eq_open),
            @"pl_open" : @(s->pl_open),
            @"always_on_top" : @(s->top),
            @"recent" : recent,
            @"window_pos" : isfinite(s->x) ? @[ @(s->x), @(s->y) ] : NSNull.null,
        };
        NSData *data = [NSJSONSerialization dataWithJSONObject:json options:0 error:nil];
        if (![data writeToFile:@(path) atomically:YES])
            NSLog(@"Could not save Headspace settings");
    }
}

void hs_load_cache(const char *path, const char *root, void *tracks) {
    @autoreleasepool {
        NSDictionary *json = readJSON(path);
        if (![string(json[@"root"]) isEqualToString:@(root)])
            return;
        for (NSDictionary *row in array(json[@"tracks"])) {
            if (![row isKindOfClass:NSDictionary.class] || !string(row[@"path"]) || !string(row[@"title"]) ||
                !string(row[@"artist"]) || !string(row[@"album"]))
                continue;
            hs_cached(tracks, [row[@"path"] UTF8String], [row[@"title"] UTF8String], [row[@"artist"] UTF8String],
                      [row[@"album"] UTF8String], number(row[@"disc"]).unsignedIntValue,
                      number(row[@"number"]).unsignedIntValue, number(row[@"secs"]).floatValue,
                      number(row[@"mtime"]).unsignedLongLongValue);
        }
    }
}

static bool writeJSON(FILE *file, id object) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:object options:NSJSONWritingFragmentsAllowed error:nil];
    return data.length && fwrite(data.bytes, 1, data.length, file) == data.length;
}

// Stream one row at a time. Publish the temporary file only after a successful close.
bool hs_cache_row(FILE *file, const char *path, const char *title, const char *artist, const char *album, uint32_t disc,
                  uint32_t track, float seconds, uint64_t mtime) {
    @autoreleasepool {
        return writeJSON(file, @{
            @"path" : @(path),
            @"title" : @(title),
            @"artist" : @(artist),
            @"album" : @(album),
            @"disc" : @(disc),
            @"number" : @(track),
            @"secs" : @(seconds),
            @"mtime" : @(mtime)
        });
    }
}

extern bool hs_write_track(FILE *, const void *, size_t);

void hs_save_cache(const char *path, const char *root, const void *tracks, size_t count) {
    @autoreleasepool {
        NSString *tmp = [@(path) stringByAppendingString:@".XXXXXX"];
        char *name = strdup(tmp.fileSystemRepresentation);
        if (!name)
            return;
        int fd = mkstemp(name);
        FILE *file = fd >= 0 ? fdopen(fd, "wb") : NULL;
        if (file) {
            bool ok = fputs("{\"root\":", file) >= 0 && writeJSON(file, @(root)) &&
                      fputs(",\"tracks\":[", file) >= 0;
            for (size_t i = 0; ok && i < count; i++)
                ok = (!i || fputc(',', file) != EOF) && hs_write_track(file, tracks, i);
            ok = ok && fputs("]}", file) >= 0;
            if (fclose(file) || !ok || rename(name, path)) {
                unlink(name);
                NSLog(@"Could not save Headspace cache");
            }
        } else if (fd >= 0) {
            close(fd);
            unlink(name);
        }
        free(name);
    }
}
