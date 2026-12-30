//! Focused text-field discovery and safety filtering.

use objc2_application_services::AXUIElement;
use objc2_core_foundation::{CFRetained, Type as _};

use crate::ax::element::{
    bool_attr, children, copy_attr, element_attr, element_frame, is_settable, parent, text_attr,
};
use crate::ax::error::{AxError, RefusalReason};

/// Roles accepted as writable text inputs during descendant discovery.
pub(crate) const TEXT_ROLES: [&str; 2] = ["AXTextArea", "AXTextField"];

/// Explicit non-prose control roles rejected even when they expose editable values.
const NON_PROSE_ROLES: &[&str] = &[
    "AXComboBox",
    "AXPopUpButton",
    "AXMenuButton",
    "AXIncrementor",
    "AXDateField",
    "AXTimeField",
    "AXSlider",
    "AXColorWell",
    "AXSegmentedControl",
    "AXList",
    "AXOutline",
    "AXTable",
];

/// Explicit non-prose subroles rejected on text-bearing elements.
const NON_PROSE_SUBROLES: &[&str] = &[
    "AXComboBox",
    "AXNumberField",
    "AXDateField",
    "AXTimeField",
    "AXIncrementor",
    "AXPopUpButton",
    "AXMenuButton",
    "AXColorWell",
];

/// Enclosing control roles whose descendant `AXTextField`s are part of non-prose widgets.
const NON_PROSE_ANCESTOR_ROLES: &[&str] = &[
    "AXComboBox",
    "AXIncrementor",
    "AXDateField",
    "AXTimeField",
    "AXPopUpButton",
    "AXMenuButton",
    "AXStepper",
];

/// Roles skipped during descendant text-input search so non-prose widget internals are ignored.
const NON_PROSE_SKIP_ROLES: &[&str] = &[
    "AXComboBox",
    "AXIncrementor",
    "AXDateField",
    "AXTimeField",
    "AXPopUpButton",
    "AXMenuButton",
];

/// Structured non-prose `AXRoleDescription` markers (matched case-insensitively on `AXTextField`).
const NON_PROSE_ROLE_DESCRIPTIONS: &[&str] = &[
    "combo box",
    "combobox",
    "dropdown",
    "drop-down",
    "pop-up",
    "pop up",
    "selector",
    "listbox",
    "menu",
    "number",
    "numeric",
    "stepper",
    "spin button",
    "spinbutton",
    "incrementor",
    "slider",
    "date",
    "time",
    "calendar",
    "month",
    "week",
    "email",
    "e-mail",
    "url",
    "uri",
    "web address",
    "telephone",
    "phone",
    "color",
];

/// Minimum width in points required for a single-line `AXTextField` to qualify as prose.
const MIN_PROSE_TEXT_FIELD_WIDTH: f64 = 180.0;
/// Minimum height in points required for a single-line `AXTextField` to qualify as prose.
const MIN_PROSE_TEXT_FIELD_HEIGHT: f64 = 16.0;

/// Maximum depth when walking down from `AXFocusedUIElement`.
pub(crate) const WALK_DEPTH: usize = 12;

/// Maximum depth when probing an Electron app for its composer `AXTextArea`.
pub(crate) const PROBE_DEPTH: usize = 25;

/// Maximum nodes visited during a single discovery walk.
pub(crate) const NODE_BUDGET: usize = 4000;

/// Maximum ancestor hops walked when checking for an enclosing `AXToolbar`.
const MAX_ANCESTOR_DEPTH: usize = 32;

/// Whether a control exposes an attached popup, menu, or dropdown indicator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PopupPresence {
    #[default]
    None,
    HasPopup,
}

/// Attributes inspected by [`check_field_safety`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FieldInfo {
    pub(crate) role: String,
    pub(crate) subrole: Option<String>,
    pub(crate) role_description: Option<String>,
    pub(crate) value_settable: Option<bool>,
    pub(crate) editable: Option<bool>,
    pub(crate) enabled: Option<bool>,
    pub(crate) size: Option<(f64, f64)>,
    pub(crate) popup: PopupPresence,
}

/// Returns `true` if `ancestors` (nearest parent first) contains an `AXToolbar`
/// before any `AXWebArea` or `AXWindow` boundary.
pub(crate) fn is_in_toolbar(ancestors: &[&str]) -> bool {
    has_ancestor_before_boundary(ancestors, &["AXToolbar"])
}

fn is_in_non_prose_control(ancestors: &[&str]) -> bool {
    has_ancestor_before_boundary(ancestors, NON_PROSE_ANCESTOR_ROLES)
}

fn has_ancestor_before_boundary(ancestors: &[&str], targets: &[&str]) -> bool {
    for &role in ancestors {
        if targets.contains(&role) {
            return true;
        }
        if matches!(role, "AXWebArea" | "AXWindow" | "AXApplication") {
            return false;
        }
    }
    false
}

fn role_desc_contains(role_description: Option<&str>, markers: &[&str]) -> bool {
    let Some(desc) = role_description else {
        return false;
    };
    let lower = desc.to_ascii_lowercase();
    markers.iter().any(|marker| lower.contains(marker))
}

/// Validates whether a focused element is safe and prose-capable for Slacker to read and edit.
///
/// # Errors
///
/// Returns [`RefusalReason`] for non-text inputs, secure fields, search fields,
/// toolbar `AXTextField` fields, small/non-prose controls, disabled controls, or
/// read-only views.
pub(crate) fn check_field_safety(
    info: &FieldInfo,
    ancestors: &[&str],
) -> Result<(), RefusalReason> {
    if info.role == "AXSecureTextField"
        || info.subrole.as_deref() == Some("AXSecureTextField")
        || role_desc_contains(info.role_description.as_deref(), &["secure", "password"])
    {
        return Err(RefusalReason::SecureField);
    }
    if info.role == "AXSearchField"
        || info.subrole.as_deref() == Some("AXSearchField")
        || role_desc_contains(info.role_description.as_deref(), &["search"])
    {
        return Err(RefusalReason::SearchField);
    }
    if NON_PROSE_ROLES.contains(&info.role.as_str())
        || info
            .subrole
            .as_deref()
            .is_some_and(|sub| NON_PROSE_SUBROLES.contains(&sub))
    {
        return Err(RefusalReason::NonProseField);
    }
    if !matches!(info.role.as_str(), "AXTextArea" | "AXTextField") {
        return Err(RefusalReason::NotTextInput);
    }
    if info.role == "AXTextField" {
        if is_in_toolbar(ancestors) {
            return Err(RefusalReason::ToolbarField);
        }
        if is_in_non_prose_control(ancestors) {
            return Err(RefusalReason::NonProseField);
        }
        if info.popup == PopupPresence::HasPopup {
            return Err(RefusalReason::NonProseField);
        }
        if role_desc_contains(
            info.role_description.as_deref(),
            NON_PROSE_ROLE_DESCRIPTIONS,
        ) {
            return Err(RefusalReason::NonProseField);
        }
        if let Some((width, height)) = info.size
            && (width < MIN_PROSE_TEXT_FIELD_WIDTH || height < MIN_PROSE_TEXT_FIELD_HEIGHT)
        {
            return Err(RefusalReason::NonProseField);
        }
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
        role_description: text_attr(element, "AXRoleDescription"),
        value_settable: is_settable(element, "AXValue").ok(),
        editable: bool_attr(element, "AXEditable").ok(),
        enabled: bool_attr(element, "AXEnabled").ok(),
        size: element_frame(element).map(|rect| (rect.width, rect.height)),
        popup: read_popup_presence(element),
    }
}

fn read_popup_presence(element: &AXUIElement) -> PopupPresence {
    if let Ok(has_popup) = bool_attr(element, "AXHasPopup") {
        if has_popup {
            return PopupPresence::HasPopup;
        }
    } else if let Some(popup_str) = text_attr(element, "AXHasPopup") {
        let trimmed = popup_str.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("false") {
            return PopupPresence::HasPopup;
        }
    }
    if bool_attr(element, "AXExpanded").is_ok() || copy_attr(element, "AXPopupValue").is_ok() {
        return PopupPresence::HasPopup;
    }
    PopupPresence::None
}

/// Returns `true` if `element` has an enclosing `AXWebArea` ancestor.
pub(crate) fn has_web_area_ancestor(element: &AXUIElement) -> bool {
    collect_ancestor_roles(element)
        .iter()
        .any(|role| role == "AXWebArea")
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
        "AXTextArea" | "AXTextField" | "AXSecureTextField" | "AXSearchField"
    ) || NON_PROSE_ROLES.contains(&info.role.as_str())
        || matches!(
            info.subrole.as_deref(),
            Some("AXSecureTextField" | "AXSearchField")
        )
        || info
            .subrole
            .as_deref()
            .is_some_and(|sub| NON_PROSE_SUBROLES.contains(&sub))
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
    if NON_PROSE_SKIP_ROLES.contains(&role) {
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
            role_description: None,
            value_settable: Some(true),
            editable: Some(true),
            enabled: Some(true),
            size: None,
            popup: PopupPresence::None,
        }
    }

    #[test]
    fn allows_writable_text_area_and_wide_text_field() {
        assert_eq!(
            check_field_safety(&field("AXTextArea"), &["AXWebArea"]),
            Ok(())
        );
        let mut wide = field("AXTextField");
        wide.size = Some((412.0, 32.0));
        assert_eq!(check_field_safety(&wide, &["AXWindow"]), Ok(()));
        assert_eq!(
            check_field_safety(&field("AXTextField"), &["AXWindow"]),
            Ok(()),
            "absent optional size remains allowed"
        );
    }

    #[test]
    fn refuses_secure_and_search_fields_by_role_subrole_or_description() {
        let mut secure_subrole = field("AXTextField");
        secure_subrole.subrole = Some("AXSecureTextField".to_owned());
        assert_eq!(
            check_field_safety(&secure_subrole, &[]),
            Err(RefusalReason::SecureField)
        );
        let mut secure_desc = field("AXTextField");
        secure_desc.role_description = Some("password text field".to_owned());
        assert_eq!(
            check_field_safety(&secure_desc, &[]),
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
        let mut search_desc = field("AXTextField");
        search_desc.role_description = Some("search text field".to_owned());
        assert_eq!(
            check_field_safety(&search_desc, &[]),
            Err(RefusalReason::SearchField)
        );
        assert_eq!(
            check_field_safety(&field("AXSearchField"), &[]),
            Err(RefusalReason::SearchField)
        );
    }

    #[test]
    fn refuses_small_and_non_prose_controls_without_blocking_text_areas() {
        for role in [
            "AXComboBox",
            "AXPopUpButton",
            "AXMenuButton",
            "AXIncrementor",
            "AXDateField",
            "AXTimeField",
            "AXSlider",
            "AXColorWell",
        ] {
            assert_eq!(
                check_field_safety(&field(role), &["AXGroup", "AXWindow"]),
                Err(RefusalReason::NonProseField),
                "role {role} must be refused"
            );
        }

        for subrole in [
            "AXNumberField",
            "AXDateField",
            "AXTimeField",
            "AXComboBox",
            "AXIncrementor",
        ] {
            let mut info = field("AXTextField");
            info.subrole = Some(subrole.to_owned());
            assert_eq!(
                check_field_safety(&info, &[]),
                Err(RefusalReason::NonProseField),
                "subrole {subrole} must be refused"
            );
        }

        for desc in [
            "number field",
            "date field",
            "time picker",
            "email address",
            "URL",
            "combobox",
            "dropdown selector",
            "stepper",
            "spin button",
            "telephone",
        ] {
            let mut info = field("AXTextField");
            info.role_description = Some(desc.to_owned());
            assert_eq!(
                check_field_safety(&info, &[]),
                Err(RefusalReason::NonProseField),
                "role_description {desc:?} must be refused on AXTextField"
            );
        }

        let mut narrow = field("AXTextField");
        narrow.size = Some((120.0, 28.0));
        assert_eq!(
            check_field_safety(&narrow, &[]),
            Err(RefusalReason::NonProseField),
            "narrow AXTextField must be refused"
        );
        let mut short = field("AXTextField");
        short.size = Some((320.0, 14.0));
        assert_eq!(
            check_field_safety(&short, &[]),
            Err(RefusalReason::NonProseField),
            "short AXTextField must be refused"
        );

        let mut with_popup = field("AXTextField");
        with_popup.popup = PopupPresence::HasPopup;
        assert_eq!(
            check_field_safety(&with_popup, &[]),
            Err(RefusalReason::NonProseField),
            "AXTextField with popup must be refused"
        );

        assert_eq!(
            check_field_safety(&field("AXTextField"), &["AXIncrementor", "AXWindow"]),
            Err(RefusalReason::NonProseField),
            "AXTextField nested inside AXIncrementor must be refused"
        );
        assert_eq!(
            check_field_safety(&field("AXTextField"), &["AXWebArea", "AXComboBox"]),
            Ok(()),
            "ancestor check must stop at AXWebArea"
        );

        // AXTextArea must NOT be rejected by popup presence or narrow width (mention popups!).
        let mut mention_area = field("AXTextArea");
        mention_area.popup = PopupPresence::HasPopup;
        mention_area.size = Some((120.0, 24.0));
        assert_eq!(check_field_safety(&mention_area, &[]), Ok(()));
    }

    #[test]
    fn refuses_toolbar_text_field_but_stops_at_web_area_and_window() {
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
            Err(RefusalReason::NonProseField)
        );
        assert_eq!(
            check_field_safety(&field("AXTextField"), &["AXWebArea", "AXToolbar"]),
            Ok(()),
            "field inside web area should not be treated as a toolbar field"
        );
        assert_eq!(
            check_field_safety(&field("AXComboBox"), &["AXWebArea", "AXToolbar"]),
            Err(RefusalReason::NonProseField),
            "combo box stays refused even inside web area"
        );
        assert_eq!(
            check_field_safety(&field("AXTextArea"), &["AXToolbar", "AXWindow"]),
            Ok(()),
            "toolbar refusal applies to AXTextField"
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
            role_description: None,
            value_settable: None,
            editable: None,
            enabled: None,
            size: None,
            popup: PopupPresence::None,
        };
        assert_eq!(check_field_safety(&minimal, &[]), Ok(()));
    }

    #[test]
    fn search_node_classifier_skips_non_prose_widget_subtrees() {
        assert_eq!(
            classify_search_node(
                "AXComboBox",
                None,
                &["AXTextField"],
                SecureFieldMode::StopAndReturn
            ),
            NodeMatch::SkipSubtree
        );
        assert_eq!(
            classify_search_node(
                "AXIncrementor",
                None,
                &["AXTextField"],
                SecureFieldMode::StopAndReturn
            ),
            NodeMatch::SkipSubtree
        );
    }
}
