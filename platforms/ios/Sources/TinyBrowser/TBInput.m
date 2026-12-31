#import "TBInternal.h"

/// A place in the text that an input method has not finished yet.
@interface TBPosition : UITextPosition
@property(nonatomic) NSInteger index;
@end

@implementation TBPosition
@end

@interface TBRange : UITextRange
@property(nonatomic) NSRange range;
@end

@implementation TBRange

+ (TBRange *)rangeWithRange:(NSRange)range {
    TBRange *new = [TBRange new];
    new.range = range;
    return new;
}

static TBPosition *positionAt(NSInteger index) {
    TBPosition *p = [TBPosition new];
    p.index = index;
    return p;
}

- (UITextPosition *)start {
    return positionAt((NSInteger)self.range.location);
}

- (UITextPosition *)end {
    return positionAt((NSInteger)NSMaxRange(self.range));
}

- (BOOL)isEmpty {
    return self.range.length == 0;
}

@end

// The system sees no more than the text that is being composed. The rest stays in the page, which
// also draws the selection.
@implementation TBInput {
    __weak TBView *_owner;
    NSString *_marked;
    NSRange _selection;
}

@synthesize inputDelegate, markedTextStyle, tokenizer = _tokenizer;
@synthesize autocapitalizationType, autocorrectionType, spellCheckingType, smartQuotesType, smartDashesType,
    smartInsertDeleteType, keyboardType, returnKeyType, secureTextEntry;

- (instancetype)initWithOwner:(TBView *)owner {
    if ((self = [super initWithFrame:CGRectZero])) {
        _owner = owner;
        _marked = @"";
        // Corrections need the text around the caret.
        self.autocorrectionType = UITextAutocorrectionTypeNo;
        self.spellCheckingType = UITextSpellCheckingTypeNo;
        self.smartQuotesType = UITextSmartQuotesTypeNo;
        self.smartDashesType = UITextSmartDashesTypeNo;
        self.smartInsertDeleteType = UITextSmartInsertDeleteTypeNo;
    }
    return self;
}

- (void)setType:(NSString *)type multiline:(BOOL)multiline {
    NSDictionary<NSString *, NSNumber *> *types = @{
        @"number": @(UIKeyboardTypeNumbersAndPunctuation),
        @"tel": @(UIKeyboardTypePhonePad),
        @"email": @(UIKeyboardTypeEmailAddress),
        @"url": @(UIKeyboardTypeURL),
        @"search": @(UIKeyboardTypeWebSearch),
    };
    self.keyboardType = types[type].integerValue;
    self.secureTextEntry = [type isEqualToString:@"password"];
    BOOL isSentence = multiline || [type isEqualToString:@"text"];
    self.autocapitalizationType =
        isSentence ? UITextAutocapitalizationTypeSentences : UITextAutocapitalizationTypeNone;
    self.returnKeyType = multiline ? UIReturnKeyDefault
        : [type isEqualToString:@"search"] ? UIReturnKeySearch : UIReturnKeyGo;
    _marked = @"";
    _selection = NSMakeRange(0, 0);
    [self reloadInputViews];
}

- (BOOL)canBecomeFirstResponder {
    return YES;
}

- (BOOL)becomeFirstResponder {
    BOOL is = [super becomeFirstResponder];
    [_owner focusWillChange];
    return is;
}

- (BOOL)resignFirstResponder {
    BOOL is = [super resignFirstResponder];
    [_owner focusWillChange];
    return is;
}

- (void)pressesBegan:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *rest = [_owner handlePresses:presses down:YES];
    if (rest.count) [super pressesBegan:rest withEvent:event];
}

- (void)pressesEnded:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *rest = [_owner handlePresses:presses down:NO];
    if (rest.count) [super pressesEnded:rest withEvent:event];
}

- (void)pressesCancelled:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *rest = [_owner handlePresses:presses down:NO];
    if (rest.count) [super pressesCancelled:rest withEvent:event];
}

- (BOOL)canPerformAction:(SEL)action withSender:(id)sender {
    // Everything else is up to the view around this one.
    return NO;
}

#pragma mark - Text

- (BOOL)hasText {
    // Or else the keyboard would not send the key for deleting.
    return YES;
}

- (void)insertText:(NSString *)text {
    _marked = @"";
    _selection = NSMakeRange(0, 0);
    if ([text isEqualToString:@"\n"]) {
        [_owner press:@"Enter" code:@"Enter" modifiers:0];
    } else if ([text isEqualToString:@"\t"]) {
        [_owner press:@"Tab" code:@"Tab" modifiers:0];
    } else {
        [_owner insertText:text];
    }
}

- (void)deleteBackward {
    if (_marked.length) {
        [self setMarkedText:@"" selectedRange:NSMakeRange(0, 0)];
        return;
    }
    [_owner press:@"Backspace" code:@"Backspace" modifiers:0];
}

- (void)setMarkedText:(NSString *)text selectedRange:(NSRange)range {
    _marked = [text copy] ?: @"";
    NSUInteger start = MIN(range.location, _marked.length);
    _selection = NSMakeRange(start, MIN(range.length, _marked.length - start));
    [_owner compose:_marked selection:_selection];
}

- (void)unmarkText {
    if (_marked.length) [self insertText:_marked];
}

- (NSString *)textInRange:(UITextRange *)range {
    NSRange r = NSIntersectionRange(((TBRange *)range).range, NSMakeRange(0, _marked.length));
    return [_marked substringWithRange:r];
}

- (void)replaceRange:(UITextRange *)range withText:(NSString *)text {
    if (_marked.length) {
        NSRange r = NSIntersectionRange(((TBRange *)range).range, NSMakeRange(0, _marked.length));
        text = [_marked stringByReplacingCharactersInRange:r withString:text];
    }
    [self insertText:text];
}

- (UITextRange *)selectedTextRange {
    return [TBRange rangeWithRange:_selection];
}

- (void)setSelectedTextRange:(UITextRange *)range {
    // Only the page moves the caret.
}

- (UITextRange *)markedTextRange {
    return _marked.length ? [TBRange rangeWithRange:NSMakeRange(0, _marked.length)] : nil;
}

- (id<UITextInputTokenizer>)tokenizer {
    if (!_tokenizer) _tokenizer = [[UITextInputStringTokenizer alloc] initWithTextInput:self];
    return _tokenizer;
}

#pragma mark - Places

static NSInteger indexOf(UITextPosition *position) {
    return ((TBPosition *)position).index;
}

- (UITextPosition *)beginningOfDocument {
    return positionAt(0);
}

- (UITextPosition *)endOfDocument {
    return positionAt((NSInteger)_marked.length);
}

- (UITextRange *)textRangeFromPosition:(UITextPosition *)from toPosition:(UITextPosition *)to {
    NSInteger a = indexOf(from), b = indexOf(to);
    return [TBRange rangeWithRange:NSMakeRange((NSUInteger)MIN(a, b), (NSUInteger)labs(a - b))];
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)position offset:(NSInteger)offset {
    NSInteger to = indexOf(position) + offset;
    return to >= 0 && to <= (NSInteger)_marked.length ? positionAt(to) : nil;
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)position
                             inDirection:(UITextLayoutDirection)direction
                                  offset:(NSInteger)offset {
    BOOL isBack = direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp;
    return [self positionFromPosition:position offset:isBack ? -offset : offset];
}

- (NSComparisonResult)comparePosition:(UITextPosition *)a toPosition:(UITextPosition *)b {
    return [@(indexOf(a)) compare:@(indexOf(b))];
}

- (NSInteger)offsetFromPosition:(UITextPosition *)from toPosition:(UITextPosition *)to {
    return indexOf(to) - indexOf(from);
}

- (UITextPosition *)positionWithinRange:(UITextRange *)range farthestInDirection:(UITextLayoutDirection)direction {
    BOOL isBack = direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp;
    return isBack ? range.start : range.end;
}

- (UITextRange *)characterRangeByExtendingPosition:(UITextPosition *)position
                                       inDirection:(UITextLayoutDirection)direction {
    UITextPosition *to = [self positionFromPosition:position inDirection:direction offset:1];
    return to ? [self textRangeFromPosition:position toPosition:to] : nil;
}

- (NSWritingDirection)baseWritingDirectionForPosition:(UITextPosition *)position
                                          inDirection:(UITextStorageDirection)direction {
    return NSWritingDirectionNatural;
}

- (void)setBaseWritingDirection:(NSWritingDirection)direction forRange:(UITextRange *)range {
}

- (CGRect)caretRectForPosition:(UITextPosition *)position {
    return [self convertRect:self.caret fromView:_owner];
}

- (CGRect)firstRectForRange:(UITextRange *)range {
    // Input methods show their suggestions there.
    return [self convertRect:self.caret fromView:_owner];
}

- (NSArray<UITextSelectionRect *> *)selectionRectsForRange:(UITextRange *)range {
    return @[];
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point {
    return self.endOfDocument;
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point withinRange:(UITextRange *)range {
    return range.end;
}

- (UITextRange *)characterRangeAtPoint:(CGPoint)point {
    return nil;
}

@end
