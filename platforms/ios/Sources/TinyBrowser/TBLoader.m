#import "TBInternal.h"

@implementation TBReply {
    // NULL after the end.
    tb_reply *_reply;
}

- (instancetype)initWithReply:(tb_reply *)reply {
    if ((self = [super init])) _reply = reply;
    return self;
}

- (void)dealloc {
    if (_reply) tb_reply_fail(_reply, "Nobody has answered");
}

- (void)forget {
    @synchronized(self) {
        _reply = NULL;
    }
}

- (BOOL)isCancelled {
    @synchronized(self) {
        return !_reply || tb_reply_is_cancelled(_reply);
    }
}

- (void)headWithStatus:(NSInteger)status headers:(NSDictionary<NSString *, NSString *> *)headers url:(NSURL *)url {
    NSMutableString *lines = [NSMutableString string];
    [headers enumerateKeysAndObjectsUsingBlock:^(NSString *name, NSString *value, BOOL *stop) {
        NSCharacterSet *ends = NSCharacterSet.newlineCharacterSet;
        NSString *line = [[value componentsSeparatedByCharactersInSet:ends] componentsJoinedByString:@" "];
        [lines appendFormat:@"%@: %@\n", name, line];
    }];
    @synchronized(self) {
        if (_reply) tb_reply_head(_reply, (int)status, lines.UTF8String, url.absoluteString.UTF8String);
    }
}

- (void)data:(NSData *)data {
    @synchronized(self) {
        if (!_reply) return;
        [data enumerateByteRangesUsingBlock:^(const void *bytes, NSRange range, BOOL *stop) {
            tb_reply_data(self->_reply, bytes, range.length);
        }];
    }
}

- (void)end {
    @synchronized(self) {
        if (_reply) tb_reply_end(_reply);
        _reply = NULL;
    }
}

- (void)failWithReason:(NSString *)why {
    @synchronized(self) {
        if (_reply) tb_reply_fail(_reply, why.UTF8String);
        _reply = NULL;
    }
}

@end

@implementation TBSystemLoader {
    NSURLSession *_session;
    /// The replies by the numbers of their tasks.
    NSMutableDictionary<NSNumber *, TBReply *> *_replies;
}

- (instancetype)init {
    if ((self = [super init])) {
        _replies = [NSMutableDictionary dictionary];
        NSURLSessionConfiguration *configuration = NSURLSessionConfiguration.defaultSessionConfiguration;
        // The session keeps this object until -stop.
        _session = [NSURLSession sessionWithConfiguration:configuration delegate:self delegateQueue:nil];
    }
    return self;
}

- (void)stop {
    [_session invalidateAndCancel];
}

- (BOOL)load:(NSURLRequest *)request reply:(TBReply *)reply {
    NSString *scheme = request.URL.scheme.lowercaseString;
    if (![scheme isEqualToString:@"https"] && ![scheme isEqualToString:@"http"]) return NO;
    NSURLSessionDataTask *task = [_session dataTaskWithRequest:request];
    @synchronized(_replies) {
        _replies[@(task.taskIdentifier)] = reply;
    }
    [task resume];
    return YES;
}

- (TBReply *)replyFor:(NSURLSessionTask *)task {
    @synchronized(_replies) {
        return _replies[@(task.taskIdentifier)];
    }
}

- (void)URLSession:(NSURLSession *)session
              dataTask:(NSURLSessionDataTask *)task
    didReceiveResponse:(NSURLResponse *)response
     completionHandler:(void (^)(NSURLSessionResponseDisposition))next {
    TBReply *reply = [self replyFor:task];
    if (reply.isCancelled) {
        next(NSURLSessionResponseCancel);
        return;
    }
    NSInteger status = 200;
    NSMutableDictionary *headers = [NSMutableDictionary dictionary];
    if ([response isKindOfClass:NSHTTPURLResponse.class]) {
        status = ((NSHTTPURLResponse *)response).statusCode;
        BOOL isPacked = NO;
        for (NSString *name in ((NSHTTPURLResponse *)response).allHeaderFields) {
            isPacked |= [name caseInsensitiveCompare:@"content-encoding"] == NSOrderedSame;
        }
        [((NSHTTPURLResponse *)response).allHeaderFields enumerateKeysAndObjectsUsingBlock:^(
            NSString *name, NSString *value, BOOL *stop) {
            // The system has unpacked it already.
            NSString *lower = name.lowercaseString;
            BOOL isAboutPacked = [lower isEqualToString:@"content-encoding"] || [lower isEqualToString:@"content-length"];
            if (!isPacked || !isAboutPacked) headers[lower] = value;
        }];
    } else if (response.MIMEType) {
        headers[@"content-type"] = response.MIMEType;
    }
    [reply headWithStatus:status headers:headers url:response.URL];
    next(NSURLSessionResponseAllow);
}

- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)task didReceiveData:(NSData *)data {
    TBReply *reply = [self replyFor:task];
    if (reply.isCancelled) {
        [task cancel];
    } else {
        [reply data:data];
    }
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didCompleteWithError:(NSError *)error {
    TBReply *reply = [self replyFor:task];
    @synchronized(_replies) {
        [_replies removeObjectForKey:@(task.taskIdentifier)];
    }
    if (error) {
        [reply failWithReason:error.localizedDescription];
    } else {
        [reply end];
    }
}

@end
