#import "native.h"
#import <ImageIO/ImageIO.h>

// Tool tags follow the order in glint_core::config::toolbar.
typedef NS_ENUM(NSInteger, Tool) {
    ToolPen, ToolHighlighter, ToolArrow, ToolRectangle, ToolBlur, ToolPixelate,
    ToolEraser, ToolText, ToolStep, ToolCursor, ToolGrab, ToolImage,
};
enum { EditCancel, EditDone, EditCopy, EditSave, EditPin, EditUpload };
typedef NS_OPTIONS(NSUInteger, SelectionDrag) {
    DragLeft = 1 << 0, DragRight = 1 << 1, DragTop = 1 << 2, DragBottom = 1 << 3, DragMove = 1 << 4,
};

static CGFloat clamp(CGFloat value, CGFloat lower, CGFloat upper) {
    return fmax(lower, fmin(upper, value));
}

static NSRect area_rect(GlintEditorArea rect) {
    return NSMakeRect(rect.x, rect.y, rect.w, rect.h);
}

static GlintEditorArea rect_area(NSRect rect) {
    rect = NSIntegralRect(rect);
    return (GlintEditorArea){ rect.origin.x, rect.origin.y, rect.size.width, rect.size.height };
}

@interface GlintMark : NSObject
@property Tool tool;
@property NSPoint from;
@property NSPoint to;
@property NSColor *color;
@property CGFloat size;
@property NSMutableArray<NSValue *> *points;
@property BOOL brush;
@property NSString *text;
@property NSImage *image;
@property NSRect box;
- (GlintMark *)offsetBy:(NSPoint)offset;
@end

@implementation GlintMark
- (GlintMark *)offsetBy:(NSPoint)d {
    GlintMark *mark = [GlintMark new];
    mark.tool = self.tool;
    mark.color = self.color;
    mark.size = self.size;
    mark.text = self.text;
    mark.image = self.image;
    mark.brush = self.brush;
    mark.from = NSMakePoint(self.from.x + d.x, self.from.y + d.y);
    mark.to = NSMakePoint(self.to.x + d.x, self.to.y + d.y);
    mark.box = NSOffsetRect(self.box, d.x, d.y);
    if (self.points) {
        mark.points = [NSMutableArray arrayWithCapacity:self.points.count];
        for (NSValue *point in self.points) {
            NSPoint p = point.pointValue;
            [mark.points addObject:[NSValue valueWithPoint:NSMakePoint(p.x + d.x, p.y + d.y)]];
        }
    }
    return mark;
}
@end

static NSRect between(NSPoint a, NSPoint b) {
    return NSMakeRect(fmin(a.x, b.x), fmin(a.y, b.y), fabs(a.x - b.x), fabs(a.y - b.y));
}

static NSRect mark_bounds(GlintMark *mark) {
    NSRect bounds = between(mark.from, mark.to);
    if (mark.brush) {
        CGFloat radius = glint_brush_radius(mark.tool == ToolBlur, mark.size);
        for (NSValue *point in mark.points) {
            NSPoint p = point.pointValue;
            bounds = NSUnionRect(bounds, NSMakeRect(p.x - radius, p.y - radius, radius * 2, radius * 2));
        }
        return bounds;
    }
    switch (mark.tool) {
        case ToolText:
        case ToolCursor:
        case ToolGrab:
        case ToolImage: return mark.box;
        case ToolStep: {
            NSRect circle = NSMakeRect(mark.from.x - mark.size / 2, mark.from.y - mark.size / 2, mark.size, mark.size);
            return NSUnionRect(circle, bounds);
        }
        case ToolPen:
        case ToolHighlighter:
            for (NSValue *point in mark.points) {
                NSPoint p = point.pointValue;
                bounds = NSUnionRect(bounds, NSMakeRect(p.x, p.y, 1, 1));
            }
            return NSInsetRect(bounds, -mark.size / 2, -mark.size / 2);
        default: return bounds;
    }
}

static bool is_effect(GlintMark *mark) {
    return mark.tool == ToolBlur || mark.tool == ToolPixelate;
}

static NSDictionary *text_style(NSColor *color, CGFloat size) {
    return @{NSFontAttributeName: [NSFont systemFontOfSize:size weight:NSFontWeightSemibold],
        NSForegroundColorAttributeName: color};
}

static void arrow(CGContextRef ctx, NSPoint from, NSPoint to, CGFloat width, float (*headSize)(float, float)) {
    CGFloat dx = to.x - from.x, dy = to.y - from.y;
    CGFloat length = hypot(dx, dy);
    if (length < 1) return;
    CGFloat ux = dx / length, uy = dy / length;
    CGFloat head = headSize(width, length), half = head * 0.55;
    NSPoint base = NSMakePoint(to.x - ux * head, to.y - uy * head);
    CGContextMoveToPoint(ctx, from.x, from.y);
    CGContextAddLineToPoint(ctx, base.x + ux * head * 0.3, base.y + uy * head * 0.3);
    CGContextSetLineWidth(ctx, width);
    CGContextStrokePath(ctx);
    CGContextMoveToPoint(ctx, to.x, to.y);
    CGContextAddLineToPoint(ctx, base.x - uy * half, base.y + ux * half);
    CGContextAddLineToPoint(ctx, base.x + uy * half, base.y - ux * half);
    CGContextClosePath(ctx);
    CGContextFillPath(ctx);
}

static void draw_mark(GlintMark *mark, NSUInteger step, float alpha, float (*headSize)(float, float)) {
    CGContextRef ctx = NSGraphicsContext.currentContext.CGContext;
    CGContextSaveGState(ctx);
    CGContextSetLineCap(ctx, kCGLineCapRound);
    CGContextSetLineJoin(ctx, kCGLineJoinRound);
    CGContextSetLineWidth(ctx, mark.size);
    CGContextSetStrokeColorWithColor(ctx, mark.color.CGColor);
    CGContextSetFillColorWithColor(ctx, mark.color.CGColor);
    NSRect bounds = mark_bounds(mark);
    switch (mark.tool) {
        case ToolPen:
        case ToolHighlighter: {
            if (mark.tool == ToolHighlighter) CGContextSetAlpha(ctx, alpha);
            if (mark.points.count <= 1) {
                CGFloat r = mark.size / 2;
                CGContextFillEllipseInRect(ctx, NSMakeRect(mark.from.x - r, mark.from.y - r, r * 2, r * 2));
            } else {
                CGContextMoveToPoint(ctx, mark.from.x, mark.from.y);
                for (NSValue *point in mark.points) {
                    NSPoint p = point.pointValue;
                    CGContextAddLineToPoint(ctx, p.x, p.y);
                }
                CGContextStrokePath(ctx);
            }
            break;
        }
        case ToolArrow: arrow(ctx, mark.from, mark.to, mark.size, headSize); break;
        case ToolRectangle: CGContextStrokeRect(ctx, bounds); break;
        case ToolEraser: CGContextFillRect(ctx, bounds); break;
        case ToolText: [mark.text drawAtPoint:mark.box.origin withAttributes:text_style(mark.color, mark.size)]; break;
        case ToolStep: {
            CGFloat r = mark.size * 0.5;
            CGFloat dx = mark.to.x - mark.from.x, dy = mark.to.y - mark.from.y;
            CGFloat length = hypot(dx, dy);
            if (length > r) {
                NSPoint start = NSMakePoint(mark.from.x + dx * r / length, mark.from.y + dy * r / length);
                arrow(ctx, start, mark.to, fmax(2, r * 0.22), headSize);
            }
            CGContextFillEllipseInRect(ctx, NSMakeRect(mark.from.x - r, mark.from.y - r, mark.size, mark.size));
            NSString *number = @(step).stringValue;
            NSColor *rgb = [mark.color colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
            CGFloat luminance = 0.2126 * rgb.redComponent + 0.7152 * rgb.greenComponent + 0.0722 * rgb.blueComponent;
            NSDictionary *attributes = text_style(luminance > 0.73 ? NSColor.blackColor : NSColor.whiteColor, r * 1.15);
            NSSize size = [number sizeWithAttributes:attributes];
            [number drawAtPoint:NSMakePoint(mark.from.x - size.width / 2, mark.from.y - size.height / 2) withAttributes:attributes];
            break;
        }
        case ToolCursor:
        case ToolGrab:
        case ToolImage:
            [mark.image drawInRect:mark.box fromRect:NSZeroRect operation:NSCompositingOperationSourceOver fraction:1 respectFlipped:YES hints:nil];
            break;
        case ToolBlur:
        case ToolPixelate: {
            CGContextSetFillColorWithColor(ctx, [mark.color colorWithAlphaComponent:0.18].CGColor);
            CGContextSetLineWidth(ctx, 1);
            CGContextFillRect(ctx, bounds);
            CGContextStrokeRect(ctx, bounds);
            break;
        }
    }
    CGContextRestoreGState(ctx);
}

@interface GlintCanvas : NSView <NSTextFieldDelegate>
@property NSImage *source;
@property NSImage *rendered;
@property NSSize pixels;
@property GlintShotOptions shotOptions;
@property NSPoint guide;
@property BOOL hasGuide;
@property void *snapTargets;
@property NSRect selection;
@property NSRect selectionBeforeDrag;
@property BOOL selected;
@property BOOL pickingRegion;
@property BOOL pickingDrag;
@property NSPoint pickAnchor;
@property (copy) void (^regionPicked)(BOOL edit);
@property SelectionDrag selectionDrag;
@property (copy) void (^selectionChanged)(void);
@property (copy) BOOL (^dismissPicker)(void);
@property NSArray<GlintMark *> *marks;
@property GlintMark *draft;
@property GlintMark *placement;
@property GlintMark *typing;
@property NSUInteger moving;
@property NSPoint grabbed;
@property NSTextField *field;
@property void *history;
@property (copy) void (^historyChanged)(void);
@property NSColor *color;
@property NSInteger tool;
@property CGFloat strength;
@property float highlighterAlpha;
@property float (*arrowHead)(float, float);
@property GlintEditorEffect effect;
@property GlintEditorBrush brush;
@property (copy) BOOL (^keyHandler)(NSEvent *);
- (CGImageRef)flatten CF_RETURNS_RETAINED;
- (NSRect)selectionOnScreen;
- (void)commitText;
- (void)pasteImage;
- (void)placeImage:(NSImage *)image;
@end

@implementation GlintCanvas
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder { return YES; }
- (void)dealloc {
    if (self.history) glint_editor_history_free(self.history);
    if (self.snapTargets) glint_editor_snap_free(self.snapTargets);
}

- (void)travelHistory:(BOOL)back {
    void *snapshot = glint_editor_history_travel(self.history, (__bridge_retained void *)self.marks, back);
    if (!snapshot) return;
    self.marks = (__bridge_transfer NSArray<GlintMark *> *)snapshot;
    [self refresh:self.marks];
    if (self.historyChanged) self.historyChanged();
}

- (NSRect)selectionOnScreen {
    CGAffineTransform scale = CGAffineTransformMakeScale(NSWidth(self.bounds) / self.pixels.width, NSHeight(self.bounds) / self.pixels.height);
    return CGRectApplyAffineTransform(self.selection, scale);
}

- (void)updateSelection:(NSRect)selection {
    self.selection = selection;
    self.needsDisplay = YES;
    if (self.selectionChanged) self.selectionChanged();
}

- (SelectionDrag)edgesAt:(NSPoint)point {
    int32_t radius = lround(7 * self.pixels.width / fmax(1, NSWidth(self.bounds)));
    return glint_selection_edges(rect_area(self.selection), lround(point.x), lround(point.y), radius);
}

- (void)resizeSelection:(NSPoint)point snapping:(BOOL)snap {
    GlintEditorArea original = rect_area(self.selectionBeforeDrag);
    GlintEditorArea bounds = { 0, 0, self.pixels.width, self.pixels.height };
    GlintEditorPixel start = { lround(self.grabbed.x), lround(self.grabbed.y) };
    GlintEditorPixel end = { lround(point.x), lround(point.y) };
    float scale = self.pixels.width / fmax(1, NSWidth(self.bounds));
    GlintEditorArea result = glint_selection_drag(original, bounds, start, end, (uint32_t)self.selectionDrag,
        self.snapTargets, scale, snap);
    [self updateSelection:area_rect(result)];
}

- (CGImageRef)flatten {
    CGImageRef full = [self flattenMarks:self.marks];
    if (!full) return NULL;
    CGImageRef crop = CGImageCreateWithImageInRect(full, NSIntegralRect(self.selection));
    CGImageRelease(full);
    return crop;
}

- (CGImageRef)flattenMarks:(NSArray<GlintMark *> *)marks CF_RETURNS_RETAINED {
    size_t width = (size_t)self.pixels.width, height = (size_t)self.pixels.height;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!space) return NULL;
    CGContextRef ctx = CGBitmapContextCreate(NULL, width, height, 8, 0, space, kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(space);
    if (!ctx) return NULL;
    CGImageRef source = [self.source CGImageForProposedRect:NULL context:nil hints:nil];
    NSRect image = NSMakeRect(0, 0, width, height);
    CGContextDrawImage(ctx, image, source);
    for (GlintMark *mark in marks) {
        if (!is_effect(mark)) continue;
        NSRect bounds = NSIntersectionRect(NSIntegralRect(mark_bounds(mark)), image);
        if (NSIsEmptyRect(bounds)) continue;
        GlintEditorArea rect = { (int32_t)bounds.origin.x, (int32_t)bounds.origin.y, (int32_t)bounds.size.width, (int32_t)bounds.size.height };
        uint32_t *pixels = CGBitmapContextGetData(ctx);
        size_t stride = CGBitmapContextGetBytesPerRow(ctx) / sizeof(uint32_t);
        if (mark.brush) {
            NSMutableData *path = [NSMutableData dataWithLength:mark.points.count * sizeof(float[2])];
            float (*points)[2] = path.mutableBytes;
            [mark.points enumerateObjectsUsingBlock:^(NSValue *value, NSUInteger i, __unused BOOL *stop) {
                NSPoint point = value.pointValue;
                points[i][0] = point.x;
                points[i][1] = point.y;
            }];
            self.brush(pixels, stride, height, rect, points, mark.points.count, mark.tool == ToolBlur, mark.size);
        } else {
            self.effect(pixels, stride, height, rect, mark.tool == ToolBlur, (uint32_t)lround(mark.size));
        }
    }
    CGContextTranslateCTM(ctx, 0, height);
    CGContextScaleCTM(ctx, 1, -1);
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:ctx flipped:YES];
    NSUInteger step = 0;
    for (GlintMark *mark in marks) {
        if (mark.tool == ToolStep) ++step;
        if (!is_effect(mark)) draw_mark(mark, step, self.highlighterAlpha, self.arrowHead);
    }
    [NSGraphicsContext restoreGraphicsState];
    CGImageRef result = CGBitmapContextCreateImage(ctx);
    CGContextRelease(ctx);
    return result;
}

- (void)replaceMarks:(NSArray<GlintMark *> *)marks {
    glint_editor_history_record(self.history, (__bridge_retained void *)self.marks);
    self.marks = marks;
    [self refresh:marks];
    if (self.historyChanged) self.historyChanged();
}

- (void)refresh:(NSArray<GlintMark *> *)marks {
    CGImageRef result = [self flattenMarks:marks];
    if (result) {
        self.rendered = [[NSImage alloc] initWithCGImage:result size:self.pixels];
        CGImageRelease(result);
    }
    self.needsDisplay = YES;
}

- (NSUInteger)draftStep {
    NSUInteger step = self.moving == NSNotFound ? 1 : 0;
    for (NSUInteger i = 0; i < self.marks.count; ++i) {
        if (self.marks[i].tool == ToolStep) ++step;
        if (i == self.moving) break;
    }
    return step;
}

- (void)drawRect:(NSRect)dirty {
    NSRect frame = self.bounds;
    NSImage *base = self.rendered ?: self.source;
    [base drawInRect:frame fromRect:NSZeroRect operation:NSCompositingOperationCopy fraction:1 respectFlipped:YES hints:nil];
    NSRect selected = [self selectionOnScreen];
    if (self.selected || self.pickingDrag) {
        NSBezierPath *shade = [NSBezierPath bezierPathWithRect:frame];
        shade.windingRule = NSWindingRuleEvenOdd;
        [shade appendBezierPathWithRect:selected];
        [[NSColor colorWithWhite:0 alpha:0.46] setFill];
        [shade fill];
        [NSColor.whiteColor setStroke];
        [[NSBezierPath bezierPathWithRect:selected] stroke];
        [NSColor.whiteColor setFill];
        CGFloat xs[] = {NSMinX(selected), NSMidX(selected), NSMaxX(selected)};
        CGFloat ys[] = {NSMinY(selected), NSMidY(selected), NSMaxY(selected)};
        for (size_t y = 0; y < 3; ++y) {
            for (size_t x = 0; x < 3; ++x) {
                if (x != 1 || y != 1) NSRectFill(NSMakeRect(xs[x] - 2, ys[y] - 2, 4, 4));
            }
        }
    }
    if (self.hasGuide && (self.pickingRegion || (self.selectionDrag && self.selectionDrag != DragMove))) {
        CGFloat sx = NSWidth(self.bounds) / self.pixels.width, sy = NSHeight(self.bounds) / self.pixels.height;
        NSPoint cursor = NSMakePoint(self.guide.x * sx, self.guide.y * sy);
        BOOL left = self.selectionDrag & DragLeft, top = self.selectionDrag & DragTop;
        NSPoint at = cursor;
        NSRect clear = self.selected || self.pickingDrag ? [self selectionOnScreen] : NSZeroRect;
        if (self.selectionDrag) {
            if (self.selectionDrag & (DragLeft | DragRight)) at.x = left ? NSMinX(clear) : NSMaxX(clear);
            if (self.selectionDrag & (DragTop | DragBottom)) at.y = top ? NSMinY(clear) : NSMaxY(clear);
        } else if (self.pickingDrag) {
            left = self.guide.x < self.pickAnchor.x;
            top = self.guide.y < self.pickAnchor.y;
            at = glint_mac_aid_corner(clear, cursor, left, top);
        }
        glint_mac_draw_selection_aids(self, self.source, self.shotOptions, at, clear, left, top);
    }

    GlintMark *draft = self.draft ?: self.placement;
    if (!draft || NSIsEmptyRect(frame)) return;
    CGContextRef ctx = NSGraphicsContext.currentContext.CGContext;
    CGContextSaveGState(ctx);
    CGContextClipToRect(ctx, frame);
    CGContextTranslateCTM(ctx, frame.origin.x, frame.origin.y);
    CGContextScaleCTM(ctx, frame.size.width / self.pixels.width, frame.size.height / self.pixels.height);
    if (draft.brush) {
        CGFloat radius = glint_brush_radius(draft.tool == ToolBlur, draft.size);
        CGContextSetStrokeColorWithColor(ctx, [NSColor colorWithWhite:1 alpha:0.65].CGColor);
        CGContextSetLineWidth(ctx, 1);
        CGContextStrokeEllipseInRect(ctx, NSMakeRect(draft.to.x - radius, draft.to.y - radius, radius * 2, radius * 2));
    } else if (draft.tool == ToolGrab && !draft.image) {
        CGContextSetStrokeColorWithColor(ctx, NSColor.whiteColor.CGColor);
        CGContextSetLineWidth(ctx, 1);
        CGContextStrokeRect(ctx, between(draft.from, draft.to));
    } else {
        draw_mark(draft, [self draftStep], self.highlighterAlpha, self.arrowHead);
    }
    CGContextRestoreGState(ctx);
}

- (NSPoint)location:(NSEvent *)event inside:(BOOL *)inside {
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    NSRect rect = self.bounds;
    if (inside) *inside = NSPointInRect(point, rect);
    if (NSIsEmptyRect(rect)) return NSZeroPoint;
    return NSMakePoint(clamp(point.x * self.pixels.width / rect.size.width, 0, self.pixels.width),
        clamp(point.y * self.pixels.height / rect.size.height, 0, self.pixels.height));
}

- (NSColor *)sample:(NSPoint)point {
    CGImageRef source = [self.source CGImageForProposedRect:NULL context:nil hints:nil];
    CGImageRef pixel = CGImageCreateWithImageInRect(source, NSMakeRect(floor(point.x), floor(point.y), 1, 1));
    if (!pixel) return self.color;
    NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc] initWithCGImage:pixel];
    CGImageRelease(pixel);
    return [bitmap colorAtX:0 y:0] ?: self.color;
}

- (void)beginText:(NSPoint)point {
    GlintMark *mark = [GlintMark new];
    mark.tool = ToolText;
    mark.color = self.color;
    mark.size = self.strength;
    mark.box = NSMakeRect(point.x, point.y, 0, 0);
    self.typing = mark;
    NSRect rect = self.bounds;
    CGFloat scale = rect.size.width / self.pixels.width;
    CGFloat x = point.x * scale, y = point.y * rect.size.height / self.pixels.height;
    CGFloat width = fmin(280, fmax(120, NSMaxX([self selectionOnScreen]) - x));
    self.field = [[NSTextField alloc] initWithFrame:NSMakeRect(fmin(x, NSMaxX(self.bounds) - width),
        fmin(y, NSMaxY(self.bounds) - 30), width, 28)];
    self.field.font = [NSFont systemFontOfSize:fmin(17, fmax(12, mark.size * scale))];
    self.field.placeholderString = @"text";
    self.field.delegate = self;
    [self addSubview:self.field];
    [self.window makeFirstResponder:self.field];
}

- (void)commitText {
    if (!self.field) return;
    GlintMark *mark = self.typing;
    mark.text = self.field.currentEditor.string ?: self.field.stringValue;
    mark.box = (NSRect){ mark.box.origin, [mark.text sizeWithAttributes:text_style(mark.color, mark.size)] };
    NSTextField *field = self.field;
    self.field = nil;
    self.typing = nil;
    field.delegate = nil;
    [field removeFromSuperview];
    if (mark.text.length) [self replaceMarks:[self.marks arrayByAddingObject:mark]];
}

- (void)controlTextDidEndEditing:(NSNotification *)notification {
    if (notification.object == self.field) [self commitText];
}

- (BOOL)control:(NSControl *)control textView:(NSTextView *)textView doCommandBySelector:(SEL)selector {
    if (selector != @selector(insertNewline:) && selector != @selector(cancelOperation:)) return NO;
    [self commitText];
    [self.window makeFirstResponder:self];
    return YES;
}

- (NSUInteger)markAt:(NSPoint)point {
    return [self.marks indexOfObjectWithOptions:NSEnumerationReverse passingTest:^BOOL(GlintMark *mark, __unused NSUInteger i, __unused BOOL *stop) {
        return NSPointInRect(point, NSInsetRect(mark_bounds(mark), -5, -5));
    }];
}

- (NSPoint)snapped:(NSPoint)point event:(NSEvent *)event {
    GlintEditorPixel pixel = { lround(point.x), lround(point.y) };
    float scale = self.pixels.width / fmax(1, NSWidth(self.bounds));
    GlintEditorPixel result = glint_editor_snap_point(pixel, self.snapTargets, scale,
        !(event.modifierFlags & NSEventModifierFlagOption));
    return NSMakePoint(clamp(result.x, 0, self.pixels.width), clamp(result.y, 0, self.pixels.height));
}

- (void)mouseDown:(NSEvent *)event {
    if (self.dismissPicker) self.dismissPicker();
    [self commitText];
    [self.window makeFirstResponder:self];
    BOOL inside = NO;
    NSPoint point = [self location:event inside:&inside];
    if (!inside) return;
    if (self.placement) {
        [self mouseMoved:event];
        [self replaceMarks:[self.marks arrayByAddingObject:self.placement]];
        self.placement = nil;
        return;
    }
    if (self.pickingRegion) {
        self.pickAnchor = [self snapped:point event:event];
        self.selectionBeforeDrag = self.selection;
        self.pickingDrag = YES;
        [self updateSelection:NSMakeRect(self.pickAnchor.x, self.pickAnchor.y, 0, 0)];
        return;
    }
    SelectionDrag edges = self.selected ? [self edgesAt:point] : 0;
    BOOL inSelection = NSPointInRect(point, self.selection);
    BOOL control = (event.modifierFlags & NSEventModifierFlagControl) != 0;
    if (self.selected && control && (edges || inSelection)) edges = DragMove;
    if (self.tool < 0 && !edges) {
        self.moving = [self markAt:point];
        self.grabbed = point;
        if (self.moving != NSNotFound || !inSelection || !self.selected) return;
        edges = DragMove;
    }
    if (edges) {
        self.selectionDrag = edges;
        self.selectionBeforeDrag = self.selection;
        self.grabbed = point;
        return;
    }
    if (self.tool == ToolImage) return;
    if (self.tool == ToolText) return [self beginText:point];
    GlintMark *mark = [GlintMark new];
    mark.tool = self.tool;
    mark.color = mark.tool == ToolEraser ? [self sample:point] : self.color;
    mark.size = self.strength;
    mark.from = point;
    mark.to = point;
    mark.brush = is_effect(mark) && (event.modifierFlags & NSEventModifierFlagShift);
    if (mark.tool == ToolPen || mark.tool == ToolHighlighter || mark.brush) {
        mark.points = [NSMutableArray arrayWithObject:[NSValue valueWithPoint:point]];
    }
    if (mark.tool == ToolCursor) mark.image = NSCursor.arrowCursor.image;
    self.draft = mark;
    [self mouseDragged:event];
}

- (void)mouseDragged:(NSEvent *)event {
    NSPoint p = [self location:event inside:NULL];
    self.hasGuide = YES;
    self.guide = p;
    if (self.pickingDrag) {
        [self updateSelection:NSIntersectionRect(NSIntegralRect(between(self.pickAnchor, [self snapped:p event:event])),
            NSMakeRect(0, 0, self.pixels.width, self.pixels.height))];
        return;
    }
    if (self.selectionDrag) {
        return [self resizeSelection:p snapping:!(event.modifierFlags & NSEventModifierFlagOption)];
    }
    if (self.moving != NSNotFound) {
        if (!self.draft) {
            NSMutableArray *marks = self.marks.mutableCopy;
            [marks removeObjectAtIndex:self.moving];
            [self refresh:marks];
        }
        self.draft = [self.marks[self.moving] offsetBy:NSMakePoint(p.x - self.grabbed.x, p.y - self.grabbed.y)];
        self.needsDisplay = YES;
        return;
    }
    GlintMark *mark = self.draft;
    if (!mark) return;
    if ((event.modifierFlags & NSEventModifierFlagShift) && mark.tool == ToolRectangle) {
        CGFloat dx = p.x - mark.from.x, dy = p.y - mark.from.y;
        CGFloat side = fmin(fabs(dx), fabs(dy));
        p = NSMakePoint(mark.from.x + copysign(side, dx), mark.from.y + copysign(side, dy));
    }
    mark.to = p;
    if (mark.points && !NSEqualPoints(mark.points.lastObject.pointValue, p)) {
        if (mark.tool == ToolPen && (event.modifierFlags & NSEventModifierFlagShift)) {
            [mark.points setArray:@[[NSValue valueWithPoint:mark.from]]];
        }
        [mark.points addObject:[NSValue valueWithPoint:p]];
    }
    if (mark.tool == ToolCursor) {
        CGFloat scale = mark.size / 100;
        NSPoint hot = NSCursor.arrowCursor.hotSpot;
        mark.box = NSMakeRect(p.x - hot.x * scale, p.y - hot.y * scale, mark.image.size.width * scale, mark.image.size.height * scale);
    }
    self.needsDisplay = YES;
}

- (void)mouseUp:(NSEvent *)event {
    if (self.pickingDrag) {
        [self mouseDragged:event];
        self.pickingDrag = NO;
        if (self.selection.size.width < 2 || self.selection.size.height < 2) {
            [self updateSelection:self.selectionBeforeDrag];
        } else {
            self.selected = YES;
            self.pickingRegion = NO;
            self.needsDisplay = YES;
            if (self.regionPicked) self.regionPicked((event.modifierFlags & NSEventModifierFlagShift) != 0);
        }
        return;
    }
    if (self.selectionDrag) {
        [self mouseDragged:event];
        self.selectionDrag = 0;
        self.needsDisplay = YES;
        return;
    }
    if (self.moving != NSNotFound) {
        if (self.draft) {
            [self mouseDragged:event];
            NSMutableArray *marks = self.marks.mutableCopy;
            marks[self.moving] = self.draft;
            self.draft = nil;
            [self replaceMarks:marks];
        }
        self.moving = NSNotFound;
        return;
    }
    GlintMark *mark = self.draft;
    if (!mark) return;
    [self mouseDragged:event];
    self.draft = nil;
    self.needsDisplay = YES;
    NSRect rect = mark_bounds(mark);
    if (mark.tool == ToolGrab) {
        rect = NSIntegralRect(between(mark.from, mark.to));
        if (rect.size.width < 2 || rect.size.height < 2) return;
        CGImageRef source = [self.source CGImageForProposedRect:NULL context:nil hints:nil];
        CGImageRef piece = CGImageCreateWithImageInRect(source, rect);
        if (!piece) return;
        mark.image = [[NSImage alloc] initWithCGImage:piece size:rect.size];
        CGImageRelease(piece);
        mark.box = rect;
        self.placement = mark;
        [self mouseMoved:event];
        return;
    }
    if ((mark.tool == ToolRectangle || mark.tool == ToolEraser || is_effect(mark))
        && (rect.size.width < 2 || rect.size.height < 2)) return;
    if (mark.tool == ToolArrow && hypot(mark.to.x - mark.from.x, mark.to.y - mark.from.y) < 1) return;
    [self replaceMarks:[self.marks arrayByAddingObject:mark]];
}

- (void)mouseMoved:(NSEvent *)event {
    if (self.pickingRegion) {
        self.guide = [self snapped:[self location:event inside:NULL] event:event];
        self.hasGuide = YES;
        self.needsDisplay = YES;
    }
    if (!self.placement) return;
    NSRect rect = self.placement.box;
    rect.origin = [self location:event inside:NULL];
    self.placement.box = rect;
    self.needsDisplay = YES;
}

- (void)rightMouseDown:(NSEvent *)event {
    if (self.draft || self.selectionDrag || self.moving != NSNotFound) return;
    [self commitText];
    if (self.placement) {
        self.placement = nil;
        self.needsDisplay = YES;
        return;
    }
    NSUInteger index = [self markAt:[self location:event inside:NULL]];
    if (index != NSNotFound) {
        NSMutableArray *marks = self.marks.mutableCopy;
        [marks removeObjectAtIndex:index];
        [self replaceMarks:marks];
    }
}

- (void)pasteImage {
    NSImage *image = [[NSImage alloc] initWithPasteboard:NSPasteboard.generalPasteboard];
    [self placeImage:image];
}

- (void)placeImage:(NSImage *)image {
    if (!image || image.size.width <= 0 || image.size.height <= 0) return NSBeep();
    CGFloat scale = fmin(1.0, 0.5 * fmin(NSWidth(self.selection) / image.size.width, NSHeight(self.selection) / image.size.height));
    GlintMark *mark = [GlintMark new];
    mark.tool = ToolImage;
    mark.image = image;
    mark.box = NSMakeRect(NSMidX(self.selection) - image.size.width * scale / 2,
        NSMidY(self.selection) - image.size.height * scale / 2, image.size.width * scale, image.size.height * scale);
    self.placement = mark;
    self.needsDisplay = YES;
}

- (void)keyDown:(NSEvent *)event {
    if (event.keyCode == 53 && self.pickingDrag) {
        self.pickingDrag = NO;
        [self updateSelection:self.selectionBeforeDrag];
        return;
    }
    if (event.keyCode == 53 && self.selectionDrag) {
        self.selectionDrag = 0;
        [self updateSelection:self.selectionBeforeDrag];
        return;
    }
    if (event.keyCode == 53 && (self.placement || self.draft || self.moving != NSNotFound)) {
        self.placement = nil;
        self.draft = nil;
        if (self.moving != NSNotFound) {
            self.moving = NSNotFound;
            [self refresh:self.marks];
        }
        self.needsDisplay = YES;
        return;
    }
    if (self.draft || self.selectionDrag || self.moving != NSNotFound) return;
    if (!self.keyHandler(event)) [super keyDown:event];
}
@end

static void toolbar_color(CGContextRef ctx, GlintToolbarColor color) {
    CGContextSetRGBFillColor(ctx, color.r, color.g, color.b, color.a);
    CGContextSetRGBStrokeColor(ctx, color.r, color.g, color.b, color.a);
}

void glint_mac_toolbar_polyline(void *context, const float (*points)[2], size_t count, float width, GlintToolbarColor color) {
    if (!count) return;
    CGContextRef ctx = context;
    toolbar_color(ctx, color);
    CGContextBeginPath(ctx);
    CGContextMoveToPoint(ctx, points[0][0], points[0][1]);
    for (size_t i = 1; i < count; ++i) CGContextAddLineToPoint(ctx, points[i][0], points[i][1]);
    if (width > 0) {
        CGContextSetLineWidth(ctx, width);
        CGContextSetLineCap(ctx, kCGLineCapRound);
        CGContextSetLineJoin(ctx, kCGLineJoinRound);
        CGContextStrokePath(ctx);
    } else {
        CGContextClosePath(ctx);
        CGContextFillPath(ctx);
    }
}

void glint_mac_toolbar_round_rect(void *context, float x, float y, float width, float height, float radius, float stroke, GlintToolbarColor color) {
    CGContextRef ctx = context;
    toolbar_color(ctx, color);
    CGRect rect = CGRectMake(x, y, width, height);
    CGPathRef path = radius > 0 ? CGPathCreateWithRoundedRect(rect, radius, radius, NULL) : CGPathCreateWithRect(rect, NULL);
    CGContextBeginPath(ctx);
    CGContextAddPath(ctx, path);
    CGPathRelease(path);
    if (stroke > 0) {
        CGContextSetLineWidth(ctx, stroke);
        CGContextStrokePath(ctx);
    } else {
        CGContextFillPath(ctx);
    }
}

void glint_mac_toolbar_circle(void *context, float x, float y, float radius, float stroke, GlintToolbarColor color) {
    CGContextRef ctx = context;
    toolbar_color(ctx, color);
    CGRect rect = CGRectMake(x - radius, y - radius, 2 * radius, 2 * radius);
    if (stroke > 0) {
        CGContextSetLineWidth(ctx, stroke);
        CGContextStrokeEllipseInRect(ctx, rect);
    } else {
        CGContextFillEllipseInRect(ctx, rect);
    }
}

void glint_mac_toolbar_label(__unused void *context, const char *label, float x, float y, float size, GlintToolbarColor color) {
    NSString *text = @(label);
    NSDictionary *attrs = @{
        NSFontAttributeName: [NSFont systemFontOfSize:size weight:NSFontWeightSemibold],
        NSForegroundColorAttributeName: [NSColor colorWithSRGBRed:color.r green:color.g blue:color.b alpha:color.a],
    };
    NSSize bounds = [text sizeWithAttributes:attrs];
    [text drawAtPoint:NSMakePoint(x - bounds.width / 2, y - bounds.height / 2) withAttributes:attrs];
}

@interface GlintToolbar : NSView
@property NSArray<NSValue *> *dividers;
@end
@implementation GlintToolbar
- (BOOL)isFlipped { return YES; }
- (void)drawRect:(NSRect)dirty {
    [[NSColor colorWithSRGBRed:16.0 / 255 green:16.0 / 255 blue:20.0 / 255 alpha:0.92] setFill];
    [[NSBezierPath bezierPathWithRoundedRect:self.bounds xRadius:10 yRadius:10] fill];
    [[NSColor colorWithWhite:1 alpha:0.16] setFill];
    for (NSValue *divider in self.dividers) {
        NSPoint point = divider.pointValue;
        NSRectFill(NSMakeRect(point.x, point.y + 11, 1, 18));
    }
}
@end

@interface GlintToolbarButton : NSButton
@property uint32_t icon;
@property uint32_t rgb;
@property BOOL selected;
@property BOOL hovered;
@property NSTrackingArea *tracking;
@end
@implementation GlintToolbarButton
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (self.tracking) [self removeTrackingArea:self.tracking];
    self.tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveInKeyWindow | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:self.tracking];
}
- (void)mouseEntered:(NSEvent *)event { self.hovered = YES; self.needsDisplay = YES; }
- (void)mouseExited:(NSEvent *)event { self.hovered = NO; self.needsDisplay = YES; }
- (void)highlight:(BOOL)flag { [super highlight:flag]; self.needsDisplay = YES; }
- (void)drawRect:(NSRect)dirty {
    CGFloat alpha = self.highlighted ? 0.26 : self.selected ? 0.18 : self.hovered ? 0.10 : 0;
    if (alpha > 0) {
        [[NSColor colorWithWhite:1 alpha:alpha] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds, 2, 2) xRadius:7 yRadius:7] fill];
    }
    glint_toolbar_icon(NSGraphicsContext.currentContext.CGContext, self.icon, self.enabled, self.rgb);
}
@end

static GlintToolbarColor rgb_color(uint32_t rgb, float alpha) {
    return (GlintToolbarColor){ ((rgb >> 16) & 255) / 255.0f, ((rgb >> 8) & 255) / 255.0f, (rgb & 255) / 255.0f, alpha };
}

void glint_mac_palette_bitmap(void *context, GlintEditorArea rect, const uint32_t *pixels, uint32_t width, uint32_t height) {
    CGContextRef ctx = context;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CFDataRef copy = CFDataCreate(NULL, (const uint8_t *)pixels, (size_t)width * height * 4);
    if (!space || !copy) {
        if (space) CGColorSpaceRelease(space);
        if (copy) CFRelease(copy);
        return;
    }
    CGDataProviderRef data = CGDataProviderCreateWithCFData(copy);
    CFRelease(copy);
    if (!data) {
        CGColorSpaceRelease(space);
        return;
    }
    CGImageRef image = CGImageCreate(width, height, 8, 32, width * 4, space,
        kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst, data, NULL, false, kCGRenderingIntentDefault);
    if (image) {
        CGContextSaveGState(ctx);
        CGContextTranslateCTM(ctx, 0, 2 * rect.y + rect.h);
        CGContextScaleCTM(ctx, 1, -1);
        CGContextDrawImage(ctx, area_rect(rect), image);
        CGContextRestoreGState(ctx);
        CGImageRelease(image);
    }
    CGDataProviderRelease(data);
    CGColorSpaceRelease(space);
}

@interface GlintColorPicker : NSView <NSTextFieldDelegate>
@property (nonatomic) GlintPaletteLayout geometry;
@property GlintHsv hsv;
@property NSTextField *hex;
@property BOOL strip;
@property BOOL dragging;
@property (copy) void (^changed)(uint32_t);
@property (copy) void (^close)(void);
@end

@implementation GlintColorPicker
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)setGeometry:(GlintPaletteLayout)layout {
    _geometry = layout;
    self.frame = area_rect(layout.rect);
    self.hex.frame = NSInsetRect(area_rect(layout.hex), 8, 3);
}
- (void)showColor:(BOOL)updateField {
    uint32_t rgb = glint_palette_rgb(self.hsv);
    if (updateField) self.hex.stringValue = [NSString stringWithFormat:@"#%06X", rgb & 0xFFFFFF];
    self.needsDisplay = YES;
    if (self.changed) self.changed(rgb);
}
- (void)drawRect:(NSRect)dirty {
    CGContextRef ctx = NSGraphicsContext.currentContext.CGContext;
    GlintPaletteLayout l = self.geometry;
    GlintHsv hsv = self.hsv;
    GlintToolbarColor bg = rgb_color(0x101014, 0.92), white = rgb_color(0xFFFFFF, 0.96);
    GlintToolbarColor shadow = rgb_color(0x000000, 0.45);
    GlintToolbarColor color = rgb_color(glint_palette_rgb(hsv), 1);
    glint_mac_toolbar_round_rect(ctx, 0, 0, l.rect.w, l.rect.h, 10, 0, bg);
    glint_palette_gradient(ctx, l.square, hsv.hue, false);
    glint_palette_gradient(ctx, l.strip, hsv.hue, true);
    float x = l.square.x + hsv.sat * (l.square.w - 1), y = l.square.y + (1 - hsv.val) * (l.square.h - 1);
    glint_mac_toolbar_circle(ctx, x, y, 7.5, 0, shadow);
    glint_mac_toolbar_circle(ctx, x, y, 6.5, 0, white);
    glint_mac_toolbar_circle(ctx, x, y, 4.5, 0, color);
    x = l.strip.x + hsv.hue * (l.strip.w - 1);
    y = l.strip.y;
    GlintToolbarColor pure = rgb_color(glint_palette_rgb((GlintHsv){ hsv.hue, 1, 1 }), 1);
    glint_mac_toolbar_round_rect(ctx, x - 4.5, y - 3.5, 9, l.strip.h + 7, 3, 0, shadow);
    glint_mac_toolbar_round_rect(ctx, x - 3.5, y - 2.5, 7, l.strip.h + 5, 2.5, 0, white);
    glint_mac_toolbar_round_rect(ctx, x - 2, y - 1, 4, l.strip.h + 2, 1.5, 0, pure);
    glint_mac_toolbar_round_rect(ctx, l.swatch.x, l.swatch.y, l.swatch.w, l.swatch.h, 6, 0, color);
    glint_mac_toolbar_round_rect(ctx, l.hex.x, l.hex.y, l.hex.w, l.hex.h, 6, 0, rgb_color(0xFFFFFF, 0.07));
}
- (void)mouseDown:(NSEvent *)event {
    NSPoint pos = [self convertPoint:event.locationInWindow fromView:nil];
    self.strip = NSPointInRect(pos, area_rect(self.geometry.strip));
    self.dragging = self.strip || NSPointInRect(pos, area_rect(self.geometry.square));
    if (self.dragging) [self mouseDragged:event];
}
- (void)mouseDragged:(NSEvent *)event {
    if (!self.dragging) return;
    NSPoint pos = [self convertPoint:event.locationInWindow fromView:nil];
    GlintHsv hsv = self.hsv;
    if (self.strip) {
        GlintEditorArea r = self.geometry.strip;
        hsv.hue = clamp((pos.x - r.x) / (r.w - 1), 0, 1);
    } else {
        GlintEditorArea r = self.geometry.square;
        hsv.sat = clamp((pos.x - r.x) / (r.w - 1), 0, 1);
        hsv.val = 1 - clamp((pos.y - r.y) / (r.h - 1), 0, 1);
    }
    self.hsv = hsv;
    [self showColor:YES];
}
- (void)mouseUp:(NSEvent *)event {
    [self mouseDragged:event];
    self.dragging = NO;
}
- (void)controlTextDidChange:(NSNotification *)note {
    NSString *text = self.hex.stringValue;
    if ([text hasPrefix:@"#"]) text = [text substringFromIndex:1];
    if (text.length != 6 || [text rangeOfCharacterFromSet:[NSCharacterSet characterSetWithCharactersInString:@"0123456789abcdefABCDEF"].invertedSet].location != NSNotFound) return;
    unsigned rgb = 0;
    if (![[NSScanner scannerWithString:text] scanHexInt:&rgb]) return;
    self.hsv = glint_palette_hsv(rgb);
    [self showColor:NO];
}
- (BOOL)control:(NSControl *)control textView:(NSTextView *)view doCommandBySelector:(SEL)action {
    if (action != @selector(cancelOperation:) && action != @selector(insertNewline:)) return NO;
    if (self.close) self.close();
    return YES;
}
@end

@interface GlintToolInfo : NSObject
@property NSString *label;
@property NSString *sizeLabel;
@property uint8_t digit;
@property uint8_t letter;
@property CGFloat size;
@property NSArray<NSNumber *> *presets;
@property CGFloat min;
@property CGFloat max;
@property CGFloat step;
@end
@implementation GlintToolInfo
@end

@interface GlintScreenshotEditor : NSObject <NSWindowDelegate>
@property NSWindow *window;
@property GlintCanvas *canvas;
@property NSMutableDictionary<NSNumber *, GlintToolInfo *> *tools;
@property NSMutableDictionary<NSNumber *, GlintToolbarButton *> *buttons;
@property NSArray<NSColor *> *palette;
@property GlintColorPicker *picker;
@property GlintToolbarButton *pickerButton;
@property uint32_t ink;
@property GlintToolbar *toolbar;
@property NSArray<GlintToolbarButton *> *sizeButtons;
@property GlintToolbarButton *undoButton;
@property GlintToolbarButton *redoButton;
@property NSSize toolbarSize;
@property GlintToolbarButton *regionButton;
@property GlintToolbar *imageStrip;
@property NSArray<NSURL *> *recentShots;
@property NSArray *imageSources;
@property GlintEditorHandler handler;
@property void *context;
@end

static GlintScreenshotEditor *editor;

static GlintToolbarButton *button(NSString *label, uint32_t icon, id target, SEL action) {
    GlintToolbarButton *button = [[GlintToolbarButton alloc] init];
    button.title = label;
    button.bordered = NO;
    button.target = target;
    button.action = action;
    button.icon = icon;
    button.accessibilityLabel = label;
    button.toolTip = label;
    return button;
}

static void indicate(GlintToolbarButton *button, BOOL selected) {
    button.selected = selected;
    button.needsDisplay = YES;
}

@implementation GlintScreenshotEditor
- (void)selectTool:(NSInteger)index {
    BOOL reselect = index == self.canvas.tool;
    [self hideColorPicker];
    [self hideImageStrip];
    [self.canvas commitText];
    self.canvas.placement = nil;
    self.canvas.pickingRegion = NO;
    indicate(self.regionButton, NO);
    self.canvas.tool = reselect ? -1 : index;
    for (NSNumber *key in self.buttons) {
        indicate(self.buttons[key], key.integerValue == self.canvas.tool);
    }
    GlintToolInfo *info = self.tools[@(self.canvas.tool)];
    self.canvas.strength = info.size;
    [self updateSizeButtons];
    if (self.canvas.tool == ToolImage) [self showImageStrip];
    self.canvas.needsDisplay = YES;
    [self.window makeFirstResponder:self.canvas];
}

- (void)toolPressed:(NSButton *)sender { [self selectTool:sender.tag]; }

- (BOOL)hideImageStrip {
    if (!self.imageStrip) return NO;
    [self.imageStrip removeFromSuperview];
    self.imageStrip = nil;
    self.imageSources = nil;
    if (self.canvas.tool == ToolImage) {
        self.canvas.tool = -1;
        indicate(self.buttons[@(ToolImage)], NO);
    }
    return YES;
}

- (void)choosePicture:(NSButton *)sender {
    id source = self.imageSources[sender.tag];
    NSImage *image = [source isKindOfClass:NSImage.class] ? source : [[NSImage alloc] initWithContentsOfURL:source];
    [self hideImageStrip];
    [self.canvas placeImage:image];
    [self.window makeFirstResponder:self.canvas];
}

- (void)showImageStrip {
    self.imageStrip = [[GlintToolbar alloc] init];
    self.imageStrip.appearance = self.toolbar.appearance;
    NSImage *clipboard = [[NSImage alloc] initWithPasteboard:NSPasteboard.generalPasteboard];
    NSMutableArray *sources = [NSMutableArray array];
    NSMutableArray<NSImage *> *previews = [NSMutableArray array];
    if (clipboard && clipboard.size.width > 0 && clipboard.size.height > 0) {
        [sources addObject:clipboard];
        [previews addObject:clipboard];
    }
    NSDictionary *options = @{
        (__bridge NSString *)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
        (__bridge NSString *)kCGImageSourceCreateThumbnailWithTransform: @YES,
        (__bridge NSString *)kCGImageSourceThumbnailMaxPixelSize: @176,
    };
    for (NSURL *url in self.recentShots) {
        CGImageSourceRef file = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
        if (!file) continue;
        CGImageRef thumb = CGImageSourceCreateThumbnailAtIndex(file, 0, (__bridge CFDictionaryRef)options);
        CFRelease(file);
        if (!thumb) continue;
        [sources addObject:url];
        [previews addObject:[[NSImage alloc] initWithCGImage:thumb size:NSZeroSize]];
        CGImageRelease(thumb);
    }
    self.imageSources = sources;
    if (!sources.count) {
        NSTextField *empty = [NSTextField labelWithString:@"nothing copied yet"];
        empty.textColor = [NSColor colorWithWhite:1 alpha:0.5];
        empty.frame = NSMakeRect(12, 24, 188, 18);
        [self.imageStrip addSubview:empty];
    }
    for (NSUInteger i = 0; i < previews.count; ++i) {
        BOOL fromClipboard = [sources[i] isKindOfClass:NSImage.class];
        NSString *label = fromClipboard ? @"clipboard" : [(NSURL *)sources[i] lastPathComponent];
        NSButton *item = [NSButton buttonWithImage:previews[i] target:self action:@selector(choosePicture:)];
        item.imageScaling = NSImageScaleProportionallyDown;
        item.bordered = NO;
        item.toolTip = label;
        item.accessibilityLabel = label;
        item.tag = i;
        [self.imageStrip addSubview:item];
    }
    [self.canvas addSubview:self.imageStrip positioned:NSWindowAbove relativeTo:self.toolbar];
    [self placeToolbar];
}

- (void)chooseRegion:(id)sender {
    BOOL picking = !self.canvas.pickingRegion;
    [self selectTool:-1];
    self.canvas.pickingRegion = picking;
    indicate(self.regionButton, picking);
}
- (void)useColor:(uint32_t)rgb {
    self.ink = rgb;
    GlintToolbarColor color = rgb_color(rgb, 1);
    self.canvas.color = [NSColor colorWithSRGBRed:color.r green:color.g blue:color.b alpha:1];
    for (GlintToolbarButton *button in self.toolbar.subviews) {
        button.rgb = rgb;
        button.needsDisplay = YES;
    }
}

- (void)chooseColor:(NSButton *)sender {
    [self hideColorPicker];
    NSColor *color = self.palette[sender.tag];
    [self useColor:((uint32_t)round(color.redComponent * 255) << 16)
        | ((uint32_t)round(color.greenComponent * 255) << 8) | (uint32_t)round(color.blueComponent * 255)];
    [self.window makeFirstResponder:self.canvas];
}

- (BOOL)hideColorPicker {
    if (!self.picker) return NO;
    self.picker.hex.delegate = nil;
    [self.picker removeFromSuperview];
    self.picker = nil;
    indicate(self.pickerButton, NO);
    [self.window makeFirstResponder:self.canvas];
    return YES;
}

- (void)chooseCustomColor:(id)sender {
    if ([self hideColorPicker]) return;
    GlintColorPicker *picker = [[GlintColorPicker alloc] init];
    picker.hsv = glint_palette_hsv(self.ink);
    picker.hex = [[NSTextField alloc] init];
    picker.hex.bordered = NO;
    picker.hex.drawsBackground = NO;
    picker.hex.font = [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular];
    picker.hex.textColor = NSColor.whiteColor;
    picker.hex.accessibilityLabel = @"hex";
    picker.hex.delegate = picker;
    [picker addSubview:picker.hex];
    __weak GlintScreenshotEditor *weak = self;
    picker.changed = ^(uint32_t rgb) { [weak useColor:rgb]; };
    picker.close = ^{ [weak hideColorPicker]; };
    self.picker = picker;
    [self.canvas addSubview:picker];
    [picker showColor:YES];
    [self placeToolbar];
    indicate(self.pickerButton, YES);
}

- (void)updateHistoryButtons {
    uint32_t flags = glint_editor_history_flags(self.canvas.history);
    self.undoButton.enabled = flags & 1;
    self.redoButton.enabled = flags & 2;
    self.undoButton.needsDisplay = YES;
    self.redoButton.needsDisplay = YES;
}

- (void)updateSizeButtons {
    GlintToolInfo *info = self.tools[@(self.canvas.tool)];
    for (GlintToolbarButton *item in self.sizeButtons) {
        item.enabled = info.step > 0;
        CGFloat preset = info.presets[item.tag].doubleValue;
        indicate(item, item.enabled && preset == info.size);
        if (item.enabled) item.toolTip = [NSString stringWithFormat:@"%@ %g", info.sizeLabel, preset];
    }
}

- (void)setToolSize:(CGFloat)size {
    GlintToolInfo *info = self.tools[@(self.canvas.tool)];
    if (info.step <= 0) return;
    info.size = clamp(size, info.min, info.max);
    self.canvas.strength = info.size;
    [self updateSizeButtons];
    [self.window makeFirstResponder:self.canvas];
}

- (void)chooseSize:(NSButton *)sender {
    [self setToolSize:self.tools[@(self.canvas.tool)].presets[sender.tag].doubleValue];
}

- (void)undo:(id)sender {
    [self.canvas commitText];
    [self.canvas travelHistory:YES];
    [self.window makeFirstResponder:self.canvas];
}

- (void)redo:(id)sender {
    [self.canvas travelHistory:NO];
    [self.window makeFirstResponder:self.canvas];
}

- (void)finish:(uint32_t)action {
    [self.canvas commitText];
    CGImageRef image = [self.canvas flatten];
    if (!image) return glint_mac_message("glint", "couldn't render the edited screenshot");
    GlintEditorHandler handler = self.handler;
    void *context = self.context;
    self.handler = NULL;
    NSRect rect = [self.window convertRectToScreen:[self.canvas convertRect:[self.canvas selectionOnScreen] toView:nil]];
    GlintPinLocation location = { rect.origin.x, rect.origin.y, rect.size.width, rect.size.height };
    [self.window close];
    if (handler) handler(context, action, (void *)image, action == EditPin ? &location : NULL, NULL);
    CGImageRelease(image);
}

- (void)done:(id)sender { [self finish:EditDone]; }
- (void)copy:(id)sender { [self finish:EditCopy]; }
- (void)save:(id)sender { [self finish:EditSave]; }
- (void)pin:(id)sender { [self finish:EditPin]; }
- (void)upload:(id)sender { [self finish:EditUpload]; }
- (void)cancel:(id)sender { [self.window close]; }

- (BOOL)key:(NSEvent *)event {
    NSString *key = event.charactersIgnoringModifiers.uppercaseString;
    NSEventModifierFlags flags = event.modifierFlags;
    if (event.keyCode == 53) {
        if (![self hideColorPicker] && ![self hideImageStrip]) [self cancel:nil];
        return YES;
    }
    if (flags & (NSEventModifierFlagCommand | NSEventModifierFlagControl)) {
        if ([key isEqualToString:@"C"]) [self copy:nil];
        else if ([key isEqualToString:@"S"]) [self save:nil];
        else if ([key isEqualToString:@"U"]) [self upload:nil];
        else if ([key isEqualToString:@"V"]) {
            [self hideImageStrip];
            [self.canvas pasteImage];
        }
        else if ([key isEqualToString:@"Y"] || ([key isEqualToString:@"Z"] && (flags & NSEventModifierFlagShift))) [self redo:nil];
        else if ([key isEqualToString:@"Z"]) [self undo:nil];
        else return NO;
        return YES;
    }
    if ([key isEqualToString:@"\r"] || [key isEqualToString:@"\x03"] || [key isEqualToString:@" "]) {
        [self done:nil];
        return YES;
    }
    if (flags & NSEventModifierFlagShift) {
        const unsigned short keyCodes[] = {18, 19, 20, 21, 23};
        for (size_t i = 0; i < sizeof(keyCodes) / sizeof(*keyCodes); ++i) {
            if (event.keyCode == keyCodes[i]) {
                [self hideColorPicker];
                NSColor *color = self.palette[i];
                [self useColor:((uint32_t)round(color.redComponent * 255) << 16)
                    | ((uint32_t)round(color.greenComponent * 255) << 8) | (uint32_t)round(color.blueComponent * 255)];
                return YES;
            }
        }
        return NO;
    }
    if (self.regionButton && [key isEqualToString:@"Q"] && !(flags & NSEventModifierFlagOption)) {
        [self chooseRegion:nil];
        return YES;
    }
    if ([key isEqualToString:@"["] || [key isEqualToString:@"]"]) {
        GlintToolInfo *info = self.tools[@(self.canvas.tool)];
        if (info.step <= 0) return NO;
        [self setToolSize:info.size + ([key isEqualToString:@"]"] ? info.step : -info.step)];
        return YES;
    }
    if (key.length != 1 || (flags & NSEventModifierFlagOption)) return NO;
    unichar code = [key characterAtIndex:0];
    for (NSNumber *tag in self.tools) {
        GlintToolInfo *info = self.tools[tag];
        if (code == info.letter || code == info.digit) {
            [self selectTool:tag.integerValue];
            return YES;
        }
    }
    return NO;
}

- (void)windowWillClose:(NSNotification *)notification {
    self.picker.hex.delegate = nil;
    self.canvas.field.delegate = nil;
    GlintEditorHandler handler = self.handler;
    void *context = self.context;
    self.handler = NULL;
    editor = nil;
    if (handler) dispatch_async(dispatch_get_main_queue(), ^{ handler(context, EditCancel, NULL, NULL, NULL); });
}

- (void)placeToolbar {
    NSRect rect = [self.canvas selectionOnScreen];
    GlintEditorArea selection = rect_area(rect);
    NSRect frame = self.window.frame;
    NSMutableData *screenList = [NSMutableData data];
    for (NSScreen *screen in NSScreen.screens) {
        NSRect overlap = NSIntersectionRect(screen.frame, frame);
        if (NSIsEmptyRect(overlap)) continue;
        GlintEditorArea area = rect_area(NSMakeRect(NSMinX(overlap) - NSMinX(frame),
            NSMaxY(frame) - NSMaxY(overlap), NSWidth(overlap), NSHeight(overlap)));
        [screenList appendBytes:&area length:sizeof(area)];
    }
    NSPoint mouse = NSEvent.mouseLocation;
    GlintEditorArea placed = glint_toolbar_placement(selection, screenList.bytes, screenList.length / sizeof(GlintEditorArea),
        lround(self.toolbarSize.width), lround(self.toolbarSize.height), self.canvas.selected,
        lround(mouse.x - NSMinX(frame)), lround(NSMaxY(frame) - mouse.y));
    self.toolbar.frame = area_rect(placed);
    if (self.imageStrip) {
        const GlintEditorArea *screens = screenList.bytes;
        GlintEditorArea bounds = rect_area(self.canvas.bounds);
        NSPoint center = NSMakePoint(NSMidX(self.toolbar.frame), NSMidY(self.toolbar.frame));
        for (size_t i = 0; i < screenList.length / sizeof(*screens); ++i) {
            if (NSPointInRect(center, area_rect(screens[i]))) {
                bounds = screens[i];
                break;
            }
        }
        NSUInteger count = self.imageSources.count;
        NSMutableData *cellList = [NSMutableData dataWithLength:count * sizeof(GlintEditorArea)];
        GlintEditorArea *cells = cellList.mutableBytes;
        size_t shown = 0;
        BOOL clipboard = [self.imageSources.firstObject isKindOfClass:NSImage.class];
        self.imageStrip.frame = area_rect(glint_editor_strip_layout(count, clipboard, placed, bounds,
            (!self.canvas.selected || placed.y >= NSMaxY(rect)), cells, &shown));
        for (NSView *item in self.imageStrip.subviews) {
            if (![item isKindOfClass:NSButton.class]) continue;
            NSUInteger index = (NSUInteger)((NSButton *)item).tag;
            item.hidden = index >= shown;
            if (!item.hidden) item.frame = area_rect(cells[index]);
        }
    }
    if (self.picker) {
        NSRect anchor = [self.toolbar convertRect:self.pickerButton.frame toView:self.canvas];
        NSSize screen = self.canvas.bounds.size;
        GlintEditorArea bounds = { 0, 0, screen.width, screen.height };
        const GlintEditorArea *screens = screenList.bytes;
        for (size_t i = 0; i < screenList.length / sizeof(*screens); ++i) {
            if (NSPointInRect(NSMakePoint(NSMidX(anchor), NSMidY(anchor)), area_rect(screens[i]))) {
                bounds = screens[i];
                break;
            }
        }
        self.picker.geometry = glint_palette_layout(rect_area(anchor), placed, bounds, placed.y >= NSMaxY(rect));
    }
}

- (void)show:(CGImageRef)image panel:(NSPanel *)panel region:(NSRect)region shot:(GlintShotOptions)shot options:(const GlintEditorOptions *)options {
    NSSize pixels = NSMakeSize(CGImageGetWidth(image), CGImageGetHeight(image));
    self.window = panel;
    self.canvas = [[GlintCanvas alloc] initWithFrame:panel.contentView.bounds];
    self.canvas.source = [[NSImage alloc] initWithCGImage:image size:pixels];
    self.canvas.pixels = pixels;
    self.canvas.snapTargets = glint_mac_snap_targets(panel.frame, pixels);
    self.canvas.shotOptions = shot;
    NSSize points = self.canvas.bounds.size;
    CGAffineTransform scale = CGAffineTransformMakeScale(pixels.width / points.width, pixels.height / points.height);
    self.canvas.selection = NSIntersectionRect(NSIntegralRect(CGRectApplyAffineTransform(region, scale)),
        NSMakeRect(0, 0, pixels.width, pixels.height));
    self.canvas.selected = !shot.drawFirst;
    self.canvas.pickingRegion = shot.drawFirst;
    self.canvas.marks = @[];
    self.canvas.history = glint_editor_history_new();
    self.canvas.tool = -1;
    self.canvas.moving = NSNotFound;
    self.canvas.highlighterAlpha = options->highlightAlpha;
    self.canvas.arrowHead = options->arrowHead;
    self.canvas.effect = options->effect;
    self.canvas.brush = options->brush;
    __weak GlintScreenshotEditor *weak = self;
    self.canvas.keyHandler = ^BOOL(NSEvent *event) { return [weak key:event]; };
    self.canvas.selectionChanged = ^{ [weak placeToolbar]; };
    self.canvas.regionPicked = ^(BOOL edit) {
        GlintScreenshotEditor *target = weak;
        if (edit) {
            indicate(target.regionButton, NO);
            [target placeToolbar];
        } else {
            [target done:nil];
        }
    };
    self.canvas.historyChanged = ^{ [weak updateHistoryButtons]; };
    self.canvas.dismissPicker = ^BOOL{ return [weak hideColorPicker] || [weak hideImageStrip]; };
    NSMutableArray *paths = [NSMutableArray arrayWithCapacity:options->recentCount];
    for (size_t i = 0; i < options->recentCount; ++i) {
        const char *path = options->recentShots[i];
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        if (url) [paths addObject:url];
    }
    self.recentShots = paths;
    self.tools = [NSMutableDictionary dictionary];
    self.buttons = [NSMutableDictionary dictionary];
    NSMutableArray *palette = [NSMutableArray arrayWithCapacity:5];
    for (size_t i = 0; i < 5; ++i) {
        const uint8_t *color = options->palette + i * 3;
        [palette addObject:[NSColor colorWithSRGBRed:color[0] / 255.0 green:color[1] / 255.0 blue:color[2] / 255.0 alpha:1]];
    }
    self.palette = palette;
    self.canvas.color = self.palette.firstObject;

    self.toolbar = [[GlintToolbar alloc] init];
    self.toolbar.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
    self.toolbarSize = NSMakeSize(options->toolbarSize[0], options->toolbarSize[1]);
    NSMutableArray *dividers = [NSMutableArray arrayWithCapacity:options->dividerCount];
    for (size_t i = 0; i < options->dividerCount; ++i) {
        [dividers addObject:[NSValue valueWithPoint:NSMakePoint(options->dividers[i][0], options->dividers[i][1])]];
    }
    self.toolbar.dividers = dividers;
    for (size_t i = 0; i < options->count; ++i) {
        GlintEditorTool tool = options->tools[i];
        GlintToolInfo *info = [GlintToolInfo new];
        info.label = @(tool.label);
        info.sizeLabel = @(tool.sizeLabel);
        info.digit = tool.digit;
        info.letter = tool.letter;
        info.size = tool.size;
        info.presets = @[@(tool.presets[0]), @(tool.presets[1]), @(tool.presets[2])];
        info.min = tool.min;
        info.max = tool.max;
        info.step = tool.step;
        self.tools[@(tool.index)] = info;
    }
    NSArray *colorNames = @[@"red", @"yellow", @"green", @"blue", @"white"];
    NSArray *actions = @[@"undo", @"redo", @"copy", @"save", @"done", @"cancel", @"pin to screen"];
    SEL actionSelectors[] = {
        @selector(undo:), @selector(redo:), @selector(copy:), @selector(save:), @selector(done:), @selector(cancel:), @selector(pin:),
    };
    NSMutableArray *sizes = [NSMutableArray array];
    for (size_t i = 0; i < options->cellCount; ++i) {
        GlintToolbarCell cell = options->cells[i];
        uint32_t icon = cell.id;
        GlintToolbarButton *control;
        if (icon < 12) {
            GlintToolInfo *info = self.tools[@(icon)];
            control = button(info.label, icon, self, @selector(toolPressed:));
            control.tag = icon;
            NSMutableString *hint = info.label.mutableCopy;
            if (info.digit) [hint appendFormat:@"  %c", info.digit];
            if (info.letter) [hint appendFormat:@"  %c", info.letter];
            control.toolTip = hint;
            self.buttons[@(icon)] = control;
        } else if (icon <= 20) {
            control = button(colorNames[icon - 16], icon, self, @selector(chooseColor:));
            control.tag = icon - 16;
        } else if (icon == 21) {
            control = button(@"pick a colour", icon, self, @selector(chooseCustomColor:));
            self.pickerButton = control;
        } else if (icon <= 24) {
            control = button(@"size", icon, self, @selector(chooseSize:));
            control.tag = icon - 22;
            [sizes addObject:control];
        } else if (icon == 32) {
            control = button(@"region", icon, self, @selector(chooseRegion:));
            self.regionButton = control;
            indicate(control, self.canvas.pickingRegion);
        } else if (icon == 33) {
            control = button(@"upload", icon, self, @selector(upload:));
        } else {
            control = button(actions[icon - 25], icon, self, actionSelectors[icon - 25]);
            if (icon == 25) self.undoButton = control;
            if (icon == 26) self.redoButton = control;
        }
        control.frame = NSMakeRect(cell.rect.x, cell.rect.y, cell.rect.w, cell.rect.h);
        [self.toolbar addSubview:control];
    }
    self.sizeButtons = sizes;
    [self useColor:((uint32_t)options->palette[0] << 16) | ((uint32_t)options->palette[1] << 8) | options->palette[2]];
    [self updateSizeButtons];
    [self updateHistoryButtons];

    self.window.title = @"glint — screenshot";
    self.window.releasedWhenClosed = NO;
    self.window.delegate = self;
    self.window.acceptsMouseMovedEvents = YES;
    self.window.contentView = self.canvas;
    [self.canvas addSubview:self.toolbar];
    [self placeToolbar];
    [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self.canvas];
}
@end

void glint_mac_edit_image(void *image, const GlintShotRegion *selection, const GlintEditorOptions *options,
    GlintEditorHandler handler, void *context) {
    NSPanel *panel = selection ? (__bridge NSPanel *)selection->panel : nil;
    if (!image || !panel || editor) {
        [panel orderOut:nil];
        dispatch_async(dispatch_get_main_queue(), ^{ handler(context, EditCancel, NULL, NULL, "couldn't open the screenshot editor"); });
        return;
    }
    editor = [GlintScreenshotEditor new];
    editor.handler = handler;
    editor.context = context;
    [editor show:image panel:panel region:selection->region shot:selection->options options:options];
}

int32_t glint_mac_selection_width(const GlintShotRegion *selection) {
    NSPanel *panel = selection ? (__bridge NSPanel *)selection->panel : nil;
    CGFloat width = NSWidth(panel.contentView.bounds);
    for (NSScreen *screen in NSScreen.screens) {
        NSRect overlap = NSIntersectionRect(screen.frame, panel.frame);
        if (!NSIsEmptyRect(overlap)) width = fmin(width, NSWidth(overlap));
    }
    return lround(width);
}

void glint_mac_editor_release(void *snapshot) { CFRelease(snapshot); }

bool glint_mac_draw_first(const GlintShotRegion *selection) { return selection && selection->options.drawFirst; }
