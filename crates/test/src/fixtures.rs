//! Shared visual-state fixture catalog for Slacker UI views.
//!
//! Reused by the interactive [`crate::StorybookView`] walkthrough and by Tier 1
//! headless `CoreTextEngine` UI-lint tests so every documented surface state is
//! exercised from a single source of truth.

use nsh_core::geometry::{Points, Size};
use slacker_ui::{
    EDITOR_DEFAULT_HEIGHT, EDITOR_DEFAULT_WIDTH, FallbackReason, FixPanelContent, FixPanelPayload,
    PANEL_WIDTH, SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, SETTINGS_MIN_HEIGHT,
    SETTINGS_MIN_WIDTH, SettingsSection, SuggestionContent, estimate_payload_height,
};

/// Top-level Slacker UI surface grouping fixtures in the catalog.
///
/// New surfaces (for example, underline or inline suggestion popups) plug in by
/// adding a variant here and appending their fixtures in [`all_fixtures`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FixtureSurface {
    /// Standalone editor window root (`slacker_ui::EditorView`).
    Editor,
    /// Non-activating floating fix panel (`slacker_ui::FixPanelView`).
    FixPanel,
    /// Settings window shell (`slacker_ui::SettingsView`).
    Settings,
}

impl FixtureSurface {
    /// All surfaces in sidebar display order.
    pub const ALL: [Self; 3] = [Self::Editor, Self::FixPanel, Self::Settings];

    /// Stable lowercase identifier for filtering and automation.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::FixPanel => "fix-panel",
            Self::Settings => "settings",
        }
    }

    /// Human-readable group heading shown in the Storybook sidebar.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::FixPanel => "Fix Panel",
            Self::Settings => "Settings",
        }
    }
}

/// View payload associated with a single [`Fixture`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixtureContent {
    /// Default ready state for [`slacker_ui::EditorView`].
    Editor,
    /// Suggestion or fallback state for [`slacker_ui::FixPanelView`].
    FixPanel(FixPanelPayload),
    /// Active section state for [`slacker_ui::SettingsView`].
    Settings {
        /// Section initially selected in the sidebar.
        section: SettingsSection,
    },
}

/// One reproducible visual state with its target macOS viewport dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixture {
    /// Unique, stable slug used for `test_id`s and lookups.
    pub id: &'static str,
    /// Surface group displayed in the sidebar.
    pub group: FixtureSurface,
    /// Short label shown in the fixture picker and toolbar.
    pub label: &'static str,
    /// Brief description of what this fixture demonstrates.
    pub subtitle: &'static str,
    /// Target viewport width in `AppKit` points.
    pub viewport_width: u16,
    /// Target viewport height in `AppKit` points.
    pub viewport_height: u16,
    /// Whether the body is expected to scroll vertically at the target viewport.
    pub scrolls: bool,
    /// Concrete surface state rendered inside the preview frame.
    pub content: FixtureContent,
}

/// Converts a finite non-negative point measurement to whole `u16` points.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=u16::MAX and rounded before narrowing conversion"
)]
fn points_to_u16(value: f64) -> u16 {
    value.round().clamp(0.0, f64::from(u16::MAX)) as u16
}

/// Returns the target viewport [`Size`] in points for `fixture`.
pub fn fixture_viewport(fixture: &Fixture) -> Size<Points> {
    Size::new(
        Points(f32::from(fixture.viewport_width)),
        Points(f32::from(fixture.viewport_height)),
    )
}

/// Finds a fixture by its stable [`Fixture::id`].
pub fn find_fixture<'a>(fixtures: &'a [Fixture], id: &str) -> Option<&'a Fixture> {
    fixtures.iter().find(|fixture| fixture.id == id)
}

/// Returns all fixtures belonging to `surface`, preserving catalog order.
pub fn fixtures_for_surface(surface: FixtureSurface) -> Vec<Fixture> {
    all_fixtures()
        .into_iter()
        .filter(|fixture| fixture.group == surface)
        .collect()
}

/// Long multi-paragraph draft that forces internal vertical scrolling in [`slacker_ui::FixPanelView`].
pub fn long_scrolling_text() -> String {
    (1..=16)
        .map(|idx| {
            format!(
                "Paragraph {idx}: Revised wording preserves the original intent while tightening phrasing and fixing punctuation."
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Medium wrapping draft that grows [`slacker_ui::FixPanelView`] strictly between min and max height.
pub const MEDIUM_WRAPPING_TEXT: &str = "This is a medium-length draft spanning multiple lines so CoreText wrapping and estimate_panel_height must both grow beyond the minimum panel height without causing internal scrollbars.";

fn fix_panel_fixture(
    id: &'static str,
    label: &'static str,
    subtitle: &'static str,
    payload: FixPanelPayload,
) -> Fixture {
    let height = estimate_payload_height(&payload);
    Fixture {
        id,
        group: FixtureSurface::FixPanel,
        label,
        subtitle,
        viewport_width: points_to_u16(PANEL_WIDTH),
        viewport_height: points_to_u16(height),
        scrolls: false,
        content: FixtureContent::FixPanel(payload),
    }
}

/// Standard suggestion fixtures covering replacement, insertion, and deletion states.
pub fn suggestion_contents() -> Vec<SuggestionContent> {
    vec![
        SuggestionContent {
            paragraph_index: 1,
            span_index: 2,
            start_utf16: 10,
            end_utf16: 13,
            original: String::from("teh"),
            replacement: String::from("the"),
            explanation: String::from("Replace \"teh\" with \"the\"."),
            detail: Some(String::from("Spelling error in paragraph 2.")),
        },
        SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 5,
            end_utf16: 5,
            original: String::new(),
            replacement: String::from("very"),
            explanation: SuggestionContent::default_explanation("", "very"),
            detail: None,
        },
        SuggestionContent {
            paragraph_index: 0,
            span_index: 1,
            start_utf16: 4,
            end_utf16: 9,
            original: String::from("extra"),
            replacement: String::new(),
            explanation: SuggestionContent::default_explanation("extra", ""),
            detail: None,
        },
    ]
}

/// Standard fallback fixtures covering every [`FallbackReason`] variant.
pub fn fallback_contents() -> Vec<FixPanelContent> {
    vec![
        FixPanelContent {
            reason: FallbackReason::RichDraftMentionGuard,
            suggested_text: String::from("Hi @alice, let's ship this today."),
            detail: Some(String::from("Overlaps mention node at 3..9.")),
        },
        FixPanelContent {
            reason: FallbackReason::RichDraftEmbeddedObject,
            suggested_text: String::from("Looks great!"),
            detail: None,
        },
        FixPanelContent {
            reason: FallbackReason::RichDraftStructureGuard,
            suggested_text: String::from("Formatted draft text ready to copy."),
            detail: Some(String::from("Inline link span crosses edit boundary.")),
        },
        FixPanelContent {
            reason: FallbackReason::RichDraftMarkerOrFocusFailed,
            suggested_text: String::from("Recovered fix text."),
            detail: None,
        },
        FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(42),
            },
            suggested_text: String::from("A substantially rewritten message."),
            detail: None,
        },
        FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: None,
            },
            suggested_text: String::from("A rewritten message without distance percentage."),
            detail: Some(String::from(
                "Word edit distance exceeded the 30% guardrail.",
            )),
        },
        FixPanelContent {
            reason: FallbackReason::StaleText,
            suggested_text: String::from("Original suggested fix."),
            detail: None,
        },
    ]
}

fn suggestion_fixtures() -> Vec<Fixture> {
    let meta = [
        (
            "fix-panel-suggestion-replace",
            "Suggestion: Replace",
            "Apply / Dismiss card with detail line",
        ),
        (
            "fix-panel-suggestion-insert",
            "Suggestion: Insert",
            "Insertion card with empty original snippet",
        ),
        (
            "fix-panel-suggestion-delete",
            "Suggestion: Delete",
            "Deletion card with empty replacement snippet",
        ),
    ];
    suggestion_contents()
        .into_iter()
        .zip(meta)
        .map(|(content, (id, label, subtitle))| {
            fix_panel_fixture(id, label, subtitle, FixPanelPayload::Suggestion(content))
        })
        .collect()
}

fn fallback_fixtures() -> Vec<Fixture> {
    let fallback_meta = [
        (
            "fix-panel-mention-guard",
            "Mention guard",
            "Blocked rich-draft edit with detail",
        ),
        (
            "fix-panel-embedded-object",
            "Embedded object",
            "Blocked inline object without detail",
        ),
        (
            "fix-panel-structure-guard",
            "Structure guard",
            "Blocked formatting span with detail",
        ),
        (
            "fix-panel-marker-or-focus",
            "Marker / focus failed",
            "Could not apply in place, no detail",
        ),
        (
            "fix-panel-large-rewrite-pct",
            "Large rewrite (42%)",
            "Edit distance percentage shown, no detail",
        ),
        (
            "fix-panel-large-rewrite-no-pct",
            "Large rewrite (no %)",
            "Generic >30% message with detail",
        ),
        (
            "fix-panel-stale-text",
            "Stale draft",
            "Outdated badge, short text, no detail",
        ),
    ];
    let mut fixtures: Vec<Fixture> = fallback_contents()
        .into_iter()
        .zip(fallback_meta)
        .map(|(content, (id, label, subtitle))| {
            fix_panel_fixture(id, label, subtitle, FixPanelPayload::Fallback(content))
        })
        .collect();

    fixtures.push(fix_panel_fixture(
        "fix-panel-medium-text",
        "Medium wrapping",
        "Grows between min and max height without scrolling",
        FixPanelPayload::Fallback(FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(38),
            },
            suggested_text: String::from(MEDIUM_WRAPPING_TEXT),
            detail: Some(String::from("Wraps across multiple lines cleanly.")),
        }),
    ));
    let mut long_fixture = fix_panel_fixture(
        "fix-panel-long-scrolling",
        "Long scrolling",
        "Clamped to MAX_PANEL_HEIGHT with internal scroll",
        FixPanelPayload::Fallback(FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(61),
            },
            suggested_text: long_scrolling_text(),
            detail: Some(String::from("Scroll to review the full rewritten draft.")),
        }),
    );
    long_fixture.scrolls = true;
    fixtures.push(long_fixture);
    fixtures
}

fn settings_fixtures() -> Vec<Fixture> {
    let entries = [
        (
            "settings-default-general",
            "General (680×460)",
            "Default Settings window size",
            SETTINGS_DEFAULT_WIDTH,
            SETTINGS_DEFAULT_HEIGHT,
            SettingsSection::General,
        ),
        (
            "settings-default-model-backend",
            "Model / Backend (680×460)",
            "Default Settings window size",
            SETTINGS_DEFAULT_WIDTH,
            SETTINGS_DEFAULT_HEIGHT,
            SettingsSection::ModelBackend,
        ),
        (
            "settings-default-apps-permissions",
            "Apps & Permissions (680×460)",
            "Default Settings window size",
            SETTINGS_DEFAULT_WIDTH,
            SETTINGS_DEFAULT_HEIGHT,
            SettingsSection::AppsAndPermissions,
        ),
        (
            "settings-compact-general",
            "General (560×380)",
            "Compact minimum Settings size",
            SETTINGS_MIN_WIDTH,
            SETTINGS_MIN_HEIGHT,
            SettingsSection::General,
        ),
        (
            "settings-compact-model-backend",
            "Model / Backend (560×380)",
            "Compact minimum Settings size",
            SETTINGS_MIN_WIDTH,
            SETTINGS_MIN_HEIGHT,
            SettingsSection::ModelBackend,
        ),
        (
            "settings-compact-apps-permissions",
            "Apps & Permissions (560×380)",
            "Compact minimum Settings size",
            SETTINGS_MIN_WIDTH,
            SETTINGS_MIN_HEIGHT,
            SettingsSection::AppsAndPermissions,
        ),
    ];
    entries
        .into_iter()
        .map(
            |(id, label, subtitle, viewport_width, viewport_height, section)| Fixture {
                id,
                group: FixtureSurface::Settings,
                label,
                subtitle,
                viewport_width,
                viewport_height,
                scrolls: false,
                content: FixtureContent::Settings { section },
            },
        )
        .collect()
}

/// Builds the complete, deterministically ordered Slacker visual fixture catalog.
pub fn all_fixtures() -> Vec<Fixture> {
    let mut fixtures = Vec::with_capacity(19);
    // Editor surface (current root; future slacker-4eo states append here).
    fixtures.push(Fixture {
        id: "editor-default",
        group: FixtureSurface::Editor,
        label: "Ready",
        subtitle: "Default standalone editor window state",
        viewport_width: EDITOR_DEFAULT_WIDTH,
        viewport_height: EDITOR_DEFAULT_HEIGHT,
        scrolls: false,
        content: FixtureContent::Editor,
    });
    fixtures.extend(suggestion_fixtures());
    fixtures.extend(fallback_fixtures());
    fixtures.extend(settings_fixtures());
    fixtures
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use slacker_ui::{MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT, PANEL_WIDTH, SettingsSection};

    use super::{
        FixtureContent, FixtureSurface, all_fixtures, fallback_contents, find_fixture,
        fixture_viewport, fixtures_for_surface, points_to_u16, suggestion_contents,
    };

    #[test]
    fn fixture_ids_are_unique_and_surfaces_are_populated() {
        let fixtures = all_fixtures();
        assert_eq!(fixtures.len(), 19, "expected 19 fixtures in catalog");

        let mut seen = HashSet::new();
        for fixture in &fixtures {
            assert!(
                seen.insert(fixture.id),
                "duplicate fixture id {:?}",
                fixture.id
            );
            assert!(
                fixture.viewport_width > 0 && fixture.viewport_height > 0,
                "fixture {:?} must have positive viewport dimensions",
                fixture.id
            );
            let vp = fixture_viewport(fixture);
            assert!(
                (vp.width.0 - f32::from(fixture.viewport_width)).abs() < f32::EPSILON
                    && (vp.height.0 - f32::from(fixture.viewport_height)).abs() < f32::EPSILON,
                "fixture_viewport should match integer fixture dimensions"
            );
        }

        for surface in FixtureSurface::ALL {
            assert!(
                !fixtures_for_surface(surface).is_empty(),
                "expected at least one fixture for surface {surface:?}"
            );
        }
    }

    #[test]
    fn fix_panel_fixtures_cover_suggestions_fallbacks_heights_and_detail() {
        let fixtures = all_fixtures();
        assert!(
            find_fixture(&fixtures, "fix-panel-suggestion-replace").is_some()
                && find_fixture(&fixtures, "fix-panel-suggestion-insert").is_some()
                && find_fixture(&fixtures, "fix-panel-suggestion-delete").is_some(),
            "expected replacement, insertion, and deletion suggestion fixtures"
        );
        assert_eq!(suggestion_contents().len(), 3);
        assert_eq!(fallback_contents().len(), 7);

        let panel_w = points_to_u16(PANEL_WIDTH);
        let min_h = points_to_u16(MIN_PANEL_HEIGHT);
        let max_h = points_to_u16(MAX_PANEL_HEIGHT);

        let medium = find_fixture(&fixtures, "fix-panel-medium-text").expect("medium fixture");
        assert_eq!(medium.viewport_width, panel_w);
        assert!(
            medium.viewport_height > min_h && medium.viewport_height < max_h,
            "expected medium fixture strictly between {min_h} and {max_h}, got {}",
            medium.viewport_height
        );
        assert!(!medium.scrolls);

        let long = find_fixture(&fixtures, "fix-panel-long-scrolling").expect("long fixture");
        assert_eq!(long.viewport_width, panel_w);
        assert_eq!(long.viewport_height, max_h);
        assert!(long.scrolls);

        let mut saw_with_detail = false;
        let mut saw_without_detail = false;
        for fixture in fixtures_for_surface(FixtureSurface::FixPanel) {
            if let FixtureContent::FixPanel(payload) = fixture.content {
                if payload.detail().is_some() {
                    saw_with_detail = true;
                } else {
                    saw_without_detail = true;
                }
            }
        }
        assert!(
            saw_with_detail && saw_without_detail,
            "expected both with-detail and without-detail FixPanel fixtures"
        );
    }

    #[test]
    fn settings_fixtures_cover_all_sections_at_default_and_compact_sizes() {
        let settings = fixtures_for_surface(FixtureSurface::Settings);
        assert_eq!(settings.len(), SettingsSection::ALL.len() * 2);

        for (width, height) in [(680_u16, 460_u16), (560_u16, 380_u16)] {
            for section in SettingsSection::ALL {
                let exists = settings.iter().any(|fixture| {
                    fixture.viewport_width == width
                        && fixture.viewport_height == height
                        && matches!(
                            fixture.content,
                            FixtureContent::Settings { section: active } if active == section
                        )
                });
                assert!(
                    exists,
                    "missing Settings fixture for {section:?} at {width}x{height}"
                );
            }
        }
    }
}
