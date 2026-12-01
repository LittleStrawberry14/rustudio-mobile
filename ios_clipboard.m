// iOS system clipboard (UIPasteboard) for the app's clipboard bridge
// (src/android_bridge.rs). The Android build reaches the system
// clipboard through its JNI host callbacks; iOS has no host, so the
// bridge calls these directly. Compiled by build.rs on iOS only.

#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>

#include <stdlib.h>
#include <string.h>

// A malloc'd UTF-8 copy of the pasteboard's string, or NULL when the
// pasteboard holds no string. Release with rustudio_ios_clipboard_free.
const char *rustudio_ios_clipboard_get(void) {
    NSString *s = [UIPasteboard generalPasteboard].string;
    if (s == nil) {
        return NULL;
    }
    const char *utf8 = [s UTF8String];
    return utf8 == NULL ? NULL : strdup(utf8);
}

void rustudio_ios_clipboard_set(const char *utf8) {
    if (utf8 == NULL) {
        return;
    }
    NSString *s = [NSString stringWithUTF8String:utf8];
    if (s != nil) {
        [UIPasteboard generalPasteboard].string = s;
    }
}

void rustudio_ios_clipboard_free(const char *p) {
    free((void *)p);
}
