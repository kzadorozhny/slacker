//! Shared visual-state fixture catalog for Slacker UI views.
//!
//! Reused by the interactive [`crate::StorybookView`] walkthrough and by Tier 1
//! headless `CoreTextEngine` UI-lint tests so every documented surface state is
//! exercised from a single source of truth.

use std::collections::BTreeSet;

use nsh_core::geometry::{Points, Size};
use slacker_ui::{
    AccessibilitySettingsState, ActiveBrowserPage, AiBackendChoice, AppInfo, AppState,
    AppleIntelligenceStatusState, ClaudeStatusState, DEFAULT_HOTKEY_SHORTCUT,
    DictionaryChoicesContent, FallbackReason, FixPanelContent, FixPanelPayload,
    HighlightsAvailability, HotkeyStatusState, LaunchAtLoginState, LoadingContent, OfflineAppEntry,
    PanelPlacement, RunningAppEntry, SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH,
    SETTINGS_MIN_HEIGHT, SETTINGS_MIN_WIDTH, SettingsSection, SettingsSyncState, SnapshotInput,
    SuggestionBadge, SuggestionContent, SuggestionVariantsContent, TriggerModeChoice, TrustStatus,
    UpdateCheckKind, UpdateStatusState, build_snapshot, estimate_payload_size,
};

use crate::storybook::menu_bar::{MenuBarPreviewPayload, default_status_icon_previews};
use crate::storybook::overlay::{
    OVERLAY_PREVIEW_HEIGHT, OVERLAY_PREVIEW_WIDTH, OverlayPreviewFixture, overlay_fixture_specs,
};

/// Top-level Slacker UI surface grouping fixtures in the catalog.
///
/// New surfaces plug in by adding a variant here and appending their fixtures in
/// [`all_fixtures`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FixtureSurface {
    /// Click-through active-editor underline overlay and anchored suggestion popup preview.
    ActiveEditorOverlay,
    /// Non-activating floating fix panel (`slacker_ui::FixPanelView`).
    FixPanel,
    /// macOS menu bar status item, dropdown menu, and Apps submenu.
    MenuBar,
    /// Settings window shell (`slacker_ui::SettingsView`).
    Settings,
    // Standalone editor window root (`slacker_ui::EditorView`).
    // Editor,
}

impl FixtureSurface {
    /// All surfaces in sidebar display order.
    pub const ALL: [Self; 4] = [
        // Self::Editor,
        Self::ActiveEditorOverlay,
        Self::FixPanel,
        Self::MenuBar,
        Self::Settings,
    ];

    /// Stable lowercase identifier for filtering and automation.
    pub const fn id(self) -> &'static str {
        match self {
            // Self::Editor => "editor",
            Self::ActiveEditorOverlay => "active-editor-overlay",
            Self::FixPanel => "fix-panel",
            Self::MenuBar => "menu-bar",
            Self::Settings => "settings",
        }
    }

    /// Human-readable group heading shown in the Storybook sidebar.
    pub const fn title(self) -> &'static str {
        match self {
            // Self::Editor => "Editor",
            Self::ActiveEditorOverlay => "Active Editor Overlay",
            Self::FixPanel => "Fix Panel",
            Self::MenuBar => "Menu Bar",
            Self::Settings => "Settings",
        }
    }
}

/// View payload associated with a single [`Fixture`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixtureContent {
    // Default ready state for [`slacker_ui::EditorView`].
    // Editor,
    /// Simulated target text field, underline overlay, and anchored suggestion popup state.
    ActiveEditorOverlay(OverlayPreviewFixture),
    /// Suggestion or fallback state for [`slacker_ui::FixPanelView`].
    FixPanel {
        /// Payload rendered inside the two-band card.
        payload: FixPanelPayload,
        /// Band orientation relative to the anchored underlined word.
        placement: PanelPlacement,
    },
    /// Status-item strip or open dropdown menu state driven by `slacker_ui::MenuSnapshot`.
    MenuBar(MenuBarPreviewPayload),
    /// Active section and synced state for [`slacker_ui::SettingsView`].
    Settings {
        /// Section initially selected in the sidebar.
        section: SettingsSection,
        /// Populated state snapshot rendered inside the pane.
        state: Box<SettingsSyncState>,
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

/// Long multi-paragraph draft that truncates to 4 lines in [`slacker_ui::FixPanelView`].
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
    fix_panel_fixture_with_placement(id, label, subtitle, payload, PanelPlacement::Above)
}

fn fix_panel_fixture_with_placement(
    id: &'static str,
    label: &'static str,
    subtitle: &'static str,
    payload: FixPanelPayload,
    placement: PanelPlacement,
) -> Fixture {
    let (width, height) = estimate_payload_size(&payload);
    Fixture {
        id,
        group: FixtureSurface::FixPanel,
        label,
        subtitle,
        viewport_width: points_to_u16(width),
        viewport_height: points_to_u16(height),
        scrolls: false,
        content: FixtureContent::FixPanel { payload, placement },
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

fn dictionary_fixtures() -> Vec<Fixture> {
    let basic = DictionaryChoicesContent {
        paragraph_index: 0,
        span_index: 0,
        start_utf16: 0,
        end_utf16: 3,
        original: String::from("teh"),
        choices: vec![
            String::from("the"),
            String::from("ten"),
            String::from("tea"),
        ],
        explanation: DictionaryChoicesContent::default_explanation("teh"),
        detail: Some(String::from("Unknown word in paragraph 1.")),
    };
    let capped = DictionaryChoicesContent {
        paragraph_index: 0,
        span_index: 1,
        start_utf16: 8,
        end_utf16: 12,
        original: String::from("ther"),
        choices: vec![
            String::from("their"),
            String::from("there"),
            String::from("therefore"),
            String::from("other"),
            String::from("either"),
            String::from("rather"),
            String::from("tether"),
            String::from("three"),
        ],
        explanation: DictionaryChoicesContent::default_explanation("ther"),
        detail: Some(String::from("Showing top 5 of 8 suggestions.")),
    };
    vec![
        fix_panel_fixture(
            "fix-panel-dictionary-choices",
            "Dictionary: Multiple choices (above)",
            "Metadata row on top, vertical choice list closest to word below",
            FixPanelPayload::DictionaryChoices(basic.clone()),
        ),
        fix_panel_fixture_with_placement(
            "fix-panel-dictionary-below",
            "Dictionary: Multiple choices (below)",
            "Vertical choice list on top with active inline diff and ignore",
            FixPanelPayload::DictionaryChoices(basic),
            PanelPlacement::Below,
        ),
        fix_panel_fixture(
            "fix-panel-dictionary-choices-capped",
            "Dictionary: Choice cap",
            "8 candidate words capped at 5 vertical rows",
            FixPanelPayload::DictionaryChoices(capped),
        ),
    ]
}

fn suggestion_fixtures() -> Vec<Fixture> {
    let contents = suggestion_contents();
    let single = contents[0].clone();
    let insert = contents[1].clone();
    let delete = contents[2].clone();
    vec![
        fix_panel_fixture(
            "fix-panel-suggestion-replace",
            "Suggestion: Single word (above)",
            "Metadata row on top, inline word diff closest to word below",
            FixPanelPayload::Suggestion(single.clone()),
        ),
        fix_panel_fixture_with_placement(
            "fix-panel-suggestion-below",
            "Suggestion: Single word (below)",
            "Full-row clickable inline word diff on top",
            FixPanelPayload::Suggestion(single),
            PanelPlacement::Below,
        ),
        fix_panel_fixture(
            "fix-panel-suggestion-insert",
            "Suggestion: Insert",
            "Insertion card with green added span",
            FixPanelPayload::Suggestion(insert),
        ),
        fix_panel_fixture(
            "fix-panel-suggestion-delete",
            "Suggestion: Delete",
            "Deletion card with red removed span",
            FixPanelPayload::Suggestion(delete),
        ),
    ]
}

fn rewrite_fixtures() -> Vec<Fixture> {
    let ai_rewrite = SuggestionVariantsContent {
        badge: SuggestionBadge::AiRewrite,
        initial_index: 0,
        variants: vec![SuggestionContent {
            paragraph_index: 0,
            span_index: 0,
            start_utf16: 0,
            end_utf16: 196,
            original: String::from(
                "I wanted to quickly follow up on the report that we talked about in the meeting yesterday and make sure we are all aligned on the next steps moving forward before we send it out to the entire team.",
            ),
            replacement: String::from(
                "Following up on yesterday's report to confirm we are aligned on next steps before sharing it with the team.",
            ),
            explanation: String::from("Tighten sentence for clarity and conciseness."),
            detail: Some(String::from("AI rewrite of selected sentence.")),
        }],
    };
    let variants = SuggestionVariantsContent {
        badge: SuggestionBadge::AiRewrite,
        initial_index: 0,
        variants: vec![
            SuggestionContent {
                paragraph_index: 0,
                span_index: 0,
                start_utf16: 0,
                end_utf16: 72,
                original: String::from(
                    "We should probably schedule a quick meeting to discuss the new proposal.",
                ),
                replacement: String::from(
                    "Let's schedule a brief meeting to review the new proposal.",
                ),
                explanation: String::from("Option 1: Concise and collaborative tone."),
                detail: Some(String::from("Variant 1 of 3.")),
            },
            SuggestionContent {
                paragraph_index: 0,
                span_index: 0,
                start_utf16: 0,
                end_utf16: 72,
                original: String::from(
                    "We should probably schedule a quick meeting to discuss the new proposal.",
                ),
                replacement: String::from("Can we meet briefly to discuss the proposal?"),
                explanation: String::from("Option 2: Direct question format."),
                detail: Some(String::from("Variant 2 of 3.")),
            },
            SuggestionContent {
                paragraph_index: 0,
                span_index: 0,
                start_utf16: 0,
                end_utf16: 72,
                original: String::from(
                    "We should probably schedule a quick meeting to discuss the new proposal.",
                ),
                replacement: String::from("I suggest a short meeting to go over the new proposal."),
                explanation: String::from("Option 3: Polite and formal phrasing."),
                detail: Some(String::from("Variant 3 of 3.")),
            },
        ],
    };
    vec![
        fix_panel_fixture(
            "fix-panel-ai-loading",
            "Loading: Generating AI rewrite",
            "Non-clickable generating state while explicit selection rewrite runs",
            FixPanelPayload::Loading(LoadingContent::default()),
        ),
        fix_panel_fixture(
            "fix-panel-ai-rewrite",
            "Suggestion: AI Rewrite",
            "Multi-edit rewrite diff capped at 4 lines",
            FixPanelPayload::SuggestionVariants(ai_rewrite),
        ),
        fix_panel_fixture(
            "fix-panel-suggestion-variants",
            "Suggestion: Multiple variants",
            "3 rewrite variants with bounded < / > stepping",
            FixPanelPayload::SuggestionVariants(variants),
        ),
    ]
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
        "Compact preview fits within 4 lines without scrollbars",
        FixPanelPayload::Fallback(FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(38),
            },
            suggested_text: String::from(MEDIUM_WRAPPING_TEXT),
            detail: Some(String::from("Wraps across multiple lines cleanly.")),
        }),
    ));
    fixtures.push(fix_panel_fixture(
        "fix-panel-long-truncated",
        "Long truncated",
        "Clamped to <= 260pt with 4-line ellipsis and zero scrollbars",
        FixPanelPayload::Fallback(FixPanelContent {
            reason: FallbackReason::LargeRewrite {
                distance_percent: Some(61),
            },
            suggested_text: long_scrolling_text(),
            detail: Some(String::from(
                "Preview truncated; Copy sends the full draft.",
            )),
        }),
    ));
    fixtures
}

fn healthy_general_state() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.general.launch_at_login = LaunchAtLoginState {
        enabled: true,
        requires_approval: false,
        status: String::from("Enabled"),
        error: None,
    };
    state.general.hotkey = HotkeyStatusState {
        shortcut: String::from(DEFAULT_HOTKEY_SHORTCUT),
        ok: true,
        status: String::from("OK"),
    };
    state.general.trigger_mode = TriggerModeChoice::Hover;
    state.general.app_version = String::from("0.1.0");
    state.general.auto_updates = true;
    state.general.update_status = UpdateStatusState {
        state: UpdateCheckKind::UpToDate,
        message: String::from("Up to date"),
    };
    state
}

fn degraded_general_state() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.general.launch_at_login = LaunchAtLoginState {
        enabled: false,
        requires_approval: true,
        status: String::from("Requires approval in System Settings"),
        error: None,
    };
    state.general.hotkey = HotkeyStatusState {
        shortcut: String::from(DEFAULT_HOTKEY_SHORTCUT),
        ok: false,
        status: String::from("Hotkey unavailable"),
    };
    state.general.trigger_mode = TriggerModeChoice::RightClick;
    state.general.app_version = String::from("0.1.0");
    state.general.auto_updates = false;
    state.general.update_status = UpdateStatusState {
        state: UpdateCheckKind::Error,
        message: String::from("Unable to reach update server"),
    };
    state
}

fn healthy_model_backend_state(selected: AiBackendChoice) -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.model_backend.selected = selected;
    state.model_backend.apple_intelligence = AppleIntelligenceStatusState {
        available: true,
        status: String::from("Available"),
        detail: None,
    };
    state.model_backend.claude = ClaudeStatusState {
        configured: true,
        status: String::from("Ready"),
        detail: Some(String::from("claude-haiku-5-5")),
    };
    state
}

fn unavailable_model_backend_state() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.model_backend.selected = AiBackendChoice::AppleIntelligence;
    state.model_backend.apple_intelligence = AppleIntelligenceStatusState {
        available: false,
        status: String::from("Unavailable"),
        detail: Some(String::from(
            "Apple Intelligence is not enabled in System Settings",
        )),
    };
    state.model_backend.claude = ClaudeStatusState {
        configured: false,
        status: String::from("Not configured"),
        detail: Some(String::from(
            "missing env.ANTHROPIC_BASE_URL in ~/.claude/settings.json",
        )),
    };
    state
}

fn default_apps_permissions_state() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.apps_permissions.accessibility = AccessibilitySettingsState {
        trusted: true,
        status: String::from("Trusted"),
        reset_error: None,
        reset_confirm_open: false,
    };
    state.apps_permissions.running_apps = vec![
        RunningAppEntry {
            bundle_id: String::from("com.apple.Notes"),
            name: String::from("Notes"),
            enabled: true,
        },
        RunningAppEntry {
            bundle_id: String::from("com.google.Chrome"),
            name: String::from("Google Chrome"),
            enabled: true,
        },
        RunningAppEntry {
            bundle_id: String::from("com.tinyspeck.slackmacgap"),
            name: String::from("Slack"),
            enabled: false,
        },
    ];
    state.apps_permissions.offline_apps = vec![OfflineAppEntry {
        bundle_id: String::from("com.example.RetiredEditor"),
        name: String::from("com.example.RetiredEditor"),
    }];
    state.apps_permissions.excluded_hosts =
        vec![String::from("docs.example.com"), String::from("github.com")];
    state
}

fn compact_apps_permissions_state() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.apps_permissions.accessibility = AccessibilitySettingsState {
        trusted: true,
        status: String::from("Trusted"),
        reset_error: None,
        reset_confirm_open: true,
    };
    state.apps_permissions.running_apps = vec![RunningAppEntry {
        bundle_id: String::from("com.example.very.long.nested.enterprise.application.identifier"),
        name: String::from("Enterprise Documentation Workspace"),
        enabled: true,
    }];
    state.apps_permissions.offline_apps = vec![OfflineAppEntry {
        bundle_id: String::from("com.example.legacy.uninstalled.notes.client.macos"),
        name: String::from("com.example.legacy.uninstalled.notes.client.macos"),
    }];
    state.apps_permissions.excluded_hosts = vec![String::from(
        "very-long-internal-engineering-subdomain.example-corp.internal",
    )];
    state
}

fn empty_untrusted_apps_permissions_state() -> SettingsSyncState {
    let mut state = SettingsSyncState::default();
    state.apps_permissions.accessibility = AccessibilitySettingsState {
        trusted: false,
        status: String::from("Permission needed"),
        reset_error: None,
        reset_confirm_open: false,
    };
    state
}

#[derive(Clone, Copy)]
enum SettingsScroll {
    Fixed,
    Vertical,
}

fn settings_fixture(
    id: &'static str,
    label: &'static str,
    subtitle: &'static str,
    size: (u16, u16),
    scroll: SettingsScroll,
    section: SettingsSection,
    state: SettingsSyncState,
) -> Fixture {
    Fixture {
        id,
        group: FixtureSurface::Settings,
        label,
        subtitle,
        viewport_width: size.0,
        viewport_height: size.1,
        scrolls: matches!(scroll, SettingsScroll::Vertical),
        content: FixtureContent::Settings {
            section,
            state: Box::new(state),
        },
    }
}

fn settings_fixtures() -> Vec<Fixture> {
    let default_size = (SETTINGS_DEFAULT_WIDTH, SETTINGS_DEFAULT_HEIGHT);
    let compact_size = (SETTINGS_MIN_WIDTH, SETTINGS_MIN_HEIGHT);
    vec![
        settings_fixture(
            "settings-default-general",
            "General (680×460)",
            "Healthy General defaults",
            default_size,
            SettingsScroll::Vertical,
            SettingsSection::General,
            healthy_general_state(),
        ),
        settings_fixture(
            "settings-default-model-backend",
            "Model / Backend (680×460)",
            "None selected with both providers healthy",
            default_size,
            SettingsScroll::Fixed,
            SettingsSection::ModelBackend,
            healthy_model_backend_state(AiBackendChoice::None),
        ),
        settings_fixture(
            "settings-default-apps-permissions",
            "Apps & Permissions (680×460)",
            "Trusted with running, offline apps, and excluded hosts",
            default_size,
            SettingsScroll::Vertical,
            SettingsSection::AppsAndPermissions,
            default_apps_permissions_state(),
        ),
        settings_fixture(
            "settings-compact-general",
            "General (560×380)",
            "Compact minimum General size",
            compact_size,
            SettingsScroll::Vertical,
            SettingsSection::General,
            healthy_general_state(),
        ),
        settings_fixture(
            "settings-general-degraded",
            "General (Degraded)",
            "Approval needed, hotkey unavailable, and update error",
            default_size,
            SettingsScroll::Vertical,
            SettingsSection::General,
            degraded_general_state(),
        ),
        settings_fixture(
            "settings-compact-model-backend",
            "Model / Backend (560×380)",
            "Compact minimum size with Claude selected",
            compact_size,
            SettingsScroll::Vertical,
            SettingsSection::ModelBackend,
            healthy_model_backend_state(AiBackendChoice::Claude),
        ),
        settings_fixture(
            "settings-model-backend-unavailable",
            "Model / Backend (Unavailable)",
            "Apple Intelligence unavailable and Claude unconfigured",
            default_size,
            SettingsScroll::Fixed,
            SettingsSection::ModelBackend,
            unavailable_model_backend_state(),
        ),
        settings_fixture(
            "settings-compact-apps-permissions",
            "Apps & Permissions (560×380)",
            "Compact size with long IDs and reset confirm open",
            compact_size,
            SettingsScroll::Vertical,
            SettingsSection::AppsAndPermissions,
            compact_apps_permissions_state(),
        ),
        settings_fixture(
            "settings-apps-permissions-empty-untrusted",
            "Apps & Permissions (Empty / Untrusted)",
            "Accessibility untrusted with empty lists",
            default_size,
            SettingsScroll::Vertical,
            SettingsSection::AppsAndPermissions,
            empty_untrusted_apps_permissions_state(),
        ),
    ]
}

fn overlay_fixtures() -> Vec<Fixture> {
    overlay_fixture_specs()
        .into_iter()
        .map(|spec| Fixture {
            id: spec.id,
            group: FixtureSurface::ActiveEditorOverlay,
            label: spec.label,
            subtitle: spec.subtitle,
            viewport_width: OVERLAY_PREVIEW_WIDTH,
            viewport_height: OVERLAY_PREVIEW_HEIGHT,
            scrolls: spec.scrolls,
            content: FixtureContent::ActiveEditorOverlay(spec.fixture),
        })
        .collect()
}

fn sample_app(bundle_id: &str, name: &str) -> AppInfo {
    AppInfo {
        bundle_id: String::from(bundle_id),
        name: String::from(name),
    }
}

fn enabled_set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn menu_bar_fixture(
    id: &'static str,
    label: &'static str,
    subtitle: &'static str,
    viewport_width: u16,
    viewport_height: u16,
    payload: MenuBarPreviewPayload,
) -> Fixture {
    Fixture {
        id,
        group: FixtureSurface::MenuBar,
        label,
        subtitle,
        viewport_width,
        viewport_height,
        scrolls: false,
        content: FixtureContent::MenuBar(payload),
    }
}

struct DropdownFixtureSpec<'a> {
    id: &'static str,
    label: &'static str,
    subtitle: &'static str,
    viewport_width: u16,
    viewport_height: u16,
    state: AppState,
    trust: TrustStatus,
    highlights: HighlightsAvailability,
    last_failure: Option<&'static str>,
    frontmost: Option<&'a AppInfo>,
    browser_page: Option<&'a ActiveBrowserPage>,
    enabled_ids: &'a BTreeSet<String>,
    excluded_hosts: &'a BTreeSet<String>,
}

fn dropdown_fixture(spec: &DropdownFixtureSpec<'_>) -> Fixture {
    let snapshot = build_snapshot(&SnapshotInput {
        requested_state: spec.state,
        trust: spec.trust,
        highlights: spec.highlights,
        last_failure: spec.last_failure,
        frontmost: spec.frontmost,
        browser_page: spec.browser_page,
        enabled_ids: spec.enabled_ids,
        excluded_hosts: spec.excluded_hosts,
        own_bundle_id: Some("com.example.slacker"),
    });
    menu_bar_fixture(
        spec.id,
        spec.label,
        spec.subtitle,
        spec.viewport_width,
        spec.viewport_height,
        MenuBarPreviewPayload::Dropdown {
            state: snapshot.state,
            flash: None,
            snapshot,
        },
    )
}

fn menu_bar_fixtures() -> Vec<Fixture> {
    let slack = sample_app("com.tinyspeck.slackmacgap", "Slack");
    let enabled_slack = enabled_set(&["com.tinyspeck.slackmacgap"]);
    let empty_set = BTreeSet::new();

    let mut fixtures = vec![
        menu_bar_fixture(
            "menu-bar-status-strip",
            "Status Icon States",
            "All 5 AppState variants (3 template icons) and FlashStyle::Copied",
            760,
            340,
            MenuBarPreviewPayload::StatusStrip {
                icons: default_status_icon_previews(),
            },
        ),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-ready",
            label: "Dropdown: Ready",
            subtitle: "Trusted, Ready, frontmost non-browser app enabled",
            viewport_width: 420,
            viewport_height: 340,
            state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            frontmost: Some(&slack),
            browser_page: None,
            enabled_ids: &enabled_slack,
            excluded_hosts: &empty_set,
        }),
    ];
    fixtures.extend(menu_bar_browser_fixtures());
    fixtures.extend(menu_bar_status_fixtures(&slack, &enabled_slack, &empty_set));
    fixtures
}

fn menu_bar_browser_fixtures() -> Vec<Fixture> {
    let chrome = sample_app("com.google.Chrome", "Google Chrome");
    let safari = sample_app("com.apple.Safari", "Safari");
    let enabled_chrome = enabled_set(&["com.google.Chrome"]);
    let enabled_safari = enabled_set(&["com.apple.Safari"]);
    let empty_set = BTreeSet::new();
    let excluded_docs = enabled_set(&["docs.example.com"]);
    let github_page = ActiveBrowserPage::Host(String::from("github.com"));
    let docs_page = ActiveBrowserPage::Host(String::from("docs.example.com"));
    let non_host_page = ActiveBrowserPage::NonHost(String::from("chrome://settings"));

    vec![
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-browser-enabled",
            label: "Dropdown: Browser Enabled",
            subtitle: "Opted-in Chrome with active checked host github.com",
            viewport_width: 420,
            viewport_height: 340,
            state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            frontmost: Some(&chrome),
            browser_page: Some(&github_page),
            enabled_ids: &enabled_chrome,
            excluded_hosts: &empty_set,
        }),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-browser-host-excluded",
            label: "Dropdown: Browser Host Excluded",
            subtitle: "Opted-in Safari with unchecked excluded host docs.example.com",
            viewport_width: 420,
            viewport_height: 340,
            state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            frontmost: Some(&safari),
            browser_page: Some(&docs_page),
            enabled_ids: &enabled_safari,
            excluded_hosts: &excluded_docs,
        }),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-browser-non-host",
            label: "Dropdown: Browser Non-Host Page",
            subtitle: "Opted-in Chrome on chrome://settings with disabled host row",
            viewport_width: 420,
            viewport_height: 340,
            state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            frontmost: Some(&chrome),
            browser_page: Some(&non_host_page),
            enabled_ids: &enabled_chrome,
            excluded_hosts: &empty_set,
        }),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-browser-disabled",
            label: "Dropdown: Browser Disabled",
            subtitle: "Opted-out Chrome hides the browser host row",
            viewport_width: 420,
            viewport_height: 340,
            state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            frontmost: Some(&chrome),
            browser_page: Some(&github_page),
            enabled_ids: &empty_set,
            excluded_hosts: &empty_set,
        }),
    ]
}

fn menu_bar_status_fixtures(
    slack: &AppInfo,
    enabled_slack: &BTreeSet<String>,
    empty_set: &BTreeSet<String>,
) -> Vec<Fixture> {
    vec![
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-no-active-app",
            label: "Dropdown: No Active App",
            subtitle: "Disabled placeholder when no external app is frontmost",
            viewport_width: 420,
            viewport_height: 340,
            state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: None,
            frontmost: None,
            browser_page: None,
            enabled_ids: enabled_slack,
            excluded_hosts: empty_set,
        }),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-highlights-unavailable",
            label: "Dropdown: Highlights Unavailable",
            subtitle: "Missing character bounds with persistent highlights-unavailable icon",
            viewport_width: 420,
            viewport_height: 340,
            state: AppState::Ready,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Unavailable,
            last_failure: None,
            frontmost: Some(slack),
            browser_page: None,
            enabled_ids: enabled_slack,
            excluded_hosts: empty_set,
        }),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-accessibility",
            label: "Dropdown: Accessibility Needed",
            subtitle: "Untrusted with clickable status line and last failure summary",
            viewport_width: 420,
            viewport_height: 368,
            state: AppState::Ready,
            trust: TrustStatus::Untrusted,
            highlights: HighlightsAvailability::Available,
            last_failure: Some("permission revoked"),
            frontmost: None,
            browser_page: None,
            enabled_ids: enabled_slack,
            excluded_hosts: empty_set,
        }),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-claude-unconfigured",
            label: "Dropdown: Claude Not Configured",
            subtitle: "Claude selected, unconfigured, clickable to Model / Backend",
            viewport_width: 420,
            viewport_height: 368,
            state: AppState::ClaudeNotConfigured,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: Some("missing API key"),
            frontmost: Some(slack),
            browser_page: None,
            enabled_ids: enabled_slack,
            excluded_hosts: empty_set,
        }),
        dropdown_fixture(&DropdownFixtureSpec {
            id: "menu-bar-dropdown-apple-intelligence-unavailable",
            label: "Dropdown: Apple Intelligence Unavailable",
            subtitle: "Apple Intelligence selected, unavailable, clickable to Model / Backend",
            viewport_width: 420,
            viewport_height: 368,
            state: AppState::AppleIntelligenceUnavailable,
            trust: TrustStatus::Trusted,
            highlights: HighlightsAvailability::Available,
            last_failure: Some("model unavailable"),
            frontmost: Some(slack),
            browser_page: None,
            enabled_ids: enabled_slack,
            excluded_hosts: empty_set,
        }),
    ]
}

/// Builds the complete, deterministically ordered Slacker visual fixture catalog.
pub fn all_fixtures() -> Vec<Fixture> {
    let mut fixtures = Vec::with_capacity(47);
    // Standalone Editor surface (commented out until implemented).
    // fixtures.push(Fixture {
    //     id: "editor-default",
    //     group: FixtureSurface::Editor,
    //     label: "Ready",
    //     subtitle: "Default standalone editor window state",
    //     viewport_width: EDITOR_DEFAULT_WIDTH,
    //     viewport_height: EDITOR_DEFAULT_HEIGHT,
    //     scrolls: false,
    //     content: FixtureContent::Editor,
    // });
    fixtures.extend(overlay_fixtures());
    fixtures.extend(dictionary_fixtures());
    fixtures.extend(suggestion_fixtures());
    fixtures.extend(rewrite_fixtures());
    fixtures.extend(fallback_fixtures());
    fixtures.extend(menu_bar_fixtures());
    fixtures.extend(settings_fixtures());
    fixtures
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use slacker_ui::{
        AppEnabled, AppState, BrowserHostRow, FlashStyle, MAX_PANEL_HEIGHT, MIN_PANEL_HEIGHT,
        MIN_PANEL_WIDTH, PANEL_WIDTH, PanelPlacement, SettingsSection,
    };

    use crate::storybook::menu_bar::MenuBarPreviewPayload;

    use super::{
        FixtureContent, FixtureSurface, all_fixtures, fallback_contents, find_fixture,
        fixture_viewport, fixtures_for_surface, points_to_u16, suggestion_contents,
    };

    #[test]
    fn fixture_ids_are_unique_and_surfaces_are_populated() {
        let fixtures = all_fixtures();
        assert_eq!(fixtures.len(), 51, "expected 51 fixtures in catalog");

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

        let mut group_order = Vec::new();
        for fixture in &fixtures {
            if group_order.last() != Some(&fixture.group) {
                group_order.push(fixture.group);
            }
        }
        assert_eq!(
            group_order,
            FixtureSurface::ALL,
            "all_fixtures() group order must match FixtureSurface::ALL sidebar order"
        );
    }

    #[test]
    fn fix_panel_fixtures_cover_suggestions_fallbacks_heights_and_detail() {
        let fixtures = all_fixtures();
        for id in [
            "fix-panel-dictionary-choices",
            "fix-panel-dictionary-below",
            "fix-panel-dictionary-choices-capped",
            "fix-panel-suggestion-replace",
            "fix-panel-suggestion-below",
            "fix-panel-suggestion-insert",
            "fix-panel-suggestion-delete",
            "fix-panel-ai-rewrite",
            "fix-panel-suggestion-variants",
            "fix-panel-long-truncated",
        ] {
            assert!(
                find_fixture(&fixtures, id).is_some(),
                "expected fix panel fixture {id:?}"
            );
        }
        for (id, expected) in [
            ("fix-panel-dictionary-choices", PanelPlacement::Above),
            ("fix-panel-dictionary-below", PanelPlacement::Below),
            ("fix-panel-suggestion-replace", PanelPlacement::Above),
            ("fix-panel-suggestion-below", PanelPlacement::Below),
        ] {
            let fixture = find_fixture(&fixtures, id).expect("fixture should exist");
            assert!(
                matches!(
                    fixture.content,
                    FixtureContent::FixPanel { placement, .. } if placement == expected
                ),
                "expected {id:?} to have placement {expected:?}"
            );
        }
        assert!(
            find_fixture(&fixtures, "fix-panel-long-scrolling").is_none(),
            "old fix-panel-long-scrolling fixture should be renamed"
        );
        assert_eq!(suggestion_contents().len(), 3);
        assert_eq!(fallback_contents().len(), 7);

        let min_w = points_to_u16(MIN_PANEL_WIDTH);
        let panel_w = points_to_u16(PANEL_WIDTH);
        let min_h = points_to_u16(MIN_PANEL_HEIGHT);
        let max_h = points_to_u16(MAX_PANEL_HEIGHT);

        let single =
            find_fixture(&fixtures, "fix-panel-suggestion-replace").expect("single-word fixture");
        assert!(
            single.viewport_width >= min_w && single.viewport_width < panel_w,
            "expected compact width for single-word fix, got {}",
            single.viewport_width
        );

        let medium = find_fixture(&fixtures, "fix-panel-medium-text").expect("medium fixture");
        assert_eq!(medium.viewport_width, panel_w);
        assert!(
            medium.viewport_height > min_h && medium.viewport_height < max_h,
            "expected medium fixture strictly between {min_h} and {max_h}, got {}",
            medium.viewport_height
        );
        assert!(!medium.scrolls);

        let long = find_fixture(&fixtures, "fix-panel-long-truncated").expect("long fixture");
        assert_eq!(long.viewport_width, panel_w);
        assert!(
            long.viewport_height > min_h && long.viewport_height <= max_h,
            "expected truncated long fixture within ({min_h}, {max_h}], got {}",
            long.viewport_height
        );
        assert!(!long.scrolls);

        let mut saw_with_detail = false;
        let mut saw_without_detail = false;
        let mut saw_above = false;
        let mut saw_below = false;
        for fixture in fixtures_for_surface(FixtureSurface::FixPanel) {
            assert!(
                !fixture.scrolls,
                "FixPanel fixture {:?} must never scroll",
                fixture.id
            );
            if let FixtureContent::FixPanel { payload, placement } = fixture.content {
                if payload.detail().is_some() {
                    saw_with_detail = true;
                } else {
                    saw_without_detail = true;
                }
                match placement {
                    PanelPlacement::Above => saw_above = true,
                    PanelPlacement::Below => saw_below = true,
                }
            }
        }
        assert!(
            saw_with_detail && saw_without_detail,
            "expected both with-detail and without-detail FixPanel fixtures"
        );
        assert!(
            saw_above && saw_below,
            "expected both Above and Below FixPanel fixtures"
        );
    }

    #[test]
    fn overlay_fixtures_cover_all_underlines_popups_and_rich_draft_states() {
        let overlays = fixtures_for_surface(FixtureSurface::ActiveEditorOverlay);
        assert_eq!(
            overlays.len(),
            12,
            "expected 12 ActiveEditorOverlay fixtures"
        );

        for id in [
            "overlay-no-issues",
            "overlay-single-underline",
            "overlay-multiple-underlines",
            "overlay-popup-replace",
            "overlay-popup-insert",
            "overlay-popup-delete",
            "overlay-popup-flipped-below",
            "overlay-rich-draft",
            "overlay-dismissed",
            "overlay-placeholder-hint",
            "overlay-hotkey-keyboard",
            "overlay-hotkey-ai-rewrite",
        ] {
            assert!(
                find_fixture(&overlays, id).is_some(),
                "missing overlay fixture {id:?}"
            );
        }

        let rich = find_fixture(&overlays, "overlay-rich-draft").expect("rich draft fixture");
        assert!(rich.scrolls, "expected rich draft fixture to scroll/clip");
        let FixtureContent::ActiveEditorOverlay(ref rich_fixture) = rich.content else {
            panic!("expected ActiveEditorOverlay content");
        };
        let has_mention = rich_fixture.lines.iter().any(|line| {
            line.runs
                .iter()
                .any(|run| matches!(run, crate::storybook::overlay::FieldRun::Mention(_)))
        });
        let has_attachment = rich_fixture.lines.iter().any(|line| {
            line.runs
                .iter()
                .any(|run| matches!(run, crate::storybook::overlay::FieldRun::Attachment(_)))
        });
        assert!(
            has_mention && has_attachment,
            "expected rich draft fixture to include mention and attachment chips"
        );
    }

    #[test]
    fn settings_fixtures_cover_all_sections_at_default_and_compact_sizes() {
        let settings = fixtures_for_surface(FixtureSurface::Settings);
        assert_eq!(settings.len(), 9);

        for (width, height) in [(680_u16, 460_u16), (560_u16, 380_u16)] {
            for section in SettingsSection::ALL {
                let exists = settings.iter().any(|fixture| {
                    fixture.viewport_width == width
                        && fixture.viewport_height == height
                        && matches!(
                            fixture.content,
                            FixtureContent::Settings { section: active, .. } if active == section
                        )
                });
                assert!(
                    exists,
                    "missing Settings fixture for {section:?} at {width}x{height}"
                );
            }
        }
        for id in [
            "settings-general-degraded",
            "settings-model-backend-unavailable",
            "settings-apps-permissions-empty-untrusted",
        ] {
            assert!(
                find_fixture(&settings, id).is_some(),
                "missing {id} fixture"
            );
        }
    }

    #[test]
    fn menu_bar_fixtures_cover_all_eleven_spec_states() {
        let menu_fixtures = fixtures_for_surface(FixtureSurface::MenuBar);
        assert_eq!(menu_fixtures.len(), 11);

        let strip = find_fixture(&menu_fixtures, "menu-bar-status-strip")
            .expect("menu bar status strip fixture");
        let FixtureContent::MenuBar(MenuBarPreviewPayload::StatusStrip { icons }) = &strip.content
        else {
            panic!("expected StatusStrip payload");
        };
        for state in AppState::ALL {
            assert!(
                icons
                    .iter()
                    .any(|entry| entry.flash.is_none() && entry.state == state),
                "missing status icon preview for {state:?}"
            );
        }
        for flash in FlashStyle::ALL {
            assert!(
                icons.iter().any(|entry| entry.flash == Some(flash)),
                "missing flash preview for {flash:?}"
            );
        }

        let browser_enabled = find_fixture(&menu_fixtures, "menu-bar-dropdown-browser-enabled")
            .expect("browser enabled fixture");
        let FixtureContent::MenuBar(MenuBarPreviewPayload::Dropdown { snapshot, .. }) =
            &browser_enabled.content
        else {
            panic!("expected Dropdown payload");
        };
        assert_eq!(
            snapshot.browser_host,
            Some(BrowserHostRow::Toggle {
                host: String::from("github.com"),
                enabled: AppEnabled::Enabled,
            })
        );

        let browser_excluded =
            find_fixture(&menu_fixtures, "menu-bar-dropdown-browser-host-excluded")
                .expect("browser host excluded fixture");
        let FixtureContent::MenuBar(MenuBarPreviewPayload::Dropdown { snapshot, .. }) =
            &browser_excluded.content
        else {
            panic!("expected Dropdown payload");
        };
        assert_eq!(
            snapshot.browser_host,
            Some(BrowserHostRow::Toggle {
                host: String::from("docs.example.com"),
                enabled: AppEnabled::Disabled,
            })
        );

        let browser_non_host = find_fixture(&menu_fixtures, "menu-bar-dropdown-browser-non-host")
            .expect("browser non-host fixture");
        let FixtureContent::MenuBar(MenuBarPreviewPayload::Dropdown { snapshot, .. }) =
            &browser_non_host.content
        else {
            panic!("expected Dropdown payload");
        };
        assert!(matches!(
            snapshot.browser_host,
            Some(BrowserHostRow::NonHost { .. })
        ));

        let browser_disabled = find_fixture(&menu_fixtures, "menu-bar-dropdown-browser-disabled")
            .expect("browser disabled fixture");
        let FixtureContent::MenuBar(MenuBarPreviewPayload::Dropdown { snapshot, .. }) =
            &browser_disabled.content
        else {
            panic!("expected Dropdown payload");
        };
        assert_eq!(snapshot.browser_host, None);
    }
}
