//! Accessibility-only active browser URL/host reader (no Automation or `AppleScript`).

use std::collections::VecDeque;

use objc2_application_services::AXUIElement;
use objc2_core_foundation::{CFArray, CFRetained, CFType};

use slacker_ui::{ActiveBrowserPage, classify_browser_url};

use crate::ax::{
    element::{
        app_element, children, copy_attr, element_attr, is_trusted, parent, text_attr, url_attr,
    },
    workspace::is_supported_browser_bundle,
};

/// Maximum `AXParent` hops when checking whether focus sits inside an `AXWebArea`.
const MAX_ANCESTOR_DEPTH: usize = 24;
/// Maximum nodes visited during bounded BFS over the active browser window.
const MAX_BFS_NODES: usize = 120;
/// Maximum tree depth visited during bounded BFS over the active browser window.
const MAX_BFS_DEPTH: usize = 10;

/// Reads and classifies the active tab URL from a supported browser strictly via Accessibility.
///
/// Returns [`ActiveBrowserPage::Unreadable`] for non-browsers, untrusted processes,
/// or when no readable URL candidate is exposed by the browser's AX tree.
pub(crate) fn read_active_browser_page(pid: i32, bundle_id: &str) -> ActiveBrowserPage {
    if !is_supported_browser_bundle(bundle_id) || !is_trusted() {
        return ActiveBrowserPage::Unreadable;
    }
    let app_el = app_element(pid);
    read_browser_url_candidate(&app_el).map_or(ActiveBrowserPage::Unreadable, |raw| {
        classify_browser_url(&raw)
    })
}

fn read_browser_url_candidate(app_el: &AXUIElement) -> Option<String> {
    if let Some(focused) = element_attr(app_el, "AXFocusedUIElement")
        && let Some(url) = ancestor_web_area_url(focused)
    {
        return Some(url);
    }

    let window = active_window(app_el)?;
    if let Some(doc_url) = non_empty_url(&window, "AXDocument") {
        return Some(doc_url);
    }
    find_url_in_window_bfs(window)
}

fn ancestor_web_area_url(start: CFRetained<AXUIElement>) -> Option<String> {
    let mut current: Option<CFRetained<AXUIElement>> = Some(start);
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(el) = current else {
            break;
        };
        if text_attr(&el, "AXRole").as_deref() == Some("AXWebArea")
            && let Some(url) = non_empty_url(&el, "AXURL")
        {
            return Some(url);
        }
        current = parent(&el);
    }
    None
}

fn active_window(app_el: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    element_attr(app_el, "AXFocusedWindow")
        .or_else(|| element_attr(app_el, "AXMainWindow"))
        .or_else(|| first_window(app_el))
}

fn first_window(app_el: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    let value = copy_attr(app_el, "AXWindows").ok()?;
    let array = value.downcast::<CFArray>().ok()?;
    // SAFETY: `AXWindows` returns a CFArray of `AXUIElement` objects; checked via `downcast`.
    let array: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(array) };
    array.get(0)?.downcast::<AXUIElement>().ok()
}

fn find_url_in_window_bfs(window: CFRetained<AXUIElement>) -> Option<String> {
    let mut queue: VecDeque<(CFRetained<AXUIElement>, usize)> = VecDeque::new();
    queue.push_back((window, 0));
    let mut visited = 0usize;

    while let Some((el, depth)) = queue.pop_front() {
        if visited >= MAX_BFS_NODES {
            break;
        }
        visited += 1;

        if let Some(candidate) = url_candidate_from_element(&el) {
            return Some(candidate);
        }
        if depth >= MAX_BFS_DEPTH {
            continue;
        }
        for child in children(&el) {
            queue.push_back((child, depth + 1));
        }
    }
    None
}

fn url_candidate_from_element(el: &AXUIElement) -> Option<String> {
    let role = text_attr(el, "AXRole")?;
    if role == "AXWebArea" {
        return non_empty_url(el, "AXURL");
    }
    if matches!(role.as_str(), "AXTextField" | "AXComboBox") && is_address_bar(el) {
        return text_attr(el, "AXValue").filter(|value| !value.trim().is_empty());
    }
    None
}

fn is_address_bar(el: &AXUIElement) -> bool {
    if text_attr(el, "AXIdentifier").as_deref() == Some("WEB_BROWSER_ADDRESS_AND_SEARCH_FIELD") {
        return true;
    }
    text_attr(el, "AXDescription").is_some_and(|desc| {
        let lower = desc.to_ascii_lowercase();
        lower.contains("address") || lower.contains("location")
    })
}

fn non_empty_url(el: &AXUIElement, attr: &str) -> Option<String> {
    url_attr(el, attr).filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use slacker_ui::{ActiveBrowserPage, classify_browser_url};

    use super::{is_supported_browser_bundle, read_active_browser_page};

    #[test]
    fn recognizes_supported_browsers_and_rejects_non_browsers() {
        assert!(is_supported_browser_bundle("com.apple.Safari"));
        assert!(is_supported_browser_bundle("com.google.Chrome"));
        assert!(is_supported_browser_bundle("company.thebrowser.Browser"));
        assert!(is_supported_browser_bundle("com.brave.Browser"));
        assert!(is_supported_browser_bundle("com.microsoft.edgemac"));
        assert!(!is_supported_browser_bundle("com.tinyspeck.slackmacgap"));
        assert!(!is_supported_browser_bundle("com.apple.Notes"));
    }

    #[test]
    fn non_browser_returns_unreadable_without_touching_ax() {
        assert_eq!(
            read_active_browser_page(1, "com.tinyspeck.slackmacgap"),
            ActiveBrowserPage::Unreadable
        );
    }

    #[test]
    fn classifies_typical_browser_ax_urls() {
        assert_eq!(
            classify_browser_url("https://www.github.com/slacker/app"),
            ActiveBrowserPage::Host(String::from("github.com"))
        );
        assert_eq!(
            classify_browser_url("chrome://settings/privacy"),
            ActiveBrowserPage::NonHost(String::from("chrome://settings/privacy"))
        );
        assert_eq!(
            classify_browser_url("about:blank"),
            ActiveBrowserPage::NonHost(String::from("about:blank"))
        );
        assert_eq!(
            classify_browser_url("file:///tmp/index.html"),
            ActiveBrowserPage::NonHost(String::from("file:///tmp/index.html"))
        );
    }
}
