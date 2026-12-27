/** Subpixel rounding tolerance in points for layout bounds checks. */
export const LAYOUT_TOLERANCE = 0.5;

export interface LayoutNode {
  type: string;
  testID?: string;
  frame: { x: number; y: number; width: number; height: number };
  hidden: boolean;
  clipped: boolean;
  children: LayoutNode[];
}

export function findLayoutNodeByTestId(nodes: LayoutNode[], testId: string): LayoutNode | null {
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

export function assertCleanLayoutTree(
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
