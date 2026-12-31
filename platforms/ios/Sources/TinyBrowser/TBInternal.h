#import "TinyBrowser.h"

#import <tinybrowser.h>

NS_ASSUME_NONNULL_BEGIN

/// These belong to whoever calls this. Values that scripts cannot have become null.
tb_value *TBValueFromObject(id _Nullable object);
id TBObjectFromValue(const tb_value *_Nullable value);
NSError *TBError(NSString *why);

@interface TBReply ()
/// Takes the reply.
- (instancetype)initWithReply:(tb_reply *)reply NS_DESIGNATED_INITIALIZER;
/// Leaves the reply to somebody else.
- (void)forget;
@end

/// Loads https: and http: addresses with the system.
@interface TBSystemLoader : NSObject <NSURLSessionDataDelegate>
- (BOOL)load:(NSURLRequest *)request reply:(TBReply *)reply;
- (void)stop;
@end

/// What gets the text for a field of a page. The keyboard is on the screen while this is the first
/// responder.
@interface TBInput : UIView <UITextInput>
- (instancetype)initWithOwner:(TBView *)owner;
- (void)setType:(NSString *)type multiline:(BOOL)multiline;
/// Where the caret is, in points of the owner.
@property(nonatomic) CGRect caret;
@end

@interface TBView (Input)
- (void)insertText:(NSString *)text;
- (void)compose:(NSString *)text selection:(NSRange)selection;
/// Somebody else gets the keyboard, or loses it.
- (void)focusWillChange;
/// Presses a key and lets it go.
- (void)press:(NSString *)key code:(NSString *)code modifiers:(uint32_t)modifiers;
/// Handles keys of a real keyboard. Returns those for which the system has to do something.
- (NSSet<UIPress *> *)handlePresses:(NSSet<UIPress *> *)presses down:(BOOL)down;
@end

/// The names of keys as in scripts, or nil if a key has none.
NSString *_Nullable TBKeyName(UIKey *key);
NSString *TBKeyCode(UIKey *key);

NS_ASSUME_NONNULL_END
