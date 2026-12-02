#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

/// One finger's path: it touches down at `from`, slides to `to` over
/// `duration` seconds and lifts at `to`. Points are in portrait screen points.
@interface FingerPath : NSObject
@property(nonatomic) CGPoint from;
@property(nonatomic) CGPoint to;
- (instancetype)initFrom:(CGPoint)from to:(CGPoint)to;
@end

/// Plays several fingers at once through XCTest's event synthesizer, which
/// needs no accessibility element under the touches. Calls `completion` with
/// nil when the touches were delivered.
void MultiTouchPlay(NSArray<FingerPath *> *fingers, NSTimeInterval duration,
                    void (^completion)(NSError *_Nullable error));

NS_ASSUME_NONNULL_END
