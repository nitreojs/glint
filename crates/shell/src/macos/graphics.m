#import "native.h"
#import <ImageIO/ImageIO.h>

static CGRect rect(const float *box) {
    return CGRectMake(box[0], box[1], box[2], box[3]);
}

static CGColorSpaceRef srgb(void) {
    static CGColorSpaceRef color;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB); });
    return color;
}

static CGContextRef bitmap(uint32_t *pixels, size_t width, size_t height, bool alpha) {
    CGBitmapInfo info = kCGBitmapByteOrder32Little | (alpha ? kCGImageAlphaPremultipliedFirst : kCGImageAlphaNoneSkipFirst);
    return CGBitmapContextCreate(pixels, width, height, 8, pixels ? width * sizeof(uint32_t) : 0, srgb(), info);
}

void *glint_cg_surface(uint32_t *pixels, size_t width, size_t height) {
    CGContextRef ctx = bitmap(pixels, width, height, false);
    if (ctx) {
        CGContextTranslateCTM(ctx, 0, height);
        CGContextScaleCTM(ctx, 1, -1);
    }
    return ctx;
}

void glint_cg_release(void *context) { CGContextRelease(context); }

void glint_cg_begin(void *context, GlintEditorArea area) {
    CGContextSaveGState(context);
    CGContextClipToRect(context, CGRectMake(area.x, area.y, area.w, area.h));
    CGContextTranslateCTM(context, area.x, area.y);
}

void glint_cg_clip(void *context, const float *bounds) {
    CGContextSaveGState(context);
    CGContextClipToRect(context, rect(bounds));
}

void glint_cg_end(void *context) { CGContextRestoreGState(context); }
void glint_cg_translate(void *context, float x, float y) { CGContextTranslateCTM(context, x, y); }

static void ink(CGContextRef ctx, GlintToolbarColor color, float width) {
    if (width > 0) {
        CGContextSetRGBStrokeColor(ctx, color.r, color.g, color.b, color.a);
        CGContextSetLineWidth(ctx, width);
    } else {
        CGContextSetRGBFillColor(ctx, color.r, color.g, color.b, color.a);
    }
}

void glint_cg_rect(void *context, const float *bounds, float radius, float width, GlintToolbarColor color) {
    CGRect box = rect(bounds);
    ink(context, color, width);
    if (radius <= 0) {
        if (width > 0) CGContextStrokeRect(context, box);
        else CGContextFillRect(context, box);
        return;
    }
    radius = fmin(radius, fmin(box.size.width, box.size.height) / 2);
    CGPathRef path = CGPathCreateWithRoundedRect(box, radius, radius, NULL);
    CGContextAddPath(context, path);
    CGPathRelease(path);
    if (width > 0) CGContextStrokePath(context);
    else CGContextFillPath(context);
}

void glint_cg_circle(void *context, float x, float y, float radius, float width, GlintToolbarColor color) {
    CGRect box = CGRectMake(x - radius, y - radius, radius * 2, radius * 2);
    ink(context, color, width);
    if (width > 0) CGContextStrokeEllipseInRect(context, box);
    else CGContextFillEllipseInRect(context, box);
}

void glint_cg_path(void *context, const float (*points)[2], size_t count, float width, GlintToolbarColor color) {
    if (count < 2) return;
    ink(context, color, width);
    CGContextSetLineCap(context, kCGLineCapRound);
    CGContextSetLineJoin(context, kCGLineJoinRound);
    CGContextBeginPath(context);
    CGContextMoveToPoint(context, points[0][0], points[0][1]);
    for (size_t i = 1; i < count; ++i) CGContextAddLineToPoint(context, points[i][0], points[i][1]);
    if (width > 0) {
        CGContextStrokePath(context);
    } else {
        CGContextClosePath(context);
        CGContextFillPath(context);
    }
}

static CGImageRef bgra(CGDataProviderRef data, size_t stride, size_t width, size_t height, bool opaque) {
    CGBitmapInfo info = kCGBitmapByteOrder32Little | (opaque ? kCGImageAlphaNoneSkipFirst : kCGImageAlphaPremultipliedFirst);
    return CGImageCreate(width, height, 8, 32, stride * 4, srgb(), info, data, NULL, true, kCGRenderingIntentDefault);
}

void glint_cg_image(void *context, const uint32_t *pixels, size_t stride, size_t width, size_t height,
    const float *at, float opacity, bool opaque) {
    CFDataRef bytes;
    if (stride == width) {
        bytes = CFDataCreate(NULL, (const uint8_t *)pixels, width * height * 4);
    } else {
        CFMutableDataRef packed = CFDataCreateMutable(NULL, width * height * 4);
        if (!packed) return;
        CFDataSetLength(packed, width * height * 4);
        uint8_t *rows = CFDataGetMutableBytePtr(packed);
        for (size_t y = 0; y < height; ++y) {
            memcpy(rows + y * width * 4, pixels + y * stride, width * 4);
        }
        bytes = packed;
    }
    if (!bytes) return;
    CGDataProviderRef data = CGDataProviderCreateWithCFData(bytes);
    CFRelease(bytes);
    if (!data) return;
    CGImageRef image = bgra(data, width, width, height, opaque);
    CGDataProviderRelease(data);
    if (!image) return;
    CGRect box = rect(at);
    CGContextSaveGState(context);
    CGContextSetAlpha(context, opacity);
    CGContextSetInterpolationQuality(context, kCGInterpolationLow);
    CGContextTranslateCTM(context, box.origin.x, CGRectGetMaxY(box));
    CGContextScaleCTM(context, 1, -1);
    CGContextDrawImage(context, CGRectMake(0, 0, box.size.width, box.size.height), image);
    CGContextRestoreGState(context);
    CGImageRelease(image);
}

CGImageRef glint_cg_finished_image(const uint32_t *pixels, size_t width, size_t height, bool opaque) {
    CFDataRef bytes = CFDataCreate(NULL, (const uint8_t *)pixels, width * height * 4);
    if (!bytes) return NULL;
    CGDataProviderRef data = CGDataProviderCreateWithCFData(bytes);
    CFRelease(bytes);
    if (!data) return NULL;
    CGImageRef image = bgra(data, width, width, height, opaque);
    CGDataProviderRelease(data);
    return image;
}

typedef void (*ReadPixels)(void *, uint32_t, uint32_t, const uint32_t *);

void glint_cg_pixels(CGImageRef image, ReadPixels read, void *context) {
    if (!image) return;
    const size_t width = CGImageGetWidth(image), height = CGImageGetHeight(image);
    if (!width || !height || width > UINT32_MAX || height > UINT32_MAX || width > SIZE_MAX / 4 / height) return;
    uint32_t *pixels = calloc(width * height, sizeof(*pixels));
    if (!pixels) return;
    CGContextRef ctx = bitmap(pixels, width, height, true);
    if (ctx) {
        CGContextDrawImage(ctx, CGRectMake(0, 0, width, height), image);
        CGContextRelease(ctx);
        read(context, (uint32_t)width, (uint32_t)height, pixels);
    }
    free(pixels);
}

void glint_cg_decode(const uint8_t *bytes, size_t len, ReadPixels read, void *context) {
    @autoreleasepool {
        NSData *buffer = [NSData dataWithBytesNoCopy:(void *)bytes length:len freeWhenDone:NO];
        CGImageSourceRef source = CGImageSourceCreateWithData((__bridge CFDataRef)buffer, NULL);
        if (!source) return;
        CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
        CFRelease(source);
        if (!image) return;
        glint_cg_pixels(image, read, context);
        CGImageRelease(image);
    }
}

void glint_cg_clipboard_image(ReadPixels read, void *context) {
    NSImage *image = [[NSImage alloc] initWithPasteboard:NSPasteboard.generalPasteboard];
    glint_cg_pixels([image CGImageForProposedRect:NULL context:nil hints:nil], read, context);
}

void glint_cg_arrow(ReadPixels read, void *context, int32_t *point) {
    NSCursor *cursor = NSCursor.arrowCursor;
    NSSize size = cursor.image.size;
    CGImageRef image = [cursor.image CGImageForProposedRect:NULL context:nil hints:nil];
    if (!image || size.width <= 0 || size.height <= 0) return;
    point[0] = lround(cursor.hotSpot.x * CGImageGetWidth(image) / size.width);
    point[1] = lround(cursor.hotSpot.y * CGImageGetHeight(image) / size.height);
    glint_cg_pixels(image, read, context);
}

typedef void (*ReadString)(void *, const uint8_t *, size_t);

static NSString *utf8(const uint8_t *text, size_t len) {
    return [[NSString alloc] initWithBytes:text length:len encoding:NSUTF8StringEncoding];
}

static void read_string(NSString *string, ReadString read, void *context) {
    const char *text = string.UTF8String;
    if (text) read(context, (const uint8_t *)text, [string lengthOfBytesUsingEncoding:NSUTF8StringEncoding]);
}

void glint_cg_clipboard_text(ReadString read, void *context) {
    read_string([NSPasteboard.generalPasteboard stringForType:NSPasteboardTypeString], read, context);
}

bool glint_cg_copy_text(const uint8_t *bytes, size_t len) {
    NSString *text = utf8(bytes, len);
    if (!text) return false;
    NSPasteboard *pasteboard = NSPasteboard.generalPasteboard;
    [pasteboard clearContents];
    return [pasteboard setString:text forType:NSPasteboardTypeString];
}

double glint_cg_double_click(void) { return NSEvent.doubleClickInterval; }

void glint_text_fonts(ReadString read, void *context) {
    @autoreleasepool {
        for (NSString *font in NSFontManager.sharedFontManager.availableFontFamilies) read_string(font, read, context);
    }
}

@interface GlintTextLayout : NSObject
@property NSTextStorage *storage;
@property NSLayoutManager *layout;
@property NSTextContainer *container;
@property CGFloat lineHeight;
@end

@implementation GlintTextLayout
@end

void *glint_text_layout(const uint8_t *text, size_t len, const uint8_t *family, size_t familyLen,
    float size, float width, uint32_t flags, uint32_t align, float *dimensions) {
    NSString *fontName = utf8(family, familyLen);
    NSString *string = utf8(text, len);
    if (!fontName || !string) return NULL;
    NSFontTraitMask traits = ((flags & 1) ? NSBoldFontMask : 0) | ((flags & 2) ? NSItalicFontMask : 0);
    NSFont *font = [NSFontManager.sharedFontManager fontWithFamily:fontName traits:traits weight:5 size:size]
        ?: [NSFont systemFontOfSize:size weight:((flags & 1) ? NSFontWeightBold : NSFontWeightRegular)];
    NSMutableParagraphStyle *paragraph = [[NSMutableParagraphStyle alloc] init];
    paragraph.alignment = NSTextAlignmentLeft;
    paragraph.lineBreakMode = NSLineBreakByWordWrapping;
    GlintTextLayout *model = [[GlintTextLayout alloc] init];
    model.storage = [[NSTextStorage alloc] initWithString:string attributes:@{
        NSFontAttributeName: font,
        NSParagraphStyleAttributeName: paragraph,
        NSUnderlineStyleAttributeName: @((flags & 4) ? NSUnderlineStyleSingle : 0),
        NSStrikethroughStyleAttributeName: @((flags & 8) ? NSUnderlineStyleSingle : 0),
    }];
    model.layout = [[NSLayoutManager alloc] init];
    model.container = [[NSTextContainer alloc] initWithContainerSize:NSMakeSize(width > 0 ? width : 100000, 100000)];
    model.container.lineFragmentPadding = 0;
    [model.storage addLayoutManager:model.layout];
    [model.layout addTextContainer:model.container];
    model.lineHeight = [model.layout defaultLineHeightForFont:font];
    [model.layout ensureLayoutForTextContainer:model.container];
    NSRect used = [model.layout usedRectForTextContainer:model.container];
    if (align) {
        paragraph.alignment = align == 1 ? NSTextAlignmentCenter : NSTextAlignmentRight;
        if (width <= 0) model.container.containerSize = NSMakeSize(fmax(1, ceil(used.size.width)), 100000);
        if (string.length) [model.storage addAttribute:NSParagraphStyleAttributeName value:paragraph range:NSMakeRange(0, string.length)];
        [model.layout ensureLayoutForTextContainer:model.container];
    }
    NSRect extra = model.layout.extraLineFragmentUsedRect;
    dimensions[0] = width > 0 ? width : used.size.width;
    dimensions[1] = fmax(model.lineHeight, fmax(NSMaxY(used), NSMaxY(extra)));
    return (__bridge_retained void *)model;
}

void glint_text_caret(void *layout, uint32_t pos, float *out) {
    GlintTextLayout *model = (__bridge GlintTextLayout *)layout;
    NSUInteger len = model.storage.length;
    NSRect line = NSZeroRect;
    CGFloat x = 0;
    if (pos >= len && model.layout.extraLineFragmentTextContainer == model.container) {
        line = model.layout.extraLineFragmentUsedRect;
        x = NSMinX(line);
    } else if (model.layout.numberOfGlyphs) {
        NSUInteger glyph = [model.layout glyphIndexForCharacterAtIndex:MIN(pos, len - 1)];
        line = [model.layout lineFragmentRectForGlyphAtIndex:glyph effectiveRange:NULL];
        x = [model.layout locationForGlyphAtIndex:glyph].x + NSMinX(line);
        if (pos >= len) {
            NSRect last = [model.layout boundingRectForGlyphRange:NSMakeRange(glyph, 1) inTextContainer:model.container];
            x = NSMaxX(last);
        }
    }
    out[0] = x;
    out[1] = NSMinY(line);
    out[2] = NSHeight(line) ?: model.lineHeight;
}

uint32_t glint_text_hit(void *layout, float x, float y) {
    GlintTextLayout *model = (__bridge GlintTextLayout *)layout;
    CGFloat fraction = 0;
    NSUInteger index = [model.layout characterIndexForPoint:NSMakePoint(x, y)
        inTextContainer:model.container fractionOfDistanceBetweenInsertionPoints:&fraction];
    if (index >= model.storage.length) return (uint32_t)model.storage.length;
    if (fraction > 0.5) return (uint32_t)NSMaxRange([model.storage.string rangeOfComposedCharacterSequenceAtIndex:index]);
    return (uint32_t)index;
}

typedef void (*ReadRect)(void *, float, float, float, float);
void glint_text_range(void *layout, uint32_t from, uint32_t to, float minWidth, ReadRect read, void *context) {
    GlintTextLayout *model = (__bridge GlintTextLayout *)layout;
    NSUInteger end = MIN(to, model.storage.length);
    if (from >= end) return;
    NSRange glyphs = [model.layout glyphRangeForCharacterRange:NSMakeRange(from, end - from) actualCharacterRange:NULL];
    [model.layout enumerateEnclosingRectsForGlyphRange:glyphs withinSelectedGlyphRange:NSMakeRange(NSNotFound, 0)
        inTextContainer:model.container usingBlock:^(NSRect box, __unused BOOL *stop) {
            read(context, box.origin.x, box.origin.y, fmax(minWidth, box.size.width), box.size.height);
        }];
}

void glint_text_draw(void *layout, void *context, float x, float y, GlintToolbarColor color) {
    GlintTextLayout *model = (__bridge GlintTextLayout *)layout;
    if (!model.storage.length) return;
    [model.storage addAttribute:NSForegroundColorAttributeName
        value:[NSColor colorWithSRGBRed:color.r green:color.g blue:color.b alpha:color.a]
        range:NSMakeRange(0, model.storage.length)];
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:context flipped:YES];
    NSRange glyphs = [model.layout glyphRangeForTextContainer:model.container];
    [model.layout drawGlyphsForGlyphRange:glyphs atPoint:NSMakePoint(x, y)];
    [NSGraphicsContext restoreGraphicsState];
}

void glint_text_free(void *layout) { CFRelease(layout); }

void glint_cgimage_release(CGImageRef image) { CGImageRelease(image); }
