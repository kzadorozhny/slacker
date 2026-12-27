export interface A11yNode {
  role?: string;
  label?: string;
  name: string;
  disabled: boolean;
  selected: boolean;
  children: A11yNode[];
}

export function collectA11yNodes(root: A11yNode): A11yNode[] {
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
