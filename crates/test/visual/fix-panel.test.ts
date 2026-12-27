import { expect, open, test } from "nsh/test";

import { type A11yNode, collectA11yNodes } from "./accessibility";
import { type LayoutNode, assertCleanLayoutTree } from "./layout";

const PANEL_WIDTH = 420;
const MIN_PANEL_HEIGHT = 188;
const MAX_PANEL_HEIGHT = 320;

type Scheme = "light" | "dark";

interface FixPanelCase {
  slug: string;
  kind: string;
  distance_percent: number | null;
  title: string;
  badge: string;
  suggested_text: string;
  detail: string | null;
  height: number;
  scrolls?: boolean;
}

const LONG_TEXT = Array.from(
  { length: 28 },
  (_, idx) =>
    `Paragraph ${
      idx + 1
    }: Revised wording preserves the original intent while tightening phrasing and fixing punctuation.`,
).join("\n\n");

const FALLBACK_CASES: FixPanelCase[] = [
  {
    slug: "mention-guard",
    kind: "rich_draft_mention",
    distance_percent: null,
    title: "Mention protected",
    badge: "Blocked",
    suggested_text: "Hi @alice, let's ship this today.",
    detail: "Overlaps mention node at 3..9.",
    height: MIN_PANEL_HEIGHT,
  },
  {
    slug: "embedded-object",
    kind: "rich_draft_embedded_object",
    distance_percent: null,
    title: "Embedded item protected",
    badge: "Blocked",
    suggested_text: "Looks great!",
    detail: null,
    height: MIN_PANEL_HEIGHT,
  },
  {
    slug: "structure-guard",
    kind: "rich_draft_structure",
    distance_percent: null,
    title: "Rich draft not edited",
    badge: "Blocked",
    suggested_text: "Formatted draft text ready to copy.",
    detail: "Inline link span crosses edit boundary.",
    height: 208,
  },
  {
    slug: "marker-or-focus",
    kind: "rich_draft_marker_or_focus",
    distance_percent: null,
    title: "Could not apply in place",
    badge: "Blocked",
    suggested_text: "Recovered fix text.",
    detail: null,
    height: MIN_PANEL_HEIGHT,
  },
  {
    slug: "large-rewrite-pct",
    kind: "large_rewrite",
    distance_percent: 42,
    title: "Large rewrite",
    badge: "Review",
    suggested_text: "A substantially rewritten message.",
    detail: null,
    height: MIN_PANEL_HEIGHT,
  },
  {
    slug: "large-rewrite-no-pct",
    kind: "large_rewrite",
    distance_percent: null,
    title: "Large rewrite",
    badge: "Review",
    suggested_text: "A rewritten message without distance percentage.",
    detail: "Word edit distance exceeded the 30% guardrail.",
    height: 208,
  },
  {
    slug: "stale-text",
    kind: "stale_text",
    distance_percent: null,
    title: "Draft changed",
    badge: "Outdated",
    suggested_text: "Original suggested fix.",
    detail: null,
    height: MIN_PANEL_HEIGHT,
  },
  {
    slug: "long-scrolling",
    kind: "large_rewrite",
    distance_percent: 61,
    title: "Large rewrite",
    badge: "Review",
    suggested_text: LONG_TEXT,
    detail: "Scroll to review the full rewritten draft.",
    height: MAX_PANEL_HEIGHT,
    scrolls: true,
  },
];

function assertFixPanelA11y(root: A11yNode | null): void {
  expect(root).not.toBeNull();
  const nodes = collectA11yNodes(root!);
  expect(
    nodes.some((n) => n.role === "dialog" && n.name === "Slacker fix suggestion"),
  ).toBe(true);
  expect(
    nodes.some((n) => n.role === "button" && n.name === "Dismiss" && !n.disabled),
  ).toBe(true);
  expect(
    nodes.some((n) => n.role === "button" && n.name === "Copy suggested fix" && !n.disabled),
  ).toBe(true);
}

for (const scheme of ["light", "dark"] as Scheme[]) {
  test(`fix panel renders all fallback reasons, scrolling text, and detail states (${scheme})`, async () => {
    const app = await open("..", {
      width: PANEL_WIDTH,
      height: MIN_PANEL_HEIGHT,
      colorScheme: scheme,
      platform: "macos",
    });

    await app.host.send("harness.show", { view: "fix_panel" });

    for (const item of FALLBACK_CASES) {
      await app.setViewport(PANEL_WIDTH, item.height);
      await app.host.send("fix_panel.show", {
        kind: item.kind,
        distance_percent: item.distance_percent,
        suggested_text: item.suggested_text,
        detail: item.detail,
      });

      await app.waitFor(item.title);
      expect(app.shows(item.badge)).toBe(true);
      if (item.distance_percent !== null) {
        expect(app.texts().some((t) => t.includes(`${item.distance_percent}%`))).toBe(true);
      }
      if (item.detail !== null) {
        expect(app.shows(item.detail)).toBe(true);
      }

      assertCleanLayoutTree(
        app.layoutTree() as LayoutNode[],
        "fix-panel-root",
        PANEL_WIDTH,
        item.height,
        `${item.slug}-${scheme}`,
      );
      assertFixPanelA11y(app.accessibility() as A11yNode | null);

      if (item.scrolls) {
        await app.scroll("id:fix-panel-body", 240);
      }

      // Exercise real pointer hits without occlusion (rejects with ERR_NSH_TEST_COVERED if covered).
      await app.press("role:button[Copy suggested fix]");
      await app.press("role:button[Dismiss]");

      await app.screenshot(`artifacts/fix-panel-${item.slug}-${scheme}.png`);
    }
  });
}
