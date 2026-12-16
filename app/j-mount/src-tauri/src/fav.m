// J-MOUNT: Finder sidebar Favorites (LSSharedFileList). Used by fav.rs; the decisions are made there.
// Runs inside the signed J-MOUNT app: macOS shows the Favorites list only to a signed app (a bare program sees 0 items).
// Safety: only folders inside ~/Mounts/ are ever added or removed. An entry is found by its resolved path (resolving
// never mounts anything and never asks the user), or removed by the id we saw earlier for exactly that path, and then
// only if its name still matches and it does not now resolve to another place. Every call is time-limited by fav.rs.
#import <Foundation/Foundation.h>
#import <CoreServices/CoreServices.h>
#include <stdlib.h>
#include <string.h>
#pragma clang diagnostic ignored "-Wdeprecated-declarations"

static const UInt32 kFlags = kLSSharedFileListNoUserInteraction | kLSSharedFileListDoNotMountVolumes;

static NSString *mountsRoot(void) { return [NSHomeDirectory() stringByAppendingPathComponent:@"Mounts"]; }
static BOOL inMounts(NSString *p) {
  NSString *r = [mountsRoot() stringByAppendingString:@"/"];
  return [p hasPrefix:r] && p.length > r.length && [p rangeOfString:@"/" options:0 range:NSMakeRange(r.length, p.length - r.length)].location == NSNotFound;
}
static NSString *itemPath(LSSharedFileListItemRef i) {
  CFErrorRef err = NULL;
  NSURL *u = CFBridgingRelease(LSSharedFileListItemCopyResolvedURL(i, kFlags, &err));
  if (err) CFRelease(err);
  if (!u.isFileURL) return nil;
  NSString *p = u.path;
  return p.length > 1 && [p hasSuffix:@"/"] ? [p substringToIndex:p.length - 1] : p;
}
static NSString *itemName(LSSharedFileListItemRef i) { return CFBridgingRelease(LSSharedFileListItemCopyDisplayName(i)) ?: @""; }
static LSSharedFileListRef openList(void) { return LSSharedFileListCreate(NULL, kLSSharedFileListFavoriteItems, NULL); }
static NSArray *snapshot(LSSharedFileListRef l) { UInt32 seed; return CFBridgingRelease(LSSharedFileListCopySnapshot(l, &seed)) ?: @[]; }
static NSString *str(const char *s) { return s ? [NSString stringWithUTF8String:s] : nil; }

// JSON array of every favourite: {"id", "name", "path"}. Only entries whose name is in names_json (a JSON array of
// strings) are resolved, so a favourite on another, perhaps frozen, network drive is never touched; others get no
// "path". Returns NULL when the list cannot be opened. Free with jm_fav_free.
char *jm_fav_list(const char *names_json) { @autoreleasepool {
  NSData *d = [str(names_json) ?: @"[]" dataUsingEncoding:NSUTF8StringEncoding];
  NSArray *want = [NSJSONSerialization JSONObjectWithData:d options:0 error:nil];
  NSSet *names = [NSSet setWithArray:[want isKindOfClass:NSArray.class] ? want : @[]];
  LSSharedFileListRef l = openList();
  if (!l) return NULL;
  NSMutableArray *out = [NSMutableArray array];
  for (id it in snapshot(l)) {
    LSSharedFileListItemRef i = (__bridge LSSharedFileListItemRef)it;
    NSMutableDictionary *e = [@{@"id": @(LSSharedFileListItemGetID(i)), @"name": itemName(i)} mutableCopy];
    if ([names containsObject:e[@"name"]]) { NSString *p = itemPath(i); if (p) e[@"path"] = p; }
    [out addObject:e];
  }
  CFRelease(l);
  NSData *j = [NSJSONSerialization dataWithJSONObject:out options:0 error:nil];
  char *s = malloc(j.length + 1); memcpy(s, j.bytes, j.length); s[j.length] = 0;
  return s;
}}
void jm_fav_free(char *s) { free(s); }

// Remove the favourite with this id. 0 removed, 1 not there, 2 refused (name differs, or it resolves to another
// place, or the path is not a drive folder), -1 the list cannot be opened, -2 removing failed.
// alt (may be NULL): the same drive's new folder after a rename in J-MOUNT. The old entry may already resolve there
// and carry its name, so that place and name count as the drive's too.
int jm_fav_remove(uint32_t fid, const char *name, const char *path, const char *alt) { @autoreleasepool {
  NSString *n = str(name), *p = str(path), *a = str(alt);
  if (!n || !p || !inMounts(p) || (a && !inMounts(a))) return 2;
  LSSharedFileListRef l = openList();
  if (!l) return -1;
  int rc = 1;
  for (id it in snapshot(l)) {
    LSSharedFileListItemRef i = (__bridge LSSharedFileListItemRef)it;
    if (LSSharedFileListItemGetID(i) != fid) continue;
    NSString *now = itemPath(i);
    NSString *nm = itemName(i);
    BOOL nameOk = [nm isEqualToString:n] || (a && [nm isEqualToString:a.lastPathComponent]);
    BOOL placeOk = !now || [now isEqualToString:p] || (a && [now isEqualToString:a]);
    if (!nameOk || !placeOk) { rc = 2; break; }
    rc = LSSharedFileListItemRemove(l, i) == noErr ? 0 : -2;
    break;
  }
  CFRelease(l);
  return rc;
}}

// Add the drive folder `path` to Favorites after the entry that resolves to after_path (or, failing that, the only
// entry called after_name), else at the end. Returns the entry's id (also when it is there already), 0 refused (not a
// drive folder, or not a reachable folder), -1 the list cannot be opened, -2 adding failed.
int64_t jm_fav_add(const char *path, const char *after_path, const char *after_name) { @autoreleasepool {
  NSString *p = str(path), *ap = str(after_path), *an = str(after_name);
  if (!p || !inMounts(p)) return 0;
  BOOL dir = NO;
  if (![[NSFileManager defaultManager] fileExistsAtPath:p isDirectory:&dir] || !dir) return 0;
  LSSharedFileListRef l = openList();
  if (!l) return -1;
  NSArray *items = snapshot(l);
  LSSharedFileListItemRef after = kLSSharedFileListItemLast, byName = NULL;
  int named = 0;
  for (id it in items) {
    LSSharedFileListItemRef i = (__bridge LSSharedFileListItemRef)it;
    NSString *nm = itemName(i);
    if ([nm isEqualToString:p.lastPathComponent] && [itemPath(i) isEqualToString:p]) { int64_t id_ = LSSharedFileListItemGetID(i); CFRelease(l); return id_; }
    if (ap.length && [nm isEqualToString:(an ?: ap.lastPathComponent)] && [itemPath(i) isEqualToString:ap]) after = i;
    if (an.length && [nm isEqualToString:an]) { byName = i; named++; }
  }
  if (after == kLSSharedFileListItemLast && named == 1) after = byName;
  NSURL *u = [NSURL fileURLWithPath:p isDirectory:YES];
  LSSharedFileListItemRef n = LSSharedFileListInsertItemURL(l, after, (__bridge CFStringRef)p.lastPathComponent, NULL, (__bridge CFURLRef)u, NULL, NULL);
  int64_t rc = -2;
  if (n) { rc = LSSharedFileListItemGetID(n); CFRelease(n); }
  CFRelease(l);
  return rc;
}}
