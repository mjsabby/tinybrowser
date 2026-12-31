#import "TBInternal.h"

@implementation TBNumbers

- (instancetype)initWithKind:(TBNumberKind)kind data:(NSData *)data {
    if ((self = [super init])) {
        _kind = kind;
        _data = [data copy];
    }
    return self;
}

- (instancetype)initWithDoubles:(NSData *)data {
    return [self initWithKind:TBNumberKindDouble data:data];
}

- (NSUInteger)count {
    return self.data.length / (self.kind == TBNumberKindDouble ? sizeof(double) : sizeof(float));
}

@end

/// Lists and maps deeper than this are cut off, which also ends circles.
static const int kMaxDepth = 200;

static tb_value *valueFrom(id object, int depth) {
    if (object == nil || object == NSNull.null || depth > kMaxDepth) return tb_value_null();
    if ([object isKindOfClass:NSNumber.class]) {
        BOOL isBool = CFGetTypeID((__bridge CFTypeRef)object) == CFBooleanGetTypeID();
        return isBool ? tb_value_bool([object boolValue]) : tb_value_number([object doubleValue]);
    }
    if ([object isKindOfClass:NSString.class]) {
        NSData *text = [object dataUsingEncoding:NSUTF8StringEncoding allowLossyConversion:YES];
        return tb_value_text(text.length ? text.bytes : "", text.length);
    }
    if ([object isKindOfClass:NSData.class]) return tb_value_bytes([object bytes], [object length]);
    if ([object isKindOfClass:TBNumbers.class]) {
        TBNumbers *numbers = object;
        const void *data = numbers.data.bytes;
        switch (numbers.kind) {
            case TBNumberKindDouble:
                return tb_value_doubles(data, numbers.count);
            case TBNumberKindFloat:
                return tb_value_floats(data, numbers.count);
            case TBNumberKindInt32:
                return tb_value_ints(data, numbers.count);
        }
    }
    if ([object isKindOfClass:NSArray.class]) {
        tb_value *list = tb_value_list();
        for (id item in object) tb_list_add(list, valueFrom(item, depth + 1));
        return list;
    }
    if ([object isKindOfClass:NSDictionary.class]) {
        tb_value *map = tb_value_map();
        [object enumerateKeysAndObjectsUsingBlock:^(id key, id item, BOOL *stop) {
            tb_map_set(map, [key description].UTF8String, valueFrom(item, depth + 1));
        }];
        return map;
    }
    return tb_value_null();
}

tb_value *TBValueFromObject(id object) {
    return valueFrom(object, 0);
}

static NSString *textFrom(const char *text, size_t length) {
    return [[NSString alloc] initWithBytes:text length:length encoding:NSUTF8StringEncoding] ?: @"";
}

id TBObjectFromValue(const tb_value *value) {
    size_t n = 0;
    switch (value ? tb_value_type(value) : TB_NULL) {
        case TB_NULL:
            return NSNull.null;
        case TB_BOOL:
            return @((BOOL)tb_value_as_bool(value));
        case TB_NUMBER:
            return @(tb_value_as_number(value));
        case TB_TEXT: {
            const char *text = tb_value_as_text(value, &n);
            return textFrom(text, n);
        }
        case TB_BYTES: {
            const void *data = tb_value_as_array(value, &n);
            return [NSData dataWithBytes:data length:n];
        }
        case TB_DOUBLES:
        case TB_FLOATS:
        case TB_INTS: {
            const void *data = tb_value_as_array(value, &n);
            TBNumberKind kind = (TBNumberKind)tb_value_type(value);
            size_t size = kind == TBNumberKindDouble ? sizeof(double) : sizeof(float);
            return [[TBNumbers alloc] initWithKind:kind data:[NSData dataWithBytes:data length:n * size]];
        }
        case TB_LIST: {
            size_t count = tb_value_count(value);
            NSMutableArray *list = [NSMutableArray arrayWithCapacity:count];
            for (size_t i = 0; i < count; i++) [list addObject:TBObjectFromValue(tb_value_at(value, i))];
            return list;
        }
        case TB_MAP: {
            size_t count = tb_value_count(value);
            NSMutableDictionary *map = [NSMutableDictionary dictionaryWithCapacity:count];
            for (size_t i = 0; i < count; i++) {
                map[@(tb_value_name_at(value, i))] = TBObjectFromValue(tb_value_at(value, i));
            }
            return map;
        }
    }
    return NSNull.null;
}

NSError *TBError(NSString *why) {
    return [NSError errorWithDomain:@"org.tinybrowser" code:1 userInfo:@{NSLocalizedDescriptionKey: why}];
}
