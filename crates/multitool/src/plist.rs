//! `Info.plist` generation for the Slacker macOS app bundle.

use crate::paths::{APP_NAME, BUNDLE_ID, EXEC_NAME};

const MIN_MACOS_VERSION: &str = "14.0";
const ACCESSIBILITY_USAGE_DESCRIPTION: &str =
    "Slacker reads and updates text in the field you are writing in when you press the hotkey.";

/// Renders the XML `Info.plist` for `Slacker.app`.
pub(crate) fn render_info_plist(version: &str) -> String {
    let app_name = escape_xml(APP_NAME);
    let bundle_id = escape_xml(BUNDLE_ID);
    let exec_name = escape_xml(EXEC_NAME);
    let version = escape_xml(version);
    let min_macos = escape_xml(MIN_MACOS_VERSION);
    let ax_desc = escape_xml(ACCESSIBILITY_USAGE_DESCRIPTION);

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>{app_name}</string>
    <key>CFBundleDisplayName</key>
    <string>{app_name}</string>
    <key>CFBundleIdentifier</key>
    <string>{bundle_id}</string>
    <key>CFBundleExecutable</key>
    <string>{exec_name}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>LSMinimumSystemVersion</key>
    <string>{min_macos}</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSAccessibilityUsageDescription</key>
    <string>{ax_desc}</string>
</dict>
</plist>
"#
    )
}

fn escape_xml(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::{escape_xml, render_info_plist};

    #[test]
    fn plist_contains_required_keys_and_values() {
        let plist = render_info_plist("0.1.0");
        assert!(
            plist.contains(
                "<key>CFBundleIdentifier</key>\n    <string>com.kzadorozhny.slacker</string>"
            ),
            "missing bundle id in plist:\n{plist}"
        );
        assert!(
            plist.contains("<key>LSUIElement</key>\n    <true/>"),
            "missing LSUIElement in plist:\n{plist}"
        );
        assert!(
            plist.contains("<key>NSAccessibilityUsageDescription</key>"),
            "missing NSAccessibilityUsageDescription in plist:\n{plist}"
        );
        assert!(
            plist.contains("<key>CFBundleShortVersionString</key>\n    <string>0.1.0</string>"),
            "missing version in plist:\n{plist}"
        );
        assert!(
            plist.contains("<key>LSMinimumSystemVersion</key>\n    <string>14.0</string>"),
            "missing minimum macOS version 14.0 in plist:\n{plist}"
        );
    }

    #[test]
    fn escape_xml_escapes_special_characters() {
        assert_eq!(
            escape_xml("a&b<c>d\"e'f"),
            "a&amp;b&lt;c&gt;d&quot;e&apos;f",
            "XML escaping mismatch"
        );
    }
}
