#import "native.h"
#import <CFNetwork/CFNetwork.h>

#define GLINT_HTTP_LIMIT (8 * 1024 * 1024)

@interface GlintHTTPDelegate : NSObject <NSURLSessionDataDelegate, NSURLSessionTaskDelegate>
@property dispatch_semaphore_t finished;
@property NSMutableData *data;
@property NSHTTPURLResponse *response;
@property NSError *error;
@property BOOL tooBig;
@property (atomic) uint64_t sent;
@end

@implementation GlintHTTPDelegate
- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)task didReceiveResponse:(NSURLResponse *)response
    completionHandler:(void (^)(NSURLSessionResponseDisposition))completionHandler {
    self.response = [response isKindOfClass:NSHTTPURLResponse.class] ? (NSHTTPURLResponse *)response : nil;
    completionHandler(self.response ? NSURLSessionResponseAllow : NSURLSessionResponseCancel);
}

- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)task didReceiveData:(NSData *)data {
    if (data.length > GLINT_HTTP_LIMIT - self.data.length) {
        self.tooBig = YES;
        [task cancel];
        return;
    }
    [self.data appendData:data];
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didSendBodyData:(int64_t)bytesSent
    totalBytesSent:(int64_t)sent totalBytesExpectedToSend:(int64_t)total {
    self.sent = sent > 0 ? (uint64_t)sent : 0;
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didCompleteWithError:(NSError *)error {
    self.error = error;
    dispatch_semaphore_signal(self.finished);
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task willPerformHTTPRedirection:(NSHTTPURLResponse *)response
    newRequest:(NSURLRequest *)request completionHandler:(void (^)(NSURLRequest *))completionHandler {
    NSURL *from = response.URL, *to = request.URL;
    BOOL same = [from.scheme.lowercaseString isEqualToString:to.scheme.lowercaseString]
        && [from.host.lowercaseString isEqualToString:to.host.lowercaseString]
        && (from.port == to.port || [from.port isEqual:to.port]);
    if (same || [request.HTTPMethod isEqualToString:@"GET"]) {
        NSMutableURLRequest *safe = [request mutableCopy];
        if (!same) {
            for (NSString *key in safe.allHTTPHeaderFields) [safe setValue:nil forHTTPHeaderField:key];
        }
        completionHandler(safe);
    } else {
        completionHandler(nil);
    }
}
@end

void glint_mac_http(const GlintHTTP *options, GlintHTTPProgress progress, GlintHTTPDone done, void *context) {
    @autoreleasepool {
        NSURL *url = [NSURL URLWithString:@(options->url)];
        if (!url || !url.host.length || ![@[@"http", @"https"] containsObject:url.scheme.lowercaseString]) {
            return done(context, 0, NULL, NULL, NULL, 0, "invalid http address");
        }
        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
        request.HTTPMethod = @(options->method);
        for (size_t i = 0; i < options->headerCount; ++i) {
            [request setValue:@(options->headers[i].value) forHTTPHeaderField:@(options->headers[i].key)];
        }
        NSURLSessionConfiguration *configuration = NSURLSessionConfiguration.ephemeralSessionConfiguration;
        configuration.timeoutIntervalForRequest = 60;
        configuration.timeoutIntervalForResource = 900;
        configuration.HTTPShouldSetCookies = NO;
        configuration.URLCredentialStorage = nil;
        if (options->direct) {
            configuration.connectionProxyDictionary = @{ @"HTTPEnable": @0, @"HTTPSEnable": @0, @"SOCKSEnable": @0 };
        } else if (options->proxyHost) {
            NSString *host = @(options->proxyHost);
            NSNumber *port = @(options->proxyPort);
            configuration.connectionProxyDictionary = @{
                @"HTTPEnable": @1, @"HTTPProxy": host, @"HTTPPort": port,
                @"HTTPSEnable": @1, @"HTTPSProxy": host, @"HTTPSPort": port,
                @"SOCKSEnable": @0,
            };
        }
        GlintHTTPDelegate *delegate = [GlintHTTPDelegate new];
        delegate.finished = dispatch_semaphore_create(0);
        delegate.data = [NSMutableData data];
        NSURLSession *session = [NSURLSession sessionWithConfiguration:configuration delegate:delegate delegateQueue:nil];
        NSURLSessionTask *task = options->body
            ? [session uploadTaskWithRequest:request fromFile:[NSURL fileURLWithFileSystemRepresentation:options->body isDirectory:NO relativeToURL:nil]]
            : [session dataTaskWithRequest:request];
        bool cancelled = !progress(context, 0);
        if (cancelled) [task cancel];
        else [task resume];
        while (dispatch_semaphore_wait(delegate.finished, dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC))) {
            if (!cancelled && !progress(context, delegate.sent)) {
                cancelled = true;
                [task cancel];
            }
        }
        if (!cancelled) cancelled = !progress(context, delegate.sent);
        [session finishTasksAndInvalidate];

        if (cancelled) return done(context, 0, NULL, NULL, NULL, 0, "upload cancelled");
        NSHTTPURLResponse *response = delegate.response;
        if (delegate.error || !response) {
            NSString *error = delegate.tooBig ? @"the http response is too large" : delegate.error.localizedDescription;
            return done(context, 0, NULL, NULL, NULL, 0, (error ?: @"no http response").UTF8String);
        }
        NSMutableString *headers = [NSMutableString stringWithFormat:@"HTTP %ld\n", (long)response.statusCode];
        for (NSString *key in response.allHeaderFields) {
            [headers appendFormat:@"%@: %@\n", key, response.allHeaderFields[key]];
        }
        done(context, (uint32_t)response.statusCode, response.URL.absoluteString.UTF8String, headers.UTF8String,
            delegate.data.bytes, delegate.data.length, NULL);
    }
}
