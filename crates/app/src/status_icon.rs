//! Native `AppKit` vector renderer for Slacker's custom proofreader-caret+badge
//! monochrome template status-bar icons (`18×18pt`, `is_template: true`).

use block2::RcBlock;
use objc2::{rc::Retained, runtime::Bool};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSCompositingOperation, NSGraphicsContext, NSImage, NSLineCapStyle,
    NSLineJoinStyle,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use slacker_ui::{IconAppearance, StatusIconKind};

/// Square point size for Slacker's custom menu bar template icons.
pub(crate) const STATUS_ICON_SIZE_PT: f64 = 18.0;

const GRID_UNITS: f64 = 20.0;

/// Builds a monochrome template `NSImage` for `appearance`, falling back to SF Symbols
/// when `appearance` does not match one of Slacker's custom caret+badge identifiers.
pub(crate) fn status_bar_image(appearance: IconAppearance) -> Option<Retained<NSImage>> {
    let description = NSString::from_str(appearance.accessibility_description);
    let Some(kind) = appearance.kind() else {
        let symbol_name = NSString::from_str(appearance.symbol_name);
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &symbol_name,
            Some(&description),
        )?;
        image.setTemplate(appearance.is_template);
        return Some(image);
    };

    let size = NSSize::new(STATUS_ICON_SIZE_PT, STATUS_ICON_SIZE_PT);
    let handler = RcBlock::new(move |rect: NSRect| {
        let k = rect.size.width.min(rect.size.height) / GRID_UNITS;
        draw_status_icon(kind, k);
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, true, &handler);
    image.setTemplate(appearance.is_template);
    image.setAccessibilityDescription(Some(&description));
    Some(image)
}

fn draw_status_icon(kind: StatusIconKind, k: f64) {
    NSColor::blackColor().setStroke();
    NSColor::blackColor().setFill();

    draw_caret_base(k);
    draw_badge_circle(k);

    if let Some(ctx) = NSGraphicsContext::currentContext() {
        ctx.saveGraphicsState();
        ctx.setCompositingOperation(NSCompositingOperation::Clear);
        draw_badge_cutout(kind, k);
        ctx.restoreGraphicsState();
    }

    if kind == StatusIconKind::Clipboard {
        NSColor::blackColor().setStroke();
        NSColor::blackColor().setFill();
        draw_clipboard_details_and_rays(k);
    }
}

fn draw_caret_base(k: f64) {
    let caret = NSBezierPath::bezierPath();
    caret.setLineWidth(1.85 * k);
    caret.setLineCapStyle(NSLineCapStyle::Round);
    caret.setLineJoinStyle(NSLineJoinStyle::Round);

    caret.moveToPoint(pt(1.6, 14.3, k));
    caret.lineToPoint(pt(3.4, 16.4, k));
    caret.lineToPoint(pt(8.2, 3.6, k));
    caret.lineToPoint(pt(13.2, 16.6, k));
    caret.curveToPoint_controlPoint1_controlPoint2(
        pt(12.6, 12.8, k),
        pt(15.8, 15.9, k),
        pt(16.0, 12.8, k),
    );
    caret.curveToPoint_controlPoint1_controlPoint2(
        pt(8.2, 14.6, k),
        pt(10.8, 12.8, k),
        pt(9.4, 13.8, k),
    );
    caret.stroke();
}

fn draw_badge_circle(k: f64) {
    let radius = 4.4 * k;
    let rect = NSRect::new(
        NSPoint::new(14.2 * k - radius, 5.8 * k - radius),
        NSSize::new(radius * 2.0, radius * 2.0),
    );
    let badge = NSBezierPath::bezierPathWithOvalInRect(rect);
    badge.fill();
}

fn draw_badge_cutout(kind: StatusIconKind, k: f64) {
    NSColor::blackColor().setStroke();
    NSColor::blackColor().setFill();

    match kind {
        StatusIconKind::Checkmark => {
            let mark = NSBezierPath::bezierPath();
            mark.setLineWidth(1.55 * k);
            mark.setLineCapStyle(NSLineCapStyle::Round);
            mark.setLineJoinStyle(NSLineJoinStyle::Round);
            mark.moveToPoint(pt(12.2, 5.9, k));
            mark.lineToPoint(pt(13.6, 7.4, k));
            mark.lineToPoint(pt(16.3, 4.3, k));
            mark.stroke();
        }
        StatusIconKind::Xmark => {
            let mark = NSBezierPath::bezierPath();
            mark.setLineWidth(1.55 * k);
            mark.setLineCapStyle(NSLineCapStyle::Round);
            mark.moveToPoint(pt(12.5, 4.1, k));
            mark.lineToPoint(pt(15.9, 7.5, k));
            mark.moveToPoint(pt(15.9, 4.1, k));
            mark.lineToPoint(pt(12.5, 7.5, k));
            mark.stroke();
        }
        StatusIconKind::Warning => {
            let stem = NSBezierPath::bezierPath();
            stem.setLineWidth(1.65 * k);
            stem.setLineCapStyle(NSLineCapStyle::Round);
            stem.moveToPoint(pt(14.2, 3.4, k));
            stem.lineToPoint(pt(14.2, 6.2, k));
            stem.stroke();

            let r = 0.95 * k;
            let dot = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(14.2 * k - r, 8.0 * k - r),
                NSSize::new(r * 2.0, r * 2.0),
            ));
            dot.fill();
        }
        StatusIconKind::Clipboard => {
            let body = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                NSRect::new(pt(12.2, 3.9, k), sz(4.0, 4.4, k)),
                0.7 * k,
                0.7 * k,
            );
            body.fill();

            let clip = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                NSRect::new(pt(13.2, 3.1, k), sz(2.0, 1.1, k)),
                0.4 * k,
                0.4 * k,
            );
            clip.fill();
        }
    }
}

fn draw_clipboard_details_and_rays(k: f64) {
    let line1 = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        NSRect::new(pt(13.0, 5.4, k), sz(2.4, 0.7, k)),
        0.35 * k,
        0.35 * k,
    );
    line1.fill();

    let line2 = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        NSRect::new(pt(13.0, 6.7, k), sz(2.4, 0.7, k)),
        0.35 * k,
        0.35 * k,
    );
    line2.fill();

    let rays = NSBezierPath::bezierPath();
    rays.setLineWidth(1.1 * k);
    rays.setLineCapStyle(NSLineCapStyle::Round);
    for (x1, y1, x2, y2) in [
        (10.8, 1.9, 10.1, 1.0),
        (14.2, 0.8, 14.2, 0.2),
        (17.4, 2.2, 18.3, 1.3),
        (18.9, 5.6, 19.6, 5.6),
        (17.8, 8.8, 18.6, 9.5),
    ] {
        rays.moveToPoint(pt(x1, y1, k));
        rays.lineToPoint(pt(x2, y2, k));
    }
    rays.stroke();
}

fn pt(x: f64, y: f64, k: f64) -> NSPoint {
    NSPoint::new(x * k, y * k)
}

fn sz(w: f64, h: f64, k: f64) -> NSSize {
    NSSize::new(w * k, h * k)
}

#[cfg(test)]
mod tests {
    use slacker_ui::{DEFAULT_ICON, FlashStyle, HIGHLIGHTS_UNAVAILABLE_ICON, NEEDS_ATTENTION_ICON};

    use super::{STATUS_ICON_SIZE_PT, status_bar_image};

    #[test]
    fn builds_template_images_for_all_four_custom_status_icons() {
        let appearances = [
            DEFAULT_ICON,
            HIGHLIGHTS_UNAVAILABLE_ICON,
            NEEDS_ATTENTION_ICON,
            FlashStyle::Copied.appearance(),
        ];
        for appearance in appearances {
            let image = status_bar_image(appearance)
                .expect("custom caret+badge template icon should render");
            assert!(
                image.isTemplate(),
                "expected template image for {}",
                appearance.symbol_name
            );
            let size = image.size();
            assert!(
                (size.width - STATUS_ICON_SIZE_PT).abs() < f64::EPSILON
                    && (size.height - STATUS_ICON_SIZE_PT).abs() < f64::EPSILON,
                "expected {STATUS_ICON_SIZE_PT}x{STATUS_ICON_SIZE_PT}pt image for {}, got {}x{}",
                appearance.symbol_name,
                size.width,
                size.height
            );
            assert_eq!(
                image.accessibilityDescription().map(|d| d.to_string()),
                Some(appearance.accessibility_description.to_owned()),
                "accessibility description mismatch for {}",
                appearance.symbol_name
            );
        }
    }
}
