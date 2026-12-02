#import "MultiTouch.h"

#import <UIKit/UIKit.h>
#import <XCTest/XCTest.h>

// XCTest's own event types. They are private, so they are looked up by name
// and only these methods are declared.
@protocol PointerEventPath <NSObject>
- (id)initForTouchAtPoint:(CGPoint)point offset:(double)offset;
- (void)moveToPoint:(CGPoint)point atOffset:(double)offset;
- (void)liftUpAtOffset:(double)offset;
@end

@protocol SynthesizedEventRecord <NSObject>
- (id)initWithName:(NSString *)name interfaceOrientation:(UIInterfaceOrientation)orientation;
- (void)addPointerEventPath:(id)path;
@end

@protocol EventSynthesizer <NSObject>
- (void)synthesizeEvent:(id)record completion:(void (^)(BOOL, NSError *))completion;
@end

@implementation FingerPath
- (instancetype)initFrom:(CGPoint)from to:(CGPoint)to {
    if ((self = [super init])) {
        _from = from;
        _to = to;
    }
    return self;
}
@end

static NSError *Missing(NSString *what) {
    return [NSError errorWithDomain:@"MultiTouch"
                               code:1
                           userInfo:@{NSLocalizedDescriptionKey : [what stringByAppendingString:@" is missing from XCTest"]}];
}

void MultiTouchPlay(NSArray<FingerPath *> *fingers, NSTimeInterval duration,
                    void (^completion)(NSError *_Nullable error)) {
    Class pathClass = NSClassFromString(@"XCPointerEventPath");
    Class recordClass = NSClassFromString(@"XCSynthesizedEventRecord");
    XCUIDevice *device = XCUIDevice.sharedDevice;
    SEL synthesizerSelector = NSSelectorFromString(@"eventSynthesizer");

    if (pathClass == nil) {
        completion(Missing(@"XCPointerEventPath"));
        return;
    }
    if (recordClass == nil) {
        completion(Missing(@"XCSynthesizedEventRecord"));
        return;
    }
    if (![device respondsToSelector:synthesizerSelector]) {
        completion(Missing(@"XCUIDevice.eventSynthesizer"));
        return;
    }

    id<SynthesizedEventRecord> record = [(id<SynthesizedEventRecord>)[recordClass alloc]
               initWithName:@"multi-touch"
        interfaceOrientation:UIInterfaceOrientationPortrait];

    for (FingerPath *finger in fingers) {
        id<PointerEventPath> path = [(id<PointerEventPath>)[pathClass alloc] initForTouchAtPoint:finger.from offset:0];
        [path moveToPoint:finger.to atOffset:duration];
        [path liftUpAtOffset:duration + 0.1];
        [record addPointerEventPath:path];
    }

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Warc-performSelector-leaks"
    id<EventSynthesizer> synthesizer = [device performSelector:synthesizerSelector];
#pragma clang diagnostic pop

    [synthesizer synthesizeEvent:record
                      completion:^(BOOL done, NSError *error) {
                        completion(error);
                      }];
}
