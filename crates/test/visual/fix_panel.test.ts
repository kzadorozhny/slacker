import { expect, open, test } from "nsh/test";

import { type A11yNode, collectA11yNodes } from "./accessibility";
import { type LayoutNode, assertCleanLayoutTree, findLayoutNodeByTestId } from "./layout";

const MIN_PANEL_WIDTH = 260;
const PANEL_WIDTH = 420;
const MIN_PANEL_HEIGHT = 84;
const MAX_PANEL_HEIGHT = 260;
const MAX_DICTIONARY_CHOICES = 5;
const SINGLE_LINE_ROW_HEIGHT = 28;

type Scheme = "light" | "dark";
type Placement = "below" | "above";

interface ViewStyleSnapshot {
  backgroundColor?: string;
  borderColors?: string[];
  opacity: number;
  effectiveOpacity: number;
}

interface FixPanelCase {
  slug: string;
  mode: "dictionary" | "suggestion" | "variants" | "loading" | "fallback";
  placement: Placement;
  payload: Record<string, unknown>;
  metaLabel: string;
  choices?: string[];
  variantCount?: number;
  variantSnippets?: string[];
  width: number;
  height: number;
  isSingleWord?: boolean;
  isMultiline?: boolean;
}

const LONG_TEXT = Array.from(
  { length: 16 },
  (_, idx) =>
    `Paragraph ${
      idx + 1
    }: Revised wording preserves the original intent while tightening phrasing and fixing punctuation.`,
).join("\n\n");

const MEDIUM_TEXT =
  "This is a medium-length draft spanning multiple lines so CoreText wrapping and estimate_panel_height must both grow beyond the minimum panel height without causing internal scrollbars.";

const DICT_BASIC_PAYLOAD = {
  kind: "dictionary_choices",
  paragraph_index: 0,
  span_index: 0,
  start_utf16: 0,
  end_utf16: 3,
  original: "teh",
  choices: ["the", "ten", "tea"],
  explanation: 'Choose a replacement for "teh".',
  detail: "Unknown word in paragraph 1.",
};

const SUGGESTION_SINGLE_PAYLOAD = {
  kind: "suggestion",
  paragraph_index: 1,
  span_index: 2,
  start_utf16: 10,
  end_utf16: 13,
  original: "teh",
  replacement: "the",
  explanation: 'Replace "teh" with "the".',
  detail: "Spelling error in paragraph 2.",
};

const FIX_PANEL_CASES: FixPanelCase[] = [
  {
    slug: "dictionary-choices",
    mode: "dictionary",
    placement: "above",
    metaLabel: 'Spelling · "teh"',
    choices: ["the", "ten", "tea"],
    width: 260,
    height: 150,
    payload: { ...DICT_BASIC_PAYLOAD, placement: "above" },
  },
  {
    slug: "dictionary-below",
    mode: "dictionary",
    placement: "below",
    metaLabel: 'Spelling · "teh"',
    choices: ["the", "ten", "tea"],
    width: 260,
    height: 150,
    payload: { ...DICT_BASIC_PAYLOAD, placement: "below" },
  },
  {
    slug: "dictionary-choices-capped",
    mode: "dictionary",
    placement: "above",
    metaLabel: 'Spelling · "ther"',
    choices: ["their", "there", "therefore", "other", "either", "rather", "tether", "three"],
    width: 260,
    height: 214,
    payload: {
      kind: "dictionary_choices",
      placement: "above",
      paragraph_index: 0,
      span_index: 1,
      start_utf16: 8,
      end_utf16: 12,
      original: "ther",
      choices: ["their", "there", "therefore", "other", "either", "rather", "tether", "three"],
      explanation: 'Choose a replacement for "ther".',
      detail: "Showing top 5 of 8 suggestions.",
    },
  },
  {
    slug: "suggestion-replace",
    mode: "suggestion",
    placement: "above",
    metaLabel: "Spelling",
    isSingleWord: true,
    width: 260,
    height: 90,
    payload: { ...SUGGESTION_SINGLE_PAYLOAD, placement: "above" },
  },
  {
    slug: "suggestion-below",
    mode: "suggestion",
    placement: "below",
    metaLabel: "Spelling",
    isSingleWord: true,
    width: 260,
    height: 90,
    payload: { ...SUGGESTION_SINGLE_PAYLOAD, placement: "below" },
  },
  {
    slug: "suggestion-insert",
    mode: "suggestion",
    placement: "above",
    metaLabel: "Suggestion",
    width: 260,
    height: 90,
    payload: {
      kind: "suggestion",
      placement: "above",
      paragraph_index: 0,
      span_index: 0,
      start_utf16: 5,
      end_utf16: 5,
      original: "",
      replacement: "very",
      explanation: 'Insert "very".',
      detail: null,
    },
  },
  {
    slug: "suggestion-delete",
    mode: "suggestion",
    placement: "above",
    metaLabel: "Suggestion",
    width: 260,
    height: 90,
    payload: {
      kind: "suggestion",
      placement: "above",
      paragraph_index: 0,
      span_index: 1,
      start_utf16: 4,
      end_utf16: 9,
      original: "extra",
      replacement: "",
      explanation: 'Remove "extra".',
      detail: null,
    },
  },
  {
    slug: "ai-loading",
    mode: "loading",
    placement: "above",
    metaLabel: "AI Rewrite",
    width: 260,
    height: 86,
    payload: {
      kind: "loading",
      placement: "above",
      message: "Generating rewrite…",
    },
  },
  {
    slug: "ai-rewrite",
    mode: "variants",
    placement: "above",
    metaLabel: "AI Rewrite",
    variantCount: 1,
    isMultiline: true,
    width: 420,
    height: 156,
    payload: {
      kind: "suggestion_variants",
      placement: "above",
      badge: "ai_rewrite",
      initial_index: 0,
      variants: [
        {
          kind: "suggestion",
          paragraph_index: 0,
          span_index: 0,
          start_utf16: 0,
          end_utf16: 196,
          original:
            "I wanted to quickly follow up on the report that we talked about in the meeting yesterday and make sure we are all aligned on the next steps moving forward before we send it out to the entire team.",
          replacement:
            "Following up on yesterday's report to confirm we are aligned on next steps before sharing it with the team.",
          explanation: "Tighten sentence for clarity and conciseness.",
          detail: "AI rewrite of selected sentence.",
        },
      ],
    },
  },
  {
    slug: "suggestion-variants",
    mode: "variants",
    placement: "above",
    metaLabel: "AI Rewrite",
    variantCount: 3,
    variantSnippets: ["review", "Can we meet", "I suggest"],
    isMultiline: true,
    width: 420,
    height: 134,
    payload: {
      kind: "suggestion_variants",
      placement: "above",
      badge: "ai_rewrite",
      initial_index: 0,
      variants: [
        {
          kind: "suggestion",
          paragraph_index: 0,
          span_index: 0,
          start_utf16: 0,
          end_utf16: 72,
          original: "We should probably schedule a quick meeting to discuss the new proposal.",
          replacement: "Let's schedule a brief meeting to review the new proposal.",
          explanation: "Option 1: Concise and collaborative tone.",
          detail: "Variant 1 of 3.",
        },
        {
          kind: "suggestion",
          paragraph_index: 0,
          span_index: 0,
          start_utf16: 0,
          end_utf16: 72,
          original: "We should probably schedule a quick meeting to discuss the new proposal.",
          replacement: "Can we meet briefly to discuss the proposal?",
          explanation: "Option 2: Direct question format.",
          detail: "Variant 2 of 3.",
        },
        {
          kind: "suggestion",
          paragraph_index: 0,
          span_index: 0,
          start_utf16: 0,
          end_utf16: 72,
          original: "We should probably schedule a quick meeting to discuss the new proposal.",
          replacement: "I suggest a short meeting to go over the new proposal.",
          explanation: "Option 3: Polite and formal phrasing.",
          detail: "Variant 3 of 3.",
        },
      ],
    },
  },
  {
    slug: "mention-guard",
    mode: "fallback",
    placement: "above",
    metaLabel: "Mention protected",
    width: 341,
    height: 86,
    payload: {
      kind: "rich_draft_mention",
      placement: "above",
      distance_percent: null,
      suggested_text: "Hi @alice, let's ship this today.",
      detail: "Overlaps mention node at 3..9.",
    },
  },
  {
    slug: "embedded-object",
    mode: "fallback",
    placement: "above",
    metaLabel: "Embedded item protected",
    width: 260,
    height: 86,
    payload: {
      kind: "rich_draft_embedded_object",
      placement: "above",
      distance_percent: null,
      suggested_text: "Looks great!",
      detail: null,
    },
  },
  {
    slug: "structure-guard",
    mode: "fallback",
    placement: "above",
    metaLabel: "Rich draft not edited",
    width: 356,
    height: 86,
    payload: {
      kind: "rich_draft_structure",
      placement: "above",
      distance_percent: null,
      suggested_text: "Formatted draft text ready to copy.",
      detail: "Inline link span crosses edit boundary.",
    },
  },
  {
    slug: "marker-or-focus",
    mode: "fallback",
    placement: "above",
    metaLabel: "Could not apply in place",
    width: 260,
    height: 86,
    payload: {
      kind: "rich_draft_marker_or_focus",
      placement: "above",
      distance_percent: null,
      suggested_text: "Recovered fix text.",
      detail: null,
    },
  },
  {
    slug: "large-rewrite-pct",
    mode: "fallback",
    placement: "above",
    metaLabel: "Large rewrite (42%)",
    width: 349,
    height: 86,
    payload: {
      kind: "large_rewrite",
      placement: "above",
      distance_percent: 42,
      suggested_text: "A substantially rewritten message.",
      detail: null,
    },
  },
  {
    slug: "large-rewrite-no-pct",
    mode: "fallback",
    placement: "above",
    metaLabel: "Large rewrite (>30%)",
    width: 420,
    height: 98,
    payload: {
      kind: "large_rewrite",
      placement: "above",
      distance_percent: null,
      suggested_text: "A rewritten message without distance percentage.",
      detail: "Word edit distance exceeded the 30% guardrail.",
    },
  },
  {
    slug: "stale-text",
    mode: "fallback",
    placement: "above",
    metaLabel: "Draft changed",
    width: 265,
    height: 86,
    payload: {
      kind: "stale_text",
      placement: "above",
      distance_percent: null,
      suggested_text: "Original suggested fix.",
      detail: null,
    },
  },
  {
    slug: "medium-text",
    mode: "fallback",
    placement: "above",
    metaLabel: "Large rewrite (38%)",
    width: 420,
    height: 138,
    payload: {
      kind: "large_rewrite",
      placement: "above",
      distance_percent: 38,
      suggested_text: MEDIUM_TEXT,
      detail: "Wraps across multiple lines cleanly.",
    },
  },
  {
    slug: "long-truncated",
    mode: "fallback",
    placement: "above",
    metaLabel: "Large rewrite (61%)",
    width: 420,
    height: 138,
    payload: {
      kind: "large_rewrite",
      placement: "above",
      distance_percent: 61,
      suggested_text: LONG_TEXT,
      detail: "Preview truncated; Copy sends the full draft.",
    },
  },
];

function assertNoScrollNodes(nodes: LayoutNode[], context: string): void {
  const visit = (node: LayoutNode): void => {
    if (node.type === "scroll") {
      throw new Error(`${context}: unexpected scroll container in Fix Panel`);
    }
    for (const child of node.children) {
      visit(child);
    }
  };
  for (const node of nodes) {
    visit(node);
  }
}

function choiceTextStartX(tree: LayoutNode[], idx: number, context: string): number {
  const choiceBtn = findLayoutNodeByTestId(tree, `fix-panel-choice-${idx}`);
  if (!choiceBtn) {
    throw new Error(`${context}: missing fix-panel-choice-${idx}`);
  }
  const textChild = choiceBtn.children.find((child) => child.type === "text") ?? choiceBtn.children[0];
  if (!textChild) {
    throw new Error(`${context}: missing text child inside fix-panel-choice-${idx}`);
  }
  return textChild.frame.x;
}

function assertDictionaryTextStartAligned(
  tree: LayoutNode[],
  visibleCount: number,
  context: string,
): void {
  const tol = 0.5;
  const baselineX = choiceTextStartX(tree, 0, context);
  for (let idx = 1; idx < visibleCount; idx += 1) {
    const rowX = choiceTextStartX(tree, idx, context);
    if (Math.abs(rowX - baselineX) > tol) {
      throw new Error(
        `${context}: choice row ${idx} text-start x (${rowX}) jumped relative to row 0 (${baselineX})`,
      );
    }
  }
}

function assertBandOrder(tree: LayoutNode[], item: FixPanelCase, context: string): void {
  const root = findLayoutNodeByTestId(tree, "fix-panel-root");
  const body = findLayoutNodeByTestId(tree, "fix-panel-body");
  const meta = findLayoutNodeByTestId(tree, "fix-panel-meta");
  const close = findLayoutNodeByTestId(tree, "fix-panel-dismiss");
  if (!root || !body || !meta || !close) {
    throw new Error(`${context}: missing band/close nodes for placement check`);
  }

  if (item.placement === "below") {
    if (!(body.frame.y < meta.frame.y)) {
      throw new Error(
        `${context}: below placement expects body (${body.frame.y}) above meta (${meta.frame.y})`,
      );
    }
  } else {
    if (!(meta.frame.y < body.frame.y)) {
      throw new Error(
        `${context}: above placement expects meta (${meta.frame.y}) above body (${body.frame.y})`,
      );
    }
  }

  const tol = 0.5;
  if (
    close.frame.y < meta.frame.y - tol ||
    close.frame.y + close.frame.height > meta.frame.y + meta.frame.height + tol
  ) {
    throw new Error(`${context}: Close button must stay inside meta band in both placements`);
  }

  const rootRight = root.frame.x + root.frame.width;
  const closeRight = close.frame.x + close.frame.width;
  if (closeRight < rootRight - 24) {
    throw new Error(
      `${context}: Close button (${closeRight}) must stay pinned to trailing edge of meta (${rootRight})`,
    );
  }

  const ignore = findLayoutNodeByTestId(tree, "fix-panel-ignore");
  if (item.mode === "loading") {
    if (ignore !== null) {
      throw new Error(`${context}: Loading mode must hide Ignore icon button`);
    }
    const loadingRow = findLayoutNodeByTestId(tree, "fix-panel-loading");
    if (!loadingRow) {
      throw new Error(`${context}: missing fix-panel-loading`);
    }
  } else if (item.mode === "fallback") {
    if (ignore !== null) {
      throw new Error(`${context}: Fallback mode must hide Ignore icon button`);
    }
  } else if (item.mode === "dictionary") {
    if (ignore === null) {
      throw new Error(`${context}: Dictionary mode must render Ignore icon button`);
    }
    const visibleCount = Math.min((item.choices ?? []).length, MAX_DICTIONARY_CHOICES);
    let prevBottom: number | null = null;
    for (let idx = 0; idx < visibleCount; idx += 1) {
      const row = findLayoutNodeByTestId(tree, `fix-panel-choice-row-${idx}`);
      if (!row) {
        throw new Error(`${context}: missing fix-panel-choice-row-${idx}`);
      }
      if (prevBottom !== null && row.frame.y + tol < prevBottom) {
        throw new Error(
          `${context}: dictionary choice rows must stack vertically (row ${idx} y=${row.frame.y} < prev bottom=${prevBottom})`,
        );
      }
      prevBottom = row.frame.y + row.frame.height;
    }
    assertDictionaryTextStartAligned(tree, visibleCount, context);
    const activeRow = findLayoutNodeByTestId(tree, "fix-panel-choice-row-0");
    if (!activeRow) {
      throw new Error(`${context}: missing active row fix-panel-choice-row-0`);
    }
    if (
      ignore.frame.y < activeRow.frame.y - tol ||
      ignore.frame.y + ignore.frame.height > activeRow.frame.y + activeRow.frame.height + tol
    ) {
      throw new Error(`${context}: Ignore icon button must stay inside active choice row 0`);
    }
    if (
      Math.abs(ignore.frame.width - SINGLE_LINE_ROW_HEIGHT) > 1.0 ||
      Math.abs(ignore.frame.height - SINGLE_LINE_ROW_HEIGHT) > 1.0
    ) {
      throw new Error(
        `${context}: dictionary Ignore hit area must be ${SINGLE_LINE_ROW_HEIGHT}x${SINGLE_LINE_ROW_HEIGHT} square, got ${ignore.frame.width}x${ignore.frame.height}`,
      );
    }
    const ignoreRight = ignore.frame.x + ignore.frame.width;
    if (ignoreRight < rootRight - 24) {
      throw new Error(
        `${context}: Ignore button (${ignoreRight}) must stay pinned to trailing edge of active row (${rootRight})`,
      );
    }
  } else {
    if (ignore === null) {
      throw new Error(`${context}: Non-fallback mode must render Ignore icon button`);
    }
    const suggestionRow = findLayoutNodeByTestId(tree, "fix-panel-suggestion-row");
    if (!suggestionRow) {
      throw new Error(`${context}: missing fix-panel-suggestion-row`);
    }
    if (
      ignore.frame.y < suggestionRow.frame.y - tol ||
      ignore.frame.y + ignore.frame.height >
        suggestionRow.frame.y + suggestionRow.frame.height + tol
    ) {
      throw new Error(`${context}: Ignore icon button must stay inside fix-panel-suggestion-row`);
    }
    if (Math.abs(ignore.frame.width - SINGLE_LINE_ROW_HEIGHT) > 1.0) {
      throw new Error(
        `${context}: Ignore width (${ignore.frame.width}) must match single-line row height (${SINGLE_LINE_ROW_HEIGHT})`,
      );
    }
    if (item.isMultiline) {
      if (
        suggestionRow.frame.height <= SINGLE_LINE_ROW_HEIGHT + 4 ||
        Math.abs(ignore.frame.height - suggestionRow.frame.height) > 1.0
      ) {
        throw new Error(
          `${context}: multiline Ignore height (${ignore.frame.height}) must match multiline suggestion row height (${suggestionRow.frame.height})`,
        );
      }
    } else if (Math.abs(ignore.frame.height - SINGLE_LINE_ROW_HEIGHT) > 1.0) {
      throw new Error(
        `${context}: single-line Ignore hit area must be ${SINGLE_LINE_ROW_HEIGHT}x${SINGLE_LINE_ROW_HEIGHT} square, got ${ignore.frame.width}x${ignore.frame.height}`,
      );
    }
    const ignoreRight = ignore.frame.x + ignore.frame.width;
    if (ignoreRight < rootRight - 24) {
      throw new Error(
        `${context}: Ignore button (${ignoreRight}) must stay pinned to trailing edge of body (${rootRight})`,
      );
    }
  }
}

function assertFixPanelA11y(root: A11yNode | null, item: FixPanelCase): void {
  expect(root).not.toBeNull();
  const nodes = collectA11yNodes(root!);
  expect(nodes.some((n) => n.role === "dialog" && n.name === "Slacker fix suggestion")).toBe(true);
  expect(nodes.some((n) => n.role === "button" && n.name === "Close" && !n.disabled)).toBe(true);

  if (item.mode === "dictionary") {
    const visible = (item.choices ?? []).slice(0, MAX_DICTIONARY_CHOICES);
    for (const choice of visible) {
      expect(
        nodes.some((n) => n.role === "button" && n.name === `Apply "${choice}"` && !n.disabled),
      ).toBe(true);
    }
    expect(nodes.some((n) => n.role === "button" && n.name === "Ignore suggestion")).toBe(true);
    expect(
      nodes.some(
        (n) =>
          n.role === "button" &&
          (n.name === "Previous suggestion variant" || n.name === "Next suggestion variant"),
      ),
    ).toBe(false);
  } else if (item.mode === "loading") {
    expect(nodes.some((n) => n.role === "button" && n.name === "Apply suggested fix")).toBe(false);
    expect(nodes.some((n) => n.role === "button" && n.name === "Ignore suggestion")).toBe(false);
    expect(nodes.some((n) => n.role === "button" && n.name === "Copy suggested fix")).toBe(false);
  } else if (item.mode === "fallback") {
    expect(
      nodes.some((n) => n.role === "button" && n.name === "Copy suggested fix" && !n.disabled),
    ).toBe(true);
    expect(nodes.some((n) => n.role === "button" && n.name === "Apply suggested fix")).toBe(false);
  } else {
    expect(
      nodes.some((n) => n.role === "button" && n.name === "Apply suggested fix" && !n.disabled),
    ).toBe(true);
    expect(nodes.some((n) => n.role === "button" && n.name === "Ignore suggestion")).toBe(true);
    const hasMulti = (item.variantCount ?? 1) > 1;
    expect(nodes.some((n) => n.role === "button" && n.name === "Previous suggestion variant")).toBe(
      hasMulti,
    );
    expect(nodes.some((n) => n.role === "button" && n.name === "Next suggestion variant")).toBe(
      hasMulti,
    );
  }
}

function assertVisualOrder(
  tree: LayoutNode[],
  orderedTestIds: string[],
  context: string,
): void {
  const frames = orderedTestIds.map((id) => {
    const node = findLayoutNodeByTestId(tree, id);
    if (node === null) {
      throw new Error(`${context}: missing node "${id}" for focus order check`);
    }
    return { id, frame: node.frame };
  });
  for (let i = 1; i < frames.length; i += 1) {
    const prev = frames[i - 1];
    const curr = frames[i];
    const sameRow = Math.abs(curr.frame.y - prev.frame.y) <= 8;
    const ordered = sameRow ? curr.frame.x >= prev.frame.x : curr.frame.y > prev.frame.y;
    if (!ordered) {
      throw new Error(
        `${context}: expected "${prev.id}" (${prev.frame.x},${prev.frame.y}) before "${curr.id}" (${curr.frame.x},${curr.frame.y})`,
      );
    }
  }
}

for (const scheme of ["light", "dark"] as Scheme[]) {
  test(`fix panel renders all 19 fixtures without scrolling, with band order, hit-testing, and hover (${scheme})`, async () => {
    const app = await open("..", {
      width: MIN_PANEL_WIDTH,
      height: MIN_PANEL_HEIGHT,
      colorScheme: scheme,
      platform: "macos",
    });

    await app.host.send("harness.show", { view: "fix_panel" });

    for (const item of FIX_PANEL_CASES) {
      expect(item.width >= MIN_PANEL_WIDTH && item.width <= PANEL_WIDTH).toBe(true);
      expect(item.height >= MIN_PANEL_HEIGHT && item.height <= MAX_PANEL_HEIGHT).toBe(true);
      await app.setViewport(item.width, item.height);
      await app.host.send("fix_panel.show", item.payload);

      await app.waitFor(item.metaLabel);
      // Park the pointer on the non-interactive metadata band before inspecting resting
      // layout/styles (in case the previous fixture's dismiss click left the pointer over
      // a dictionary choice row), then re-send show for dictionary fixtures to reset row 0.
      await app.hover("id:fix-panel-meta");
      if (item.mode === "dictionary") {
        await app.host.send("fix_panel.show", item.payload);
        await app.waitFor(item.metaLabel);
      }
      expect(app.shows("Dismiss")).toBe(false);
      const tree = app.layoutTree() as LayoutNode[];
      if (item.isSingleWord) {
        expect(app.shows("teh → the")).toBe(false);
        expect(app.shows("teh the")).toBe(false);
        expect(app.shows("tehe")).toBe(true);
      }
      assertNoScrollNodes(tree, `${item.slug}-${scheme}`);
      assertCleanLayoutTree(
        tree,
        "fix-panel-root",
        item.width,
        item.height,
        `${item.slug}-${scheme}`,
      );
      assertBandOrder(tree, item, `${item.slug}-${scheme}`);
      assertFixPanelA11y(app.accessibility() as A11yNode | null, item);

      if (item.mode === "dictionary") {
        const visibleCount = Math.min((item.choices ?? []).length, MAX_DICTIONARY_CHOICES);
        expect(findLayoutNodeByTestId(tree, "fix-panel-choice-5")).toBeNull();

        await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);

        const restingRow0 = app.viewStyle("id:fix-panel-choice-row-0") as ViewStyleSnapshot | null;
        const restingRow1 = app.viewStyle("id:fix-panel-choice-row-1") as ViewStyleSnapshot | null;
        expect(restingRow0?.backgroundColor).toBeDefined();
        expect(restingRow1?.backgroundColor).toBeUndefined();

        await app.hover("id:fix-panel-choice-row-1");
        const hoveredTree = app.layoutTree() as LayoutNode[];
        assertDictionaryTextStartAligned(
          hoveredTree,
          visibleCount,
          `${item.slug}-${scheme}-hover-row-1`,
        );
        const hoveredRow0 = app.viewStyle("id:fix-panel-choice-row-0") as ViewStyleSnapshot | null;
        const hoveredRow1 = app.viewStyle("id:fix-panel-choice-row-1") as ViewStyleSnapshot | null;
        expect(hoveredRow0?.backgroundColor).toBeUndefined();
        expect(hoveredRow1?.backgroundColor).toBe(restingRow0?.backgroundColor);
        if (item.slug === "dictionary-choices" || item.slug === "dictionary-below") {
          expect(app.shows("tehn")).toBe(true);
        }

        // Hover Ignore (⊘) on the active row and verify a distinct hover indicator over the
        // active row surface, plus clean hit-testing.
        const restingIgnore = app.viewStyle("id:fix-panel-ignore") as ViewStyleSnapshot | null;
        expect(restingIgnore?.backgroundColor).toBeUndefined();
        await app.hover("id:fix-panel-ignore");
        const hoveredIgnore = app.viewStyle("id:fix-panel-ignore") as ViewStyleSnapshot | null;
        expect(hoveredIgnore?.backgroundColor).toBeDefined();
        expect(hoveredIgnore?.backgroundColor).not.toBe(restingIgnore?.backgroundColor);
        expect(hoveredIgnore?.backgroundColor).not.toBe(hoveredRow1?.backgroundColor);

        for (let idx = 0; idx < visibleCount; idx += 1) {
          await app.press(`id:fix-panel-choice-${idx}`);
        }
        await app.press("id:fix-panel-ignore");
        await app.press("id:fix-panel-dismiss");
      } else if (item.mode === "loading") {
        await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);

        const restingLoading = app.viewStyle("id:fix-panel-loading") as ViewStyleSnapshot | null;
        await app.hover("id:fix-panel-loading");
        const hoveredLoading = app.viewStyle("id:fix-panel-loading") as ViewStyleSnapshot | null;
        expect(hoveredLoading).toEqual(restingLoading);

        await app.press("id:fix-panel-dismiss");
      } else if (item.mode === "fallback") {
        await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);

        const restingBody = app.viewStyle("id:fix-panel-body") as ViewStyleSnapshot | null;
        await app.hover("id:fix-panel-body");
        const hoveredBody = app.viewStyle("id:fix-panel-body") as ViewStyleSnapshot | null;
        expect(hoveredBody).toEqual(restingBody);

        await app.press("role:button[Copy suggested fix]");
        await app.press("id:fix-panel-dismiss");
      } else {
        await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);

        const restingRow = app.viewStyle("id:fix-panel-suggestion-row") as ViewStyleSnapshot | null;
        const restingIgnore = app.viewStyle("id:fix-panel-ignore") as ViewStyleSnapshot | null;
        expect(restingIgnore?.backgroundColor).toBeUndefined();
        await app.hover("id:fix-panel-apply");
        const hoveredRow = app.viewStyle("id:fix-panel-suggestion-row") as ViewStyleSnapshot | null;
        expect(hoveredRow).not.toBeNull();
        expect(restingRow).not.toBeNull();
        expect(hoveredRow!.backgroundColor).not.toBe(restingRow!.backgroundColor);

        await app.hover("id:fix-panel-ignore");
        const hoveredIgnore = app.viewStyle("id:fix-panel-ignore") as ViewStyleSnapshot | null;
        expect(hoveredIgnore?.backgroundColor).toBeDefined();
        expect(hoveredIgnore?.backgroundColor).not.toBe(restingIgnore?.backgroundColor);
        expect(hoveredIgnore?.backgroundColor).not.toBe(hoveredRow!.backgroundColor);

        if (item.mode === "variants" && (item.variantCount ?? 1) > 1 && item.variantSnippets) {
          await app.press("id:fix-panel-next-variant");
          await app.waitUntil(() => app.texts().some((t) => t.includes(item.variantSnippets![1])));
          await app.press("id:fix-panel-prev-variant");
          await app.waitUntil(() => app.texts().some((t) => t.includes(item.variantSnippets![0])));
        }

        await app.press("id:fix-panel-apply");
        await app.press("id:fix-panel-ignore");
        await app.press("id:fix-panel-dismiss");
      }
    }
  }, 120_000);
}

test("fix panel keyboard focus order matches visual top-to-bottom left-to-right order", async () => {
  const variantsCase = FIX_PANEL_CASES.find((c) => c.slug === "suggestion-variants")!;
  const app = await open("..", {
    width: variantsCase.width,
    height: variantsCase.height,
    colorScheme: "light",
    platform: "macos",
  });

  await app.host.send("harness.show", { view: "fix_panel" });
  await app.host.send("fix_panel.show", variantsCase.payload);
  await app.waitFor(variantsCase.metaLabel);

  const variantTree = app.layoutTree() as LayoutNode[];
  assertVisualOrder(
    variantTree,
    [
      "fix-panel-prev-variant",
      "fix-panel-next-variant",
      "fix-panel-dismiss",
      "fix-panel-apply",
      "fix-panel-ignore",
    ],
    "suggestion-variants",
  );

  // Tab through: (prev disabled, skipped) -> next (>)
  await app.keyboard.press("tab");
  await app.keyboard.press("space");
  await app.waitUntil(() => app.texts().some((t) => t.includes(variantsCase.variantSnippets![1])));

  // Dictionary below fixture visual order: choice 0 -> Ignore (⊘) -> choice 1 -> choice 2 -> Close ([×])
  const dictBelowCase = FIX_PANEL_CASES.find((c) => c.slug === "dictionary-below")!;
  await app.setViewport(dictBelowCase.width, dictBelowCase.height);
  await app.host.send("fix_panel.show", dictBelowCase.payload);
  await app.waitFor(dictBelowCase.metaLabel);
  const dictBelowTree = app.layoutTree() as LayoutNode[];
  assertVisualOrder(
    dictBelowTree,
    [
      "fix-panel-choice-0",
      "fix-panel-ignore",
      "fix-panel-choice-1",
      "fix-panel-choice-2",
      "fix-panel-dismiss",
    ],
    "dictionary-below",
  );
});
