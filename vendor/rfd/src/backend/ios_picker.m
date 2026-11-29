// iOS document picker glue for the vendored rfd backend (rustudio patch).
//
// rfd's async dialogs on iOS, implemented with UIDocumentPickerViewController:
//
// - pick (files): initForOpeningContentTypes:asCopy:YES. The system copies
//   the chosen files into the app container and hands back ordinary paths,
//   so the paths Rust gets need no security-scope handling at all.
// - pick (folders): asCopy:NO, the real folder URL comes back
//   security-scoped; access is started and the URL is retained for the
//   whole session (see RfdRetainedURLs), so the returned path stays
//   readable/writable while the app runs.
// - save: an empty temp file with the requested name is exported with
//   initForExportingURLs:asCopy:YES; the picker returns the destination
//   URL (security-scoped, retained like folders). The app then writes the
//   real contents over the empty placeholder at that path.
//
// Results go back through the C callback as newline-joined UTF-8 paths,
// or NULL when the user cancels. Everything here runs on the main queue;
// the callback fires on the main queue too (rfd's oneshot sender is
// thread-safe and wakes the awaiting worker thread).

#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

typedef void (*RfdIosCallback)(void *ctx, const char *paths);

// Security-scoped URLs whose access is held for the session (folder picks
// and save destinations). Bounded by the number of dialogs in a session.
static NSMutableArray<NSURL *> *RfdRetainedURLs;
// Picker delegates are weakly held by their picker, so keep them here
// until they report a result.
static NSMutableSet *RfdActiveDelegates;

@interface RfdIosPickerDelegate : NSObject <UIDocumentPickerDelegate>
@property(nonatomic, assign) void *ctx;
@property(nonatomic, assign) RfdIosCallback cb;
@end

@implementation RfdIosPickerDelegate

- (void)finishWithURLs:(NSArray<NSURL *> *)urls {
    RfdIosCallback cb = self.cb;
    void *ctx = self.ctx;
    self.cb = NULL;
    if (cb) {
        if (urls.count == 0) {
            cb(ctx, NULL);
        } else {
            NSMutableArray<NSString *> *paths = [NSMutableArray array];
            for (NSURL *u in urls) {
                if (u.path) {
                    [paths addObject:u.path];
                }
            }
            NSString *joined = [paths componentsJoinedByString:@"\n"];
            cb(ctx, joined.UTF8String);
        }
    }
    [RfdActiveDelegates removeObject:self];
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller
    didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    for (NSURL *u in urls) {
        if ([u startAccessingSecurityScopedResource]) {
            if (!RfdRetainedURLs) {
                RfdRetainedURLs = [NSMutableArray array];
            }
            [RfdRetainedURLs addObject:u];
        }
    }
    [self finishWithURLs:urls];
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    [self finishWithURLs:@[]];
}

@end

static void RfdIosPresent(UIDocumentPickerViewController *picker,
                          RfdIosPickerDelegate *delegate) {
    if (!RfdActiveDelegates) {
        RfdActiveDelegates = [NSMutableSet set];
    }
    [RfdActiveDelegates addObject:delegate];
    picker.delegate = delegate;
    picker.modalPresentationStyle = UIModalPresentationFormSheet;
    dispatch_async(dispatch_get_main_queue(), ^{
      UIViewController *root = nil;
      for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
          if ([scene isKindOfClass:[UIWindowScene class]] &&
              scene.activationState == UISceneActivationStateForegroundActive) {
              for (UIWindow *w in ((UIWindowScene *)scene).windows) {
                  if (w.isKeyWindow) {
                      root = w.rootViewController;
                  }
              }
          }
      }
      if (!root) {
          root = UIApplication.sharedApplication.keyWindow.rootViewController;
      }
      UIViewController *top = root;
      while (top.presentedViewController) {
          top = top.presentedViewController;
      }
      [top presentViewController:picker animated:YES completion:nil];
    });
}

// extensions_csv: comma-separated filename extensions for the type
// filter ("" = anything). folders != 0 picks directories instead of
// files. multiple != 0 allows more than one selection.
void rfd_ios_pick(const char *extensions_csv, int multiple, int folders,
                  void *ctx, RfdIosCallback cb) {
    NSMutableArray<UTType *> *types = [NSMutableArray array];
    if (folders) {
        [types addObject:[UTType folder]];
    } else {
        NSString *csv = extensions_csv ? @(extensions_csv) : @"";
        for (NSString *ext in [csv componentsSeparatedByString:@","]) {
            NSString *e = [ext stringByTrimmingCharactersInSet:
                                   NSCharacterSet.whitespaceCharacterSet];
            if (e.length == 0) {
                continue;
            }
            UTType *t = [UTType typeWithFilenameExtension:e];
            if (t) {
                [types addObject:t];
            }
        }
        if (types.count == 0) {
            [types addObject:[UTType item]];
        }
    }
    UIDocumentPickerViewController *picker =
        [[UIDocumentPickerViewController alloc]
            initForOpeningContentTypes:types
                                asCopy:folders ? NO : YES];
    picker.allowsMultipleSelection = multiple ? YES : NO;
    RfdIosPickerDelegate *delegate = [RfdIosPickerDelegate new];
    delegate.ctx = ctx;
    delegate.cb = cb;
    RfdIosPresent(picker, delegate);
}

// file_name: the suggested name (with extension) for the new file.
void rfd_ios_save(const char *file_name, void *ctx, RfdIosCallback cb) {
    NSString *name = file_name ? @(file_name) : @"untitled";
    name = [name lastPathComponent];
    if (name.length == 0) {
        name = @"untitled";
    }
    NSURL *tmp = [NSURL fileURLWithPath:[NSTemporaryDirectory()
                                            stringByAppendingPathComponent:name]];
    [[NSFileManager defaultManager] removeItemAtURL:tmp error:nil];
    [[NSFileManager defaultManager] createFileAtPath:tmp.path
                                            contents:[NSData data]
                                          attributes:nil];
    UIDocumentPickerViewController *picker =
        [[UIDocumentPickerViewController alloc] initForExportingURLs:@[ tmp ]
                                                              asCopy:YES];
    RfdIosPickerDelegate *delegate = [RfdIosPickerDelegate new];
    delegate.ctx = ctx;
    delegate.cb = cb;
    RfdIosPresent(picker, delegate);
}
