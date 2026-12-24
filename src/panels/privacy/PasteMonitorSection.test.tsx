import { expect, test } from "bun:test";

declare const Bun: {
  spawn(args: string[], options: { stdout: "pipe"; stderr: "pipe" }): {
    stderr: ReadableStream<Uint8Array>; exited: Promise<number>; kill(): void;
  };
};

test("the card says the organisation is watching even when its rules arrived after the panel opened", async () => {
  const script = String.raw`
    import { mock } from 'bun:test';
    import { strict as assert } from 'node:assert';
    import { JSDOM } from 'jsdom';
    const dom = new JSDOM('<div id="root"></div>', { url: 'http://localhost', pretendToBeVisual: true });
    globalThis.window = dom.window; globalThis.document = dom.window.document;
    globalThis.navigator = dom.window.navigator; globalThis.IS_REACT_ACT_ENVIRONMENT = true;
    const React = await import('react'); const { act, createElement: h } = React;
    const { createRoot } = await import('react-dom/client');
    let managed = [{ enabled: true }]; let running = true;
    mock.module('@tauri-apps/api/core', () => ({ invoke: async (name) => {
      if (name === 'get_managed_clipboard_guard_rules') return { policy_version: 1, rules: managed };
      if (name === 'paste_monitor_status') return running;
      if (name === 'paste_monitor_snooze_remaining') return 0;
      return [];
    }}));
    const none = () => null;
    mock.module('@/components/ui/bp', () => ({ Button: none, Icon: none, Switch: none, CheckboxControl: none, Tag: ({ children }) => h('span', null, children) }));
    mock.module('./src/components/shared/SectionCard', () => ({ default: ({ headerRight, children }) => h('section', null, headerRight, children) }));
    mock.module('./src/components/shared/AppConfirmDialog', () => ({ useAppConfirm: () => async () => false }));
    mock.module('./src/hooks/useEntitlements', () => ({ default: () => ({ canUse: () => false }) }));
    mock.module('./src/panels/privacy/MonitorIntros', () => ({ PasteMonitorIntro: none }));
    mock.module('./src/panels/privacy/PrivacyEventTable', () => ({ default: none }));
    mock.module('./src/panels/privacy/LocalClipboardRulesEditor', () => ({ default: none }));
    const { default: Card } = await import('./src/panels/privacy/PasteMonitorSection');
    const render = async () => {
      const host = document.createElement('div'); const root = createRoot(host);
      // The rules list the panel read on mount, before the first policy sync.
      await act(async () => { root.render(h(Card, { isAdvanced: false, searchQuery: '', enabled: false, categories: null, fleetRules: [], onPatchClipboard: none })); });
      const text = host.textContent;
      await act(async () => { root.unmount(); });
      return text;
    };
    assert.match(await render(), /ORGANISATION.*even with this/);
    managed = [];
    assert.match(await render(), /OFF/);
    managed = [{ enabled: true }]; running = false;
    assert.match(await render(), /OFF/);
    process.exit(0);
  `;
  const child = Bun.spawn(["bun", "--eval", script], { stdout: "pipe", stderr: "pipe" });
  const code = await child.exited;
  expect(await new Response(child.stderr).text()).toBe("");
  expect(code).toBe(0);
}, 30_000);
