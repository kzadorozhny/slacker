import { expect, open, test } from "nsh/test";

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

interface SectionSpec {
  id: string;
  title: string;
  tabTestId: string;
  placeholderHeading: string;
}

const SECTIONS: SectionSpec[] = [
  {
    id: "general",
    title: "General",
    tabTestId: "settings-tab-general",
    placeholderHeading: "General preferences plug in here",
  },
  {
    id: "model-backend",
    title: "Model / Backend",
    tabTestId: "settings-tab-model-backend",
    placeholderHeading: "Model backend settings plug in here",
  },
  {
    id: "apps-permissions",
    title: "Apps & Permissions",
    tabTestId: "settings-tab-apps-permissions",
    placeholderHeading: "Apps and permissions controls plug in here",
  },
];

const VIEWPORTS = [
  { label: "680x460", width: 680, height: 460 },
  { label: "560x380", width: 560, height: 380 },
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

function assertSettingsA11y(root: A11yNode | null, active: SectionSpec): void {
  expect(root).not.toBeNull();
  const nodes = collectA11yNodes(root!);
  expect(nodes.some((n) => n.role === "tablist" && n.name === "Settings sections")).toBe(true);
  expect(
    nodes.some((n) => n.role === "tab" && n.name === active.title && n.selected),
  ).toBe(true);
  expect(
    nodes.some((n) => n.role === "tabpanel" && n.name === active.title),
  ).toBe(true);
}

for (const vp of VIEWPORTS) {
  for (const scheme of ["light", "dark"] as Scheme[]) {
    test(`settings renders all sections cleanly at ${vp.label} (${scheme})`, async () => {
      const app = await open(".", {
        width: vp.width,
        height: vp.height,
        colorScheme: scheme,
        platform: "macos",
      });

      await app.host.send("harness.show", { view: "settings" });
      await app.waitFor(SECTIONS[0].placeholderHeading);

      for (const section of SECTIONS) {
        // Real click on sidebar tab (rejects with ERR_NSH_TEST_COVERED if occluded).
        await app.press(`id:${section.tabTestId}`);
        await app.waitFor(section.placeholderHeading);

        assertCleanLayoutTree(
          app.layoutTree() as LayoutNode[],
          "settings-root",
          vp.width,
          vp.height,
          `${section.id}-${vp.label}-${scheme}`,
        );
        assertSettingsA11y(app.accessibility() as A11yNode | null, section);

        await app.screenshot(`artifacts/settings-${section.id}-${vp.label}-${scheme}.png`);
      }
    });
  }
}

test("settings supports keyboard arrow navigation across all sections", async () => {
  const app = await open(".", {
    width: 680,
    height: 460,
    colorScheme: "light",
    platform: "macos",
  });

  await app.host.send("harness.show", { view: "settings" });
  await app.waitFor(SECTIONS[0].placeholderHeading);

  await app.keyboard.press("tab");
  await app.keyboard.press("down");
  await app.waitFor(SECTIONS[1].placeholderHeading);
  assertSettingsA11y(app.accessibility() as A11yNode | null, SECTIONS[1]);

  await app.keyboard.press("down");
  await app.waitFor(SECTIONS[2].placeholderHeading);
  assertSettingsA11y(app.accessibility() as A11yNode | null, SECTIONS[2]);

  await app.keyboard.press("down");
  await app.waitFor(SECTIONS[0].placeholderHeading);
  assertSettingsA11y(app.accessibility() as A11yNode | null, SECTIONS[0]);
});
