import { expect, open, test } from "nsh/test";

import { type A11yNode, collectA11yNodes } from "./accessibility";
import { type LayoutNode, assertCleanLayoutTree, findLayoutNodeByTestId } from "./layout";

const PANEL_WIDTH = 420;
const MIN_PANEL_HEIGHT = 188;
const MAX_PANEL_HEIGHT = 320;
const MAX_DICTIONARY_CHOICES = 5;

type Scheme = "light" | "dark";

interface ViewStyleSnapshot {
  backgroundColor?: string;
  borderColors?: string[];
  opacity: number;
  effectiveOpacity: number;
}

interface FixPanelCase {
  slug: string;
  mode: "dictionary" | "suggestion" | "variants" | "fallback";
  payload: Record<string, unknown>;
  title: string;
  badge: string;
  detail: string | null;
  distancePercent?: number | null;
  choices?: string[];
  variantCount?: number;
  variantExplanations?: string[];
  height: number;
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

const FIX_PANEL_CASES: FixPanelCase[] = [
  {
    slug: "dictionary-choices",
    mode: "dictionary",
    title: "Spelling suggestions",
    badge: "Suggestion",
    detail: "Unknown word in paragraph 1.",
    choices: ["the", "ten", "tea"],
    height: 222,
    payload: {
      kind: "dictionary_choices",
      paragraph_index: 0,
      span_index: 0,
      start_utf16: 0,
      end_utf16: 3,
      original: "teh",
      choices: ["the", "ten", "tea"],
      explanation: 'Choose a replacement for "teh".',
      detail: "Unknown word in paragraph 1.",
    },
  },
  {
    slug: "dictionary-choices-capped",
    mode: "dictionary",
    title: "Spelling suggestions",
    badge: "Suggestion",
    detail: "Showing top 5 of 8 suggestions.",
    choices: ["their", "there", "therefore", "other", "either", "rather", "tether", "three"],
    height: 290,
    payload: {
      kind: "dictionary_choices",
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
    title: "Suggested fix",
    badge: "Suggestion",
    detail: "Spelling error in paragraph 2.",
    height: 216,
    payload: {
      kind: "suggestion",
      paragraph_index: 1,
      span_index: 2,
      start_utf16: 10,
      end_utf16: 13,
      original: "teh",
      replacement: "the",
      explanation: 'Replace "teh" with "the".',
      detail: "Spelling error in paragraph 2.",
    },
  },
  {
    slug: "suggestion-insert",
    mode: "suggestion",
    title: "Suggested fix",
    badge: "Suggestion",
    detail: null,
    height: 196,
    payload: {
      kind: "suggestion",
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
    title: "Suggested fix",
    badge: "Suggestion",
    detail: null,
    height: 196,
    payload: {
      kind: "suggestion",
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
    slug: "ai-rewrite",
    mode: "variants",
    title: "Suggested rewrite",
    badge: "AI Rewrite",
    detail: "AI rewrite of selected sentence.",
    variantCount: 1,
    variantExplanations: ["Tighten sentence for clarity and conciseness."],
    height: 276,
    payload: {
      kind: "suggestion_variants",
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
    title: "Suggested rewrite",
    badge: "AI Rewrite",
    detail: "Variant 1 of 3.",
    variantCount: 3,
    variantExplanations: [
      "Option 1: Concise and collaborative tone.",
      "Option 2: Direct question format.",
      "Option 3: Polite and formal phrasing.",
    ],
    height: 256,
    payload: {
      kind: "suggestion_variants",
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
    title: "Mention protected",
    badge: "Blocked",
    detail: "Overlaps mention node at 3..9.",
    height: 208,
    payload: {
      kind: "rich_draft_mention",
      distance_percent: null,
      suggested_text: "Hi @alice, let's ship this today.",
      detail: "Overlaps mention node at 3..9.",
    },
  },
  {
    slug: "embedded-object",
    mode: "fallback",
    title: "Embedded item protected",
    badge: "Blocked",
    detail: null,
    height: MIN_PANEL_HEIGHT,
    payload: {
      kind: "rich_draft_embedded_object",
      distance_percent: null,
      suggested_text: "Looks great!",
      detail: null,
    },
  },
  {
    slug: "structure-guard",
    mode: "fallback",
    title: "Rich draft not edited",
    badge: "Blocked",
    detail: "Inline link span crosses edit boundary.",
    height: 208,
    payload: {
      kind: "rich_draft_structure",
      distance_percent: null,
      suggested_text: "Formatted draft text ready to copy.",
      detail: "Inline link span crosses edit boundary.",
    },
  },
  {
    slug: "marker-or-focus",
    mode: "fallback",
    title: "Could not apply in place",
    badge: "Blocked",
    detail: null,
    height: MIN_PANEL_HEIGHT,
    payload: {
      kind: "rich_draft_marker_or_focus",
      distance_percent: null,
      suggested_text: "Recovered fix text.",
      detail: null,
    },
  },
  {
    slug: "large-rewrite-pct",
    mode: "fallback",
    title: "Large rewrite",
    badge: "Review",
    detail: null,
    distancePercent: 42,
    height: MIN_PANEL_HEIGHT,
    payload: {
      kind: "large_rewrite",
      distance_percent: 42,
      suggested_text: "A substantially rewritten message.",
      detail: null,
    },
  },
  {
    slug: "large-rewrite-no-pct",
    mode: "fallback",
    title: "Large rewrite",
    badge: "Review",
    detail: "Word edit distance exceeded the 30% guardrail.",
    distancePercent: null,
    height: 208,
    payload: {
      kind: "large_rewrite",
      distance_percent: null,
      suggested_text: "A rewritten message without distance percentage.",
      detail: "Word edit distance exceeded the 30% guardrail.",
    },
  },
  {
    slug: "stale-text",
    mode: "fallback",
    title: "Draft changed",
    badge: "Outdated",
    detail: null,
    height: MIN_PANEL_HEIGHT,
    payload: {
      kind: "stale_text",
      distance_percent: null,
      suggested_text: "Original suggested fix.",
      detail: null,
    },
  },
  {
    slug: "medium-text",
    mode: "fallback",
    title: "Large rewrite",
    badge: "Review",
    detail: "Wraps across multiple lines cleanly.",
    distancePercent: 38,
    height: 268,
    payload: {
      kind: "large_rewrite",
      distance_percent: 38,
      suggested_text: MEDIUM_TEXT,
      detail: "Wraps across multiple lines cleanly.",
    },
  },
  {
    slug: "long-truncated",
    mode: "fallback",
    title: "Large rewrite",
    badge: "Review",
    detail: "Preview truncated; Copy sends the full draft.",
    distancePercent: 61,
    height: 268,
    payload: {
      kind: "large_rewrite",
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
  test(`fix panel renders all 16 fixtures without scrolling, with hit-testing and hover (${scheme})`, async () => {
    const app = await open("..", {
      width: PANEL_WIDTH,
      height: MIN_PANEL_HEIGHT,
      colorScheme: scheme,
      platform: "macos",
    });

    await app.host.send("harness.show", { view: "fix_panel" });

    for (const item of FIX_PANEL_CASES) {
      await app.setViewport(PANEL_WIDTH, item.height);
      expect(item.height <= MAX_PANEL_HEIGHT).toBe(true);
      await app.host.send("fix_panel.show", item.payload);

      await app.waitFor(item.title);
      expect(app.shows(item.badge)).toBe(true);
      if (item.distancePercent !== undefined && item.distancePercent !== null) {
        expect(app.texts().some((t) => t.includes(`${item.distancePercent}%`))).toBe(true);
      }
      if (item.detail !== null) {
        expect(app.shows(item.detail)).toBe(true);
      }
      expect(app.shows("Dismiss")).toBe(false);

      const tree = app.layoutTree() as LayoutNode[];
      assertNoScrollNodes(tree, `${item.slug}-${scheme}`);
      assertCleanLayoutTree(tree, "fix-panel-root", PANEL_WIDTH, item.height, `${item.slug}-${scheme}`);
      assertFixPanelA11y(app.accessibility() as A11yNode | null, item);

      if (item.mode === "dictionary") {
        const visibleCount = Math.min((item.choices ?? []).length, MAX_DICTIONARY_CHOICES);
        expect(findLayoutNodeByTestId(tree, "fix-panel-choice-5")).toBeNull();

        // Capture resting screenshot before hover mutation.
        await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);

        // Verify hover highlight on dictionary pill.
        const resting = app.viewStyle("id:fix-panel-choice-0") as ViewStyleSnapshot | null;
        await app.hover("id:fix-panel-choice-0");
        const hovered = app.viewStyle("id:fix-panel-choice-0") as ViewStyleSnapshot | null;
        expect(hovered).not.toBeNull();
        expect(resting).not.toBeNull();
        expect(
          hovered!.backgroundColor !== resting!.backgroundColor ||
            JSON.stringify(hovered!.borderColors) !== JSON.stringify(resting!.borderColors),
        ).toBe(true);

        // Pointer hit-test all visible pills, Ignore, and Close (rejects with ERR_NSH_TEST_COVERED if covered).
        for (let idx = 0; idx < visibleCount; idx += 1) {
          await app.press(`id:fix-panel-choice-${idx}`);
        }
        await app.press("id:fix-panel-ignore");
        await app.press("id:fix-panel-dismiss");
      } else if (item.mode === "fallback") {
        await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);

        // Verify hover is disabled on fallback preview.
        const restingBody = app.viewStyle("id:fix-panel-body") as ViewStyleSnapshot | null;
        await app.hover("id:fix-panel-body");
        const hoveredBody = app.viewStyle("id:fix-panel-body") as ViewStyleSnapshot | null;
        expect(hoveredBody).toEqual(restingBody);

        await app.press("role:button[Copy suggested fix]");
        await app.press("id:fix-panel-dismiss");
      } else {
        await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);

        // Verify hover highlight on clickable diff container.
        const restingDiff = app.viewStyle("id:fix-panel-apply") as ViewStyleSnapshot | null;
        await app.hover("id:fix-panel-apply");
        const hoveredDiff = app.viewStyle("id:fix-panel-apply") as ViewStyleSnapshot | null;
        expect(hoveredDiff).not.toBeNull();
        expect(restingDiff).not.toBeNull();
        expect(hoveredDiff!.backgroundColor).not.toBe(restingDiff!.backgroundColor);

        if (item.mode === "variants" && (item.variantCount ?? 1) > 1 && item.variantExplanations) {
          await app.press("id:fix-panel-next-variant");
          await app.waitFor(item.variantExplanations[1]);
          await app.press("id:fix-panel-prev-variant");
          await app.waitFor(item.variantExplanations[0]);
        }

        await app.press("id:fix-panel-apply");
        await app.press("id:fix-panel-ignore");
        await app.press("id:fix-panel-dismiss");
      }
    }
  });
}

test("fix panel keyboard focus order matches visual top-to-bottom left-to-right order", async () => {
  const variantsCase = FIX_PANEL_CASES.find((c) => c.slug === "suggestion-variants")!;
  const app = await open("..", {
    width: PANEL_WIDTH,
    height: variantsCase.height,
    colorScheme: "light",
    platform: "macos",
  });

  await app.host.send("harness.show", { view: "fix_panel" });
  await app.host.send("fix_panel.show", variantsCase.payload);
  await app.waitFor(variantsCase.variantExplanations![0]);

  const variantTree = app.layoutTree() as LayoutNode[];
  assertVisualOrder(
    variantTree,
    [
      "fix-panel-dismiss",
      "fix-panel-apply",
      "fix-panel-ignore",
      "fix-panel-prev-variant",
      "fix-panel-next-variant",
    ],
    "suggestion-variants",
  );

  // Tab through: [×] -> diff -> Ignore -> (prev disabled, skipped) -> next (>)
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  await app.keyboard.press("space");
  await app.waitFor(variantsCase.variantExplanations![1]);

  // Dictionary fixture visual order: [×] -> pills 0..2 -> Ignore
  const dictCase = FIX_PANEL_CASES.find((c) => c.slug === "dictionary-choices")!;
  await app.setViewport(PANEL_WIDTH, dictCase.height);
  await app.host.send("fix_panel.show", dictCase.payload);
  await app.waitFor(dictCase.title);
  const dictTree = app.layoutTree() as LayoutNode[];
  assertVisualOrder(
    dictTree,
    [
      "fix-panel-dismiss",
      "fix-panel-choice-0",
      "fix-panel-choice-1",
      "fix-panel-choice-2",
      "fix-panel-ignore",
    ],
    "dictionary-choices",
  );
});
