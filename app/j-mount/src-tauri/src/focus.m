#import <AppKit/AppKit.h>

// macOS holds back the banners of the front app. A jmount:// link brings J-MOUNT to the front without any window of
// ours being open; then hide + unhide-without-activating hands focus to the app that was in front before (Finder),
// and the app stays usable (panel and windows open normally later). Returns 1 when it gave focus away.
static int yield_now(void) {
    if (!NSApp.isActive) return 0;
    // a window of ours the user can work in (panel, Share, Upload …) keeps focus. The menu-bar icon is a window too
    // (NSStatusBarWindow, always visible, never key): it does not count.
    for (NSWindow *w in NSApp.windows) { if ([w isVisible] && [w canBecomeKeyWindow]) return 0; }
    [NSApp hide:nil];
    [NSApp unhideWithoutActivation];
    return 1;
}

int jm_yield_focus(void) {
    if ([NSThread isMainThread]) return yield_now();
    __block int r = 0;
    dispatch_sync(dispatch_get_main_queue(), ^{ r = yield_now(); });
    return r;
}
