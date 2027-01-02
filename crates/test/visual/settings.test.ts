import { expect, open, test } from "nsh/test";

import { type A11yNode, collectA11yNodes } from "./accessibility";
import { type LayoutNode, assertCleanLayoutTree } from "./layout";

type Scheme = "light" | "dark";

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
    placeholderHeading: "Launch at Login",
  },
  {
    id: "model-backend",
    title: "Model / Backend",
    tabTestId: "settings-tab-model-backend",
    placeholderHeading: "AI Provider",
  },
  {
    id: "apps-permissions",
    title: "Apps & Permissions",
    tabTestId: "settings-tab-apps-permissions",
    placeholderHeading: "Accessibility Permission",
  },
];

const VIEWPORTS = [
  { label: "680x460", width: 680, height: 460 },
  { label: "560x380", width: 560, height: 380 },
];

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
      const app = await open("..", {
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
  const app = await open("..", {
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

test("settings model-backend pane handles sync state and unavailable providers cleanly", async () => {
  for (const scheme of ["light", "dark"] as Scheme[]) {
    const app = await open("..", {
      width: 680,
      height: 460,
      colorScheme: scheme,
      platform: "macos",
    });

    await app.host.send("harness.show", { view: "settings" });
    await app.host.send("settings.select_section", { section: "model-backend" });
    await app.host.send("settings.sync_state", {
      modelBackend: {
        selected: "apple_intelligence",
        appleIntelligence: {
          available: false,
          status: "Unavailable",
          detail: "Apple Intelligence is not enabled in System Settings",
        },
        claude: {
          configured: false,
          status: "Not configured",
          detail: "missing env.ANTHROPIC_BASE_URL in ~/.claude/settings.json",
        },
      },
    });
    await app.waitFor("Not configured");

    await app.waitFor("Apple Intelligence & Siri Settings");
    await app.press("id:settings-open-apple-intelligence-settings");
    assertCleanLayoutTree(
      app.layoutTree() as LayoutNode[],
      "settings-root",
      680,
      460,
      `model-backend-apple-expanded-${scheme}`,
    );
    await app.screenshot(`artifacts/settings-model-backend-unavailable-${scheme}.png`);

    await app.press("id:settings-backend-claude");
    await app.waitFor("Re-check");
    await app.press("id:settings-claude-recheck");
    assertCleanLayoutTree(
      app.layoutTree() as LayoutNode[],
      "settings-root",
      680,
      460,
      `model-backend-claude-expanded-${scheme}`,
    );
    await app.screenshot(`artifacts/settings-model-backend-claude-${scheme}.png`);

    await app.press("id:settings-backend-none");
    await app.waitFor("Local spell and grammar checking continues with harper-core. On-demand AI rewrites stay off.");
  }
});

test("settings general pane handles degraded state and interactive controls cleanly", async () => {
  for (const scheme of ["light", "dark"] as Scheme[]) {
    const app = await open("..", {
      width: 680,
      height: 460,
      colorScheme: scheme,
      platform: "macos",
    });

    await app.host.send("harness.show", { view: "settings" });
    await app.host.send("settings.sync_state", {
      general: {
        launchAtLogin: {
          enabled: false,
          requiresApproval: true,
          status: "Requires approval in System Settings",
          error: null,
        },
        hotkey: { shortcut: "⌃⌥G", ok: false, status: "Hotkey unavailable" },
        triggerMode: "right_click",
        appVersion: "0.1.0",
        autoUpdates: false,
        updateStatus: { state: "error", message: "Unable to reach update server" },
      },
    });
    await app.waitFor("Open Login Items Settings");

    await app.press("id:settings-launch-at-login-toggle");
    await app.press("id:settings-open-login-items");
    await app.press("id:settings-trigger-hover");
    await app.press("id:settings-auto-updates-checkbox");
    await app.press("id:settings-check-updates");

    assertCleanLayoutTree(
      app.layoutTree() as LayoutNode[],
      "settings-root",
      680,
      460,
      `general-degraded-${scheme}`,
    );
    await app.screenshot(`artifacts/settings-general-degraded-${scheme}.png`);
  }
});

test("settings apps-permissions pane handles populated, compact confirm, and empty states", async () => {
  for (const scheme of ["light", "dark"] as Scheme[]) {
    const app = await open("..", {
      width: 560,
      height: 380,
      colorScheme: scheme,
      platform: "macos",
    });

    await app.host.send("harness.show", { view: "settings" });
    await app.host.send("settings.select_section", { section: "apps-permissions" });
    await app.host.send("settings.sync_state", {
      appsPermissions: {
        accessibility: {
          trusted: true,
          status: "Trusted",
          resetError: null,
          resetConfirmOpen: true,
        },
        runningApps: [
          {
            bundleId: "com.example.very.long.nested.enterprise.application.identifier",
            name: "Enterprise Documentation Workspace",
            enabled: true,
          },
        ],
        offlineApps: [
          {
            bundleId: "com.example.legacy.uninstalled.notes.client.macos",
            name: "com.example.legacy.uninstalled.notes.client.macos",
          },
        ],
        excludedHosts: ["very-long-internal-engineering-subdomain.example-corp.internal"],
      },
    });
    await app.waitFor("Confirm Reset");
    await app.press("id:settings-reset-accessibility-cancel");
    await app.press("id:settings-reset-accessibility");
    await app.waitFor("Confirm Reset");
    await app.screenshot(`artifacts/settings-apps-permissions-compact-${scheme}.png`);

    await app.host.send("settings.sync_state", {
      appsPermissions: {
        accessibility: {
          trusted: false,
          status: "Permission needed",
          resetError: null,
          resetConfirmOpen: false,
        },
        runningApps: [],
        offlineApps: [],
        excludedHosts: [],
      },
    });
    await app.waitFor("No other regular apps are currently running.");
    assertCleanLayoutTree(
      app.layoutTree() as LayoutNode[],
      "settings-root",
      560,
      380,
      `apps-permissions-empty-${scheme}`,
    );
    await app.screenshot(`artifacts/settings-apps-permissions-empty-${scheme}.png`);
  }
});
