import { expect, open, test } from "nsh/test";

const PANEL_WIDTH = 420;
const MIN_PANEL_HEIGHT = 188;
const MAX_PANEL_HEIGHT = 320;
const LAYOUT_TOLERANCE = 0.5;

type Scheme = "light" | "dark";

interface LayoutNode {
  type: string;
  testID?: string;
  frame: { x: number; y: number; width: number; height: number };
  hidden: boolean;
  clipped: boolean;
  children: LayoutNode[];
}

interface A11yNode {
  role?: string;
  label?: string;
  name: string;
  disabled: boolean;
  selected: boolean;
  children: A11yNode[];
}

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

function collectA11yNodes(root: A11yNode): A11yNode[] {
  const out: A11yNode[] = [];
  const stack: A11yNode[] = [root];
  while (stack.length > 0) {
    const node = stack.pop()!;
    out.push(node);
    for (let i = node.children.length - 1; i >= 0; i -= 1) {
      stack.push(node.children[i]);
    }
  }
  return out;
}

function findLayoutNodeByTestId(nodes: LayoutNode[], testId: string): LayoutNode | null {
  for (const node of nodes) {
    if (node.testID === testId) {
      return node;
    }
    const found = findLayoutNodeByTestId(node.children, testId);
    if (found !== null) {
      return found;
    }
  }
  return null;
}

function assertCleanLayoutTree(
  nodes: LayoutNode[],
  rootTestId: string,
  width: number,
  height: number,
  context: string,
): void {
  const root = findLayoutNodeByTestId(nodes, rootTestId);
  if (root === null) {
    throw new Error(`${context}: missing root layout node with testID "${rootTestId}"`);
  }
  const visit = (node: LayoutNode, insideScroll: boolean): void => {
    if (node.hidden) {
      return;
    }
    const label = node.testID ? `${node.type}[${node.testID}]` : node.type;
    const { x, y, width: w, height: h } = node.frame;
    if (w <= 0 || h <= 0) {
      throw new Error(`${context}: zero-size visible node ${label} (${w}x${h})`);
    }
    if (!insideScroll) {
      const overflows =
        x < -LAYOUT_TOLERANCE ||
        y < -LAYOUT_TOLERANCE ||
        x + w > width + LAYOUT_TOLERANCE ||
        y + h > height + LAYOUT_TOLERANCE;
      if (overflows) {
        throw new Error(
          `${context}: node ${label} (${x},${y} ${w}x${h}) overflows ${width}x${height}`,
        );
      }
      if (node.clipped) {
        throw new Error(`${context}: non-scrolling node ${label} is clipped`);
      }
    }
    const nextInsideScroll = insideScroll || node.type === "scroll";
    for (const child of node.children) {
      visit(child, nextInsideScroll);
    }
  };
  visit(root, false);
}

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
    const app = await open(".", {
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
