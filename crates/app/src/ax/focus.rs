//! Focused text-field discovery and safety filtering.

use objc2_application_services::AXUIElement;
use objc2_core_foundation::{CFRetained, Type as _};

use crate::ax::element::{bool_attr, children, element_attr, is_settable, parent, text_attr};
use crate::ax::error::{AxError, RefusalReason};

/// Roles accepted as writable text inputs during descendant discovery.
pub(crate) const TEXT_ROLES: [&str; 2] = ["AXTextArea", "AXTextField"];

/// Maximum depth when walking down from `AXFocusedUIElement`.
pub(crate) const WALK_DEPTH: usize = 12;

/// Maximum depth when probing an Electron app for its composer `AXTextArea`.
pub(crate) const PROBE_DEPTH: usize = 25;

/// Maximum nodes visited during a single discovery walk.
pub(crate) const NODE_BUDGET: usize = 4000;

/// Maximum ancestor hops walked when checking for an enclosing `AXToolbar`.
const MAX_ANCESTOR_DEPTH: usize = 32;

/// Attributes inspected by [`check_field_safety`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FieldInfo {
    pub(crate) role: String,
    pub(crate) subrole: Option<String>,
    pub(crate) value_settable: Option<bool>,
    pub(crate) editable: Option<bool>,
    pub(crate) enabled: Option<bool>,
}

/// Returns `true` if `ancestors` (nearest parent first) contains an `AXToolbar`
/// before any `AXWebArea` or `AXWindow` boundary.
pub(crate) fn is_in_toolbar(ancestors: &[&str]) -> bool {
    for &role in ancestors {
        match role {
            "AXToolbar" => return true,
            "AXWebArea" | "AXWindow" | "AXApplication" => return false,
            _ => {}
        }
    }
    false
}

/// Validates whether a focused element is safe for Slacker to read and edit.
///
/// # Errors
///
/// Returns [`RefusalReason`] for non-text inputs, secure fields, search fields,
/// toolbar `AXTextField`/`AXComboBox` fields, disabled controls, or read-only views.
pub(crate) fn check_field_safety(
    info: &FieldInfo,
    ancestors: &[&str],
) -> Result<(), RefusalReason> {
    if info.role == "AXSecureTextField" || info.subrole.as_deref() == Some("AXSecureTextField") {
        return Err(RefusalReason::SecureField);
    }
    if info.role == "AXSearchField" || info.subrole.as_deref() == Some("AXSearchField") {
        return Err(RefusalReason::SearchField);
    }
    if !matches!(
        info.role.as_str(),
        "AXTextArea" | "AXTextField" | "AXComboBox"
    ) {
        return Err(RefusalReason::NotTextInput);
    }
    if matches!(info.role.as_str(), "AXTextField" | "AXComboBox") && is_in_toolbar(ancestors) {
        return Err(RefusalReason::ToolbarField);
    }
    if info.enabled == Some(false) {
        return Err(RefusalReason::Disabled);
    }
    if info.editable == Some(false) || info.value_settable == Some(false) {
        return Err(RefusalReason::ReadOnly);
    }
    Ok(())
}

/// Reads [`FieldInfo`] attributes from a live `AXUIElement`.
pub(crate) fn read_field_info(element: &AXUIElement) -> FieldInfo {
    FieldInfo {
        role: text_attr(element, "AXRole").unwrap_or_default(),
        subrole: text_attr(element, "AXSubrole"),
        value_settable: is_settable(element, "AXValue").ok(),
        editable: bool_attr(element, "AXEditable").ok(),
        enabled: bool_attr(element, "AXEnabled").ok(),
    }
}

/// Walks `AXParent` from `element` (nearest parent first), stopping at `AXWebArea`,
/// `AXWindow`, `AXApplication`, or [`MAX_ANCESTOR_DEPTH`].
fn collect_ancestor_roles(element: &AXUIElement) -> Vec<String> {
    let mut roles = Vec::new();
    let mut current = parent(element);
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(node) = current else {
            break;
        };
        let role = text_attr(&node, "AXRole").unwrap_or_default();
        let stop = matches!(role.as_str(), "AXWebArea" | "AXWindow" | "AXApplication");
        roles.push(role);
        if stop {
            break;
        }
        current = parent(&node);
    }
    roles
}

/// Discovers the focused editable text field for `app_element` and verifies it passes
/// the safety filter.
///
/// Returns `Ok(None)` when nothing is focused or no text field is reachable under focus.
///
/// # Errors
///
/// Returns [`AxError::Refused`] if the focused field fails the safety filter.
pub(crate) fn discover_focused_field(
    app_element: &AXUIElement,
) -> Result<Option<CFRetained<AXUIElement>>, AxError> {
    let Some(focused) = element_attr(app_element, "AXFocusedUIElement") else {
        return Ok(None);
    };
    let focused_info = read_field_info(&focused);
    if is_direct_candidate(&focused_info) {
        let ancestors = collect_ancestor_roles(&focused);
        let ancestor_refs: Vec<&str> = ancestors.iter().map(String::as_str).collect();
        check_field_safety(&focused_info, &ancestor_refs)?;
        return Ok(Some(focused));
    }

    let mut budget = NODE_BUDGET;
    let Some(candidate) = find_text_input(&focused, &TEXT_ROLES, WALK_DEPTH, &mut budget) else {
        return Ok(None);
    };
    let info = read_field_info(&candidate);
    let ancestors = collect_ancestor_roles(&candidate);
    let ancestor_refs: Vec<&str> = ancestors.iter().map(String::as_str).collect();
    check_field_safety(&info, &ancestor_refs)?;
    Ok(Some(candidate))
}

fn is_direct_candidate(info: &FieldInfo) -> bool {
    matches!(
        info.role.as_str(),
        "AXTextArea" | "AXTextField" | "AXComboBox" | "AXSecureTextField" | "AXSearchField"
    ) || matches!(
        info.subrole.as_deref(),
        Some("AXSecureTextField" | "AXSearchField")
    )
}

/// How [`find_text_input_with`] handles `AXSecureTextField` nodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SecureFieldMode {
    /// Return secure fields immediately so callers can refuse them explicitly.
    StopAndReturn,
    /// Ignore secure fields and keep searching siblings (used when probing for `AXTextArea`).
    Skip,
}

/// Decision for one node during a depth-first text-input walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodeMatch {
    SkipSubtree,
    Return,
    Descend,
}

/// Pure node classifier used by [`find_text_input_with`].
fn classify_search_node(
    role: &str,
    subrole: Option<&str>,
    target_roles: &[&str],
    secure_mode: SecureFieldMode,
) -> NodeMatch {
    let is_search = role == "AXSearchField" || subrole == Some("AXSearchField");
    if is_search {
        return NodeMatch::SkipSubtree;
    }
    let is_secure = role == "AXSecureTextField" || subrole == Some("AXSecureTextField");
    if is_secure {
        return match secure_mode {
            SecureFieldMode::StopAndReturn => NodeMatch::Return,
            SecureFieldMode::Skip => NodeMatch::SkipSubtree,
        };
    }
    if target_roles.contains(&role) {
        NodeMatch::Return
    } else {
        NodeMatch::Descend
    }
}

/// Returns `true` if `app_element` currently exposes an `AXTextArea` under focus or
/// its focused window (used to finish Electron's `Preparing` state).
///
/// Skips `AXSecureTextField` and `AXSearchField` nodes so password-only screens do not
/// report ready and a password field before the composer does not mask a sibling `AXTextArea`.
pub(crate) fn has_text_area(app_element: &AXUIElement) -> bool {
    let mut budget = NODE_BUDGET;
    if let Some(focused) = element_attr(app_element, "AXFocusedUIElement")
        && find_text_input_with(
            &focused,
            &["AXTextArea"],
            PROBE_DEPTH,
            &mut budget,
            SecureFieldMode::Skip,
        )
        .is_some()
    {
        return true;
    }
    let mut budget = NODE_BUDGET;
    element_attr(app_element, "AXFocusedWindow")
        .and_then(|window| {
            find_text_input_with(
                &window,
                &["AXTextArea"],
                PROBE_DEPTH,
                &mut budget,
                SecureFieldMode::Skip,
            )
        })
        .is_some()
}

/// Depth-first search for the first element matching `roles`, skipping `AXSearchField`
/// subtrees while returning secure fields so the caller can refuse them explicitly.
pub(crate) fn find_text_input(
    root: &AXUIElement,
    roles: &[&str],
    depth: usize,
    budget: &mut usize,
) -> Option<CFRetained<AXUIElement>> {
    find_text_input_with(root, roles, depth, budget, SecureFieldMode::StopAndReturn)
}

fn find_text_input_with(
    root: &AXUIElement,
    roles: &[&str],
    depth: usize,
    budget: &mut usize,
    secure_mode: SecureFieldMode,
) -> Option<CFRetained<AXUIElement>> {
    if *budget == 0 {
        return None;
    }
    *budget -= 1;

    let role = text_attr(root, "AXRole").unwrap_or_default();
    let subrole = text_attr(root, "AXSubrole");
    match classify_search_node(&role, subrole.as_deref(), roles, secure_mode) {
        NodeMatch::SkipSubtree => return None,
        NodeMatch::Return => return Some(root.retain()),
        NodeMatch::Descend => {}
    }
    if depth == 0 {
        return None;
    }
    children(root)
        .iter()
        .find_map(|child| find_text_input_with(child, roles, depth - 1, budget, secure_mode))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(role: &str) -> FieldInfo {
        FieldInfo {
            role: role.to_owned(),
            subrole: None,
            value_settable: Some(true),
            editable: Some(true),
            enabled: Some(true),
        }
    }

    #[test]
    fn allows_writable_text_area_and_text_field() {
        assert_eq!(
            check_field_safety(&field("AXTextArea"), &["AXWebArea"]),
            Ok(())
        );
        assert_eq!(
            check_field_safety(&field("AXTextField"), &["AXWindow"]),
            Ok(())
        );
        assert_eq!(
            check_field_safety(&field("AXComboBox"), &["AXGroup", "AXWindow"]),
            Ok(())
        );
    }

    #[test]
    fn refuses_secure_and_search_fields_by_role_or_subrole() {
        let mut secure_subrole = field("AXTextField");
        secure_subrole.subrole = Some("AXSecureTextField".to_owned());
        assert_eq!(
            check_field_safety(&secure_subrole, &[]),
            Err(RefusalReason::SecureField)
        );
        assert_eq!(
            check_field_safety(&field("AXSecureTextField"), &[]),
            Err(RefusalReason::SecureField)
        );

        let mut search_subrole = field("AXTextField");
        search_subrole.subrole = Some("AXSearchField".to_owned());
        assert_eq!(
            check_field_safety(&search_subrole, &[]),
            Err(RefusalReason::SearchField)
        );
        assert_eq!(
            check_field_safety(&field("AXSearchField"), &[]),
            Err(RefusalReason::SearchField)
        );
    }

    #[test]
    fn refuses_toolbar_text_field_and_combo_box_but_stops_at_web_area_and_window() {
        assert!(is_in_toolbar(&["AXGroup", "AXToolbar", "AXWindow"]));
        assert!(
            !is_in_toolbar(&["AXGroup", "AXWebArea", "AXToolbar", "AXWindow"]),
            "walk must stop at AXWebArea"
        );
        assert!(
            !is_in_toolbar(&["AXGroup", "AXWindow", "AXToolbar"]),
            "walk must stop at AXWindow"
        );
        assert!(
            !is_in_toolbar(&["AXGroup", "AXApplication", "AXToolbar"]),
            "walk must stop at AXApplication"
        );

        assert_eq!(
            check_field_safety(&field("AXTextField"), &["AXToolbar", "AXWindow"]),
            Err(RefusalReason::ToolbarField)
        );
        assert_eq!(
            check_field_safety(&field("AXComboBox"), &["AXGroup", "AXToolbar", "AXWindow"]),
            Err(RefusalReason::ToolbarField)
        );
        assert_eq!(
            check_field_safety(&field("AXTextField"), &["AXWebArea", "AXToolbar"]),
            Ok(()),
            "field inside web area should not be treated as a toolbar field"
        );
        assert_eq!(
            check_field_safety(&field("AXComboBox"), &["AXWebArea", "AXToolbar"]),
            Ok(()),
            "combo box inside web area should not be treated as a toolbar field"
        );
        assert_eq!(
            check_field_safety(&field("AXTextArea"), &["AXToolbar", "AXWindow"]),
            Ok(()),
            "toolbar refusal applies to AXTextField and AXComboBox"
        );
    }

    #[test]
    fn refuses_read_only_disabled_and_non_text_elements() {
        let mut not_settable = field("AXTextArea");
        not_settable.value_settable = Some(false);
        assert_eq!(
            check_field_safety(&not_settable, &[]),
            Err(RefusalReason::ReadOnly)
        );

        let mut not_editable = field("AXTextField");
        not_editable.editable = Some(false);
        assert_eq!(
            check_field_safety(&not_editable, &[]),
            Err(RefusalReason::ReadOnly)
        );

        let mut disabled = field("AXTextField");
        disabled.enabled = Some(false);
        assert_eq!(
            check_field_safety(&disabled, &[]),
            Err(RefusalReason::Disabled)
        );

        assert_eq!(
            check_field_safety(&field("AXStaticText"), &[]),
            Err(RefusalReason::NotTextInput)
        );
    }

    #[test]
    fn search_node_classifier_handles_secure_and_search_modes() {
        assert_eq!(
            classify_search_node(
                "AXTextField",
                Some("AXSecureTextField"),
                &["AXTextArea"],
                SecureFieldMode::StopAndReturn
            ),
            NodeMatch::Return,
            "focus discovery should stop and return secure fields for explicit refusal"
        );
        assert_eq!(
            classify_search_node(
                "AXTextField",
                Some("AXSecureTextField"),
                &["AXTextArea"],
                SecureFieldMode::Skip
            ),
            NodeMatch::SkipSubtree,
            "has_text_area probe must ignore password fields and continue to siblings"
        );
        assert_eq!(
            classify_search_node(
                "AXSecureTextField",
                None,
                &["AXTextArea"],
                SecureFieldMode::Skip
            ),
            NodeMatch::SkipSubtree
        );
        assert_eq!(
            classify_search_node(
                "AXTextField",
                Some("AXSearchField"),
                &["AXTextArea"],
                SecureFieldMode::StopAndReturn
            ),
            NodeMatch::SkipSubtree
        );
        assert_eq!(
            classify_search_node("AXTextArea", None, &["AXTextArea"], SecureFieldMode::Skip),
            NodeMatch::Return
        );
        assert_eq!(
            classify_search_node("AXGroup", None, &["AXTextArea"], SecureFieldMode::Skip),
            NodeMatch::Descend
        );
    }

    #[test]
    fn allows_fields_when_optional_read_only_attributes_are_absent() {
        let minimal = FieldInfo {
            role: "AXTextArea".to_owned(),
            subrole: None,
            value_settable: None,
            editable: None,
            enabled: None,
        };
        assert_eq!(check_field_safety(&minimal, &[]), Ok(()));
    }
}
