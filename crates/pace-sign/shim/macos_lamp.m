// The p's lit counter in a Mac's menu bar. A template image takes one color
// from the system, so the letter stays a template and the green is a layer
// of its own over it, the same size as the image.

#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

static NSString *const LampName = @"pace-remote-lamp";

static CALayer *find_lamp(CALayer *parent) {
    for (CALayer *layer in parent.sublayers) {
        if ([layer.name isEqualToString:LampName]) {
            return layer;
        }
    }
    return nil;
}

// `rgba` is `side` by `side` pixels of straight alpha, or NULL to put the
// lamp out. `scale` is pixels to a point.
void pace_sign_set_lamp(void *status_item, const uint8_t *rgba, size_t side, double scale) {
    NSStatusItem *item = (__bridge NSStatusItem *)status_item;
    NSStatusBarButton *button = item.button;
    if (button == nil) {
        return;
    }
    button.wantsLayer = YES;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    CALayer *lamp = find_lamp(button.layer);
    if (rgba == NULL) {
        [lamp removeFromSuperlayer];
    } else {
        if (lamp == nil) {
            lamp = [CALayer layer];
            lamp.name = LampName;
            [button.layer addSublayer:lamp];
        }
        NSData *pixels = [NSData dataWithBytes:rgba length:side * side * 4];
        CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)pixels);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGImageRef image = CGImageCreate(side, side, 8, 32, side * 4, space,
                                         kCGBitmapByteOrderDefault | kCGImageAlphaLast, provider,
                                         NULL, false, kCGRenderingIntentDefault);
        lamp.contents = (__bridge id)image;
        lamp.contentsScale = scale;
        lamp.contentsGravity = kCAGravityResize;
        lamp.frame = [button.cell imageRectForBounds:button.bounds];
        CGImageRelease(image);
        CGColorSpaceRelease(space);
        CGDataProviderRelease(provider);
    }
    [CATransaction commit];
}
