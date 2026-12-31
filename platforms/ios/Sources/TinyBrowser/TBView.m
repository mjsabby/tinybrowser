#import "TBInternal.h"

#import <stdatomic.h>

/// Pictures are kept in parts of this height, so that only some have to go to the GPU.
static const size_t kBand = 256;

@implementation TBConfiguration

- (instancetype)init {
    if ((self = [super init])) {
        _background = UIColor.whiteColor;
        _language = NSLocale.preferredLanguages.firstObject ?: @"en";
        _timeZone = NSTimeZone.localTimeZone;
        _readsFiles = YES;
        _followsLinks = YES;
        _fonts = @{};
        NSURL *folder = [NSFileManager.defaultManager URLForDirectory:NSApplicationSupportDirectory
                                                             inDomain:NSUserDomainMask
                                                    appropriateForURL:nil
                                                               create:YES
                                                                error:NULL];
        _storage = [folder URLByAppendingPathComponent:@"tinybrowser.json"];
    }
    return self;
}

@end

/// What the engine has of the view. It can stay longer than the view, and is used on any thread.
@interface TBContext : NSObject {
@public
    atomic_bool isWoken;
}
@property(weak) TBView *view;
@property(nonatomic, copy) TBLoader loader;
@property(nonatomic) TBSystemLoader *system;
@end

@implementation TBContext
@end

/// Does not keep the view, which CADisplayLink would do.
@interface TBFrames : NSObject
@property(nonatomic, weak) TBView *view;
@end

/// A function of the application.
@interface TBBound : NSObject
@property(nonatomic, copy) TBFunction function;
@property(nonatomic, copy) TBAsyncFunction later;
@property(nonatomic) NSString *failure;
@property(nonatomic, weak) TBView *view;
@end

@implementation TBBound
@end

/// The answer to a call of an asynchronous function, which is given once.
@interface TBPending : NSObject
- (instancetype)initWithAnswer:(tb_answer *)answer;
- (void)give:(id)result;
@end

@implementation TBPending {
    _Atomic(tb_answer *) _answer;
}

- (instancetype)initWithAnswer:(tb_answer *)answer {
    if ((self = [super init])) atomic_init(&_answer, answer);
    return self;
}

- (void)give:(id)result {
    tb_answer *answer = atomic_exchange(&_answer, NULL);
    if (!answer) return;
    if ([result isKindOfClass:NSError.class]) {
        tb_answer_fail(answer, [result localizedDescription].UTF8String);
    } else {
        tb_answer_give(answer, TBValueFromObject(result));
    }
}

- (void)dealloc {
    tb_answer *answer = atomic_load(&_answer);
    if (answer) tb_answer_fail(answer, "Nobody has answered");
}

@end

@interface TBView ()
- (void)drawFrame;
- (void)enter;
- (void)leave;
@end

@implementation TBFrames

- (void)frame:(CADisplayLink *)link {
    if (self.view) {
        [self.view drawFrame];
    } else {
        [link invalidate];
    }
}

@end

static void wake(void *user) {
    TBContext *context = (__bridge TBContext *)user;
    if (atomic_exchange(&context->isWoken, true)) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        atomic_store(&context->isWoken, false);
        [context.view refresh];
    });
}

static bool load(void *user, const tb_request *request, tb_reply *handle) {
    TBContext *context = (__bridge TBContext *)user;
    NSURL *url = [NSURL URLWithString:@(request->url)];
    if (!url) return false;
    BOOL isRemote = [@[@"http", @"https"] containsObject:url.scheme.lowercaseString ?: @""];
    if (!context.loader && !isRemote) return false;
    NSMutableURLRequest *new = [NSMutableURLRequest requestWithURL:url];
    new.HTTPMethod = @(request->method);
    for (NSString *line in [@(request->headers) componentsSeparatedByString:@"\n"]) {
        NSRange colon = [line rangeOfString:@": "];
        if (colon.location == NSNotFound) continue;
        [new setValue:[line substringFromIndex:NSMaxRange(colon)]
            forHTTPHeaderField:[line substringToIndex:colon.location]];
    }
    if (request->body_length) new.HTTPBody = [NSData dataWithBytes:request->body length:request->body_length];

    TBReply *reply = [[TBReply alloc] initWithReply:handle];
    TBView *view = context.view;
    [view enter];
    BOOL isTaken = context.loader && context.loader(new, reply);
    [view leave];
    if (isTaken || [context.system load:new reply:reply]) return true;
    // It goes back to the engine.
    [reply forget];
    return false;
}

static void releaseObject(void *user) {
    CFBridgingRelease(user);
}

static tb_value *call(void *user, const tb_value *arguments, const char **error) {
    TBBound *bound = (__bridge TBBound *)user;
    TBView *view = bound.view;
    [view enter];
    id result = bound.function(TBObjectFromValue(arguments));
    [view leave];
    if (![result isKindOfClass:NSError.class]) return TBValueFromObject(result);
    bound.failure = [result localizedDescription];
    *error = bound.failure.UTF8String;
    return NULL;
}

static void callLater(void *user, const tb_value *arguments, tb_answer *answer) {
    TBBound *bound = (__bridge TBBound *)user;
    TBView *view = bound.view;
    TBPending *pending = [[TBPending alloc] initWithAnswer:answer];
    [view enter];
    bound.later(TBObjectFromValue(arguments), ^(id result) {
        [pending give:result];
    });
    [view leave];
}

static uint32_t modifiersOf(UIKeyModifierFlags flags) {
    return (flags & UIKeyModifierShift ? TB_SHIFT : 0) | (flags & UIKeyModifierControl ? TB_CONTROL : 0)
        | (flags & UIKeyModifierAlternate ? TB_ALT : 0) | (flags & UIKeyModifierCommand ? TB_META : 0);
}

@implementation TBView {
    TBContext *_context;
    tb_view *_view;
    CADisplayLink *_link;
    NSTimer *_timer;
    BOOL _isRefreshing, _isUpdating, _hasFocus;
    /// How many functions of the application the engine is calling.
    int _inside;

    CGFloat _scale;
    size_t _width, _height;
    uint8_t *_pixels;
    NSArray<CALayer *> *_bands;
    CGColorSpaceRef _colors;
    /// How much of the view the keyboard covers.
    CGFloat _covered;

    TBInput *_input;
    BOOL _hasField;
    NSMapTable<UITouch *, NSNumber *> *_fingers;
    int32_t _button;
    /// A key that is held.
    NSTimer *_repeat;
    NSString *_repeated;
}

- (instancetype)initWithFrame:(CGRect)frame {
    return [self initWithFrame:frame configuration:[TBConfiguration new]];
}

- (instancetype)initWithFrame:(CGRect)frame configuration:(TBConfiguration *)configuration {
    if ((self = [super initWithFrame:frame])) [self setUp:configuration];
    return self;
}

- (instancetype)initWithCoder:(NSCoder *)coder {
    if ((self = [super initWithCoder:coder])) [self setUp:[TBConfiguration new]];
    return self;
}

- (void)setUp:(TBConfiguration *)c {
    _avoidsKeyboard = YES;
    _scale = UIScreen.mainScreen.scale;
    _colors = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    _fingers = [NSMapTable weakToStrongObjectsMapTable];
    _bands = @[];
    _context = [TBContext new];
    _context.view = self;
    _context.loader = c.loader;
    _context.system = [TBSystemLoader new];

    CGFloat r = 1, g = 1, b = 1, a = 1;
    [c.background getRed:&r green:&g blue:&b alpha:&a];
    uint32_t (^part)(CGFloat) = ^(CGFloat v) {
        return (uint32_t)lround(MIN(MAX(v, 0), 1) * 255);
    };
    self.opaque = a >= 1;

    tb_config config;
    tb_config_init(&config);
    CGSize screen = UIScreen.mainScreen.bounds.size;
    config.width = config.height = 1;
    config.scale = (float)_scale;
    config.screen_width = (uint32_t)lround(screen.width * _scale);
    config.screen_height = (uint32_t)lround(screen.height * _scale);
    config.background = part(r) << 24 | part(g) << 16 | part(b) << 8 | part(a);
    config.memory_limit = c.memoryLimit;
    config.language = c.language.UTF8String;
    config.timezone = c.timeZone.name.UTF8String;
    config.storage = c.storage.path.UTF8String;
    config.dark = self.traitCollection.userInterfaceStyle == UIUserInterfaceStyleDark;
    config.reduced_motion = UIAccessibilityIsReduceMotionEnabled();
    config.touch = true;
    config.read_files = c.readsFiles;
    config.follow_links = c.followsLinks;
    NSMutableData *fonts = [NSMutableData data];
    [c.fonts enumerateKeysAndObjectsUsingBlock:^(NSString *family, NSData *data, BOOL *stop) {
        tb_font font = {.family = family.UTF8String, .data = data.bytes, .length = data.length};
        [fonts appendBytes:&font length:sizeof font];
    }];
    config.fonts = fonts.bytes;
    config.font_count = fonts.length / sizeof(tb_font);
    config.user = (void *)CFBridgingRetain(_context);
    config.wake = wake;
    config.load = load;
    config.release = releaseObject;
    _view = tb_view_new(&config);
    NSAssert(_view, @"The header and the library are not of the same version");

    self.multipleTouchEnabled = YES;
    _input = [[TBInput alloc] initWithOwner:self];
    [self addSubview:_input];
    // A trackpad or a mouse.
    [self addGestureRecognizer:[[UIHoverGestureRecognizer alloc] initWithTarget:self action:@selector(hover:)]];
    UIPanGestureRecognizer *wheel = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(wheel:)];
    wheel.allowedScrollTypesMask = UIScrollTypeMaskAll;
    wheel.allowedTouchTypes = @[];
    [self addGestureRecognizer:wheel];

    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center addObserver:self
               selector:@selector(motionChanged)
                   name:UIAccessibilityReduceMotionStatusDidChangeNotification
                 object:nil];
    [center addObserver:self
               selector:@selector(keyboardChanged:)
                   name:UIKeyboardWillChangeFrameNotification
                 object:nil];
}

- (void)dealloc {
    [self close];
    CGColorSpaceRelease(_colors);
}

- (void)close {
    [self stop];
    [_repeat invalidate];
    _repeat = nil;
    if (!_view) return;
    if (_inside > 0) {
        // The engine is still busy with the function that has called this.
        dispatch_async(dispatch_get_main_queue(), ^{
            [self close];
        });
        return;
    }
    tb_view_free(_view);
    _view = NULL;
    [_context.system stop];
    for (CALayer *band in _bands) [band removeFromSuperlayer];
    _bands = @[];
    free(_pixels);
    _pixels = NULL;
}

- (tb_view *)handle {
    return _view;
}

- (void)enter {
    _inside++;
}

- (void)leave {
    _inside--;
}

#pragma mark - Pages

- (NSString *)take:(char *)text {
    NSString *s = text ? @(text) : @"";
    tb_text_free(text);
    return s ?: @"";
}

- (NSString *)url {
    return [self take:tb_view_url(_view)];
}

- (NSString *)title {
    return [self take:tb_view_title(_view)];
}

- (void)loadURL:(NSString *)url {
    tb_view_load_url(_view, url.UTF8String);
    [self refresh];
}

- (void)loadHTML:(NSString *)html base:(NSString *)base {
    NSData *text = [html dataUsingEncoding:NSUTF8StringEncoding allowLossyConversion:YES];
    tb_view_load_html(_view, text.bytes, text.length, base.UTF8String);
    [self refresh];
}

- (void)reload {
    tb_view_reload(_view);
    [self refresh];
}

- (BOOL)goBy:(NSInteger)steps {
    BOOL went = tb_view_go(_view, (int)steps);
    [self refresh];
    return went;
}

- (BOOL)canGoBy:(NSInteger)steps {
    return tb_view_can_go(_view, (int)steps);
}

- (id)evaluate:(NSString *)source error:(NSError **)error {
    NSData *text = [source dataUsingEncoding:NSUTF8StringEncoding allowLossyConversion:YES];
    char *why = NULL;
    tb_value *value = tb_view_eval(_view, text.length ? text.bytes : "", text.length, &why);
    if (!value) {
        NSString *reason = why ? [self take:why] : @"The view cannot be used now";
        if (error) *error = TBError(reason);
        return nil;
    }
    id result = TBObjectFromValue(value);
    tb_value_free(value);
    [self refresh];
    return result;
}

- (void)bind:(NSString *)name to:(TBFunction)function {
    TBBound *bound = [TBBound new];
    bound.function = function;
    bound.view = self;
    tb_view_bind(_view, name.UTF8String, call, (void *)CFBridgingRetain(bound), releaseObject);
}

- (void)bindAsync:(NSString *)name to:(TBAsyncFunction)function {
    TBBound *bound = [TBBound new];
    bound.later = function;
    bound.view = self;
    tb_view_bind_async(_view, name.UTF8String, callLater, (void *)CFBridgingRetain(bound), releaseObject);
}

- (void)postMessage:(id)value {
    tb_value *message = TBValueFromObject(value);
    tb_view_post_message(_view, message);
    tb_value_free(message);
    [self refresh];
}

- (void)chooseFiles:(NSArray<NSURL *> *)urls {
    NSMutableData *files = [NSMutableData data];
    NSMutableArray *contents = [NSMutableArray array];
    for (NSURL *url in urls) {
        BOOL isGuarded = [url startAccessingSecurityScopedResource];
        NSData *data = [NSData dataWithContentsOfURL:url];
        NSDate *date = nil;
        [url getResourceValue:&date forKey:NSURLContentModificationDateKey error:NULL];
        if (isGuarded) [url stopAccessingSecurityScopedResource];
        if (!data) continue;
        // It has to stay until the engine has read it.
        [contents addObject:data];
        tb_file file = {
            .name = url.lastPathComponent.UTF8String,
            .type = "",
            .data = data.bytes,
            .length = data.length,
            .modified = date.timeIntervalSince1970 * 1000,
        };
        [files appendBytes:&file length:sizeof file];
    }
    tb_view_choose_files(_view, files.bytes, contents.count);
    [self refresh];
}

#pragma mark - Time and pictures

- (void)refresh {
    if (_isRefreshing || !_view) return;
    _isRefreshing = YES;
    __weak TBView *weak = self;
    dispatch_async(dispatch_get_main_queue(), ^{
        TBView *view = weak;
        if (!view) return;
        view->_isRefreshing = NO;
        [view update];
    });
}

- (void)stop {
    [_timer invalidate];
    _timer = nil;
    [_link invalidate];
    _link = nil;
}

- (void)update {
    // A delegate can do something that comes back here.
    if (!_view || _isUpdating) return;
    _isUpdating = YES;
    double milliseconds = 0;
    tb_wait wait = tb_view_run(_view, &milliseconds);
    [self tell];
    _isUpdating = NO;
    [_timer invalidate];
    _timer = nil;
    if (!_view) return;
    if (wait == TB_WAIT_FRAME && self.window && _width > 0) {
        if (!_link) {
            TBFrames *frames = [TBFrames new];
            frames.view = self;
            _link = [CADisplayLink displayLinkWithTarget:frames selector:@selector(frame:)];
            [_link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
        }
        _link.paused = NO;
        return;
    }
    _link.paused = YES;
    if (wait == TB_WAIT_UNTIL) {
        __weak TBView *weak = self;
        _timer = [NSTimer timerWithTimeInterval:milliseconds / 1000 repeats:NO block:^(NSTimer *timer) {
            [weak update];
        }];
        [NSRunLoop.mainRunLoop addTimer:_timer forMode:NSRunLoopCommonModes];
    }
}

- (void)drawFrame {
    _link.paused = YES;
    if (!_view || !_pixels) return;
    tb_rect areas[TB_MAX_RECTS];
    size_t count = tb_view_frame(_view, areas, TB_MAX_RECTS);
    size_t stride = _width * 4;
    for (size_t i = 0; i < count; i++) tb_view_paint(_view, _pixels, stride, &areas[i], TB_BGRA);
    [CATransaction begin];
    CATransaction.disableActions = YES;
    for (size_t b = 0; b < _bands.count; b++) {
        size_t from = b * kBand, to = MIN(_height, from + kBand);
        BOOL isTouched = NO;
        for (size_t i = 0; i < count; i++) {
            isTouched |= areas[i].y < (int32_t)to && areas[i].y + areas[i].height > (int32_t)from;
        }
        if (isTouched) _bands[b].contents = (__bridge_transfer id)[self copyImageFrom:from to:to];
    }
    [CATransaction commit];
    [self update];
}

/// Some rows of the picture, copied because the GPU gets them later.
- (CGImageRef)copyImageFrom:(size_t)from to:(size_t)to {
    size_t stride = _width * 4;
    CFDataRef data = CFDataCreate(NULL, _pixels + from * stride, (CFIndex)((to - from) * stride));
    CGDataProviderRef provider = CGDataProviderCreateWithCFData(data);
    CGImageAlphaInfo alpha = self.opaque ? kCGImageAlphaNoneSkipFirst : kCGImageAlphaPremultipliedFirst;
    CGImageRef image = CGImageCreate(_width, to - from, 8, 32, stride, _colors,
        (CGBitmapInfo)alpha | kCGBitmapByteOrder32Little, provider, NULL, false, kCGRenderingIntentDefault);
    CGDataProviderRelease(provider);
    CFRelease(data);
    return image;
}

- (void)layoutSubviews {
    [super layoutSubviews];
    if (self.window) _scale = self.window.screen.scale;
    CGSize size = self.bounds.size;
    size_t width = (size_t)MAX(0, lround(size.width * _scale));
    size_t height = (size_t)MAX(0, lround((size.height - _covered) * _scale));
    if (!_view || (width == _width && height == _height)) return;
    _width = width;
    _height = height;
    for (CALayer *band in _bands) [band removeFromSuperlayer];
    _bands = @[];
    free(_pixels);
    _pixels = NULL;
    if (width == 0 || height == 0) return;
    _pixels = calloc(height, width * 4);
    if (!_pixels) return;
    NSMutableArray *bands = [NSMutableArray array];
    for (size_t top = 0; top < height; top += kBand) {
        CALayer *band = [CALayer layer];
        band.opaque = self.opaque;
        band.frame = CGRectMake(0, top / _scale, width / _scale, MIN(kBand, height - top) / _scale);
        [self.layer addSublayer:band];
        [bands addObject:band];
    }
    _bands = bands;
    tb_view_resize(_view, (uint32_t)width, (uint32_t)height, (float)_scale);
    [self sendSafeArea];
    tb_view_invalidate(_view);
    // Without this, the view would be empty until the next picture.
    tb_view_run(_view, NULL);
    [self drawFrame];
}

- (void)didMoveToWindow {
    [super didMoveToWindow];
    if (self.window) {
        [self setNeedsLayout];
        [self refresh];
    } else {
        [self stop];
    }
}

- (void)traitCollectionDidChange:(UITraitCollection *)previous {
    [super traitCollectionDidChange:previous];
    tb_view_set_dark(_view, self.traitCollection.userInterfaceStyle == UIUserInterfaceStyleDark);
    [self setNeedsLayout];
    [self refresh];
}

- (void)motionChanged {
    tb_view_set_reduced_motion(_view, UIAccessibilityIsReduceMotionEnabled());
    [self refresh];
}

- (void)safeAreaInsetsDidChange {
    [super safeAreaInsetsDidChange];
    [self sendSafeArea];
    [self refresh];
}

- (void)sendSafeArea {
    UIEdgeInsets i = self.safeAreaInsets;
    CGFloat bottom = MAX(0, i.bottom - _covered);
    tb_view_set_safe_area(_view, (float)i.top, (float)i.right, (float)bottom, (float)i.left);
}

- (void)keyboardChanged:(NSNotification *)note {
    CGFloat covered = 0;
    UIScreen *screen = self.window.screen;
    if (_avoidsKeyboard && _hasField && screen) {
        CGRect keys = [note.userInfo[UIKeyboardFrameEndUserInfoKey] CGRectValue];
        CGRect own = [self convertRect:keys fromCoordinateSpace:screen.coordinateSpace];
        CGRect shared = CGRectIntersection(own, self.bounds);
        // One that floats covers no more than any other window.
        BOOL isAtBottom = !CGRectIsEmpty(shared) && CGRectGetMaxY(shared) >= CGRectGetMaxY(self.bounds) - 1;
        if (isAtBottom) covered = MIN(shared.size.height, self.bounds.size.height);
    }
    if (covered == _covered) return;
    _covered = covered;
    [self setNeedsLayout];
}

#pragma mark - What the page tells

- (void)tell {
    tb_event event;
    while (_view && tb_view_next_event(_view, &event)) {
        NSString *name = @(event.name);
        id value = TBObjectFromValue(event.value);
        id<TBViewDelegate> delegate = self.delegate;
        BOOL isDone = [delegate respondsToSelector:@selector(browserView:handleEvent:value:)]
            && [delegate browserView:self handleEvent:name value:value];
        if (_view && !isDone) [self handle:event.kind value:value];
    }
}

- (void)handle:(tb_event_kind)kind value:(id)value {
    switch (kind) {
        case TB_EVENT_TITLE:
            self.accessibilityLabel = value;
            break;
        case TB_EVENT_CONSOLE:
            NSLog(@"tinybrowser: %@: %@", value[@"level"], value[@"text"]);
            break;
        case TB_EVENT_FAILED:
            NSLog(@"tinybrowser: %@: %@", value[@"url"], value[@"why"]);
            break;
        case TB_EVENT_COPY:
            UIPasteboard.generalPasteboard.string = value;
            break;
        case TB_EVENT_PASTE: {
            NSString *text = UIPasteboard.generalPasteboard.string;
            if (text) tb_view_paste(_view, text.UTF8String);
            [self refresh];
            break;
        }
        case TB_EVENT_TEXT_INPUT:
            [self setField:value == NSNull.null ? nil : value];
            break;
        case TB_EVENT_ALERT: {
            UIAlertController *alert = [UIAlertController alertControllerWithTitle:nil
                                                                           message:value
                                                                    preferredStyle:UIAlertControllerStyleAlert];
            [alert addAction:[UIAlertAction actionWithTitle:@"OK" style:UIAlertActionStyleDefault handler:nil]];
            [self.controller presentViewController:alert animated:YES completion:nil];
            break;
        }
        case TB_EVENT_NAVIGATE: {
            NSURL *url = [NSURL URLWithString:value[@"url"]];
            if ([@[@"http", @"https", @"mailto"] containsObject:url.scheme.lowercaseString ?: @""]) {
                [UIApplication.sharedApplication openURL:url options:@{} completionHandler:nil];
            }
            break;
        }
        case TB_EVENT_CHOOSE_FILES:
            // Nothing is chosen, so that the page can go on.
            [self chooseFiles:@[]];
            break;
        default:
            break;
    }
}

/// The controller that shows this view.
- (UIViewController *)controller {
    UIResponder *r = self;
    while (r && ![r isKindOfClass:UIViewController.class]) r = r.nextResponder;
    UIViewController *controller = (UIViewController *)r ?: self.window.rootViewController;
    while (controller.presentedViewController) controller = controller.presentedViewController;
    return controller;
}

#pragma mark - Fingers and mice

- (BOOL)send:(tb_phase)phase
         kind:(tb_pointer_kind)kind
           at:(CGPoint)place
           id:(int32_t)number
     pressure:(CGFloat)pressure
    modifiers:(UIKeyModifierFlags)flags {
    tb_pointer event = {
        .phase = phase,
        .kind = kind,
        .x = (float)place.x,
        .y = (float)place.y,
        .button = _button,
        .id = number,
        .pressure = (float)MIN(MAX(pressure, 0), 1),
        .modifiers = modifiersOf(flags),
    };
    return tb_view_pointer(_view, &event);
}

- (void)send:(tb_phase)phase touches:(NSSet<UITouch *> *)touches event:(UIEvent *)event {
    for (UITouch *touch in touches) {
        NSNumber *number = [_fingers objectForKey:touch];
        if (!number) {
            int32_t free = 0;
            NSArray *taken = _fingers.objectEnumerator.allObjects;
            while ([taken containsObject:@(free)]) free++;
            number = @(free);
            [_fingers setObject:number forKey:touch];
        }
        tb_pointer_kind kind = touch.type == UITouchTypeIndirectPointer ? TB_MOUSE
            : touch.type == UITouchTypePencil ? TB_PEN : TB_TOUCH;
        CGFloat pressure = touch.maximumPossibleForce > 0 ? touch.force / touch.maximumPossibleForce : 0;
        if (phase == TB_DOWN) {
            BOOL isRight = kind == TB_MOUSE && event.buttonMask & UIEventButtonMaskSecondary;
            _button = isRight ? TB_BUTTON_RIGHT : TB_BUTTON_LEFT;
        }
        [self send:phase
                 kind:kind
                   at:[touch locationInView:self]
                   id:number.intValue
             pressure:pressure
            modifiers:event.modifierFlags];
        if (phase == TB_UP || phase == TB_CANCEL) [_fingers removeObjectForKey:touch];
    }
    [self update];
}

- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (!self.isFirstResponder && !_input.isFirstResponder) [self becomeFirstResponder];
    [self send:TB_DOWN touches:touches event:event];
}

- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    [self send:TB_MOVE touches:touches event:event];
}

- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    [self send:TB_UP touches:touches event:event];
    // The user can have hidden the keyboard meanwhile.
    if (_hasField && !_input.isFirstResponder) [_input becomeFirstResponder];
}

- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    [self send:TB_CANCEL touches:touches event:event];
}

- (void)hover:(UIHoverGestureRecognizer *)recognizer {
    BOOL isOver = recognizer.state == UIGestureRecognizerStateBegan || recognizer.state == UIGestureRecognizerStateChanged;
    [self send:isOver ? TB_MOVE : TB_LEAVE
             kind:TB_MOUSE
               at:[recognizer locationInView:self]
               id:0
         pressure:0
        modifiers:recognizer.modifierFlags];
    [self update];
}

- (void)wheel:(UIPanGestureRecognizer *)recognizer {
    CGPoint by = [recognizer translationInView:self], at = [recognizer locationInView:self];
    [recognizer setTranslation:CGPointZero inView:self];
    if (by.x == 0 && by.y == 0) return;
    tb_view_wheel(_view, (float)at.x, (float)at.y, (float)-by.x, (float)-by.y, modifiersOf(recognizer.modifierFlags));
    [self update];
}

#pragma mark - Keys and text

- (BOOL)canBecomeFirstResponder {
    return _view != NULL;
}

- (BOOL)becomeFirstResponder {
    BOOL is = [super becomeFirstResponder];
    [self focusWillChange];
    return is;
}

- (BOOL)resignFirstResponder {
    BOOL is = [super resignFirstResponder];
    [self focusWillChange];
    return is;
}

/// Tells the engine when it is known who has the keyboard now.
- (void)focusWillChange {
    __weak TBView *weak = self;
    dispatch_async(dispatch_get_main_queue(), ^{
        TBView *view = weak;
        if (!view) return;
        BOOL on = view.isFirstResponder || view->_input.isFirstResponder;
        if (on == view->_hasFocus) return;
        view->_hasFocus = on;
        if (!on) [view stopRepeating];
        tb_view_focus(view->_view, on);
        [view refresh];
    });
}

- (void)setField:(NSDictionary *)field {
    _hasField = field != nil;
    if (!field) {
        if (_input.isFirstResponder) [self becomeFirstResponder];
        return;
    }
    NSArray<NSNumber *> *caret = field[@"caret"];
    if (caret.count == 4) {
        _input.caret = CGRectMake(caret[0].doubleValue, caret[1].doubleValue, caret[2].doubleValue, caret[3].doubleValue);
    }
    [_input setType:field[@"type"] multiline:[field[@"multiline"] boolValue]];
    // Pages do not open the keyboard before the user has touched them.
    if (self.isFirstResponder) [_input becomeFirstResponder];
}

- (void)press:(NSString *)key code:(NSString *)code modifiers:(uint32_t)modifiers {
    tb_view_key(_view, key.UTF8String, code.UTF8String, true, false, modifiers);
    tb_view_key(_view, key.UTF8String, code.UTF8String, false, false, modifiers);
    [self update];
}

- (void)insertText:(NSString *)text {
    tb_view_text(_view, text.UTF8String);
    [self update];
}

- (void)compose:(NSString *)text selection:(NSRange)selection {
    int32_t (^bytes)(NSUInteger) = ^(NSUInteger index) {
        return (int32_t)[[text substringToIndex:index] lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
    };
    tb_view_compose(_view, text.UTF8String, bytes(selection.location), bytes(NSMaxRange(selection)));
    [self update];
}

- (NSSet<UIPress *> *)handlePresses:(NSSet<UIPress *> *)presses down:(BOOL)down {
    NSMutableSet *rest = [NSMutableSet set];
    for (UIPress *press in presses) {
        NSString *name = press.key ? TBKeyName(press.key) : nil;
        // An input method gets everything while it is at work.
        if (!name || (_input.isFirstResponder && _input.markedTextRange)) {
            [rest addObject:press];
            continue;
        }
        NSString *code = TBKeyCode(press.key);
        uint32_t modifiers = modifiersOf(press.key.modifierFlags);
        BOOL isUsed = tb_view_key(_view, name.UTF8String, code.UTF8String, down, false, modifiers);
        BOOL isCharacter = [name rangeOfComposedCharacterSequenceAtIndex:0].length == name.length;
        BOOL isText = isCharacter && !(modifiers & (TB_CONTROL | TB_META));
        BOOL isModifier = [@[@"Shift", @"Control", @"Alt", @"Meta", @"CapsLock"] containsObject:name];
        if (!down) {
            if ([_repeated isEqualToString:code]) [self stopRepeating];
            [rest addObject:press];
        } else if (isUsed && !isModifier) {
            if (!isText) [self repeat:name code:code modifiers:modifiers];
        } else if (isText && !_input.isFirstResponder) {
            tb_view_text(_view, name.UTF8String);
        } else if (isText || isModifier || !_input.isFirstResponder || modifiers & TB_META) {
            // The system makes text of it, or knows a shortcut.
            [rest addObject:press];
        }
    }
    [self update];
    return rest;
}

- (void)repeat:(NSString *)name code:(NSString *)code modifiers:(uint32_t)modifiers {
    [self stopRepeating];
    _repeated = code;
    __weak TBView *weak = self;
    NSDate *start = [NSDate dateWithTimeIntervalSinceNow:0.4];
    _repeat = [[NSTimer alloc] initWithFireDate:start interval:0.05 repeats:YES block:^(NSTimer *timer) {
        TBView *view = weak;
        if (!view) return;
        tb_view_key(view->_view, name.UTF8String, code.UTF8String, true, true, modifiers);
        [view update];
    }];
    [NSRunLoop.mainRunLoop addTimer:_repeat forMode:NSRunLoopCommonModes];
}

- (void)stopRepeating {
    [_repeat invalidate];
    _repeat = nil;
    _repeated = nil;
}

- (void)pressesBegan:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *rest = [self handlePresses:presses down:YES];
    if (rest.count) [super pressesBegan:rest withEvent:event];
}

- (void)pressesEnded:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *rest = [self handlePresses:presses down:NO];
    if (rest.count) [super pressesEnded:rest withEvent:event];
}

- (void)pressesCancelled:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *rest = [self handlePresses:presses down:NO];
    if (rest.count) [super pressesCancelled:rest withEvent:event];
}

- (BOOL)canPerformAction:(SEL)action withSender:(id)sender {
    BOOL isForFields = action == @selector(cut:) || action == @selector(paste:);
    if (isForFields) return _hasField;
    if (action == @selector(copy:) || action == @selector(selectAll:)) return YES;
    return [super canPerformAction:action withSender:sender];
}

- (void)cut:(id)sender {
    [self press:@"x" code:@"KeyX" modifiers:TB_META];
}

- (void)copy:(id)sender {
    [self press:@"c" code:@"KeyC" modifiers:TB_META];
}

- (void)paste:(id)sender {
    [self press:@"v" code:@"KeyV" modifiers:TB_META];
}

- (void)selectAll:(id)sender {
    [self press:@"a" code:@"KeyA" modifiers:TB_META];
}

@end
