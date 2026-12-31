//  Pages in applications for iPhone and iPad.
//
//      let view = TBView(frame: bounds, configuration: TBConfiguration())
//      view.bind("rows") { arguments in TBNumbers(doubles: data) }
//      view.loadURL("file://" + Bundle.main.path(forResource: "report", ofType: "html")!)
//
//  Everything here is used on the main thread, except TBReply and the answers of asynchronous
//  functions.

#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

struct tb_view;
@class TBView;

/// The kinds of numbers that a TBNumbers can have.
typedef NS_ENUM(NSInteger, TBNumberKind) {
    TBNumberKindDouble = 5,
    TBNumberKindFloat = 6,
    TBNumberKindInt32 = 7,
};

/// Numbers next to each other: a Float64Array, Float32Array or Int32Array of scripts. This is the
/// quickest way to hand over a column of numbers.
///
/// The other values that go back and forth are nil or NSNull, NSNumber, NSString, NSData (a
/// Uint8Array), NSArray and NSDictionary.
@interface TBNumbers : NSObject
@property(nonatomic, readonly) TBNumberKind kind;
/// The numbers in memory.
@property(nonatomic, readonly) NSData *data;
@property(nonatomic, readonly) NSUInteger count;
- (instancetype)initWithKind:(TBNumberKind)kind data:(NSData *)data NS_DESIGNATED_INITIALIZER;
- (instancetype)initWithDoubles:(NSData *)data NS_SWIFT_NAME(init(doubles:));
- (instancetype)init NS_UNAVAILABLE;
@end

/// What a loader answers with: first the head, then data, then the end or a failure. This can happen
/// on any thread. A reply that is given up fails by itself.
@interface TBReply : NSObject
/// Nobody waits for it any more.
@property(readonly) BOOL isCancelled;
- (void)headWithStatus:(NSInteger)status
               headers:(NSDictionary<NSString *, NSString *> *)headers
                   url:(nullable NSURL *)url NS_SWIFT_NAME(head(status:headers:url:));
- (void)data:(NSData *)data NS_SWIFT_NAME(data(_:));
- (void)end;
- (void)failWithReason:(NSString *)why NS_SWIFT_NAME(fail(_:));
- (instancetype)init NS_UNAVAILABLE;
@end

/// Loads something for a page. Returns NO to leave it to the view.
typedef BOOL (^TBLoader)(NSURLRequest *request, TBReply *reply);

/// A function for scripts. If the result is an NSError, the script gets an exception.
typedef id _Nullable (^TBFunction)(NSArray *arguments);
/// Gives the result or, with an NSError, the failure of an asynchronous function, on any thread.
typedef void (^TBAnswer)(id _Nullable result);
typedef void (^TBAsyncFunction)(NSArray *arguments, TBAnswer answer);

/// Settings for a view. What is missing here, such as the size and dark mode, comes from the system.
@interface TBConfiguration : NSObject
/// Behind pages that have no background of their own. White by default; can be transparent.
@property(nonatomic) UIColor *background;
/// Such as "en-US"; by default the one of the user.
@property(nonatomic, copy) NSString *language;
@property(nonatomic) NSTimeZone *timeZone;
/// Where localStorage is kept. By default a file in the folder for application support.
@property(nonatomic, nullable) NSURL *storage;
/// The most that scripts can use, in bytes, or 0.
@property(nonatomic) NSUInteger memoryLimit;
/// Whether pages can load file: addresses, such as those in the bundle of the application. YES by default.
@property(nonatomic) BOOL readsFiles;
/// Whether links are followed in the view. If not, there is an event "navigate" for each.
@property(nonatomic) BOOL followsLinks;
/// Fonts by the name of their family.
@property(nonatomic, copy) NSDictionary<NSString *, NSData *> *fonts;
/// Is asked first for everything that pages load.
@property(nonatomic, copy, nullable) TBLoader loader;
@end

@protocol TBViewDelegate <NSObject>
@optional
/// Something has happened; docs/EMBEDDING.md lists the names and values. If this returns NO, the
/// view does what is usual, if there is something.
- (BOOL)browserView:(TBView *)view
        handleEvent:(NSString *)name
              value:(id)value NS_SWIFT_NAME(browserView(_:handleEvent:value:));
@end

/// Shows pages.
@interface TBView : UIView
@property(nonatomic, weak, nullable) id<TBViewDelegate> delegate;
/// The address of the page.
@property(nonatomic, readonly) NSString *url;
@property(nonatomic, readonly) NSString *title;
/// Whether the page only gets the space above the keyboard on the screen. YES by default.
@property(nonatomic) BOOL avoidsKeyboard;
/// The view for the functions in tinybrowser.h. Call -refresh after you have used one.
@property(nonatomic, readonly, nullable) struct tb_view *handle;

- (instancetype)initWithFrame:(CGRect)frame;
- (instancetype)initWithFrame:(CGRect)frame configuration:(TBConfiguration *)configuration NS_DESIGNATED_INITIALIZER;
- (nullable instancetype)initWithCoder:(NSCoder *)coder NS_DESIGNATED_INITIALIZER;

- (void)loadURL:(NSString *)url NS_SWIFT_NAME(loadURL(_:));
/// `base` is where the addresses in the page start.
- (void)loadHTML:(NSString *)html base:(NSString *)base NS_SWIFT_NAME(loadHTML(_:base:));
- (void)reload;
/// Goes some steps in the history. Returns NO if that is not possible.
- (BOOL)goBy:(NSInteger)steps NS_SWIFT_NAME(go(by:));
- (BOOL)canGoBy:(NSInteger)steps NS_SWIFT_NAME(canGo(by:));

/// Runs a script and returns its result, or nil after an exception. A result of null is NSNull.
- (nullable id)evaluate:(NSString *)source error:(NSError **)error NS_SWIFT_NAME(evaluate(_:));
/// Makes `host.name(...)` available for scripts.
- (void)bind:(NSString *)name to:(TBFunction)function NS_SWIFT_NAME(bind(_:_:));
/// The same for something that takes a while: scripts get a promise.
- (void)bindAsync:(NSString *)name to:(TBAsyncFunction)function NS_SWIFT_NAME(bindAsync(_:_:));
/// Sends an event "message" to the `host` object of the page.
- (void)postMessage:(nullable id)value NS_SWIFT_NAME(postMessage(_:));
/// Answers the event "choosefiles".
- (void)chooseFiles:(NSArray<NSURL *> *)files NS_SWIFT_NAME(chooseFiles(_:));

/// Takes care of what the page has to do now.
- (void)refresh;
/// Ends the page. The view stays empty. Happens by itself when the view goes away.
- (void)close;
@end

NS_ASSUME_NONNULL_END
